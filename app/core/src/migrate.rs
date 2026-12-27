//! Taking over from the Tauri app, which the native app replaces in place
//! through the Tauri updater: same app id, so the same data folder.
//!
//! The Tauri app kept `device_id` and `access_token` in `settings.bin`, plain
//! JSON. The token moves to the keychain and leaves the file; the device id
//! stays, so Twitch keeps seeing the same install and shows no pre-roll ad.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

fn settings_file() -> PathBuf {
    crate::data_dir().join("settings.bin")
}

fn read(file: &Path) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(file).ok()?;
    match serde_json::from_slice::<Value>(&bytes).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

/// The Tauri app's device id, if it left one.
#[must_use]
pub fn tauri_device_id() -> Option<String> {
    let id = read(&settings_file())?.get("device_id")?.as_str()?.trim().to_owned();
    (id.len() == 32).then_some(id)
}

/// Moves the Tauri app's login to the keychain, once. A login already in the
/// keychain wins, but the plaintext copy goes either way.
pub fn take_tauri_login() {
    let file = settings_file();
    let Some(mut settings) = read(&file) else { return };
    let Some(token) = settings.remove("access_token") else { return };
    if let Some(token) = token.as_str().filter(|t| !t.is_empty())
        && crate::auth::stored_token().is_none()
    {
        crate::auth::store_token(Some(token));
        // Only drop the file's copy once the keychain really holds it.
        if crate::auth::stored_token().is_none() {
            log::warn!("migration: the keychain refused the Tauri login, keeping it in place");
            return;
        }
        log::info!("migration: moved the Tauri login to the keychain");
    }
    if let Err(e) = write(&file, &settings) {
        log::warn!("migration: cannot rewrite settings.bin: {e}");
    }
}

/// Writes through a temporary file, so a crash never leaves half a file.
fn write(file: &Path, settings: &Map<String, Value>) -> std::io::Result<()> {
    let tmp = file.with_extension("bin.tmp");
    std::fs::write(&tmp, serde_json::to_vec(settings).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, file)
}

#[cfg(test)]
mod tests {
    use super::{read, write};

    #[test]
    fn rewrite_keeps_the_device_id_and_drops_the_token() {
        let dir = std::env::temp_dir().join(format!("secousse-migrate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.bin");
        std::fs::write(&file, r#"{"device_id":"0123456789abcdef0123456789abcdef","access_token":"abc"}"#).unwrap();
        let mut s = read(&file).unwrap();
        s.remove("access_token");
        write(&file, &s).unwrap();
        let back = read(&file).unwrap();
        assert!(back.get("access_token").is_none());
        assert_eq!(back["device_id"], "0123456789abcdef0123456789abcdef");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ignores_what_is_not_a_json_object() {
        let dir = std::env::temp_dir().join(format!("secousse-migrate-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.bin");
        std::fs::write(&file, "[1,2]").unwrap();
        assert!(read(&file).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
