//! The anonymous playback token and the media playlist of one variant,
//! as Secousse's `twitch.rs` gets them.

use std::time::{SystemTime, UNIX_EPOCH};

const GQL_URL: &str = "https://gql.twitch.tv/gql";
const GQL_CLIENT_ID: &str = "kd1unb4b3q4t58fwlpcbzcbnm76a8fp";
pub const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// One rendition of the master playlist.
#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub url: String,
    /// Peak bits per second, from the master playlist's BANDWIDTH.
    pub bandwidth: u64,
}

/// The variants of `login`'s live stream, best first.
pub fn variants(login: &str) -> Result<Vec<Variant>, Error> {
    let payload = serde_json::json!({
        "operationName": "PlaybackAccessToken",
        "variables": {
            "isLive": true, "login": login, "isVod": false, "vodID": "",
            "platform": "web", "playerType": "site"
        },
        "extensions": { "persistedQuery": {
            "version": 1,
            "sha256Hash": "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9"
        }}
    });
    let res: serde_json::Value = ureq::post(GQL_URL)
        .header("Client-Id", GQL_CLIENT_ID)
        // Without one, every load counts as a new viewer and gets a pre-roll ad.
        .header("X-Device-Id", device_id())
        .header("Origin", "https://www.twitch.tv")
        .header("Referer", "https://www.twitch.tv/")
        .send_json(&payload)?
        .body_mut()
        .read_json()?;
    let token = &res["data"]["streamPlaybackAccessToken"];
    let (Some(sig), Some(value)) = (token["signature"].as_str(), token["value"].as_str()) else {
        return Err(format!("no playback token for {login}: {res}").into());
    };
    let p = SystemTime::now().duration_since(UNIX_EPOCH)?.subsec_nanos() % 9_999_999;
    let usher = format!(
        "https://usher.ttvnw.net/api/v2/channel/hls/{login}.m3u8?allow_source=true&fast_bread=true&p={p}&sig={sig}&token={}",
        urlencoding::encode(value)
    );
    let master = ureq::get(&usher)
        .header("User-Agent", CHROME_UA)
        .call()?
        .body_mut()
        .read_to_string()?;
    let mut out = Vec::new();
    let mut name = None;
    let mut bandwidth = 0u64;
    for line in master.lines() {
        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            name = attr(attrs, "IVS-NAME").or_else(|| attr(attrs, "VIDEO"));
            bandwidth = attrs
                .split(',')
                .find_map(|a| a.strip_prefix("BANDWIDTH="))
                .and_then(|b| b.parse().ok())
                .unwrap_or(0);
        } else if !line.starts_with('#') && !line.is_empty() {
            let name = name.take().unwrap_or_else(|| "?".into());
            if name != "audio_only" {
                out.push(Variant { name, url: line.to_owned(), bandwidth });
            }
        }
    }
    if out.is_empty() {
        return Err(format!("{login} is offline or has no video variant").into());
    }
    Ok(out)
}

/// Kept across runs, as Secousse keeps its own in its store.
fn device_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        // SECOUSSE_FRESH_DEVICE: a new device each run, to get a pre-roll ad.
        if std::env::var_os("SECOUSSE_FRESH_DEVICE").is_some() {
            let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            return format!("{:032x}", t.as_nanos());
        }
        let file = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default()
            .join("Library/Application Support/com.kernoeb.secousse.nsh/device_id");
        if let Ok(id) = std::fs::read_to_string(&file)
            && id.trim().len() == 32
        {
            return id.trim().to_owned();
        }
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let id = format!("{:016x}{:016x}", t.as_nanos() as u64, u64::from(std::process::id()).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&file, &id);
        id
    })
}

fn attr(attrs: &str, key: &str) -> Option<String> {
    let start = attrs.find(&format!("{key}=\""))? + key.len() + 2;
    let len = attrs[start..].find('"')?;
    Some(attrs[start..start + len].to_owned())
}
