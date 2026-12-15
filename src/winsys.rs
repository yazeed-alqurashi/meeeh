//! Registry, process and launcher helpers.

use crate::util::{wide, wide_path};
use std::path::{Path, PathBuf};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;

// ---------------------------------------------------------------- registry (HKCU only)

pub fn reg_get_string(root: HKEY, path: &str, name: &str) -> Option<String> {
    let p = wide(path);
    let n = wide(name);
    let mut len = 0u32;
    unsafe {
        if RegGetValueW(root, PCWSTR(p.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, None, None, Some(&mut len)).is_err() {
            return None;
        }
        let mut buf = vec![0u16; (len as usize / 2) + 1];
        let mut len2 = (buf.len() * 2) as u32;
        if RegGetValueW(root, PCWSTR(p.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut len2)).is_err() {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn reg_get_dword(root: HKEY, path: &str, name: &str) -> Option<u32> {
    let p = wide(path);
    let n = wide(name);
    let mut v = 0u32;
    let mut len = 4u32;
    unsafe {
        RegGetValueW(root, PCWSTR(p.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as _), Some(&mut len))
            .ok()
            .ok()?;
    }
    Some(v)
}

pub fn reg_set_string(root: HKEY, path: &str, name: &str, value: &str) -> windows::core::Result<()> {
    let p = wide(path);
    let n = wide(name);
    let v = wide(value);
    unsafe {
        RegSetKeyValueW(root, PCWSTR(p.as_ptr()), PCWSTR(n.as_ptr()), REG_SZ.0, Some(v.as_ptr() as _), (v.len() * 2) as u32).ok()
    }
}

pub fn reg_set_dword(root: HKEY, path: &str, name: &str, value: u32) -> windows::core::Result<()> {
    let p = wide(path);
    let n = wide(name);
    unsafe { RegSetKeyValueW(root, PCWSTR(p.as_ptr()), PCWSTR(n.as_ptr()), REG_DWORD.0, Some(&value as *const u32 as _), 4).ok() }
}

pub fn reg_delete_value(root: HKEY, path: &str, name: &str) {
    let p = wide(path);
    let n = wide(name);
    unsafe {
        let _ = RegDeleteKeyValueW(root, PCWSTR(p.as_ptr()), PCWSTR(n.as_ptr()));
    }
}

// ---------------------------------------------------------------- processes

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub exe: String, // file name only
}

pub fn processes() -> Vec<Proc> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                out.push(Proc { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe: String::from_utf16_lossy(&e.szExeFile[..end]) });
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub fn find(names: &[&str]) -> Vec<Proc> {
    processes().into_iter().filter(|p| names.iter().any(|n| p.exe.eq_ignore_ascii_case(n))).collect()
}

pub fn is_running(names: &[&str]) -> bool {
    !find(names).is_empty()
}

pub fn image_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

pub fn terminate(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else { return false };
        let ok = TerminateProcess(h, 1).is_ok();
        let _ = WaitForSingleObject(h, 3000);
        let _ = CloseHandle(h);
        ok
    }
}

/// Waits until none of the named processes run, up to `timeout_ms`. Returns true if all exited.
pub fn wait_gone(names: &[&str], timeout_ms: u64) -> bool {
    let start = std::time::Instant::now();
    loop {
        if !is_running(names) {
            return true;
        }
        if start.elapsed().as_millis() as u64 >= timeout_ms {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

/// Force-closes every process with one of the given names. Returns false if some survived.
pub fn kill_all(names: &[&str]) -> bool {
    for p in find(names) {
        terminate(p.pid);
    }
    wait_gone(names, 4000)
}

/// Why a launch failed, in words a user can act on.
#[derive(Debug, PartialEq)]
pub enum LaunchError {
    /// Windows asked for administrator permission and the user declined it.
    ElevationDeclined,
    Other(String),
}

impl LaunchError {
    pub fn message(&self, what: &str) -> String {
        match self {
            LaunchError::ElevationDeclined => format!(
                "Could not start {what}: Windows asked for administrator permission and it was declined. \
                 {what} is set to run as administrator in its compatibility settings."
            ),
            LaunchError::Other(e) => format!("Could not start {what}: {e}"),
        }
    }
}

const ERROR_ELEVATION_REQUIRED_CODE: u32 = 740;
const ERROR_CANCELLED_CODE: u32 = 1223;

/// Starts a program detached, with its own folder as working directory.
///
/// Uses the shell (ShellExecuteExW), not CreateProcessW: the shell honours the program's manifest and its
/// compatibility settings ("Run this program as an administrator"), and shows the normal UAC prompt when
/// Windows requires elevation. meeeh itself never runs elevated. "runas" is used only as a fallback when
/// the normal launch reports that elevation is required.
pub fn launch(exe: &Path, args: &str) -> Result<(), LaunchError> {
    match shell_execute(exe, args, None) {
        Err(code) if code == ERROR_ELEVATION_REQUIRED_CODE => match shell_execute(exe, args, Some("runas")) {
            Ok(()) => Ok(()),
            Err(code) => Err(launch_error(code)),
        },
        Err(code) => Err(launch_error(code)),
        Ok(()) => Ok(()),
    }
}

fn launch_error(code: u32) -> LaunchError {
    if code == ERROR_CANCELLED_CODE {
        LaunchError::ElevationDeclined
    } else {
        LaunchError::Other(windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(code)).message())
    }
}

fn shell_execute(exe: &Path, args: &str, verb: Option<&str>) -> Result<(), u32> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file = wide_path(exe);
    let params = wide(args);
    let dir = exe.parent().map(wide_path);
    let verb_w = verb.map(wide);
    unsafe {
        // The shell needs COM on the calling thread; launches run on worker threads.
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            // NO_UI: errors come back to meeeh instead of a shell message box. The UAC prompt is not affected.
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: verb_w.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(params.as_ptr()) },
            lpDirectory: dir.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let r = ShellExecuteExW(&mut info);
        let code = if r.is_err() { GetLastError().0 } else { 0 };
        if !info.hProcess.is_invalid() {
            let _ = CloseHandle(info.hProcess);
        }
        if com {
            CoUninitialize();
        }
        if code == 0 && r.is_ok() { Ok(()) } else { Err(if code == 0 { 1 } else { code }) }
    }
}

/// True if Windows is set to always run `exe` as administrator (Compatibility tab, or an
/// AppCompat "RUNASADMIN" layer for the current user or the machine). Read-only.
pub fn runs_as_admin(exe: &Path) -> bool {
    const KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers";
    let norm = |p: &str| p.replace('/', "\\").to_ascii_lowercase();
    let target = norm(&exe.to_string_lossy());
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().any(|root| {
        reg_values(root, KEY).into_iter().any(|(name, value)| {
            norm(&name) == target && value.split_whitespace().any(|f| f.eq_ignore_ascii_case("RUNASADMIN"))
        })
    })
}

/// All string values of a registry key (name, data).
fn reg_values(root: HKEY, path: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let p = wide(path);
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(p.as_ptr()), Some(0), KEY_READ, &mut key).is_err() {
            return out;
        }
        let mut i = 0u32;
        loop {
            let mut name = vec![0u16; 1024];
            let mut name_len = name.len() as u32;
            let mut data = vec![0u8; 4096];
            let mut data_len = data.len() as u32;
            let mut kind = 0u32;
            let r = RegEnumValueW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut name_len, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut data_len));
            if r.is_err() {
                if r == ERROR_MORE_DATA {
                    i += 1;
                    continue;
                }
                break;
            }
            if kind == REG_SZ.0 {
                let w: Vec<u16> = data[..data_len as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let v = String::from_utf16_lossy(&w).trim_end_matches('\0').to_string();
                out.push((String::from_utf16_lossy(&name[..name_len as usize]), v));
            }
            i += 1;
        }
        let _ = RegCloseKey(key);
    }
    out
}

pub fn program_files_x86() -> PathBuf {
    crate::util::env_path("ProgramFiles(x86)").unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    fn system32(name: &str) -> PathBuf {
        crate::util::env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32").join(name)
    }

    #[test]
    fn launches_a_normal_program_without_elevation() {
        // rundll32 with no arguments exits at once and shows nothing.
        assert_eq!(launch(&system32("rundll32.exe"), ""), Ok(()));
    }

    #[test]
    fn missing_program_is_reported_not_elevated() {
        let r = launch(Path::new(r"C:\meeeh-test-does-not-exist\nothing.exe"), "");
        assert!(matches!(r, Err(LaunchError::Other(_))), "{r:?}");
    }

    #[test]
    fn declined_uac_maps_to_a_clear_message() {
        assert_eq!(launch_error(ERROR_CANCELLED_CODE), LaunchError::ElevationDeclined);
        assert!(LaunchError::ElevationDeclined.message("Steam").contains("administrator permission"));
    }

    #[test]
    fn programs_without_the_compat_flag_are_not_admin() {
        assert!(!runs_as_admin(&system32("rundll32.exe")));
    }
}
