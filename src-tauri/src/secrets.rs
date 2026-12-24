//! Secrets are encrypted at rest with AES-256-GCM. The key is stored next to the database, itself protected by Windows (DPAPI)
//! for this Windows account: a copy of the folder is of no use to anyone else or on another PC. It doesn't protect against
//! programs running as you.
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use once_cell::sync::OnceCell;
use rand::RngCore;

static KEY: OnceCell<[u8; 32]> = OnceCell::new();
const MARK: &str = "dpapi:";

#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: `input` points at `data` for the whole call; Windows allocates `out`, which is copied and freed here.
    unsafe {
        let ok = if protect { CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) }
            else { CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
        if ok == 0 || out.pbData.is_null() { return None; }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData as _);
        Some(v)
    }
}
#[cfg(not(windows))]
fn dpapi(_: &[u8], _: bool) -> Option<Vec<u8>> { None }

/// Writes the key protected, after making sure it can be read back. Where Windows can't protect it, it is kept as before.
fn store(path: &std::path::Path, k: &[u8; 32]) -> anyhow::Result<()> {
    let text = match dpapi(k, true) { Some(p) if dpapi(&p, false).as_deref() == Some(k) => format!("{MARK}{}", B64.encode(p)), _ => B64.encode(k) };
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
fn read(text: &str) -> Option<[u8; 32]> {
    let raw = match text.trim().strip_prefix(MARK) { Some(p) => dpapi(&B64.decode(p).ok()?, false)?, None => B64.decode(text.trim()).ok()? };
    raw.get(..32)?.try_into().ok()
}

/// For the agents' tool processes: only reads the key the app made.
pub fn init_existing() -> anyhow::Result<()> {
    let k = read(&std::fs::read_to_string(crate::db::data_dir().join("secret.key"))?).ok_or_else(|| anyhow::anyhow!("The key can't be read"))?;
    let _ = KEY.set(k);
    Ok(())
}

pub fn init() -> anyhow::Result<()> {
    let path = crate::db::data_dir().join("secret.key");
    let k = match std::fs::read_to_string(&path) {
        Ok(text) => match read(&text) {
            Some(k) => { if !text.starts_with(MARK) { store(&path, &k)?; } k }
            None => {
                // Made by another Windows account or PC. Keep it, start a new one: accounts have to be signed in again.
                std::fs::rename(&path, path.with_file_name(format!("secret.key.unreadable-{}", crate::util::now())))?;
                crate::db::set_setting("secrets_lost", "1");
                fresh(&path)?
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => fresh(&path)?,
        Err(e) => return Err(e.into()),
    };
    let _ = KEY.set(k);
    Ok(())
}
fn fresh(path: &std::path::Path) -> anyhow::Result<[u8; 32]> {
    let mut k = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut k);
    store(path, &k)?;
    Ok(k)
}

pub fn encrypt(plain: &str) -> String {
    let cipher = Aes256Gcm::new_from_slice(KEY.get().unwrap()).unwrap();
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher.encrypt(Nonce::from_slice(&nonce), plain.as_bytes()).expect("encrypt");
    format!("v2:{}:{}", B64.encode(nonce), B64.encode(ct))
}

pub fn decrypt(blob: &str) -> String {
    if blob.is_empty() { return String::new(); }
    let parts: Vec<&str> = blob.split(':').collect();
    if parts.len() != 3 || parts[0] != "v2" { return String::new(); }
    let (Ok(nonce), Ok(ct)) = (B64.decode(parts[1]), B64.decode(parts[2])) else { return String::new() };
    if nonce.len() != 12 { return String::new(); }
    let cipher = Aes256Gcm::new_from_slice(KEY.get().unwrap()).unwrap();
    cipher.decrypt(Nonce::from_slice(&nonce), ct.as_ref()).ok().and_then(|p| String::from_utf8(p).ok()).unwrap_or_default()
}

/// Decrypt an optional column value from a JSON row.
pub fn dec(v: &serde_json::Value, k: &str) -> String {
    v[k].as_str().map(decrypt).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_plain_key_becomes_protected_and_stays_the_same() {
        let p = std::env::temp_dir().join(format!("{}.key", crate::util::uid("agentdeck-test-")));
        let k = [7u8; 32];
        assert_eq!(read(&B64.encode(k)), Some(k), "keys from earlier versions");
        store(&p, &k).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert!(t.starts_with(MARK) && !t.contains(&B64.encode(k)));
        assert_eq!(read(&t), Some(k));
        assert_eq!(read("dpapi:AAAA"), None);
        assert_eq!(read(""), None);
    }
}
