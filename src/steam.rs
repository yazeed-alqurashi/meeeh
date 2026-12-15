//! Steam: account discovery and switching via Steam's own loginusers.vdf + AutoLoginUser.
//! Sessions (refresh tokens) stay inside Steam; meeeh never reads or copies them.

use crate::util::write_atomic;
use crate::vdf::{self, Node};
use crate::winsys::*;
use std::path::{Path, PathBuf};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

const REG: &str = r"Software\Valve\Steam";
const STEAMID64_BASE: u64 = 76561197960265728;
pub const PROCESSES: [&str; 3] = ["steam.exe", "steamwebhelper.exe", "steamservice.exe"];

#[derive(Clone, Debug, PartialEq)]
pub struct LoginUser {
    pub steam_id: String,
    pub account_name: String,
    pub persona_name: String,
    pub most_recent: bool,
    pub timestamp: u64,
}

pub fn install_dir() -> Option<PathBuf> {
    if let Some(p) = reg_get_string(HKEY_CURRENT_USER, REG, "SteamPath") {
        let p = PathBuf::from(p.replace('/', "\\"));
        if p.join("steam.exe").exists() {
            return Some(p);
        }
    }
    let d = program_files_x86().join("Steam");
    d.join("steam.exe").exists().then_some(d)
}

pub fn loginusers_path(dir: &Path) -> PathBuf {
    dir.join("config").join("loginusers.vdf")
}

#[allow(dead_code)] // used by the migration tool
pub fn avatar_path(dir: &Path, steam_id: &str) -> PathBuf {
    dir.join("config").join("avatarcache").join(format!("{steam_id}.png"))
}

pub fn parse_login_users(text: &str) -> Result<Vec<LoginUser>, String> {
    let root = vdf::parse(text)?;
    let Some(users) = root.get("users") else { return Ok(vec![]) };
    Ok(users
        .entries()
        .iter()
        .filter(|(id, _)| is_steam_id64(id))
        .map(|(id, n)| LoginUser {
            steam_id: id.clone(),
            account_name: n.str("AccountName").unwrap_or("").to_string(),
            persona_name: n.str("PersonaName").unwrap_or("").to_string(),
            most_recent: n.str("MostRecent") == Some("1"),
            timestamp: n.str("Timestamp").and_then(|t| t.parse().ok()).unwrap_or(0),
        })
        .filter(|u| !u.account_name.is_empty())
        .collect())
}

pub fn is_steam_id64(s: &str) -> bool {
    s.len() == 17 && s.bytes().all(|b| b.is_ascii_digit()) && s.starts_with("765")
}

pub fn read_login_users(dir: &Path) -> Vec<LoginUser> {
    std::fs::read_to_string(loginusers_path(dir)).ok().and_then(|t| parse_login_users(&t).ok()).unwrap_or_default()
}

/// The account Steam is logged into right now, or the one it will auto-login next.
pub fn active_account(users: &[LoginUser]) -> Option<String> {
    if is_running(&["steam.exe"]) {
        if let Some(au) = reg_get_dword(HKEY_CURRENT_USER, &format!(r"{REG}\ActiveProcess"), "ActiveUser") {
            if au != 0 {
                return Some((STEAMID64_BASE + au as u64).to_string());
            }
        }
    }
    let auto = reg_get_string(HKEY_CURRENT_USER, REG, "AutoLoginUser")?;
    users.iter().find(|u| u.account_name.eq_ignore_ascii_case(&auto)).map(|u| u.steam_id.clone())
}

/// AppID of the game Steam reports as running (0 = none).
pub fn running_game() -> u32 {
    if !is_running(&["steam.exe"]) {
        return 0;
    }
    reg_get_dword(HKEY_CURRENT_USER, REG, "RunningAppID").unwrap_or(0)
}

/// Rewrites loginusers.vdf so `target` is the most recent, auto-login account.
/// Only the target's flags are raised and other rows only lose `MostRecent`;
/// their remember/auto-login flags are left untouched so Steam keeps their saved logins.
pub fn apply_login_selection(text: &str, target: &str) -> Result<String, String> {
    let mut root = vdf::parse(text)?;
    let users = root.get_mut("users").ok_or("loginusers.vdf has no users section")?;
    let entries = users.entries_mut().ok_or("loginusers.vdf users is not a section")?;
    let mut found = false;
    for (id, node) in entries.iter_mut() {
        if !matches!(node, Node::Obj(_)) {
            continue;
        }
        if id == target {
            found = true;
            node.set("MostRecent", "1");
            node.set("RememberPassword", "1");
            node.set("AllowAutoLogin", "1");
            node.set("WantsOfflineMode", "0");
            node.set("SkipOfflineModeWarning", "0");
        } else if node.get("MostRecent").is_some() {
            node.set("MostRecent", "0");
        }
    }
    if !found {
        return Err("Steam no longer has this account saved.".into());
    }
    Ok(vdf::write(&root))
}

/// Clears "most recent" so Steam opens its sign-in screen (for adding an account).
pub fn apply_no_selection(text: &str) -> Result<String, String> {
    let mut root = vdf::parse(text)?;
    if let Some(entries) = root.get_mut("users").and_then(|u| u.entries_mut()) {
        for (_, node) in entries.iter_mut() {
            if node.get("MostRecent").is_some() {
                node.set("MostRecent", "0");
            }
        }
    }
    Ok(vdf::write(&root))
}

pub fn exe(dir: &Path) -> PathBuf {
    dir.join("steam.exe")
}

/// Closes Steam: asks it to shut down cleanly first, force-closes only if it does not exit.
pub fn close(dir: &Path) -> Result<(), String> {
    if !is_running(&["steam.exe"]) {
        return Ok(());
    }
    let _ = launch(&exe(dir), "-shutdown");
    if wait_gone(&["steam.exe"], 10_000) {
        // Helpers can linger briefly after the main process exits.
        let _ = wait_gone(&PROCESSES[..2], 3000);
        kill_all(&PROCESSES[..2]);
        return Ok(());
    }
    if kill_all(&PROCESSES[..2]) {
        Ok(())
    } else if crate::winsys::runs_as_admin(&exe(dir)) {
        // An elevated Steam cannot be closed by a normal-rights program; meeeh does not elevate itself.
        Err("Steam is running as administrator, so meeeh cannot close it. Close Steam yourself, then try again.".into())
    } else {
        Err("Steam did not close. Close it manually and try again.".into())
    }
}

pub fn start(dir: &Path) -> Result<(), String> {
    launch(&exe(dir), "").map_err(|e| e.message("Steam"))
}

/// Switches Steam to `steam_id` / `account_name`. Caller has already confirmed closing a running game.
pub fn switch(dir: &Path, steam_id: &str, account_name: &str, start_after: bool) -> Result<(), String> {
    let path = loginusers_path(dir);
    let original = std::fs::read_to_string(&path).map_err(|_| "Could not read Steam's login list.".to_string())?;
    // Validate before touching anything.
    let updated = apply_login_selection(&original, steam_id);
    close(dir)?;
    match updated {
        Ok(text) => {
            let _ = std::fs::write(path.with_extension("vdf.meeeh.bak"), original.as_bytes());
            write_atomic(&path, text.as_bytes(), false).map_err(|e| format!("Could not update Steam's login list: {e}"))?;
        }
        Err(_) => {
            // Steam forgot this account: preselect the login name; Steam will ask for the password.
        }
    }
    reg_set_string(HKEY_CURRENT_USER, REG, "AutoLoginUser", account_name).map_err(|e| e.message())?;
    reg_set_dword(HKEY_CURRENT_USER, REG, "RememberPassword", 1).map_err(|e| e.message())?;
    if start_after {
        start(dir)?;
    }
    Ok(())
}

/// Prepares Steam to show its sign-in screen so a new account can be added.
pub fn begin_add_account(dir: &Path) -> Result<(), String> {
    let path = loginusers_path(dir);
    close(dir)?;
    if let Ok(original) = std::fs::read_to_string(&path) {
        if let Ok(text) = apply_no_selection(&original) {
            let _ = std::fs::write(path.with_extension("vdf.meeeh.bak"), original.as_bytes());
            write_atomic(&path, text.as_bytes(), false).map_err(|e| e.to_string())?;
        }
    }
    reg_set_string(HKEY_CURRENT_USER, REG, "AutoLoginUser", "").map_err(|e| e.message())?;
    start(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    const LU: &str = "\"users\"\n{\n\t\"76561190000000001\"\n\t{\n\t\t\"AccountName\"\t\t\"alpha\"\n\t\t\"PersonaName\"\t\t\"Alpha\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t\t\"AllowAutoLogin\"\t\t\"1\"\n\t\t\"Timestamp\"\t\t\"100\"\n\t}\n\t\"76561190000000002\"\n\t{\n\t\t\"AccountName\"\t\t\"beta\"\n\t\t\"PersonaName\"\t\t\"Be\\\"ta\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"0\"\n\t\t\"AllowAutoLogin\"\t\t\"0\"\n\t\t\"WantsOfflineMode\"\t\t\"1\"\n\t}\n}\n";

    #[test]
    fn parses_users() {
        let u = parse_login_users(LU).unwrap();
        assert_eq!(u.len(), 2);
        assert_eq!(u[1].persona_name, "Be\"ta");
        assert!(u[0].most_recent);
    }

    #[test]
    fn selection_only_changes_expected_flags() {
        let out = apply_login_selection(LU, "76561190000000002").unwrap();
        let root = vdf::parse(&out).unwrap();
        let users = root.get("users").unwrap();
        let a = users.get("76561190000000001").unwrap();
        let b = users.get("76561190000000002").unwrap();
        assert_eq!(a.str("MostRecent"), Some("0"));
        assert_eq!(a.str("RememberPassword"), Some("1"), "other accounts keep their saved login");
        assert_eq!(a.str("AllowAutoLogin"), Some("1"), "other accounts keep auto-login");
        assert_eq!(b.str("MostRecent"), Some("1"));
        assert_eq!(b.str("AllowAutoLogin"), Some("1"));
        assert_eq!(b.str("WantsOfflineMode"), Some("0"));
        assert_eq!(b.str("PersonaName"), Some("Be\"ta"));
        // Unchanged rows serialize identically apart from the flags we touched.
        assert!(out.contains("\"Timestamp\"\t\t\"100\""));
    }

    #[test]
    fn unknown_target_is_rejected_without_output() {
        assert!(apply_login_selection(LU, "76561190000000009").is_err());
    }

    #[test]
    fn no_selection_clears_most_recent_only() {
        let out = apply_no_selection(LU).unwrap();
        assert!(!out.contains("\"MostRecent\"\t\t\"1\""));
        assert!(out.contains("\"AllowAutoLogin\"\t\t\"1\""));
    }

    #[test]
    fn steam_id_validation() {
        assert!(is_steam_id64("76561190000000001"));
        assert!(!is_steam_id64("12345"));
        assert!(!is_steam_id64("7656119000000000x"));
    }
}
