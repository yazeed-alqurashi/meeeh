//! Persistent user data in %LOCALAPPDATA%\meeeh\data.json (no secrets here).

use crate::util::{data_dir, now_secs, write_atomic};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Platform {
    Steam,
    BattleNet,
    Riot,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::Steam, Platform::BattleNet, Platform::Riot];
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn name(self) -> &'static str {
        match self {
            Platform::Steam => "Steam",
            Platform::BattleNet => "Battle.net",
            Platform::Riot => "Riot Games",
        }
    }
    #[allow(dead_code)]
    pub fn key(self) -> &'static str {
        match self {
            Platform::Steam => "steam",
            Platform::BattleNet => "battlenet",
            Platform::Riot => "riot",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Account {
    /// Stable identity: SteamID64, Battle.net email (lower-case), or a random id for Riot.
    pub id: String,
    /// Steam login name / Battle.net email. Empty for Riot (username lives in the encrypted vault).
    pub login: String,
    /// Name discovered automatically (Steam persona, BattleTag).
    pub auto_name: String,
    pub custom_name: Option<String>,
    /// File name inside the avatars folder.
    pub custom_image: Option<String>,
    pub favorite: bool,
    pub added: u64,
    pub last_used: u64,
}

impl Account {
    pub fn display_name(&self) -> &str {
        if let Some(n) = self.custom_name.as_deref().filter(|n| !n.trim().is_empty()) {
            return n;
        }
        if !self.auto_name.trim().is_empty() {
            return &self.auto_name;
        }
        if !self.login.is_empty() {
            return &self.login;
        }
        "Account"
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PlatformData {
    /// Display order (drag-and-drop). Favorites are shown first, keeping this relative order.
    pub accounts: Vec<Account>,
    pub last_used: Option<String>,
    /// Ids the user removed from meeeh while the launcher still remembers them (not re-added automatically).
    pub ignored: Vec<String>,
}

impl PlatformData {
    pub fn find(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id.eq_ignore_ascii_case(id))
    }
    pub fn find_mut(&mut self, id: &str) -> Option<&mut Account> {
        self.accounts.iter_mut().find(|a| a.id.eq_ignore_ascii_case(id))
    }
    /// Adds an account unless one with the same id exists (duplicate prevention). Returns true if added.
    pub fn upsert_detected(&mut self, id: &str, login: &str, auto_name: &str) -> bool {
        if let Some(a) = self.find_mut(id) {
            if !login.is_empty() {
                a.login = login.to_string();
            }
            if !auto_name.is_empty() {
                a.auto_name = auto_name.to_string();
            }
            return false;
        }
        self.accounts.push(Account { id: id.to_string(), login: login.to_string(), auto_name: auto_name.to_string(), added: now_secs(), ..Default::default() });
        true
    }
    pub fn is_ignored(&self, id: &str) -> bool {
        self.ignored.iter().any(|i| i.eq_ignore_ascii_case(id))
    }
    pub fn unignore(&mut self, id: &str) {
        self.ignored.retain(|i| !i.eq_ignore_ascii_case(id));
    }
    /// Removes from meeeh only. `remember` keeps detection from re-adding it automatically.
    pub fn remove_and_ignore(&mut self, id: &str) -> Option<Account> {
        let a = self.remove(id)?;
        if !self.is_ignored(id) {
            self.ignored.push(a.id.clone());
        }
        Some(a)
    }
    pub fn remove(&mut self, id: &str) -> Option<Account> {
        let i = self.accounts.iter().position(|a| a.id.eq_ignore_ascii_case(id))?;
        if self.last_used.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(id)) {
            self.last_used = None;
        }
        Some(self.accounts.remove(i))
    }
    /// Indices into `accounts` in display order: favorites first, then the rest.
    pub fn display_order(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.accounts.len()).filter(|&i| self.accounts[i].favorite).collect();
        v.extend((0..self.accounts.len()).filter(|&i| !self.accounts[i].favorite));
        v
    }
    /// Moves the account at display position `from` to display position `to`.
    pub fn move_display(&mut self, from: usize, to: usize) {
        let order = self.display_order();
        if from >= order.len() || to >= order.len() || from == to {
            return;
        }
        let mut items: Vec<Account> = order.iter().map(|&i| self.accounts[i].clone()).collect();
        let a = items.remove(from);
        items.insert(to, a);
        // A dragged item takes the favorite state of the group it lands in.
        let fav_count = items.iter().filter(|a| a.favorite).count();
        let moved_fav = items[to].favorite;
        if moved_fav && to >= fav_count {
            items[to].favorite = false;
        } else if !moved_fav && to < fav_count {
            items[to].favorite = true;
        }
        self.accounts = items;
    }
    pub fn mark_used(&mut self, id: &str) {
        if let Some(a) = self.find_mut(id) {
            a.last_used = now_secs();
            let id = a.id.clone();
            self.last_used = Some(id);
        }
    }
}

/// How a background picture is fitted to the window. The aspect ratio is always kept.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum BgMode {
    /// Fills the window around the most important part of the picture; a picture whose shape is too
    /// different (for example portrait in a wide window) is shown whole over a blurred copy of itself.
    #[default]
    Smart,
    /// Covers the whole window, cropping what does not fit.
    Fill,
    /// Shows the whole picture, with dark bars where it does not reach.
    Fit,
    /// Shows the picture at its own size in the middle.
    Center,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BgStyle {
    pub mode: BgMode,
    /// 1.0 ..= 3.0
    pub zoom: f32,
    /// Which point of the picture stays in view, 0..1 on each axis; None = chosen automatically.
    pub position: Option<(f32, f32)>,
    /// 0.5 ..= 1.5
    pub brightness: f32,
    /// Blur radius in DIPs, 0 ..= 40.
    pub blur: f32,
}

impl Default for BgStyle {
    fn default() -> Self {
        Self { mode: BgMode::Smart, zoom: 1.0, position: None, brightness: 1.0, blur: 0.0 }
    }
}

impl BgStyle {
    pub fn sanitized(mut self) -> Self {
        let fin = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.zoom = fin(self.zoom, 1.0).clamp(1.0, 3.0);
        self.brightness = fin(self.brightness, 1.0).clamp(0.5, 1.5);
        self.blur = fin(self.blur, 0.0).clamp(0.0, 40.0);
        self.position = self.position.map(|(x, y)| (fin(x, 0.5).clamp(0.0, 1.0), fin(y, 0.5).clamp(0.0, 1.0)));
        self
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub start_with_windows: bool,
    pub minimize_to_tray: bool,
    pub close_after_switch: bool,
    pub streamer_mode: bool,
    /// 0.0 = artwork fully visible, 0.9 = almost black.
    pub background_dim: f32,
    /// File name of a custom background inside the data folder.
    pub custom_background: Option<String>,
    /// How the background picture is fitted and adjusted (kept across updates).
    pub background_style: BgStyle,
    /// File name of a custom app icon inside the data folder (window, taskbar and tray). Survives updates.
    pub custom_icon: Option<String>,
    pub window_w: u32,
    pub window_h: u32,
    pub window_maximized: bool,
    /// Download and install signed updates automatically (public builds).
    pub auto_update: bool,
    /// A version whose install failed its self-check; automatic updates skip it.
    pub update_skip: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            start_with_windows: false,
            minimize_to_tray: false,
            close_after_switch: false,
            streamer_mode: false,
            background_dim: 0.40,
            custom_background: None,
            custom_icon: None,
            background_style: BgStyle::default(),
            window_w: 0,
            window_h: 0,
            window_maximized: false,
            auto_update: true,
            update_skip: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Data {
    pub version: u32,
    pub settings: Settings,
    pub steam: PlatformData,
    pub battlenet: PlatformData,
    pub riot: PlatformData,
    /// VALORANT crosshairs: the user's own codes and favourites (kept across updates and in backups).
    pub crosshairs: Crosshairs,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Crosshairs {
    /// Keys of favourite crosshairs ("my:<id>").
    pub favorites: Vec<String>,
    pub custom: Vec<CustomCrosshair>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct CustomCrosshair {
    pub id: String,
    pub name: String,
    pub code: String,
}

impl Default for Data {
    fn default() -> Self {
        Self { version: SCHEMA_VERSION, settings: Settings::default(), steam: Default::default(), battlenet: Default::default(), riot: Default::default(), crosshairs: Default::default() }
    }
}

impl Data {
    pub fn platform(&self, p: Platform) -> &PlatformData {
        match p {
            Platform::Steam => &self.steam,
            Platform::BattleNet => &self.battlenet,
            Platform::Riot => &self.riot,
        }
    }
    pub fn platform_mut(&mut self, p: Platform) -> &mut PlatformData {
        match p {
            Platform::Steam => &mut self.steam,
            Platform::BattleNet => &mut self.battlenet,
            Platform::Riot => &mut self.riot,
        }
    }
}

pub fn data_file() -> PathBuf {
    data_dir().join("data.json")
}

/// If Windows redirects the data file somewhere else, returns where it really is.
///
/// Programs started by some packaged (MSIX) apps get a private copy of %LOCALAPPDATA%: their writes land in
/// `...\Packages\<app>\LocalCache\Local\...` and only they see them. A meeeh started that way would read and
/// write a different account list from the one the user sees, so it must not write at all.
pub fn redirected_to() -> Option<PathBuf> {
    let file = data_file();
    let probe = if file.exists() { file } else { data_dir() };
    let real = crate::util::final_path(&probe)?;
    let s = real.to_string_lossy().to_ascii_lowercase();
    (s.contains("\\packages\\") && s.contains("\\localcache\\")).then_some(real)
}

pub fn avatars_dir() -> PathBuf {
    data_dir().join("avatars")
}

pub enum LoadOutcome {
    Fresh,
    Loaded,
    /// The file was unreadable; it was preserved under this name and defaults were used.
    #[allow(dead_code)]
    Recovered(PathBuf),
    /// The file exists but could not be read (locked, no access). Nothing may be saved over it.
    Unreadable,
}

/// Identifies one version of the data file on disk (write time and size).
pub type Stamp = Option<(std::time::SystemTime, u64)>;

pub fn stamp() -> Stamp {
    let m = std::fs::metadata(data_file()).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub fn load() -> (Data, LoadOutcome) {
    let path = data_file();
    // Only a missing file means "first run". Any other read error (e.g. briefly locked by another program)
    // is retried; if it persists, meeeh must not start from empty data and later save over the real file.
    let mut attempt = 0;
    let bytes = loop {
        match std::fs::read(&path) {
            Ok(b) => break b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Data::default(), LoadOutcome::Fresh),
            Err(_) if attempt < 10 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(_) => return (Data::default(), LoadOutcome::Unreadable),
        }
    };
    match serde_json::from_slice::<Data>(&bytes) {
        Ok(mut d) => {
            migrate(&mut d);
            (d, LoadOutcome::Loaded)
        }
        Err(_) => {
            // Try the last good copy before giving up; never delete the damaged file.
            let bak = path.with_extension("json.bak");
            let keep = path.with_file_name(format!("data.damaged-{}.json", now_secs()));
            let _ = std::fs::rename(&path, &keep);
            if let Ok(b) = std::fs::read(&bak) {
                if let Ok(mut d) = serde_json::from_slice::<Data>(&b) {
                    migrate(&mut d);
                    return (d, LoadOutcome::Recovered(keep));
                }
            }
            (Data::default(), LoadOutcome::Recovered(keep))
        }
    }
}

/// Upgrades older schemas in place. Newer EXEs must always read older data.
fn migrate(d: &mut Data) {
    if d.version < SCHEMA_VERSION {
        d.version = SCHEMA_VERSION;
    }
    d.settings.background_dim = d.settings.background_dim.clamp(0.0, 0.9);
    d.settings.background_style = d.settings.background_style.sanitized();
    // Favourites only ever point at the user's own crosshairs (there is no built-in library).
    let own: Vec<String> = d.crosshairs.custom.iter().map(|c| format!("my:{}", c.id)).collect();
    d.crosshairs.favorites.retain(|f| own.contains(f));
    for p in Platform::ALL {
        // Drop accidental duplicates (same id) keeping the first occurrence.
        let pd = d.platform_mut(p);
        let mut seen = std::collections::HashSet::new();
        pd.accounts.retain(|a| !a.id.is_empty() && seen.insert(a.id.to_ascii_lowercase()));
    }
}

pub fn save(d: &Data) -> std::io::Result<()> {
    let json = serde_json::to_vec_pretty(d).map_err(std::io::Error::other)?;
    write_atomic(&data_file(), &json, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acc(id: &str, fav: bool) -> Account {
        Account { id: id.into(), favorite: fav, ..Default::default() }
    }

    /// Detection only ever adds: saved accounts stay when the launcher remembers fewer (all platforms).
    #[test]
    fn detection_never_removes_saved_accounts() {
        for p in Platform::ALL {
            let mut d = Data::default();
            let pd = d.platform_mut(p);
            for i in 0..6 {
                pd.accounts.push(acc(&format!("user{i}@example.invalid"), false));
            }
            // The launcher now remembers only one of them, plus one new account.
            pd.upsert_detected("user3@example.invalid", "user3@example.invalid", "");
            pd.upsert_detected("new@example.invalid", "new@example.invalid", "");
            assert_eq!(pd.accounts.len(), 7, "{p:?}");
            assert!((0..6).all(|i| pd.find(&format!("user{i}@example.invalid")).is_some()), "{p:?}");
        }
    }

    /// Saving and loading again keeps every account and their order, as at a restart.
    #[test]
    fn accounts_survive_save_and_reload() {
        let _g = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("meeeh-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("MEEEH_DATA_DIR", &dir);
        let mut d = Data::default();
        for i in 0..6 {
            d.battlenet.accounts.push(acc(&format!("b{i}@example.invalid"), false));
        }
        for i in 0..26 {
            d.steam.accounts.push(acc(&format!("7656119{i:010}"), false));
        }
        for round in 0..3 {
            save(&d).unwrap();
            let (back, outcome) = load();
            assert!(matches!(outcome, LoadOutcome::Loaded), "round {round}");
            assert_eq!(back, d, "round {round}");
            d = back;
        }
        assert!(redirected_to().is_none());
        std::env::remove_var("MEEEH_DATA_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new user starts with no crosshairs: meeeh ships no presets (personal or public build).
    #[test]
    fn new_users_start_with_no_crosshairs() {
        let d = Data::default();
        assert!(d.crosshairs.custom.is_empty() && d.crosshairs.favorites.is_empty());
        // A data file from before crosshairs existed also loads with none.
        let old: Data = serde_json::from_str(r#"{"version":1,"settings":{}}"#).unwrap();
        assert!(old.crosshairs.custom.is_empty());
    }

    /// The user's own crosshairs and favourites survive saving and loading (as across an update).
    #[test]
    fn user_crosshairs_survive_save_and_reload() {
        let _g = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("meeeh-cross-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("MEEEH_DATA_DIR", &dir);
        let mut d = Data::default();
        d.crosshairs.custom.push(CustomCrosshair { id: "a1".into(), name: "Mine".into(), code: "0;P;c;5;h;0;0l;4;0o;2;0a;1;1b;0".into() });
        d.crosshairs.favorites = vec!["my:a1".into(), "lib:Removed".into()];
        save(&d).unwrap();
        let (back, _) = load();
        assert_eq!(back.crosshairs.custom, d.crosshairs.custom);
        assert_eq!(back.crosshairs.favorites, ["my:a1"], "favourites point only at the user's own crosshairs");
        std::env::remove_var("MEEEH_DATA_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicates_are_prevented() {
        let mut p = PlatformData::default();
        assert!(p.upsert_detected("A@x.com", "A@x.com", ""));
        assert!(!p.upsert_detected("a@X.com", "a@x.com", "Tag"));
        assert_eq!(p.accounts.len(), 1);
        assert_eq!(p.accounts[0].auto_name, "Tag");
    }

    #[test]
    fn display_order_and_move() {
        let mut p = PlatformData { accounts: vec![acc("a", false), acc("b", true), acc("c", false), acc("d", true)], ..Default::default() };
        let names = |p: &PlatformData| p.display_order().iter().map(|&i| p.accounts[i].id.clone()).collect::<Vec<_>>();
        assert_eq!(names(&p), ["b", "d", "a", "c"]);
        p.move_display(3, 0); // c to top -> becomes favorite
        assert_eq!(names(&p), ["c", "b", "d", "a"]);
        assert!(p.find("c").unwrap().favorite);
        p.move_display(0, 3); // c to bottom -> no longer favorite
        assert_eq!(names(&p), ["b", "d", "a", "c"]);
        assert!(!p.find("c").unwrap().favorite);
    }

    #[test]
    fn remove_clears_last_used() {
        let mut p = PlatformData { accounts: vec![acc("a", false)], ..Default::default() };
        p.mark_used("a");
        assert_eq!(p.last_used.as_deref(), Some("a"));
        p.remove("a");
        assert!(p.last_used.is_none());
    }

    #[test]
    fn old_or_partial_json_loads_with_defaults() {
        let d: Data = serde_json::from_str(r#"{"version":0,"steam":{"accounts":[{"id":"1"},{"id":"1"},{"id":""}]}}"#).unwrap();
        let mut d = d;
        migrate(&mut d);
        assert_eq!(d.version, SCHEMA_VERSION);
        assert_eq!(d.steam.accounts.len(), 1);
        assert_eq!(d.settings, Settings::default());
    }
}

