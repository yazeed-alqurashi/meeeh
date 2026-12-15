//! Riot Games: DPAPI-encrypted credential vault and Riot Client helpers.
//! No session files are touched. Usernames and passwords are only ever stored encrypted.

use crate::crypto;
use crate::util::{b64_decode, b64_encode, data_dir, env_path, write_atomic, Secret};
use crate::winsys::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const CLIENT_PROCESSES: [&str; 4] = ["RiotClientServices.exe", "Riot Client.exe", "RiotClientUx.exe", "RiotClientUxRender.exe"];
pub const GAMES: [&str; 4] = ["VALORANT-Win64-Shipping.exe", "League of Legends.exe", "LeagueClient.exe", "LoR.exe"];
/// Executables that show the Riot sign-in window.
pub const LOGIN_WINDOW_EXES: [&str; 2] = ["Riot Client.exe", "RiotClientUx.exe"];

#[derive(Serialize, Deserialize, Default, Clone)]
struct Entry {
    u: String, // base64(DPAPI(username))
    p: String, // base64(DPAPI(password))
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Vault {
    version: u32,
    entries: BTreeMap<String, Entry>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Vault({} entries, encrypted)", self.entries.len())
    }
}

pub fn vault_path() -> PathBuf {
    data_dir().join("riot.vault")
}

impl Vault {
    pub fn load() -> Vault {
        std::fs::read(vault_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Vault { version: 1, entries: BTreeMap::new() })
    }
    pub fn save(&self) -> Result<(), String> {
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        write_atomic(&vault_path(), &json, true).map_err(|e| format!("Could not save credentials: {e}"))
    }
    pub fn set(&mut self, id: &str, username: &Secret, password: &Secret) -> Result<(), String> {
        let u = b64_encode(&crypto::protect(username.bytes())?);
        let p = b64_encode(&crypto::protect(password.bytes())?);
        self.entries.insert(id.to_string(), Entry { u, p });
        Ok(())
    }
    /// Replaces only the username (keeps the stored password).
    pub fn set_username(&mut self, id: &str, username: &Secret) -> Result<(), String> {
        let u = b64_encode(&crypto::protect(username.bytes())?);
        self.entries.get_mut(id).ok_or("No saved credentials for this account.")?.u = u;
        Ok(())
    }
    pub fn contains(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }
    pub fn remove(&mut self, id: &str) {
        self.entries.remove(id);
    }
    pub fn ids(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
    pub fn username(&self, id: &str) -> Result<Secret, String> {
        let e = self.entries.get(id).ok_or("No saved credentials for this account.")?;
        Ok(Secret::new(crypto::unprotect(&b64_decode(&e.u).ok_or("Credential store is damaged.")?)?))
    }
    pub fn password(&self, id: &str) -> Result<Secret, String> {
        let e = self.entries.get(id).ok_or("No saved credentials for this account.")?;
        Ok(Secret::new(crypto::unprotect(&b64_decode(&e.p).ok_or("Credential store is damaged.")?)?))
    }
}

/// RiotClientServices.exe, from Riot's own install manifest or the default location.
pub fn client_exe() -> Option<PathBuf> {
    if let Some(pd) = env_path("ProgramData") {
        if let Ok(t) = std::fs::read_to_string(pd.join("Riot Games").join("RiotClientInstalls.json")) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                for key in ["rc_default", "rc_live"] {
                    if let Some(p) = v.get(key).and_then(|p| p.as_str()) {
                        let p = PathBuf::from(p.replace('/', "\\"));
                        if p.exists() {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    let d = PathBuf::from(r"C:\Riot Games\Riot Client\RiotClientServices.exe");
    d.exists().then_some(d)
}

/// The Riot Client install folder; login windows must belong to an executable inside it.
pub fn client_dir() -> Option<PathBuf> {
    client_exe().and_then(|p| p.parent().map(Path::to_path_buf))
}

/// True if `image` is a Riot sign-in window executable inside the real Riot Client folder.
pub fn is_login_window_exe(image: &Path, client_dir: &Path) -> bool {
    let name_ok = image.file_name().and_then(|n| n.to_str()).is_some_and(|n| LOGIN_WINDOW_EXES.iter().any(|e| n.eq_ignore_ascii_case(e)));
    let a = image.to_string_lossy().to_lowercase();
    let mut b = client_dir.to_string_lossy().to_lowercase();
    if !b.ends_with('\\') {
        b.push('\\');
    }
    name_ok && a.starts_with(&b)
}

pub fn start_client() -> Result<(), String> {
    let exe = client_exe().ok_or("Riot Client is not installed.")?;
    launch(&exe, "--launch-product=riot_client").map_err(|e| e.message("Riot Client"))
}

pub fn running_game() -> Option<String> {
    find(&GAMES).into_iter().next().map(|p| p.exe.trim_end_matches(".exe").to_string())
}

pub fn close_client() -> Result<(), String> {
    if !is_running(&CLIENT_PROCESSES) && !is_running(&GAMES) {
        return Ok(());
    }
    let mut all: Vec<&str> = CLIENT_PROCESSES.to_vec();
    all.extend_from_slice(&GAMES);
    all.extend_from_slice(&["LeagueClientUx.exe", "LeagueClientUxRender.exe", "VALORANT.exe", "RiotClientCrashHandler.exe"]);
    if kill_all(&all) {
        Ok(())
    } else {
        Err("Riot Client did not close. Close it manually and try again.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_window_must_be_inside_client_dir() {
        let dir = Path::new(r"C:\Riot Games\Riot Client");
        assert!(is_login_window_exe(Path::new(r"C:\Riot Games\Riot Client\RiotClientElectron\Riot Client.exe"), dir));
        assert!(is_login_window_exe(Path::new(r"c:\riot games\riot client\UX\RiotClientUx.exe"), dir));
        assert!(!is_login_window_exe(Path::new(r"C:\Users\x\Downloads\Riot Client.exe"), dir));
        assert!(!is_login_window_exe(Path::new(r"C:\Riot Games\Riot Client2\Riot Client.exe"), dir));
        assert!(!is_login_window_exe(Path::new(r"C:\Riot Games\Riot Client\notepad.exe"), dir));
    }

    #[test]
    fn vault_roundtrip_never_plaintext() {
        let _g = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("meeeh-vault-{}", std::process::id()));
        std::env::set_var("MEEEH_DATA_DIR", &dir);
        let mut v = Vault::load();
        v.set("r1", &Secret::from_str("someuser"), &Secret::from_str("S3cret-pass!")).unwrap();
        v.save().unwrap();
        let raw = std::fs::read(vault_path()).unwrap();
        let raw_s = String::from_utf8_lossy(&raw);
        assert!(!raw_s.contains("someuser") && !raw_s.contains("S3cret-pass!"));
        let v2 = Vault::load();
        assert_eq!(v2.username("r1").unwrap().bytes(), b"someuser");
        assert_eq!(v2.password("r1").unwrap().bytes(), b"S3cret-pass!");
        assert!(!format!("{v2:?}").contains("someuser"));
        let _ = std::fs::remove_dir_all(dir);
        std::env::remove_var("MEEEH_DATA_DIR");
    }
}
