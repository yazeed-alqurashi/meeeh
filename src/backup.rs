//! Password-protected local backup: AES-256-GCM with a PBKDF2-SHA256 key (Windows CNG).
//! Riot credentials are decrypted from DPAPI only inside the encrypted payload, and re-encrypted
//! with DPAPI on restore, so a backup can be restored on another PC or Windows user.

use crate::crypto;
use crate::riot::Vault;
use crate::store::{self, Data};
use crate::util::{b64_decode, b64_encode, data_dir, now_secs, write_atomic, zeroize, Secret};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const MAGIC: &[u8; 8] = b"MEEEHBK1";
pub const ITERATIONS: u32 = 600_000;

#[derive(Serialize, Deserialize, Default)]
struct RiotCred {
    id: String,
    username: String,
    password: String,
}

impl Drop for RiotCred {
    fn drop(&mut self) {
        unsafe {
            zeroize(self.username.as_bytes_mut());
            zeroize(self.password.as_bytes_mut());
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Payload {
    format: String,
    created: u64,
    data: Data,
    riot: Vec<RiotCred>,
    /// file name -> base64 bytes (custom pictures and custom background)
    files: BTreeMap<String, String>,
}

/// Everything a backup contains, gathered on the UI thread.
pub struct Snapshot {
    pub data: Data,
    pub vault: Vault,
}

fn header(iterations: u32, salt: &[u8], nonce: &[u8]) -> Vec<u8> {
    let mut h = Vec::with_capacity(8 + 4 + 16 + 12);
    h.extend_from_slice(MAGIC);
    h.extend_from_slice(&iterations.to_le_bytes());
    h.extend_from_slice(salt);
    h.extend_from_slice(nonce);
    h
}

pub fn create(snap: Snapshot, password: Secret, out: &Path) -> Result<(), String> {
    let mut files = BTreeMap::new();
    let mut names: Vec<String> = Vec::new();
    for p in [&snap.data.steam, &snap.data.battlenet, &snap.data.riot] {
        names.extend(p.accounts.iter().filter_map(|a| a.custom_image.clone()));
    }
    for n in names {
        if let Ok(b) = std::fs::read(store::avatars_dir().join(&n)) {
            files.insert(format!("avatars/{n}"), b64_encode(&b));
        }
    }
    if let Some(bg) = &snap.data.settings.custom_background {
        if let Ok(b) = std::fs::read(data_dir().join(bg)) {
            files.insert(bg.clone(), b64_encode(&b));
        }
    }
    let mut riot = Vec::new();
    for id in snap.vault.ids() {
        let u = snap.vault.username(&id)?;
        let p = snap.vault.password(&id)?;
        riot.push(RiotCred { id, username: String::from_utf8_lossy(u.bytes()).into_owned(), password: String::from_utf8_lossy(p.bytes()).into_owned() });
    }
    let payload = Payload { format: "meeeh-backup".into(), created: now_secs(), data: snap.data, riot, files };
    let mut plain = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    drop(payload);

    let salt = crypto::random(16);
    let nonce: [u8; 12] = crypto::random(12).try_into().unwrap();
    let mut key = crypto::pbkdf2(password.bytes(), &salt, ITERATIONS, 32)?;
    let hdr = header(ITERATIONS, &salt, &nonce);
    let sealed = crypto::aes_gcm_seal(&key, &nonce, &hdr, &plain);
    zeroize(&mut key);
    zeroize(&mut plain);
    let mut file = hdr;
    file.extend_from_slice(&sealed?);
    write_atomic(out, &file, false).map_err(|e| format!("Could not write the backup: {e}"))
}

pub struct Restored {
    pub data: Data,
    pub riot_count: usize,
}

/// Decrypts and installs a backup. The current data is kept as `data.before-restore-*.json`.
pub fn restore(path: &Path, password: Secret, keep_window: &store::Settings) -> Result<Restored, String> {
    let file = std::fs::read(path).map_err(|_| "Could not read the backup file.".to_string())?;
    if file.len() < 8 + 4 + 16 + 12 + 16 || &file[..8] != MAGIC {
        return Err("This is not a meeeh backup file.".into());
    }
    let iterations = u32::from_le_bytes(file[8..12].try_into().unwrap());
    if !(100_000..=10_000_000).contains(&iterations) {
        return Err("This backup file is damaged.".into());
    }
    let salt = &file[12..28];
    let nonce: [u8; 12] = file[28..40].try_into().unwrap();
    let hdr = &file[..40];
    let mut key = crypto::pbkdf2(password.bytes(), salt, iterations, 32)?;
    let plain = crypto::aes_gcm_open(&key, &nonce, hdr, &file[40..]);
    zeroize(&mut key);
    let mut plain = plain?;
    let parsed: Result<Payload, _> = serde_json::from_slice(&plain);
    zeroize(&mut plain);
    let payload = parsed.map_err(|_| "This backup file is damaged.".to_string())?;
    if payload.format != "meeeh-backup" {
        return Err("This is not a meeeh backup file.".into());
    }

    // Keep the current state recoverable.
    let ts = now_secs();
    let dir = data_dir();
    let _ = std::fs::copy(store::data_file(), dir.join(format!("data.before-restore-{ts}.json")));
    let _ = std::fs::copy(crate::riot::vault_path(), dir.join(format!("riot.before-restore-{ts}.vault")));

    let mut vault = Vault::default();
    for c in &payload.riot {
        vault.set(&c.id, &Secret::from_str(&c.username), &Secret::from_str(&c.password))?;
    }
    for (name, b64) in &payload.files {
        // Only plain file names inside our own folders.
        let ok = !name.contains("..") && !name.contains(':') && (name.starts_with("avatars/") && !name[8..].contains('/') || !name.contains('/'));
        if !ok {
            continue;
        }
        if let Some(bytes) = b64_decode(b64) {
            let _ = write_atomic(&dir.join(name.replace('/', "\\")), &bytes, false);
        }
    }
    let mut data = payload.data.clone();
    data.settings.window_w = keep_window.window_w;
    data.settings.window_h = keep_window.window_h;
    data.settings.window_maximized = keep_window.window_maximized;
    store::save(&data).map_err(|e| format!("Could not save restored data: {e}"))?;
    vault.save()?;
    Ok(Restored { data, riot_count: payload.riot.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_roundtrip_and_wrong_password() {
        let _g = crate::util::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("meeeh-backup-{}", std::process::id()));
        std::env::set_var("MEEEH_DATA_DIR", &dir);
        let mut data = Data::default();
        data.steam.upsert_detected("76561190000000001", "alpha", "Alpha");
        data.riot.upsert_detected("r1", "", "");
        let mut vault = Vault::default();
        vault.set("r1", &Secret::from_str("riot-user"), &Secret::from_str("riot-pass")).unwrap();
        let out = dir.join("test.meeeh-backup");
        create(Snapshot { data: data.clone(), vault }, Secret::from_str("pw-123"), &out).unwrap();

        let raw = std::fs::read(&out).unwrap();
        let raw_s = String::from_utf8_lossy(&raw);
        assert!(!raw_s.contains("riot-pass") && !raw_s.contains("riot-user") && !raw_s.contains("alpha"), "backup must be fully encrypted");

        assert!(restore(&out, Secret::from_str("wrong"), &store::Settings::default()).is_err());
        let r = restore(&out, Secret::from_str("pw-123"), &store::Settings::default()).unwrap();
        assert_eq!(r.riot_count, 1);
        assert_eq!(r.data.steam.accounts[0].login, "alpha");
        let v = Vault::load();
        assert_eq!(v.password("r1").unwrap().bytes(), b"riot-pass");

        let mut tampered = raw.clone();
        let n = tampered.len();
        tampered[n - 20] ^= 1;
        std::fs::write(&out, &tampered).unwrap();
        assert!(restore(&out, Secret::from_str("pw-123"), &store::Settings::default()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        std::env::remove_var("MEEEH_DATA_DIR");
    }
}
