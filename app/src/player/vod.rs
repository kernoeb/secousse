//! Rewind: plays the VOD Twitch records during a broadcast, from any point
//! since the stream started. Also plays a past broadcast, which is the same
//! with an end (`Av::recorded`). A mode apart from live: no live edge, no
//! catch-up, no ABR (it keeps the rendition live was on), and a seek
//! flushes and starts again at the segment that holds the target.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use nsh_core::JsonValue;
use super::Events;
use serde_json::json;

use super::{Av, Entry, Placer, START_CUSHION, demux, get, open};
use crate::time::now_ms;
use crate::twitch;

/// Most seconds buffered ahead: a VOD is all there, so without a cap the
/// feed would download all of it.
const AHEAD: f64 = 30.0;
/// The playlist grows while the broadcast goes on: read it again this often (s).
const REFRESH: f64 = 20.0;

/// The rewind state of one player, shared by the main, feed and control threads.
#[derive(Default)]
pub(super) struct State(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    active: bool,
    /// This session's master playlist, and its renditions once read: a seek
    /// in the same VOD reuses them.
    url: String,
    variants: Vec<twitch::Variant>,
    /// The VOD time at our clock's 0: the start of the first segment played.
    base: Option<f64>,
    /// Where the last seek asked to go: the position until playback starts.
    target: f64,
    /// That seek's number, sent back with each position.
    seq: u64,
    /// The VOD's length in the last playlist read, seconds.
    edge: f64,
    /// The playlist ended (`#EXT-X-ENDLIST`): the broadcast is over.
    ended: bool,
    /// Its last segment was handed over: nothing more comes.
    done: bool,
}

impl State {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(super) fn active(&self) -> bool {
        self.lock().active
    }
    pub(super) fn leave(&self) {
        self.lock().active = false;
    }
    /// Where a paused rewind plays again: the frame on screen, or the
    /// target if it had not started. None when live.
    pub(super) fn resume(&self, clock: f64, started: bool) -> Option<Request> {
        let s = self.lock();
        let at = match s.base {
            Some(b) if started => b + clock,
            _ => s.target,
        };
        s.active.then(|| Request { url: s.url.clone(), at, seq: s.seq })
    }
}

/// The `rewind` prop: `{ "url": master playlist, "at": seconds since the
/// stream started }` plays the VOD from there; null is live. The UI adds a
/// counter so that a seek to the same point is still a change.
pub(super) struct Request {
    url: String,
    at: f64,
    seq: u64,
}

impl Request {
    pub(super) fn parse(value: Option<&JsonValue>) -> Option<Request> {
        let v = value?;
        Some(Request {
            url: v.get("url")?.as_str()?.to_owned(),
            at: v.get("at")?.as_f64()?.max(0.0),
            seq: v.get("seq").and_then(JsonValue::as_u64).unwrap_or(0),
        })
    }
}

/// Flushes what plays and starts the VOD at `req.at`.
pub(super) fn start(av: &Arc<Av>, context: &Events, req: Request) {
    let generation = av.generation.fetch_add(1, Ordering::SeqCst) + 1;
    av.flush();
    {
        let mut s = av.vod.lock();
        if s.url != req.url {
            s.variants.clear();
            s.url = req.url;
        }
        s.active = true;
        s.base = None;
        s.target = req.at;
        s.seq = req.seq;
        s.done = false;
    }
    log::info!("rewind: seek to {:.1} s", req.at);
    let (av, context) = (av.clone(), context.clone());
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&av, &context, generation)));
        let failure = match result {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some((status(&e), e.to_string())),
            Err(_) => Some((None, "panic in the VOD feed".to_owned())),
        };
        let current = av.alive.load(Ordering::SeqCst) && av.generation.load(Ordering::SeqCst) == generation;
        if let Some((status, message)) = failure.filter(|_| current) {
            // The UI decides: a 4xx hides the timeline, anything else goes back to live.
            log::warn!("rewind failed ({message})");
            context.emit("vodError", json!({ "status": status, "message": message }));
        }
    });
}

/// The HTTP status of a refused request, if that is what failed.
fn status(e: &twitch::Error) -> Option<u16> {
    match e.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::StatusCode(code)) => Some(*code),
        _ => None,
    }
}

/// One VOD segment: where it starts in the VOD and for how long.
struct Segment {
    entry: Entry,
    start: f64,
    duration: f64,
}

struct Playlist {
    segments: Vec<Segment>,
    ended: bool,
}

impl Playlist {
    fn length(&self) -> f64 {
        self.segments.last().map_or(0.0, |s| s.start + s.duration)
    }

    /// The segment holding `at`: the first one before the VOD, the last one after it.
    fn segment_at(&self, at: f64) -> Option<usize> {
        if self.segments.is_empty() {
            return None;
        }
        Some(self.segments.iter().rposition(|s| s.start <= at).unwrap_or(0))
    }

    /// The segment to play `at` from. An earlier one when the broadcast ends
    /// too soon after it: playback starts once `START_CUSHION` is buffered.
    fn start_at(&self, at: f64) -> Option<usize> {
        let i = self.segment_at(at)?;
        if !self.ended {
            return Some(i);
        }
        let latest = self.length() - START_CUSHION - 0.5;
        Some(i.min(self.segments.iter().rposition(|s| s.start <= latest).unwrap_or(0)))
    }
}

/// `href` from the playlist at `base`: VOD playlists use relative URLs.
fn resolve(base: &str, href: &str) -> String {
    if href.contains("://") {
        return href.to_owned();
    }
    let base = base.split(['?', '#']).next().unwrap_or(base);
    if href.starts_with('/') {
        let host_end = base.find("://").and_then(|i| base.get(i + 3..)?.find('/').map(|j| i + 3 + j)).unwrap_or(base.len());
        return format!("{}{href}", base.get(..host_end).unwrap_or(base));
    }
    match base.rfind('/') {
        Some(i) => format!("{}{href}", base.get(..=i).unwrap_or(base)),
        None => href.to_owned(),
    }
}

fn parse(text: &str, url: &str) -> Playlist {
    let mut segments = Vec::new();
    let (mut start, mut duration, mut seq) = (0.0_f64, None::<f64>, 0u64);
    let (mut map, mut discontinuity, mut ended) = (None, false, false);
    for line in text.lines().map(str::trim) {
        if line == "#EXT-X-ENDLIST" {
            ended = true;
        } else if line.starts_with("#EXT-X-DISCONTINUITY") && !line.starts_with("#EXT-X-DISCONTINUITY-SEQUENCE") {
            discontinuity = true;
        } else if let Some(s) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = s.parse().unwrap_or(0);
        } else if let Some(attrs) = line.strip_prefix("#EXT-X-MAP:") {
            map = attrs.split("URI=\"").nth(1).and_then(|r| r.split('"').next()).map(|u| resolve(url, u));
        } else if let Some(d) = line.strip_prefix("#EXTINF:") {
            duration = d.split(',').next().and_then(|d| d.trim().parse().ok());
        } else if !line.starts_with('#') && !line.is_empty() {
            let d = duration.take().unwrap_or(10.0);
            let entry = Entry { seq, url: resolve(url, line), pdt: None, map: map.clone(), discontinuity: std::mem::take(&mut discontinuity), ad: false };
            segments.push(Segment { entry, start, duration: d });
            start += d;
            seq += 1;
        }
    }
    Playlist { segments, ended }
}

/// Plays the VOD from the target, one segment after the other, at most
/// `AHEAD` seconds ahead of the picture.
fn run(av: &Av, context: &Events, generation: u64) -> Result<(), twitch::Error> {
    let current = || av.alive.load(Ordering::SeqCst) && av.generation.load(Ordering::SeqCst) == generation;
    let (master, target, cached) = {
        let s = av.vod.lock();
        (s.url.clone(), s.target, s.variants.clone())
    };
    let variants = if cached.is_empty() {
        let v = twitch::parse_master(&String::from_utf8_lossy(&get(&master)?.0));
        // Its feed can have been replaced meanwhile: the list is the new one's.
        if !current() {
            return Ok(());
        }
        av.vod.lock().variants.clone_from(&v);
        // No live gave its renditions: these are the ones to pick from.
        if av.recorded.load(Ordering::SeqCst) {
            let picked = super::pick(&v, &av.want.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
            av.pinned.store(picked.is_some(), Ordering::SeqCst);
            av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone_from(&v);
            av.level.store(picked.unwrap_or(0), Ordering::SeqCst);
            super::tell_levels(context, &v);
        }
        v
    } else {
        cached
    };
    // The rendition live was playing, else the quality picked, else the best.
    let playing = av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(av.level.load(Ordering::SeqCst)).map(|v| v.name.clone());
    let picked = || super::pick(&variants, &av.want.lock().unwrap_or_else(std::sync::PoisonError::into_inner)).and_then(|i| variants.get(i));
    let Some(variant) = playing.and_then(|n| variants.iter().find(|v| v.name == n)).or_else(picked).or(variants.first()) else {
        return Err("the VOD has no video rendition".into());
    };
    let media = variant.url.clone();
    log::info!("rewind: {} from {target:.1} s", variant.name);
    let mut placer = Placer::new();
    let mut init: Option<(String, Vec<u8>)> = None;
    let mut next: Option<usize> = None;
    while current() {
        let playlist = parse(&String::from_utf8_lossy(&get(&media)?.0), &media);
        let read_at = now_ms();
        {
            let mut s = av.vod.lock();
            s.edge = playlist.length();
            s.ended = playlist.ended;
        }
        let mut i = if let Some(i) = next {
            i
        } else {
            let Some(i) = playlist.start_at(target) else {
                sleep_while(&current, 2.0);
                continue;
            };
            let (start, duration) = playlist.segments.get(i).map_or((0.0, 0.0), |s| (s.start, s.duration));
            av.vod.lock().base = Some(start);
            // Play from the target, not from its segment's first frame:
            // the frames before it are decoded but not shown.
            let skip = (target - start).clamp(0.0, (duration - START_CUSHION - 0.5).max(0.0));
            av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner).begin = Some(skip);
            log::info!("rewind: segment {i} ({start:.0} s) of {}, starting {skip:.1} s into it", playlist.segments.len());
            i
        };
        while let Some(seg) = playlist.segments.get(i) {
            // Once ended, it changes no more.
            if !playlist.ended && now_ms() - read_at > REFRESH * 1000.0 {
                break;
            }
            loop {
                if !current() {
                    return Ok(());
                }
                let ahead = {
                    let tl = av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    tl.started.then(|| tl.end - av.clock())
                };
                if ahead.is_none_or(|a| a < AHEAD) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            if let Some(map) = &seg.entry.map
                && init.as_ref().is_none_or(|(u, _)| u != map)
            {
                init = Some((map.clone(), get(map)?.0));
            }
            play(av, &mut placer, &seg.entry, init.as_ref().map(|(_, b)| b.as_slice()), &current)?;
            i += 1;
            next = Some(i);
        }
        if playlist.segments.get(i).is_none() {
            if playlist.ended {
                log::info!("rewind: reached the end of the VOD");
                {
                    // Under the lock `start` takes after it ends this feed: a
                    // seek during the last download must not find it done.
                    let mut s = av.vod.lock();
                    if !current() {
                        return Ok(());
                    }
                    s.done = true;
                }
                while current() {
                    std::thread::sleep(Duration::from_millis(500));
                }
                return Ok(());
            }
            // Caught up with what Twitch has recorded so far.
            sleep_while(&current, 5.0);
        }
    }
    Ok(())
}

fn sleep_while(current: &dyn Fn() -> bool, secs: f64) {
    let until = now_ms() + secs * 1000.0;
    while current() && now_ms() < until {
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Downloads one segment and hands its frames over as they are demuxed.
fn play(av: &Av, placer: &mut Placer, entry: &Entry, init: Option<&[u8]>, current: &dyn Fn() -> bool) -> Result<(), twitch::Error> {
    use std::io::Read;
    let (mut reader, first_byte) = open(&entry.url)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut head = Vec::new();
    let mut ts: Option<demux::TsStream> = None;
    let mut fmp4 = init.filter(|_| entry.map.is_some()).map(demux::Fmp4Stream::new);
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                log::warn!("rewind: segment {} cut off ({e})", entry.seq);
                break;
            }
        };
        // A seek replaced this feed: not one more frame from it.
        if !current() {
            return Ok(());
        }
        let chunk = buf.get(..n).unwrap_or_default();
        if ts.is_none() && fmp4.is_none() && head.is_empty() && chunk.first() == Some(&0x47) {
            ts = Some(demux::TsStream::default());
        }
        if let Some(stream) = ts.as_mut() {
            stream.push(chunk);
            let frames = stream.take();
            placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
            if !frames.is_empty() {
                placer.place(av, current, entry, first_byte, frames);
            }
        } else if let Some(stream) = fmp4.as_mut() {
            stream.push(chunk);
            let frames = stream.take();
            placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
            if !frames.is_empty() {
                placer.place(av, current, entry, first_byte, frames);
            }
        } else {
            head.extend_from_slice(chunk);
        }
    }
    if let Some(stream) = ts.as_mut() {
        stream.finish();
        let frames = stream.take();
        placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
        placer.place(av, current, entry, first_byte, frames);
    } else if fmp4.is_none() && !head.is_empty() {
        let seg = demux::demux(&head, init);
        placer.update_formats(seg.video.as_ref(), seg.audio.as_ref());
        placer.place(av, current, entry, first_byte, seg.frames);
    }
    placer.end_segment();
    Ok(())
}

/// The control loop's work while rewound: stalls, decoder loss, and the
/// position for the timeline.
#[derive(Default)]
pub(super) struct Tick {
    n: u32,
    stalled: bool,
    stalls: u32,
    last_restart: u32,
    /// The tick of the last stall.
    last_stall: Option<u32>,
}

/// Two stalls this close (in ticks, 30 s) and the rendition does not fit the link.
const STALLS_APART: u32 = 120;

pub(super) fn tick(av: &Arc<Av>, context: &Events, t: &mut Tick) {
    t.n += 1;
    let (end, started) = {
        let tl = av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        (tl.end, tl.started)
    };
    let clock = av.clock();
    let ahead = end - clock;
    let (base, target, seq, edge, ended, done, url) = {
        let s = av.vod.lock();
        (s.base, s.target, s.seq, s.edge, s.ended, s.done, s.url.clone())
    };
    let position = match base {
        Some(b) if started => b + clock,
        _ => target,
    };
    // The last frames are on screen. Not as close as a stall: a player can
    // hold its clock at the start of the very last one.
    let finished = done && started && ahead < 0.25;
    // Paused, the feed is stopped: no stall to handle, no seek to restart.
    if started && !av.paused.load(Ordering::SeqCst) {
        if finished {
            // The clock would run on past the end.
            if av.rate() != 0.0 {
                av.set_rate(0.0, None);
            }
        } else if !t.stalled && ahead < 0.05 {
            t.stalled = true;
            t.stalls += 1;
            log::info!("rewind: stall at {position:.1} s");
            av.set_rate(0.0, None);
            let again = t.last_stall.replace(t.n).is_some_and(|n| t.n - n < STALLS_APART);
            if again && av.recorded.load(Ordering::SeqCst) && !av.pinned.load(Ordering::SeqCst) {
                let count = av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len();
                let level = av.level.load(Ordering::SeqCst);
                if level + 1 < count {
                    log::info!("rewind: second stall within 30 s: one quality down");
                    av.level.store(level + 1, Ordering::SeqCst);
                    t.stalled = false;
                    t.last_stall = None;
                    start(av, context, Request { url, at: position, seq });
                    return;
                }
            }
        } else if t.stalled && (done || ahead > START_CUSHION + 1.0) {
            t.stalled = false;
            av.set_rate(1.0, None);
        }
        let (failed, needs_flush) = (av.out.failed(), av.out.needs_flush());
        if (failed || needs_flush) && t.n - t.last_restart > 8 {
            log::warn!("rewind: decoder lost, seeking again to {position:.1} s");
            t.last_restart = t.n;
            t.stalled = false;
            start(av, context, Request { url, at: position, seq });
            return;
        }
    }
    if t.n.is_multiple_of(2) {
        let event = json!({
            "position": position,
            "seq": seq,
            "edge": edge,
            "started": started,
            "buffered": started.then_some(ahead),
            "rate": av.rate(),
            "stalls": t.stalls,
            "ended": ended,
            "finished": finished,
        });
        log::debug!("vod {event}");
        context.emit("vod", event);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::float_cmp)]

    use super::*;

    const FMP4: &str = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-TWITCH-ELAPSED-SECS:0.000\n#EXT-X-MAP:URI=\"init-0.mp4\"\n#EXT-X-PROGRAM-DATE-TIME:2026-12-21T08:22:15.276Z\n#EXTINF:10.000,\n0.mp4\n#EXTINF:10.000,\n1-muted.mp4\n#EXTINF:4.500,\n2.mp4\n";
    const BASE: &str = "https://cdn.example/abc_ramzes/720p60/index-dvr.m3u8";

    #[test]
    fn reads_an_event_playlist_with_relative_urls() {
        let p = parse(FMP4, BASE);
        assert_eq!(p.segments.len(), 3);
        assert!(!p.ended);
        assert_eq!(p.segments[1].entry.url, "https://cdn.example/abc_ramzes/720p60/1-muted.mp4");
        assert_eq!(p.segments[0].entry.map.as_deref(), Some("https://cdn.example/abc_ramzes/720p60/init-0.mp4"));
        assert_eq!(p.segments.iter().map(|s| s.start).collect::<Vec<_>>(), [0.0, 10.0, 20.0]);
        assert_eq!(p.length(), 24.5);
        // No program dates: they would feed the live latency stats.
        assert!(p.segments.iter().all(|s| s.entry.pdt.is_none()));
    }

    #[test]
    fn reads_mpeg_ts_and_the_end_of_a_finished_broadcast() {
        let text = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:10.000,\n0.ts\n#EXT-X-DISCONTINUITY\n#EXTINF:10.000,\nhttps://other/1.ts\n#EXT-X-ENDLIST\n";
        let p = parse(text, "https://cdn/x/chunked/index-dvr.m3u8?token=1");
        assert!(p.ended);
        assert_eq!(p.segments[0].entry.url, "https://cdn/x/chunked/0.ts");
        assert_eq!(p.segments[1].entry.url, "https://other/1.ts");
        assert!(p.segments[1].entry.discontinuity);
        assert!(p.segments[0].entry.map.is_none());
    }

    #[test]
    fn maps_an_offset_to_its_segment() {
        let p = parse(FMP4, BASE);
        assert_eq!(p.segment_at(0.0), Some(0));
        assert_eq!(p.segment_at(9.99), Some(0));
        assert_eq!(p.segment_at(10.0), Some(1));
        assert_eq!(p.segment_at(23.0), Some(2));
        // Past the end: the last segment; nothing in an empty playlist.
        assert_eq!(p.segment_at(500.0), Some(2));
        assert_eq!(parse("#EXTM3U\n", BASE).segment_at(5.0), None);
    }

    #[test]
    fn starts_early_enough_to_play_a_short_end() {
        let text = |end: &str| format!("#EXTM3U\n#EXTINF:10.000,\n0.ts\n#EXTINF:10.000,\n1.ts\n#EXTINF:0.700,\n2.ts\n{end}");
        let ended = parse(&text("#EXT-X-ENDLIST\n"), BASE);
        assert_eq!(ended.start_at(20.4), Some(1));
        assert_eq!(ended.start_at(5.0), Some(0));
        // More is on its way.
        assert_eq!(parse(&text(""), BASE).start_at(20.4), Some(2));
        assert_eq!(parse("#EXTM3U\n#EXT-X-ENDLIST\n", BASE).start_at(5.0), None);
    }

    #[test]
    fn resolves_root_relative_urls() {
        assert_eq!(resolve("https://h.example/a/b.m3u8", "/c/d.ts"), "https://h.example/c/d.ts");
    }

    #[test]
    fn reads_the_rewind_prop() {
        let r = Request::parse(Some(&json!({ "url": "https://u", "at": 120.5, "seq": 3 }))).unwrap();
        assert_eq!((r.url.as_str(), r.at, r.seq), ("https://u", 120.5, 3));
        assert!(Request::parse(Some(&JsonValue::Null)).is_none());
        assert!(Request::parse(None).is_none());
    }
}
