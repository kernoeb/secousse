//! Updates on macOS. The frontend installs them as its window closes
//! (`useUpdater.ts`), which Cmd+Q and the Dock's Quit never do.

use std::process::Command;
use std::sync::Mutex;

use log::{error, info};
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Downloaded, waiting for the app to quit.
struct Ready(Mutex<Option<(Update, Vec<u8>)>>);

/// The native app needs macOS 14 on Apple Silicon, and `latest.json` cannot
/// tell the versions of macOS apart: each group has its own file. A file that
/// is missing from the latest release means no update.
fn update_file(macos: &str) -> &'static str {
    let major = macos.trim().split('.').next().and_then(|v| v.parse::<u32>().ok());
    if cfg!(target_arch = "aarch64") && major.is_some_and(|v| v >= 14) {
        "macos-native.json"
    } else {
        "macos-tauri.json"
    }
}

async fn download(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let macos = Command::new("/usr/bin/sw_vers").arg("-productVersion").output()?;
    let latest: tauri::Url = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u["endpoints"][0].as_str())
        .ok_or("no update address")?
        .parse()?;
    let url = latest.join(update_file(&String::from_utf8_lossy(&macos.stdout)))?;
    info!("[updater] Checking {url}");
    let Some(update) = app.updater_builder().endpoints(vec![url])?.build()?.check().await? else { return Ok(()) };
    info!("[updater] Found update {}, downloading...", update.version);
    let bytes = update.download(|_, _| {}, || {}).await?;
    info!("[updater] Update downloaded, will install when the app quits");
    if let Ok(mut ready) = app.state::<Ready>().0.lock() {
        *ready = Some((update, bytes));
    }
    Ok(())
}

pub fn start(app: &AppHandle) {
    app.manage(Ready(Mutex::new(None)));
    if tauri::is_dev() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = download(&app).await {
            error!("[updater] check/download failed: {e}");
        }
    });
}

/// As the app quits, however it was asked to.
pub fn install(app: &AppHandle) {
    let ready = app.try_state::<Ready>().and_then(|r| r.0.lock().ok()?.take());
    let Some((update, bytes)) = ready else { return };
    info!("[updater] Installing {}", update.version);
    if let Err(e) = update.install(bytes) {
        error!("[updater] install failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::update_file;

    #[test]
    fn only_macos_14_on_apple_silicon_gets_the_native_app() {
        let native = if cfg!(target_arch = "aarch64") { "macos-native.json" } else { "macos-tauri.json" };
        assert_eq!(update_file("14.0\n"), native);
        assert_eq!(update_file("26.2"), native);
        assert_eq!(update_file("13.7.8\n"), "macos-tauri.json");
        assert_eq!(update_file("11.0"), "macos-tauri.json");
        assert_eq!(update_file(""), "macos-tauri.json");
    }
}
