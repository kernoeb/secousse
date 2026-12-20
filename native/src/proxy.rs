//! A localhost HTTP proxy between mpv and Twitch's CDN.
//!
//! It turns `#EXT-X-TWITCH-PREFETCH` lines into normal segments (what
//! Secousse's `promotePrefetches()` does for hls.js), adds the headers the
//! CDN wants, streams segment bodies as they arrive, and remembers each
//! segment's `PROGRAM-DATE-TIME` so the player can measure its latency.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::twitch::{CHROME_UA, Error};

#[derive(Default)]
struct State {
    /// Upstream segment URL → its wall-clock start and end, in Unix ms.
    pdt: HashMap<String, (f64, f64)>,
    /// Wall-clock end of the newest segment mpv has received in full: the
    /// end of what it can demux.
    received_end: Option<f64>,
}

pub struct Proxy {
    port: u16,
    state: Mutex<State>,
    pub promote_prefetch: AtomicBool,
}

static PROXY: OnceLock<Arc<Proxy>> = OnceLock::new();

/// The app's one proxy, started on first use.
pub fn get() -> Arc<Proxy> {
    PROXY
        .get_or_init(|| {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind a localhost port");
            let port = listener.local_addr().map(|a| a.port()).unwrap_or_default();
            let proxy = Arc::new(Proxy {
                port,
                state: Mutex::default(),
                promote_prefetch: AtomicBool::new(true),
            });
            let serving = proxy.clone();
            std::thread::Builder::new()
                .name("hls-proxy".into())
                .spawn(move || {
                    for conn in listener.incoming().flatten() {
                        let proxy = serving.clone();
                        std::thread::spawn(move || {
                            if let Err(e) = proxy.serve(conn) {
                                log::debug!("proxy: {e}");
                            }
                        });
                    }
                })
                .expect("spawn the proxy thread");
            log::info!("HLS proxy on 127.0.0.1:{port}");
            proxy
        })
        .clone()
}

impl Proxy {
    /// What mpv opens for the media playlist at `upstream`.
    pub fn playlist_url(&self, upstream: &str) -> String {
        self.local("media", upstream)
    }

    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.received_end = None;
        state.pdt.clear();
    }

    /// Wall-clock end (Unix ms) of the newest segment received in full.
    pub fn received_end(&self) -> Option<f64> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).received_end
    }

    fn local(&self, route: &str, upstream: &str) -> String {
        format!("http://127.0.0.1:{}/{route}?u={}", self.port, urlencoding::encode(upstream))
    }

    fn serve(&self, mut conn: TcpStream) -> Result<(), Error> {
        let mut reader = BufReader::new(conn.try_clone()?);
        let mut request = String::new();
        reader.read_line(&mut request)?;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header)? <= 2 {
                break;
            }
        }
        let target = request.split(' ').nth(1).unwrap_or_default();
        let (route, query) = target.split_once('?').unwrap_or((target, ""));
        let upstream = urlencoding::decode(query.strip_prefix("u=").unwrap_or_default())?.into_owned();
        match route {
            "/media" => {
                let body = self.media_playlist(&upstream)?;
                write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )?;
            }
            "/seg" | "/init" => self.segment(&mut conn, &upstream, route == "/seg")?,
            _ => write!(conn, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?,
        }
        Ok(())
    }

    fn media_playlist(&self, upstream: &str) -> Result<String, Error> {
        let text = fetch(upstream)?.body_mut().read_to_string()?;
        let promote = self.promote_prefetch.load(Ordering::Relaxed);
        let mut out = String::with_capacity(text.len() * 2);
        let mut pdt: Option<f64> = None;
        let mut duration = 2.0;
        let mut found = Vec::new();
        for line in text.lines() {
            if let Some(date) = line.strip_prefix("#EXT-X-PROGRAM-DATE-TIME:") {
                pdt = parse_iso_ms(date);
            } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
                duration = rest.split(',').next().and_then(|d| d.parse().ok()).unwrap_or(duration);
            } else if let Some(rest) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
                let uri = rest.split('"').next().unwrap_or_default();
                out.push_str(&format!("#EXT-X-MAP:URI=\"{}\"\n", self.local("init", uri)));
                continue;
            } else if let Some(url) = line.strip_prefix("#EXT-X-TWITCH-PREFETCH:") {
                if promote {
                    // The encoder is still writing it: it starts where the last one ended.
                    let start = pdt.map(|p| p + duration * 1000.0);
                    if let Some(start) = start {
                        found.push((url.to_owned(), (start, start + duration * 1000.0)));
                    }
                    pdt = start;
                    out.push_str(&format!("#EXTINF:{duration:.3},live\n{}\n", self.local("seg", url)));
                }
                continue;
            } else if !line.starts_with('#') && !line.is_empty() {
                if let Some(start) = pdt {
                    found.push((line.to_owned(), (start, start + duration * 1000.0)));
                }
                out.push_str(&self.local("seg", line));
                out.push('\n');
                pdt = pdt.map(|p| p + duration * 1000.0);
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pdt.extend(found);
        Ok(out)
    }

    fn segment(&self, conn: &mut TcpStream, upstream: &str, media: bool) -> Result<(), Error> {
        let asked = Instant::now();
        let res = fetch(upstream)?;
        let first_byte = asked.elapsed();
        let times = if media {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).pdt.get(upstream).copied()
        } else {
            None
        };
        let lag = times.map(|(start, _)| (now_ms() - start) / 1000.0);
        write!(
            conn,
            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
        )?;
        let mut body = res.into_body().into_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0usize;
        loop {
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n;
            write!(conn, "{n:x}\r\n")?;
            conn.write_all(&buf[..n])?;
            conn.write_all(b"\r\n")?;
            conn.flush()?;
        }
        conn.write_all(b"0\r\n\r\n")?;
        if let Some((_, end)) = times {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.received_end = Some(state.received_end.map_or(end, |e: f64| e.max(end)));
        }
        log::debug!(
            "segment {} KB, first byte {} ms, done {} ms, lag {}",
            total / 1024,
            first_byte.as_millis(),
            asked.elapsed().as_millis(),
            lag.map_or("-".into(), |l| format!("{l:.2} s"))
        );
        Ok(())
    }
}

pub fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn fetch(url: &str) -> Result<ureq::http::Response<ureq::Body>, Error> {
    Ok(ureq::get(url)
        .header("User-Agent", CHROME_UA)
        .header("Origin", "https://www.twitch.tv")
        .header("Referer", "https://www.twitch.tv/")
        .call()?)
}

/// `2026-12-20T19:06:46.833Z` → Unix milliseconds.
pub fn parse_iso_ms(s: &str) -> Option<f64> {
    let s = s.trim().trim_end_matches('Z');
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.split(':');
    let (h, min) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let sec: f64 = t.next()?.parse().ok()?;
    // Days from 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + h * 3600 + min * 60) as f64 + sec) * 1000.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_twitch_dates() {
        // date -u -d 2026-12-20T19:06:46.833Z +%s%3N
        assert_eq!(super::parse_iso_ms("2026-12-20T19:06:46.833Z"), Some(1_797_793_606_833.0));
    }
}
