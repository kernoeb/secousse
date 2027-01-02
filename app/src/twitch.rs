//! The anonymous playback token and the media playlist of one variant,
//! as Secousse's `twitch.rs` gets them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

const GQL_URL: &str = "https://gql.twitch.tv/gql";
const GQL_CLIENT_ID: &str = "kd1unb4b3q4t58fwlpcbzcbnm76a8fp";
pub const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// ureq waits forever by default: a socket that hangs without closing would
/// freeze the feed for good. The body budget covers a 10 s VOD segment.
pub fn bounded<B>(request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
    request
        .config()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .build()
}

/// One rendition of the master playlist.
#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub url: String,
    /// Peak bits per second, from the master playlist's BANDWIDTH.
    pub bandwidth: u64,
    /// Lines of the picture, from RESOLUTION: the quality the user picks keeps it.
    pub height: u32,
}

/// The variants of `login`'s live stream, best first.
pub fn variants(login: &str) -> Result<Vec<Variant>, Error> {
    // SECOUSSE_REPLAY=<playlist URL>: plays that instead, for the tests.
    if let Ok(url) = std::env::var("SECOUSSE_REPLAY") {
        return Ok(vec![Variant { name: "replay".into(), url, bandwidth: 0, height: 0 }]);
    }
    if let Some(url) = crate::demo::get().and_then(|d| d.videos.get(login)) {
        return Ok(vec![Variant { name: "1080p60".into(), url: url.clone(), bandwidth: 0, height: 1080 }]);
    }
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
    let res: serde_json::Value = bounded(ureq::post(GQL_URL))
        .header("Client-Id", GQL_CLIENT_ID)
        // Without one, every load counts as a new viewer and gets a pre-roll ad.
        .header("X-Device-Id", secousse_core::device_id())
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
    let master = bounded(ureq::get(&usher))
        .header("User-Agent", CHROME_UA)
        .call()?
        .body_mut()
        .read_to_string()?;
    let out = parse_master(&master);
    if out.is_empty() {
        return Err(format!("{login} is offline or has no video variant").into());
    }
    Ok(out)
}

/// The video renditions of a master playlist (live or VOD), in its order.
pub fn parse_master(master: &str) -> Vec<Variant> {
    let mut out = Vec::new();
    let mut name = None;
    let mut bandwidth = 0u64;
    let mut height = 0u32;
    let mut group = None;
    for line in master.lines() {
        if let Some(attrs) = line.strip_prefix("#EXT-X-MEDIA:") {
            group = attr(attrs, "NAME");
        } else if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            name = attr(attrs, "IVS-NAME").or_else(|| attr(attrs, "VIDEO"));
            // A VOD's source can have this for a name: its group tells the real one.
            if name.as_deref() == Some("chunked") {
                name = group.take().or(name);
            }
            bandwidth = attrs
                .split(',')
                .find_map(|a| a.strip_prefix("BANDWIDTH="))
                .and_then(|b| b.parse().ok())
                .unwrap_or(0);
            height = attrs
                .split(',')
                .find_map(|a| a.strip_prefix("RESOLUTION="))
                .and_then(|r| r.split_once('x'))
                .and_then(|(_, h)| h.parse().ok())
                .unwrap_or(0);
        } else if !line.starts_with('#') && !line.is_empty() {
            let name = name.take().unwrap_or_else(|| "?".into());
            if name != "audio_only" {
                out.push(Variant { name, url: line.to_owned(), bandwidth, height });
            }
        }
    }
    out
}

fn attr(attrs: &str, key: &str) -> Option<String> {
    let start = attrs.find(&format!("{key}=\""))? + key.len() + 2;
    let len = attrs[start..].find('"')?;
    Some(attrs[start..start + len].to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_the_source_of_a_vod() {
        let master = "#EXTM3U\n#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\",AUTOSELECT=YES\n#EXT-X-STREAM-INF:BANDWIDTH=7700494,RESOLUTION=1920x1080,VIDEO=\"chunked\"\nhttps://a/chunked/index-dvr.m3u8\n#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"480p30\",NAME=\"480p\"\n#EXT-X-STREAM-INF:BANDWIDTH=1344932,RESOLUTION=852x480,VIDEO=\"480p30\"\nhttps://a/480p30/index-dvr.m3u8\n";
        let v = super::parse_master(master);
        assert_eq!(v.iter().map(|v| (v.name.as_str(), v.height)).collect::<Vec<_>>(), [("1080p60", 1080), ("480p30", 480)]);
    }
}
