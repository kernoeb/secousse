//! Updates, as the Tauri app does them: found at startup, downloaded in the
//! background and installed as the app quits, without a word. The source and
//! its key are in `nsh.json`. It must never be `latest.json`, the Tauri app's.

use nsh_core::prelude::*;
use nsh_core::runtime::{UpdatePrompt, UpdatePromptOptions, prompt_for_update, set_update_presenter};

/// Does nothing in a development run, which has no packaged source.
pub fn start() {
    // In place of NSH's own window, which asks.
    set_update_presenter(|update| {
        spawn(install(update.clone()));
        true
    });
    spawn(prompt_for_update(UpdatePromptOptions::default().quiet(true)));
}

async fn install(update: UpdatePrompt) {
    let version = &update.version;
    if !update.can_install {
        log::warn!("update {version}: the app cannot replace itself where it is");
        return;
    }
    log::info!("update {version}: downloading");
    if let Err(e) = update.download(|_, _| {}).await {
        log::warn!("update {version}: {e}");
        return;
    }
    match update.install_on_quit().await {
        Ok(()) => log::info!("update {version}: installs when the app quits"),
        Err(e) => log::warn!("update {version}: {e}"),
    }
}
