//! Battle.net: switching by reordering Client.SavedAccountNames in Battle.net.config.
//! Battle.net manages its own sign-in tokens; meeeh never reads or copies them.

use crate::util::{env_path, write_atomic};
use crate::winsys::*;
use std::path::PathBuf;

pub const LAUNCHER: [&str; 1] = ["Battle.net.exe"];
/// Battle.net's own helpers - not games.
const NON_GAMES: [&str; 6] = ["Battle.net.exe", "Agent.exe", "Battle.net Helper.exe", "BlizzardError.exe", "crashpad_handler.exe", "BlizzardBrowser.exe"];
/// Known Blizzard / Battle.net game executables (in addition to children of Battle.net.exe).
const GAMES: [&str; 22] = [
    "Overwatch.exe", "Wow.exe", "WowClassic.exe", "Hearthstone.exe", "Diablo IV.exe", "Diablo III64.exe", "Diablo III.exe",
    "Diablo Immortal.exe", "D2R.exe", "SC2_x64.exe", "SC2.exe", "StarCraft.exe", "HeroesOfTheStorm_x64.exe",
    "Warcraft III.exe", "cod.exe", "cod23-cod.exe", "BlackOps6.exe", "ModernWarfare.exe", "BlackOpsColdWar.exe",
    "Vanguard.exe", "s2_mp64_ship.exe", "Crash4.exe",
];

pub fn config_path() -> Option<PathBuf> {
    env_path("APPDATA").map(|a| a.join("Battle.net").join("Battle.net.config"))
}

pub fn exe() -> Option<PathBuf> {
    let candidates = [program_files_x86().join("Battle.net").join("Battle.net Launcher.exe"), program_files_x86().join("Battle.net").join("Battle.net.exe")];
    candidates.into_iter().find(|p| p.exists())
}

pub fn parse_saved(text: &str) -> Result<Vec<String>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| "Battle.net.config is not valid JSON.".to_string())?;
    Ok(v.get("Client")
        .and_then(|c| c.get("SavedAccountNames"))
        .and_then(|s| s.as_str())
        .map(|s| s.split(',').map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect())
        .unwrap_or_default())
}

pub fn read_saved() -> Vec<String> {
    config_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| parse_saved(&t).ok()).unwrap_or_default()
}

fn json_escape(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Returns the config with `target` first in SavedAccountNames, changing nothing else in the file.
pub fn apply_target_first(text: &str, target: &str) -> Result<String, String> {
    let before: serde_json::Value = serde_json::from_str(text).map_err(|_| "Battle.net.config is not valid JSON.".to_string())?;
    let mut list = parse_saved(text)?;
    list.retain(|e| !e.eq_ignore_ascii_case(target));
    list.insert(0, target.to_string());
    let new_value = json_escape(&list.join(","));

    let key = "\"SavedAccountNames\"";
    let out = match (text.find(key), text.rfind(key)) {
        (Some(a), Some(b)) if a == b => {
            // Replace the string value that follows the key.
            let after_key = a + key.len();
            let colon = text[after_key..].find(':').ok_or("Unexpected Battle.net.config format.")? + after_key;
            let q1 = text[colon..].find('"').ok_or("Unexpected Battle.net.config format.")? + colon;
            let mut i = q1 + 1;
            let bytes = text.as_bytes();
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            if i >= bytes.len() {
                return Err("Unexpected Battle.net.config format.".into());
            }
            format!("{}{}{}", &text[..q1], new_value, &text[i + 1..])
        }
        (None, None) => {
            // No saved names yet: insert into "Client".
            let c = text.find("\"Client\"").ok_or("Battle.net.config has no Client section.")?;
            let brace = text[c..].find('{').ok_or("Unexpected Battle.net.config format.")? + c;
            format!("{}\n        \"SavedAccountNames\": {},{}", &text[..brace + 1], new_value, &text[brace + 1..])
        }
        _ => return Err("Unexpected Battle.net.config format.".into()),
    };

    // Verify: still valid JSON, the list is as intended, and nothing else changed.
    let mut after: serde_json::Value = serde_json::from_str(&out).map_err(|_| "Internal error editing Battle.net.config.".to_string())?;
    if parse_saved(&out)? != list {
        return Err("Internal error editing Battle.net.config.".into());
    }
    let mut before_cmp = before;
    for v in [&mut before_cmp, &mut after] {
        if let Some(c) = v.get_mut("Client").and_then(|c| c.as_object_mut()) {
            c.remove("SavedAccountNames");
        }
    }
    if before_cmp != after {
        return Err("Internal error editing Battle.net.config.".into());
    }
    Ok(out)
}

/// A Battle.net game that is running (by executable name), if any.
pub fn running_game() -> Option<String> {
    let procs = processes();
    let launcher: Vec<u32> = procs.iter().filter(|p| p.exe.eq_ignore_ascii_case("Battle.net.exe")).map(|p| p.pid).collect();
    procs
        .iter()
        .find(|p| {
            let child_of_launcher = launcher.contains(&p.parent) && !NON_GAMES.iter().any(|n| p.exe.eq_ignore_ascii_case(n));
            child_of_launcher || GAMES.iter().any(|g| p.exe.eq_ignore_ascii_case(g))
        })
        .map(|p| p.exe.trim_end_matches(".exe").to_string())
}

pub fn close() -> Result<(), String> {
    if !is_running(&LAUNCHER) {
        return Ok(());
    }
    // Battle.net only minimizes to the tray on WM_CLOSE, so it has to be ended.
    if kill_all(&LAUNCHER) {
        Ok(())
    } else {
        Err("Battle.net did not close. Close it manually and try again.".into())
    }
}

pub fn start() -> Result<(), String> {
    let exe = exe().ok_or("Battle.net is not installed.")?;
    launch(&exe, "").map_err(|e| e.message("Battle.net"))
}

pub fn switch(email: &str, start_after: bool) -> Result<(), String> {
    let path = config_path().ok_or("Battle.net settings folder not found.")?;
    let original = std::fs::read_to_string(&path).map_err(|_| "Could not read Battle.net.config.".to_string())?;
    let updated = apply_target_first(&original, email)?;
    close()?;
    let _ = std::fs::write(path.with_extension("config.meeeh.bak"), original.as_bytes());
    write_atomic(&path, updated.as_bytes(), false).map_err(|e| format!("Could not update Battle.net.config: {e}"))?;
    if start_after {
        start()?;
    }
    Ok(())
}

/// The account Battle.net will sign in with (first saved name) while it is running.
pub fn active_account() -> Option<String> {
    if !is_running(&LAUNCHER) {
        return None;
    }
    read_saved().into_iter().next()
}

pub fn looks_like_email(s: &str) -> bool {
    let s = s.trim();
    let Some((a, b)) = s.split_once('@') else { return false };
    !a.is_empty() && b.contains('.') && !b.starts_with('.') && !b.ends_with('.') && !s.contains(',') && !s.contains(' ')
}

#[cfg(test)]
mod tests {
    use super::*;
    const CFG: &str = "{\n    \"Client\": {\n        \"Version\": {\n            \"Release\": {\n                \"Latest\": \"1\"\n            }\n        },\n        \"AutoLogin\": \"true\",\n        \"SavedAccountNames\": \"one@example.com,two@example.com\",\n        \"GameSearch\": {}\n    },\n    \"Games\": {}\n}\n";

    #[test]
    fn reorders_existing() {
        let out = apply_target_first(CFG, "two@example.com").unwrap();
        assert_eq!(parse_saved(&out).unwrap(), ["two@example.com", "one@example.com"]);
        // Only the value changed: same length, same surrounding text.
        assert_eq!(out.len(), CFG.len());
        assert!(out.starts_with("{\n    \"Client\": {"));
    }

    #[test]
    fn adds_missing_target_first() {
        let out = apply_target_first(CFG, "three@example.com").unwrap();
        assert_eq!(parse_saved(&out).unwrap(), ["three@example.com", "one@example.com", "two@example.com"]);
    }

    #[test]
    fn inserts_when_key_absent() {
        let cfg = "{\n    \"Client\": {\n        \"AutoLogin\": \"true\"\n    }\n}";
        let out = apply_target_first(cfg, "a@b.co").unwrap();
        assert_eq!(parse_saved(&out).unwrap(), ["a@b.co"]);
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(apply_target_first("{not json", "a@b.co").is_err());
    }

    #[test]
    fn escapes_values() {
        let out = apply_target_first(CFG, "we\"ird@x.com").unwrap();
        assert_eq!(parse_saved(&out).unwrap()[0], "we\"ird@x.com");
    }

    #[test]
    fn email_check() {
        assert!(looks_like_email("a@b.co"));
        assert!(!looks_like_email("a@b"));
        assert!(!looks_like_email("a,b@c.d"));
    }
}
