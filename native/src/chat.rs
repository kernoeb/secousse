//! Anonymous Twitch IRC over WebSocket, as Secousse's `chat.rs`, plus the
//! 7TV emotes (global and the channel's) Secousse's chat shows.

use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// Emotes are drawn at this height, in points.
pub const EMOTE_HEIGHT: f32 = 24.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Emote { url: String, width: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub id: u64,
    pub name: String,
    pub color: u32,
    pub parts: Vec<Part>,
}

type Emotes = Arc<RwLock<HashMap<String, (String, f32)>>>;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Reads `channel`'s chat on its own thread until `generation` moves on.
pub fn start(channel: String, generation: Arc<AtomicU64>, mine: u64, tx: UnboundedSender<ChatMessage>) {
    std::thread::Builder::new()
        .name(format!("chat-{channel}"))
        .spawn(move || {
            let emotes: Emotes = Arc::default();
            {
                let emotes = emotes.clone();
                std::thread::spawn(move || load_7tv(&emotes, "https://7tv.io/v3/emote-sets/global", false));
            }
            if let Err(e) = run(&channel, &generation, mine, &tx, &emotes) {
                log::warn!("chat {channel}: {e}");
            }
        })
        .expect("spawn the chat thread");
}

fn run(
    channel: &str,
    generation: &AtomicU64,
    mine: u64,
    tx: &UnboundedSender<ChatMessage>,
    emotes: &Emotes,
) -> Result<(), crate::twitch::Error> {
    let (mut ws, _) = tungstenite::connect("wss://irc-ws.chat.twitch.tv:443")?;
    if let MaybeTlsStream::Rustls(s) = ws.get_ref() {
        // Wake up now and then to notice a channel change.
        s.sock.set_read_timeout(Some(Duration::from_secs(1)))?;
    }
    for line in [
        "CAP REQ :twitch.tv/tags twitch.tv/commands".to_owned(),
        "NICK justinfan58213".to_owned(),
        format!("JOIN #{channel}"),
    ] {
        ws.send(Message::text(line))?;
    }
    let mut room_loaded = false;
    while generation.load(Ordering::SeqCst) == mine {
        let frame = match ws.read() {
            Ok(frame) => frame,
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let Message::Text(text) = frame else { continue };
        for line in text.lines() {
            if line.starts_with("PING") {
                ws.send(Message::text(line.replacen("PING", "PONG", 1)))?;
                continue;
            }
            let Some((tags, command, body)) = split(line) else { continue };
            if !room_loaded && let Some(room) = tags.get("room-id") {
                room_loaded = true;
                let emotes = emotes.clone();
                let url = format!("https://7tv.io/v3/users/twitch/{room}");
                std::thread::spawn(move || load_7tv(&emotes, &url, true));
            }
            if command == "PRIVMSG" && tx.send(message(&tags, body, emotes)).is_err() {
                return Ok(());
            }
        }
    }
    close(ws);
    Ok(())
}

fn close(mut ws: WebSocket<MaybeTlsStream<TcpStream>>) {
    let _ = ws.close(None);
}

/// `@tags :prefix COMMAND #channel :body` → (tags, command, body).
fn split(line: &str) -> Option<(HashMap<&str, &str>, &str, &str)> {
    let (tags, rest) = match line.strip_prefix('@') {
        Some(l) => l.split_once(' ')?,
        None => ("", line),
    };
    let rest = rest.strip_prefix(':').map_or(rest, |r| r.split_once(' ').map_or("", |(_, r)| r));
    let (command, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let body = rest.split_once(" :").map_or("", |(_, b)| b);
    let tags = tags.split(';').filter_map(|kv| kv.split_once('=')).collect();
    Some((tags, command, body))
}

fn message(tags: &HashMap<&str, &str>, body: &str, emotes: &Emotes) -> ChatMessage {
    let name = tags.get("display-name").filter(|n| !n.is_empty()).unwrap_or(&"?").to_string();
    let color = tags
        .get("color")
        .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
        .unwrap_or(0x9147ff);
    // Twitch emotes: `id:start-end,start-end/id:...`, in characters, inclusive.
    let mut ranges: Vec<(usize, usize, &str)> = tags
        .get("emotes")
        .into_iter()
        .flat_map(|e| e.split('/'))
        .filter_map(|e| e.split_once(':'))
        .flat_map(|(id, spans)| {
            spans.split(',').filter_map(move |s| {
                let (a, b) = s.split_once('-')?;
                Some((a.parse().ok()?, b.parse().ok()?, id))
            })
        })
        .collect();
    ranges.sort_unstable();
    let chars: Vec<char> = body.chars().collect();
    let mut parts = Vec::new();
    let mut at = 0;
    let known = emotes.read().unwrap_or_else(|e| e.into_inner());
    let push_text = |parts: &mut Vec<Part>, s: &[char]| {
        let s: String = s.iter().collect();
        // 7TV emotes are whole words.
        let mut buf = String::new();
        for word in s.split_inclusive(' ') {
            let bare = word.trim_end();
            if let Some((url, width)) = known.get(bare) {
                if !buf.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut buf)));
                }
                parts.push(Part::Emote { url: url.clone(), width: *width });
                if word.len() > bare.len() {
                    buf.push(' ');
                }
            } else {
                buf.push_str(word);
            }
        }
        if !buf.is_empty() {
            parts.push(Part::Text(buf));
        }
    };
    for (start, end, id) in ranges {
        if start < at || end >= chars.len() {
            continue;
        }
        push_text(&mut parts, &chars[at..start]);
        parts.push(Part::Emote {
            url: format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/1.0"),
            width: EMOTE_HEIGHT,
        });
        at = end + 1;
    }
    push_text(&mut parts, &chars[at.min(chars.len())..]);
    ChatMessage { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), name, color, parts }
}

fn load_7tv(emotes: &Emotes, url: &str, channel: bool) {
    let res: Result<serde_json::Value, _> = ureq::get(url).call().and_then(|mut r| r.body_mut().read_json());
    let Ok(json) = res else {
        log::warn!("7TV {url}: {:?}", res.err());
        return;
    };
    let list = if channel { &json["emote_set"]["emotes"] } else { &json["emotes"] };
    let mut found = HashMap::new();
    for e in list.as_array().into_iter().flatten() {
        let (Some(name), Some(host)) = (e["name"].as_str(), e["data"]["host"]["url"].as_str()) else {
            continue;
        };
        let file = e["data"]["host"]["files"]
            .as_array()
            .and_then(|f| f.iter().find(|f| f["name"] == "1x.webp"));
        let (w, h) = file.map_or((32.0, 32.0), |f| {
            (f["width"].as_f64().unwrap_or(32.0), f["height"].as_f64().unwrap_or(32.0))
        });
        found.insert(name.to_owned(), (format!("https:{host}/1x.webp"), (w / h.max(1.0)) as f32 * EMOTE_HEIGHT));
    }
    log::info!("7TV: {} emotes from {url}", found.len());
    emotes.write().unwrap_or_else(|e| e.into_inner()).extend(found);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_privmsg_with_emotes() {
        let line = "@color=#FF0000;display-name=Bob;emotes=25:6-10 :bob!bob@bob.tmi.twitch.tv PRIVMSG #squeezie :hello Kappa world";
        let (tags, command, body) = split(line).unwrap();
        assert_eq!(command, "PRIVMSG");
        let emotes: Emotes = Arc::default();
        emotes.write().unwrap().insert("world".into(), ("u".into(), 24.0));
        let m = message(&tags, body, &emotes);
        assert_eq!(m.name, "Bob");
        assert_eq!(m.color, 0xff0000);
        assert_eq!(
            m.parts,
            vec![
                Part::Text("hello ".into()),
                Part::Emote { url: "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/1.0".into(), width: 24.0 },
                Part::Text(" ".into()),
                Part::Emote { url: "u".into(), width: 24.0 },
            ]
        );
    }
}
