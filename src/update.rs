//! Signed self-update from GitHub Releases.
//!
//! A release carries three assets: `meeeh.exe`, `update.json` (version, size, SHA-256 of the EXE) and
//! `update.json.sig` (ECDSA P-256 signature of update.json, hex). meeeh trusts only the public key built into it:
//! the manifest signature is checked first, then the downloaded EXE must match the signed size and hash.
//!
//! Installing never touches the data folder. The running EXE is renamed to `meeeh.exe.old`, the new one takes its
//! place and must pass `--self-test <version>` (starts the renderer, reads the data file without writing). If any
//! step fails the old EXE is put back. The new version is used from the next start; `.old` is removed then.
//!
//! Only builds made by the release workflow know a repository (MEEEH_UPDATE_REPO at build time), so personal and
//! local builds never replace themselves with a public build.

use crate::crypto;
use crate::util::wide;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const VERSION: &str = match option_env!("MEEEH_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
const REPO: Option<&str> = option_env!("MEEEH_UPDATE_REPO");
const PUBLIC_KEY_HEX: &str = match option_env!("MEEEH_UPDATE_PUBKEY") {
    Some(k) => k,
    None => include_str!("../res/update-key.pub"),
};
const PRODUCT: &str = "meeeh";
const MAX_EXE: usize = 64 << 20;
const MAX_SMALL: usize = 256 << 10;

#[derive(Debug, Deserialize, Clone, PartialEq)]
pub struct Manifest {
    pub product: String,
    pub version: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// This build has no update source (personal or local build).
    NotConfigured,
    UpToDate,
    /// The new version is in place and starts next time.
    Installed(String),
    /// A newer version exists, but automatic install skipped it (it failed before).
    Skipped(String),
    /// The new version was installed but failed its checks; the previous version was put back.
    RolledBack(String, String),
}

/// Where update files come from: the latest GitHub release, or (for testing) a folder URL from MEEEH_UPDATE_URL.
fn source() -> Option<Source> {
    if let Ok(base) = std::env::var("MEEEH_UPDATE_URL") {
        let base = base.trim_end_matches('/').to_string();
        // Plain http only for this PC; signatures are checked either way.
        let ok = base.starts_with("https://") || base.starts_with("http://127.0.0.1") || base.starts_with("http://localhost");
        return ok.then_some(Source::Folder(base));
    }
    REPO.map(|r| Source::GitHub(r.to_string()))
}

enum Source {
    GitHub(String),
    Folder(String),
}

pub fn configured() -> bool {
    source().is_some()
}

struct Assets {
    manifest: String,
    signature: String,
    exe: String,
}

fn assets(src: &Source) -> Result<Assets, String> {
    match src {
        Source::Folder(base) => Ok(Assets {
            manifest: format!("{base}/update.json"),
            signature: format!("{base}/update.json.sig"),
            exe: format!("{base}/meeeh.exe"),
        }),
        Source::GitHub(repo) => {
            #[derive(Deserialize)]
            struct Asset {
                name: String,
                browser_download_url: String,
            }
            #[derive(Deserialize)]
            struct Release {
                assets: Vec<Asset>,
            }
            let body = http_get(&format!("https://api.github.com/repos/{repo}/releases/latest"), MAX_SMALL)?;
            let rel: Release = serde_json::from_slice(&body).map_err(|_| "GitHub sent an unexpected answer.".to_string())?;
            let find = |n: &str| {
                rel.assets.iter().find(|a| a.name == n).map(|a| a.browser_download_url.clone()).ok_or_else(|| format!("The latest release has no {n}."))
            };
            Ok(Assets { manifest: find("update.json")?, signature: find("update.json.sig")?, exe: find("meeeh.exe")? })
        }
    }
}

fn public_key() -> Vec<u8> {
    from_hex(PUBLIC_KEY_HEX.trim()).unwrap_or_default()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Parses "1.2.3" (extra parts and a leading "v" are allowed) for comparison.
pub fn parse_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let parts: Option<Vec<u64>> = v.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Checks the signed manifest. Returns it only if the signature is valid for our key.
pub fn verify_manifest(manifest: &[u8], signature_hex: &[u8], key: &[u8]) -> Result<Manifest, String> {
    let sig = std::str::from_utf8(signature_hex).ok().and_then(|s| from_hex(s.trim())).ok_or("The update signature is unreadable.")?;
    if !crypto::ecdsa_p256_verify(key, manifest, &sig) {
        return Err("The update is not signed by the meeeh release key. It was not installed.".into());
    }
    let m: Manifest = serde_json::from_slice(manifest).map_err(|_| "The update description is unreadable.".to_string())?;
    if m.product != PRODUCT || parse_version(&m.version).is_none() || m.file != "meeeh.exe" || m.size as usize > MAX_EXE {
        return Err("The update description is not for meeeh.".into());
    }
    Ok(m)
}

/// The downloaded EXE must be exactly what the signed manifest describes.
pub fn verify_exe(m: &Manifest, exe: &[u8]) -> Result<(), String> {
    if exe.len() as u64 != m.size {
        return Err("The download is incomplete. Nothing was changed.".into());
    }
    if !crypto::hex(&crypto::sha256(exe)).eq_ignore_ascii_case(&m.sha256) {
        return Err("The download is damaged (checksum mismatch). Nothing was changed.".into());
    }
    if exe.len() < 2 || &exe[..2] != b"MZ" {
        return Err("The download is not a Windows program. Nothing was changed.".into());
    }
    Ok(())
}

/// Full update run (used by the background check, the Settings button and `--update-now`).
/// `skip` is a version that failed before; automatic runs do not retry it.
pub fn run(skip: Option<&str>) -> Result<Outcome, String> {
    let Some(src) = source() else { return Ok(Outcome::NotConfigured) };
    let a = assets(&src)?;
    let manifest = http_get(&a.manifest, MAX_SMALL)?;
    let signature = http_get(&a.signature, 1024)?;
    let m = verify_manifest(&manifest, &signature, &public_key())?;
    if !is_newer(&m.version, VERSION) {
        return Ok(Outcome::UpToDate);
    }
    if skip.is_some_and(|s| s == m.version) {
        return Ok(Outcome::Skipped(m.version));
    }
    let exe = http_get(&a.exe, MAX_EXE)?;
    verify_exe(&m, &exe)?;
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    match install(&current, &exe, &m.version) {
        Ok(()) => Ok(Outcome::Installed(m.version)),
        Err(e) => Ok(Outcome::RolledBack(m.version, e)),
    }
}

pub fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

fn staged_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.update")
}

fn move_file(from: &Path, to: &Path, replace: bool) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::*;
    let (a, b) = (crate::util::wide_path(from), crate::util::wide_path(to));
    let flags = MOVEFILE_WRITE_THROUGH | if replace { MOVEFILE_REPLACE_EXISTING } else { MOVE_FILE_FLAGS(0) };
    unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), flags).map_err(|e| e.message()) }
}

/// Puts `new_exe` in place of `current`, checks it, and restores the old one on any failure.
pub fn install(current: &Path, new_exe: &[u8], version: &str) -> Result<(), String> {
    let staged = staged_path(current);
    let old = old_path(current);
    std::fs::write(&staged, new_exe).map_err(|_| "meeeh cannot write next to its own file, so it cannot update itself in this folder.".to_string())?;
    // A previous update may have left the old file (it is in use until that version exits).
    if old.exists() && std::fs::remove_file(&old).is_err() {
        let _ = std::fs::remove_file(&staged);
        return Err("A previous update is still finishing. Restart meeeh and try again.".into());
    }
    // A running program can be renamed (not deleted): this keeps the current version as the rollback copy.
    if let Err(e) = move_file(current, &old, false) {
        let _ = std::fs::remove_file(&staged);
        return Err(format!("Could not set the current version aside: {e}"));
    }
    let rollback = |why: String| -> Result<(), String> {
        let _ = std::fs::remove_file(current);
        match move_file(&old, current, true) {
            Ok(()) => Err(format!("{why} The previous version was kept.")),
            Err(e) => Err(format!("{why} Restoring the previous version failed ({e}); it is saved as {}.", old.display())),
        }
    };
    if let Err(e) = move_file(&staged, current, false) {
        let _ = std::fs::remove_file(&staged);
        return rollback(format!("Could not put the new version in place ({e})."));
    }
    if let Err(e) = self_test(current, version) {
        return rollback(format!("The new version failed its self-check ({e})."));
    }
    Ok(())
}

/// Runs `exe --self-test <version>` hidden and waits for a clean exit.
fn self_test(exe: &Path, version: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = std::process::Command::new(exe)
        .args(["--self-test", version])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("could not start: {e}"))?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() { Ok(()) } else { Err(format!("exit code {}", status.code().unwrap_or(-1))) };
            }
            Ok(None) if start.elapsed() < Duration::from_secs(30) => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                return Err("no answer within 30 seconds".into());
            }
        }
    }
}

/// `--self-test <version>`: the checks a new version must pass before it is kept. Shows no window, writes nothing.
pub fn self_test_main(expected: &str) -> i32 {
    if expected != VERSION {
        return 3;
    }
    let ok = (|| -> windows::core::Result<()> {
        unsafe {
            windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED).ok()?;
        }
        let f = crate::gfx::Factories::new()?;
        let dc = crate::gfx::Device::probe(&f)?;
        crate::images::load_embedded(&f, &dc, crate::assets::STEAM_LOGO_PNG, 64)?;
        Ok(())
    })();
    if ok.is_err() {
        return 4;
    }
    // The saved accounts must still be readable by this version.
    if crate::store::data_file().exists() && !matches!(crate::store::load().1, crate::store::LoadOutcome::Loaded) {
        return 5;
    }
    0
}

/// `--update-now`: prints the result to the console it was started from.
pub fn cli() -> i32 {
    unsafe {
        let _ = windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
    }
    let (data, _) = crate::store::load();
    let r = run(None);
    let (msg, code) = match &r {
        Ok(Outcome::NotConfigured) => ("updates are not configured for this build".to_string(), 0),
        Ok(Outcome::UpToDate) => (format!("up to date ({VERSION})"), 0),
        Ok(Outcome::Installed(v)) => (format!("installed {v}"), 10),
        Ok(Outcome::Skipped(v)) => (format!("skipped {v}"), 0),
        Ok(Outcome::RolledBack(v, why)) => (format!("rolled back {v}: {why}"), 1),
        Err(e) => (format!("failed: {e}"), 1),
    };
    drop(data);
    println!("meeeh {VERSION}: {msg}");
    code
}

/// After an update: removes the previous version's file (it is free once that version has exited).
pub fn cleanup_after_update() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let _ = std::fs::remove_file(staged_path(&exe));
    let old = old_path(&exe);
    old.exists() && std::fs::remove_file(&old).is_ok()
}

/// Starts the installed (new) version and tells it to wait until this process has exited.
pub fn restart() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // current_exe() of a renamed running program points at the renamed file; the new version has the original name.
    let target = if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("old")) { exe.with_extension("") } else { exe };
    std::process::Command::new(&target)
        .args(["--after-update", &std::process::id().to_string()])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start the new version: {e}"))
}

/// Waits (up to 15 s) for the previous meeeh process to exit, so the new one can take over.
pub fn wait_for_previous(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, 15_000);
            let _ = CloseHandle(h);
        }
    }
}

// ------------------------------------------------------------------ HTTP (WinHTTP, part of Windows)

fn http_get(url: &str, max: usize) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::*;
    const OFFLINE: &str = "Could not reach the update server. Check your internet connection.";
    struct H(*mut core::ffi::c_void);
    impl Drop for H {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }
    let https = url.starts_with("https://");
    if !https && !url.starts_with("http://") {
        return Err("Unsupported update address.".into());
    }
    let rest = url.split_once("://").map(|x| x.1).unwrap_or("");
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, p.parse::<u16>().unwrap_or(0)),
        _ => (hostport, if https { 443 } else { 80 }),
    };
    let agent = wide(&format!("meeeh/{VERSION}"));
    let host_w = wide(host);
    let path_w = wide(path);
    let verb = wide("GET");
    unsafe {
        let session = H(WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(OFFLINE.into());
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let conn = H(WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), port, 0));
        if conn.0.is_null() {
            return Err(OFFLINE.into());
        }
        let flags = if https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let req = H(WinHttpOpenRequest(conn.0, PCWSTR(verb.as_ptr()), PCWSTR(path_w.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags));
        if req.0.is_null() {
            return Err(OFFLINE.into());
        }
        let headers: Vec<u16> = "Accept: application/vnd.github+json, application/octet-stream\r\n".encode_utf16().collect();
        WinHttpSendRequest(req.0, Some(&headers), None, 0, 0, 0).map_err(|_| OFFLINE.to_string())?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|_| OFFLINE.to_string())?;
        let mut status = 0u32;
        let mut len = 4u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|_| OFFLINE.to_string())?;
        if status != 200 {
            return Err(if status == 404 { "No published update was found.".into() } else { format!("The update server answered with error {status}.") });
        }
        let mut body = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(req.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut read).map_err(|_| "The download was interrupted. Nothing was changed.".to_string())?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buf[..read as usize]);
            if body.len() > max {
                return Err("The download is larger than expected. Nothing was changed.".into());
            }
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(m: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (private, public) = crypto::ecdsa_p256_generate().unwrap();
        let sig = crypto::hex(&crypto::ecdsa_p256_sign(&private, m.as_bytes()).unwrap());
        (m.as_bytes().to_vec(), sig.into_bytes(), public)
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn manifest_signature_is_required() {
        let exe = b"MZ fake program";
        let m = format!(r#"{{"product":"meeeh","version":"9.0.0","file":"meeeh.exe","size":{},"sha256":"{}"}}"#, exe.len(), crypto::hex(&crypto::sha256(exe)));
        let (manifest, sig, key) = signed(&m);
        let parsed = verify_manifest(&manifest, &sig, &key).unwrap();
        assert!(verify_exe(&parsed, exe).is_ok());
        // tampered manifest, wrong key, garbage signature
        let tampered = m.replace("9.0.0", "9.0.1");
        assert!(verify_manifest(tampered.as_bytes(), &sig, &key).is_err());
        let (_, _, other) = signed("x");
        assert!(verify_manifest(&manifest, &sig, &other).is_err());
        assert!(verify_manifest(&manifest, b"zz", &key).is_err());
        // corrupted or truncated download
        let mut bad = exe.to_vec();
        bad[4] ^= 1;
        assert!(verify_exe(&parsed, &bad).is_err());
        assert!(verify_exe(&parsed, &exe[..5]).is_err());
    }

    #[test]
    fn foreign_manifests_are_rejected() {
        let (manifest, sig, key) = signed(r#"{"product":"other","version":"9.0.0","file":"meeeh.exe","size":1,"sha256":"00"}"#);
        assert!(verify_manifest(&manifest, &sig, &key).is_err());
    }

    #[test]
    fn built_in_key_is_valid() {
        assert_eq!(public_key().len(), 64);
    }

    #[test]
    fn install_puts_back_the_old_version_when_the_new_one_fails() {
        let dir = std::env::temp_dir().join(format!("meeeh-install-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let current = dir.join("meeeh.exe");
        // "current version": a copy of a small Windows program
        let sys = crate::util::env_path("SystemRoot").unwrap().join("System32").join("where.exe");
        std::fs::copy(&sys, &current).unwrap();
        let before = std::fs::read(&current).unwrap();
        // the "new version" is a program that does not understand --self-test (where.exe fails on these args)
        let new = std::fs::read(&sys).unwrap();
        let r = install(&current, &new, "9.9.9");
        assert!(r.is_err(), "{r:?}");
        assert_eq!(std::fs::read(&current).unwrap(), before);
        assert!(!old_path(&current).exists());
        assert!(!staged_path(&current).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
