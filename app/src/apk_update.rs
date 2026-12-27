//! Updates on Android: found and downloaded at startup, then offered by a
//! button that opens the system's installer, which asks in its own words.
//! NSH does the same, with a question in English only.

use std::path::{Path, PathBuf};

use nsh_core::prelude::*;
use nsh_updater::{Config, apk};

use crate::twitch::{Error, bounded};

/// The only folder NSH's `UpdateApkProvider` gives the installer files from.
const FOLDER: &str = "nsh-updater-apks";
const MAX: u64 = 200 << 20;

/// The downloaded update, once there is one.
pub fn start() -> Signal<Option<PathBuf>> {
    let ready = signal(None);
    spawn(async move {
        let found = secousse_core::spawn(async { tokio::task::spawn_blocking(fetch).await }).await;
        match found {
            Ok(Ok(Ok(update))) => ready.set(update),
            Ok(Ok(Err(e))) => log::warn!("update: {e}"),
            Ok(Err(e)) | Err(e) => log::warn!("update: {e}"),
        }
    });
    ready
}

/// The source and its key, from the `nsh.json` this app was built with.
fn config() -> Result<Config, Error> {
    let app: serde_json::Value = serde_json::from_str(include_str!("../nsh.json"))?;
    let of = &app["updater"];
    let config = serde_json::json!({ "id": app["id"], "version": app["version"], "url": of["url"], "publicKey": of["publicKey"] });
    Ok(Config::parse(&serde_json::to_vec(&config)?)?)
}

fn fetch() -> Result<Option<PathBuf>, Error> {
    let folder = Path::new(&crate::android::folder("getCacheDir")?).join(FOLDER);
    let config = config()?;
    let get = |url: &str| -> Result<Vec<u8>, Error> { Ok(bounded(ureq::get(url)).call()?.body_mut().read_to_vec()?) };
    let manifest = get(&config.manifest_url())?;
    let signature = get(&config.signature_url().ok_or("no key to check updates with")?)?;
    let update = config.check_android(&manifest, Some(&signature), Some(std::env::consts::ARCH))?;
    let Some((update, sha256)) = update.and_then(|u| u.sha256.clone().map(|s| (u, s))) else {
        apk::prune_staged_apks(&folder, None);
        return Ok(None);
    };
    // Checked when it was put there, and the installer checks who signed it.
    let staged = folder.join(format!("update-{sha256}.apk"));
    if staged.is_file() {
        return Ok(Some(staged));
    }
    log::info!("update {}: downloading", update.version);
    let part = folder.with_extension("part");
    let staged = download(&update.url, &part).and_then(|()| Ok(apk::stage_apk(&part, &folder, &sha256, update.size)?));
    let _ = std::fs::remove_file(&part);
    let staged = staged?;
    log::info!("update {}: ready", update.version);
    Ok(Some(staged))
}

fn download(url: &str, to: &Path) -> Result<(), Error> {
    // Minutes, not `bounded`'s seconds: it comes over the phone's network.
    let mut res = ureq::get(url)
        .config()
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .timeout_recv_body(Some(std::time::Duration::from_mins(15)))
        .build()
        .call()?;
    let mut body = res.body_mut().with_config().limit(MAX).reader();
    std::io::copy(&mut body, &mut std::fs::File::create(to)?)?;
    Ok(())
}
