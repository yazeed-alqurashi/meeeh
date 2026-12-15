//! Windows-native cryptography only: DPAPI for local secrets, CNG (BCrypt) for backups.

use crate::util::zeroize;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::*;

const ENTROPY: &[u8] = b"meeeh.local-secret.v1";

/// Encrypts with the current Windows user's DPAPI key (no UI, local machine/user only).
pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let entropy = CRYPT_INTEGER_BLOB { cbData: ENTROPY.len() as u32, pbData: ENTROPY.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptProtectData(&input, w!("meeeh"), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .map_err(|_| "Windows could not encrypt the data (DPAPI).".to_string())?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Ok(v)
    }
}

pub fn unprotect(blob: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: blob.len() as u32, pbData: blob.as_ptr() as *mut u8 };
        let entropy = CRYPT_INTEGER_BLOB { cbData: ENTROPY.len() as u32, pbData: ENTROPY.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .map_err(|_| "This secret was saved by another Windows user or PC and cannot be decrypted here.".to_string())?;
        let s = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let v = s.to_vec();
        zeroize(s);
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        Ok(v)
    }
}

pub fn random(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    unsafe {
        BCryptGenRandom(None, &mut v, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok().expect("system RNG unavailable");
    }
    v
}

pub fn random_id() -> String {
    random(12).iter().map(|b| format!("{b:02x}")).collect()
}

struct Alg(BCRYPT_ALG_HANDLE);
impl Drop for Alg {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptCloseAlgorithmProvider(self.0, 0);
        }
    }
}
struct Key(BCRYPT_KEY_HANDLE);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyKey(self.0);
        }
    }
}

fn open(alg: PCWSTR, flags: BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS) -> Result<Alg, String> {
    let mut h = BCRYPT_ALG_HANDLE::default();
    unsafe { BCryptOpenAlgorithmProvider(&mut h, alg, None, flags).ok().map_err(|e| e.message())? };
    Ok(Alg(h))
}

/// PBKDF2-HMAC-SHA256.
pub fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32, len: usize) -> Result<Vec<u8>, String> {
    let alg = open(BCRYPT_SHA256_ALGORITHM, BCRYPT_ALG_HANDLE_HMAC_FLAG)?;
    let mut out = vec![0u8; len];
    unsafe {
        BCryptDeriveKeyPBKDF2(alg.0, Some(password), Some(salt), iterations as u64, &mut out, 0)
            .ok()
            .map_err(|e| e.message())?;
    }
    Ok(out)
}

fn gcm_key(key: &[u8]) -> Result<(Alg, Key), String> {
    let alg = open(BCRYPT_AES_ALGORITHM, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0))?;
    let mode: Vec<u16> = "ChainingModeGCM\0".encode_utf16().collect();
    unsafe {
        BCryptSetProperty(
            BCRYPT_HANDLE(alg.0 .0),
            BCRYPT_CHAINING_MODE,
            std::slice::from_raw_parts(mode.as_ptr() as *const u8, mode.len() * 2),
            0,
        )
        .ok()
        .map_err(|e| e.message())?;
        let mut k = BCRYPT_KEY_HANDLE::default();
        BCryptGenerateSymmetricKey(alg.0, &mut k, None, key, 0).ok().map_err(|e| e.message())?;
        Ok((alg, Key(k)))
    }
}

fn auth_info(nonce: &[u8], aad: &[u8], tag: &mut [u8]) -> BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: std::mem::size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_ptr() as *mut u8,
        cbNonce: nonce.len() as u32,
        pbAuthData: aad.as_ptr() as *mut u8,
        cbAuthData: aad.len() as u32,
        pbTag: tag.as_mut_ptr(),
        cbTag: tag.len() as u32,
        ..Default::default()
    }
}

/// AES-256-GCM. Returns ciphertext || 16-byte tag.
pub fn aes_gcm_seal(key: &[u8], nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let (_alg, k) = gcm_key(key)?;
    let mut tag = [0u8; 16];
    let info = auth_info(nonce, aad, &mut tag);
    let mut out = vec![0u8; plaintext.len()];
    let mut written = 0u32;
    unsafe {
        BCryptEncrypt(k.0, Some(plaintext), Some(&info as *const _ as _), None, Some(&mut out), &mut written, BCRYPT_FLAGS(0))
            .ok()
            .map_err(|e| e.message())?;
    }
    out.truncate(written as usize);
    out.extend_from_slice(&tag);
    Ok(out)
}

pub fn aes_gcm_open(key: &[u8], nonce: &[u8; 12], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.len() < 16 {
        return Err("Backup file is damaged.".into());
    }
    let (ct, tag) = sealed.split_at(sealed.len() - 16);
    let mut tag = tag.to_vec();
    let (_alg, k) = gcm_key(key)?;
    let info = auth_info(nonce, aad, &mut tag);
    let mut out = vec![0u8; ct.len()];
    let mut written = 0u32;
    unsafe {
        BCryptDecrypt(k.0, Some(ct), Some(&info as *const _ as _), None, Some(&mut out), &mut written, BCRYPT_FLAGS(0))
            .ok()
            .map_err(|_| "Wrong password, or the backup file was modified.".to_string())?;
    }
    out.truncate(written as usize);
    Ok(out)
}

/// SHA-256 of `data`.
pub fn sha256(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 32];
    unsafe {
        BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out).ok().expect("SHA-256 unavailable");
    }
    out
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const ECS1: u32 = 0x3153_4345; // BCRYPT_ECDSA_PUBLIC_P256_MAGIC
#[allow(dead_code)]
const ECS2: u32 = 0x3253_4345; // BCRYPT_ECDSA_PRIVATE_P256_MAGIC

fn ecc_blob(magic: u32, parts: &[&[u8]]) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + 96);
    b.extend_from_slice(&magic.to_le_bytes());
    b.extend_from_slice(&32u32.to_le_bytes());
    for p in parts {
        b.extend_from_slice(p);
    }
    b
}

/// Verifies an ECDSA P-256 / SHA-256 signature (64 bytes, r||s) over `msg` with a public key given as X||Y (64 bytes).
pub fn ecdsa_p256_verify(public_xy: &[u8], msg: &[u8], signature: &[u8]) -> bool {
    if public_xy.len() != 64 || signature.len() != 64 {
        return false;
    }
    let Ok(alg) = open(BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)) else { return false };
    let blob = ecc_blob(ECS1, &[public_xy]);
    let hash = sha256(msg);
    unsafe {
        let mut k = BCRYPT_KEY_HANDLE::default();
        if BCryptImportKeyPair(alg.0, None, BCRYPT_ECCPUBLIC_BLOB, &mut k, &blob, 0).is_err() {
            return false;
        }
        let key = Key(k);
        BCryptVerifySignature(key.0, None, &hash, signature, BCRYPT_FLAGS(0)).is_ok()
    }
}

/// Creates a new P-256 signing key. Returns (private key X||Y||d, public key X||Y). Release tooling only.
#[allow(dead_code)]
pub fn ecdsa_p256_generate() -> Result<(Vec<u8>, Vec<u8>), String> {
    let alg = open(BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0))?;
    unsafe {
        let mut k = BCRYPT_KEY_HANDLE::default();
        BCryptGenerateKeyPair(alg.0, &mut k, 256, 0).ok().map_err(|e| e.message())?;
        let key = Key(k);
        BCryptFinalizeKeyPair(key.0, 0).ok().map_err(|e| e.message())?;
        let mut len = 0u32;
        BCryptExportKey(key.0, None, BCRYPT_ECCPRIVATE_BLOB, None, &mut len, 0).ok().map_err(|e| e.message())?;
        let mut blob = vec![0u8; len as usize];
        BCryptExportKey(key.0, None, BCRYPT_ECCPRIVATE_BLOB, Some(&mut blob), &mut len, 0).ok().map_err(|e| e.message())?;
        let private = blob[8..8 + 96].to_vec();
        let public = blob[8..8 + 64].to_vec();
        zeroize(&mut blob);
        Ok((private, public))
    }
}

/// Signs `msg` (SHA-256) with a private key X||Y||d. Returns r||s. Release tooling and tests only.
#[allow(dead_code)]
pub fn ecdsa_p256_sign(private_xyd: &[u8], msg: &[u8]) -> Result<Vec<u8>, String> {
    if private_xyd.len() != 96 {
        return Err("signing key must be 96 bytes".into());
    }
    let alg = open(BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0))?;
    let mut blob = ecc_blob(ECS2, &[private_xyd]);
    let hash = sha256(msg);
    unsafe {
        let mut k = BCRYPT_KEY_HANDLE::default();
        let r = BCryptImportKeyPair(alg.0, None, BCRYPT_ECCPRIVATE_BLOB, &mut k, &blob, 0);
        zeroize(&mut blob);
        r.ok().map_err(|e| e.message())?;
        let key = Key(k);
        let mut sig = vec![0u8; 64];
        let mut len = 0u32;
        BCryptSignHash(key.0, None, &hash, Some(&mut sig), &mut len, BCRYPT_FLAGS(0)).ok().map_err(|e| e.message())?;
        sig.truncate(len as usize);
        Ok(sig)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vector() {
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn ecdsa_sign_verify_and_reject_tampering() {
        let (private, public) = ecdsa_p256_generate().unwrap();
        let msg = br#"{"version":"0.1.1"}"#;
        let sig = ecdsa_p256_sign(&private, msg).unwrap();
        assert!(ecdsa_p256_verify(&public, msg, &sig));
        assert!(!ecdsa_p256_verify(&public, br#"{"version":"9.9.9"}"#, &sig));
        let mut bad = sig.clone();
        bad[10] ^= 1;
        assert!(!ecdsa_p256_verify(&public, msg, &bad));
        let (_, other) = ecdsa_p256_generate().unwrap();
        assert!(!ecdsa_p256_verify(&other, msg, &sig));
        assert!(!ecdsa_p256_verify(&public, msg, &sig[..63]));
    }
    #[test]
    fn dpapi_roundtrip_and_ciphertext_differs() {
        let blob = protect(b"correct horse").unwrap();
        assert!(!blob.windows(13).any(|w| w == b"correct horse"));
        assert_eq!(unprotect(&blob).unwrap(), b"correct horse");
    }
    #[test]
    fn dpapi_rejects_tampering() {
        let mut blob = protect(b"x").unwrap();
        let n = blob.len();
        blob[n - 5] ^= 0xff;
        assert!(unprotect(&blob).is_err());
    }
    #[test]
    fn pbkdf2_known_vector() {
        // RFC 7914 / common PBKDF2-HMAC-SHA256 test vector: P="password", S="salt", c=1
        let k = pbkdf2(b"password", b"salt", 1, 32).unwrap();
        let hex: String = k.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
    }
    #[test]
    fn gcm_roundtrip_and_tamper() {
        let key = random(32);
        let nonce: [u8; 12] = random(12).try_into().unwrap();
        let sealed = aes_gcm_seal(&key, &nonce, b"hdr", b"secret payload").unwrap();
        assert_eq!(aes_gcm_open(&key, &nonce, b"hdr", &sealed).unwrap(), b"secret payload");
        let mut bad = sealed.clone();
        bad[0] ^= 1;
        assert!(aes_gcm_open(&key, &nonce, b"hdr", &bad).is_err());
        assert!(aes_gcm_open(&key, &nonce, b"other", &sealed).is_err());
    }
}
