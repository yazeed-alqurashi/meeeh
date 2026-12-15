// meeeh-migrate - one-time, personal migration from TcNo Account Switcher into meeeh.
// Copyright (C) 2026 meeeh contributors. GPL-3.0-only.
//
// Developer tool, NOT part of meeeh.exe (built only with `--features migrate-tool`).
// * Reads TcNo's account order, BattleNet ids and pictures READ-ONLY. Nothing in TcNo is modified.
// * Reads Steam's loginusers.vdf, and only checks whether local.vdf has a saved-login entry for each
//   account (presence of a key - token values are never printed, stored or copied).
// * Writes only to meeeh's own data folder; any existing data.json is kept as a timestamped copy.
// * The report masks every login name, email and SteamID.

#![allow(dead_code)]

#[path = "../store.rs"]
mod store;
#[path = "../steam.rs"]
mod steam;
#[path = "../util.rs"]
mod util;
#[path = "../vdf.rs"]
mod vdf;
#[path = "../winsys.rs"]
mod winsys;

use serde::de::{Deserializer, MapAccess, Visitor};
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use store::{Account, Platform, PlatformData};

/// A JSON object read with its key order preserved (TcNo's ids.json order is the display order).
struct Ordered(Vec<(String, String)>);

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object of strings")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Ordered, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = m.next_entry::<String, serde_json::Value>()? {
                    out.push((k, v.as_str().unwrap_or_default().to_string()));
                }
                Ok(Ordered(out))
            }
        }
        d.deserialize_map(V)
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    let bytes = std::fs::read(p).ok()?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    serde_json::from_slice(bytes).ok()
}

/// Copies a TcNo picture into meeeh's avatars folder; returns the new file name.
fn copy_picture(src: &Path, prefix: &str, dry: bool) -> Option<String> {
    let ext = src.extension()?.to_str()?.to_ascii_lowercase();
    if !["png", "jpg", "jpeg", "gif", "bmp", "webp"].contains(&ext.as_str()) {
        return None;
    }
    let name = format!("{prefix}-tcno-{:08x}.{ext}", crc32(src.to_string_lossy().as_bytes()));
    if !dry {
        let dir = store::avatars_dir();
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::copy(src, dir.join(&name)).ok()?;
    }
    Some(name)
}

fn find_picture(dir: &Path, stem: &str) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(stem)) {
            return Some(p);
        }
    }
    None
}

/// Keys of the first `ConnectCache` section found in local.vdf (values are dropped immediately).
fn connect_cache_keys(local_vdf: &Path) -> HashSet<String> {
    fn find(n: &vdf::Node) -> Option<&vdf::Node> {
        for (k, v) in n.entries() {
            if k.eq_ignore_ascii_case("ConnectCache") {
                return Some(v);
            }
            if let Some(r) = find(v) {
                return Some(r);
            }
        }
        None
    }
    let Ok(mut text) = std::fs::read_to_string(local_vdf) else { return HashSet::new() };
    let keys = vdf::parse(&text).ok().and_then(|root| find(&root).map(|cc| cc.entries().iter().map(|(k, _)| k.to_ascii_lowercase()).collect())).unwrap_or_default();
    // SAFETY: wiping our own String's bytes before dropping it.
    unsafe { util::zeroize(text.as_bytes_mut()) };
    keys
}

fn main() {
    let dry = std::env::args().any(|a| a == "--dry-run");
    let appdata = util::env_path("APPDATA").expect("APPDATA");
    let local = util::env_path("LOCALAPPDATA").expect("LOCALAPPDATA");
    let tcno = std::env::var_os("TCNO_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| appdata.join("TcNo Account Switcher"));
    if !tcno.is_dir() {
        eprintln!("TcNo data folder not found. Nothing to migrate.");
        std::process::exit(1);
    }
    println!("meeeh-migrate{}", if dry { " (dry run: nothing is written)" } else { "" });
    println!("Source: TcNo data folder (read-only)");
    println!("Target: {}", util::data_dir().display());
    if let Some(real) = store::redirected_to() {
        eprintln!("Refusing to run: Windows redirects this program's data folder to {} (it was started by a packaged app).", real.display());
        eprintln!("Run meeeh-migrate from your own terminal or File Explorer instead.");
        std::process::exit(2);
    }

    let (mut data, _) = store::load();
    let before = data.clone();

    // ------------------------------------------------------------------ Steam
    let tc_order: Vec<String> = read_json(&tcno.join("LoginCache").join("Steam").join("order.json")).unwrap_or_default();
    let steam_dir = steam::install_dir();
    let users = steam_dir.as_deref().map(steam::read_login_users).unwrap_or_default();
    let tokens = connect_cache_keys(&local.join("Steam").join("local.vdf"));
    let tc_img_dir = tcno.join("wwwroot").join("img").join("profiles").join("steam");
    let mut steam_new = PlatformData::default();
    let (mut ready, mut needs_login, mut not_in_steam, mut pictures) = (0, 0, 0, 0);
    let mut ids: Vec<String> = tc_order.iter().filter(|s| steam::is_steam_id64(s)).cloned().collect();
    for u in &users {
        if !ids.iter().any(|i| i == &u.steam_id) {
            ids.push(u.steam_id.clone()); // in Steam but not in TcNo: keep, after TcNo's order
        }
    }
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        let existing = data.steam.find(&id).cloned();
        let row = users.iter().find(|u| u.steam_id == id);
        let mut a = existing.unwrap_or(Account { id: id.clone(), added: util::now_secs(), ..Default::default() });
        match row {
            Some(u) => {
                a.login = u.account_name.clone();
                a.auto_name = u.persona_name.clone();
                if tokens.contains(&format!("{:x}1", crc32(u.account_name.as_bytes()))) {
                    ready += 1;
                } else {
                    needs_login += 1;
                }
            }
            None => {
                if a.auto_name.is_empty() {
                    a.auto_name = "Steam account (sign in again)".into();
                }
                not_in_steam += 1;
            }
        }
        let has_live_avatar = steam_dir.as_ref().is_some_and(|d| steam::avatar_path(d, &id).exists());
        if a.custom_image.is_none() && !has_live_avatar {
            if let Some(src) = find_picture(&tc_img_dir, &id) {
                a.custom_image = copy_picture(&src, "steam", dry);
            }
        }
        if a.custom_image.is_some() || has_live_avatar {
            pictures += 1;
        }
        steam_new.accounts.push(a);
    }
    for a in &data.steam.accounts {
        if steam_new.find(&a.id).is_none() {
            steam_new.accounts.push(a.clone());
        }
    }
    steam_new.last_used = data.steam.last_used.clone();
    steam_new.ignored = data.steam.ignored.iter().filter(|i| steam_new.find(i).is_none()).cloned().collect();
    let steam_total = steam_new.accounts.len();
    data.steam = steam_new;

    // ------------------------------------------------------------------ Battle.net
    let bn = tcno.join("LoginCache").join("BattleNet");
    let ordered: Ordered = read_json(&bn.join("ids.json")).unwrap_or(Ordered(Vec::new()));
    let order: Vec<String> = read_json(&bn.join("order.json")).unwrap_or_default();
    let mut emails: Vec<String> = order.into_iter().filter(|e| e.contains('@')).collect();
    for (k, v) in &ordered.0 {
        let e = if v.contains('@') { v } else { k };
        if e.contains('@') && !emails.iter().any(|x| x.eq_ignore_ascii_case(e)) {
            emails.push(e.clone());
        }
    }
    #[derive(serde::Deserialize)]
    struct Stored {
        #[serde(rename = "Email", default)]
        email: String,
        #[serde(rename = "BattleTag", default)]
        battle_tag: Option<String>,
    }
    let stored: Vec<Stored> = read_json(&bn.join("StoredAccounts.json")).unwrap_or_default();
    let saved_now: Vec<String> = std::fs::read_to_string(appdata.join("Battle.net").join("Battle.net.config"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("Client")?.get("SavedAccountNames")?.as_str().map(|s| s.split(',').map(|x| x.trim().to_ascii_lowercase()).collect()))
        .unwrap_or_default();
    let bn_img_dir = tcno.join("wwwroot").join("img").join("profiles").join("battlenet");
    let mut bn_new = PlatformData::default();
    let (mut bn_saved, mut bn_tags, mut bn_pics) = (0, 0, 0);
    for e in emails {
        let id = e.to_ascii_lowercase();
        if bn_new.find(&id).is_some() {
            continue;
        }
        let mut a = data.battlenet.find(&id).cloned().unwrap_or(Account { id: id.clone(), login: e.clone(), added: util::now_secs(), ..Default::default() });
        if let Some(tag) = stored.iter().find(|s| s.email.eq_ignore_ascii_case(&e)).and_then(|s| s.battle_tag.clone()).filter(|t| !t.trim().is_empty()) {
            a.auto_name = tag;
            bn_tags += 1;
        }
        if a.custom_image.is_none() {
            if let Some(src) = find_picture(&bn_img_dir, &e) {
                a.custom_image = copy_picture(&src, "battlenet", dry);
            }
        }
        if a.custom_image.is_some() {
            bn_pics += 1;
        }
        if saved_now.contains(&id) {
            bn_saved += 1;
        }
        bn_new.accounts.push(a);
    }
    for a in &data.battlenet.accounts {
        if bn_new.find(&a.id).is_none() {
            bn_new.accounts.push(a.clone());
        }
    }
    bn_new.last_used = data.battlenet.last_used.clone();
    bn_new.ignored = data.battlenet.ignored.iter().filter(|i| bn_new.find(i).is_none()).cloned().collect();
    let bn_total = bn_new.accounts.len();
    data.battlenet = bn_new;

    // ------------------------------------------------------------------ write
    if !dry && data != before {
        let dir = util::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if store::data_file().exists() {
            let keep = dir.join(format!("data.before-migration-{}.json", util::now_secs()));
            std::fs::copy(store::data_file(), &keep).expect("could not keep a copy of the current data");
            println!("Previous meeeh data kept as {}", keep.file_name().unwrap().to_string_lossy());
        }
        store::save(&data).expect("could not save meeeh data");
    }
    let _ = Platform::ALL;

    println!();
    println!("Steam: {steam_total} accounts in TcNo order (TcNo listed {}).", tc_order.len());
    println!("  Ready to switch (Steam has a saved sign-in): {ready}");
    println!("  Will ask for the password once (no saved sign-in): {needs_login}");
    println!("  Not saved in Steam any more (sign in again with Add): {not_in_steam}");
    println!("  With a picture: {pictures}");
    println!("Battle.net: {bn_total} accounts.");
    println!("  Currently remembered by Battle.net: {bn_saved} (the others will ask for the password once)");
    println!("  BattleTags found: {bn_tags}; pictures copied: {bn_pics}");
    println!("Riot: nothing to migrate (TcNo stores no Riot data meeeh can use; add accounts in meeeh).");
    println!();
    println!("TcNo was only read. {}", if dry { "Dry run: nothing was written." } else { "Done." });
}
