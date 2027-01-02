//! `secousse.player`: our Rust code fetches and demuxes Twitch's segments, and
//! the system decodes and shows them with the sound on one clock (`av.rs` on
//! macOS, `wmf.rs` on Windows, `gst.rs` on Linux, `android.rs`). We own the buffer, so the catch-up is ours.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nsh_core::JsonValue;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(windows)]
use nsh_platform_windows as platform;
#[cfg(target_os = "android")]
use nsh as platform;
use platform::{ComponentContext, Components, NativeComponent};
use serde_json::json;

use crate::demux::{self, AudioFormat, Frame, VideoFormat};
use crate::time::now_ms;
use crate::twitch;

#[cfg(target_os = "macos")]
#[path = "player/av.rs"]
mod out;
#[cfg(windows)]
#[path = "player/wmf.rs"]
mod out;
#[cfg(target_os = "linux")]
#[path = "player/gst.rs"]
mod out;
#[cfg(target_os = "android")]
#[path = "player/android.rs"]
mod out;
#[cfg(not(target_os = "macos"))]
mod es;
#[cfg(any(target_os = "macos", windows))]
pub mod moving;
mod vod;

/// Where each segment starts on our clock, for the latency.
#[derive(Default)]
struct Timeline {
    /// (our time, wall-clock ms) at the start of each enqueued segment.
    starts: VecDeque<(f64, f64)>,
    /// Our time at the end of what is enqueued.
    end: f64,
    started: bool,
    /// Recent (first byte − PROGRAM-DATE-TIME) gaps, seconds: the streamer's
    /// clock offset plus Twitch's ingest delay. The smallest is the live edge.
    edge_gaps: VecDeque<f64>,
    /// Length of the last segment, seconds (2 s on most channels, 5 s on some).
    segment: f64,
    /// Where playback will start, until it has.
    begin: Option<f64>,
}

/// Seconds buffered before playback starts or resumes.
const START_CUSHION: f64 = 1.0;

/// A player's state, shared by its threads.
struct Av {
    out: out::Output,
    timeline: Mutex<Timeline>,
    alive: AtomicBool,
    generation: AtomicU64,
    /// Set by the control thread: 1 = flush and resume at the next segment
    /// (decoder lost), 2 = flush and jump to the live edge (far behind).
    restart: std::sync::atomic::AtomicU8,
    /// Extra buffer earned by stalls (seconds, as f64 bits): bursty channels
    /// (IRL, weak uplinks) need more than the base cushion.
    extra: AtomicU64,
    /// Adaptive bitrate: the renditions (best first), the one playing, and
    /// a switch the control thread asks for (+1 lower, -1 higher).
    levels: Mutex<Vec<twitch::Variant>>,
    level: std::sync::atomic::AtomicUsize,
    abr_request: std::sync::atomic::AtomicI8,
    /// When the level last changed, Unix ms.
    switched_at: AtomicU64,
    /// Rewind (VOD) mode: see `vod.rs`.
    vod: vod::State,
    /// Paused by the user: the feed is stopped and the control thread
    /// leaves the rate at 0.
    paused: AtomicBool,
    /// The newest piece fetched is an ad's: running dry is no network trouble.
    in_ad: AtomicBool,
    /// A quality the user picked: adaptive bitrate leaves it alone.
    pinned: AtomicBool,
    /// The `recorded` prop: a past broadcast plays, and the channel's live never does.
    recorded: AtomicBool,
    /// The `quality` prop: null for auto, a height, or a rendition's name.
    want: Mutex<JsonValue>,
    /// The player that shows it: another one can take it over.
    #[cfg(any(target_os = "macos", windows))]
    owner: AtomicU64,
}

impl Av {
    fn extra(&self) -> f64 {
        f64::from_bits(self.extra.load(Ordering::Relaxed))
    }
    fn set_extra(&self, v: f64) {
        self.extra.store(v.to_bits(), Ordering::Relaxed);
    }
}

impl Av {
    fn clock(&self) -> f64 {
        self.out.clock()
    }

    fn rate(&self) -> f32 {
        self.out.rate()
    }

    fn set_rate(&self, rate: f32, at: Option<f64>) {
        self.out.set_rate(rate, at);
    }

    fn flush(&self) {
        // Held throughout: `Placer::place` enqueues under this lock, so a
        // replaced feed cannot slip a frame in after the flush.
        let mut tl = self.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.out.flush();
        self.set_rate(0.0, Some(0.0));
        *tl = Timeline::default();
    }
}

/// What a player tells the interface. Its threads keep it, and it follows the
/// stream to another window.
#[derive(Clone)]
struct Events(Arc<Mutex<ComponentContext>>);

impl Events {
    fn emit(&self, name: &str, data: JsonValue) {
        let to = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        to.emit(name, data);
    }
}

struct SbufPlayer {
    host: out::Host,
    av: Arc<Av>,
    context: Events,
    channel: Option<String>,
    #[cfg(any(target_os = "macos", windows))]
    id: u64,
    /// Its stream came from another window: what it is given first is what it plays.
    #[cfg(any(target_os = "macos", windows))]
    moved: bool,
}

pub const NAME: &str = "secousse.player";

pub fn register(components: &Components) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(out::warm_up);
    components.register(
        NAME,
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> { Box::new(SbufPlayer::new(context)) }),
    );
}

impl SbufPlayer {
    fn new(context: ComponentContext) -> Self {
        #[cfg(any(target_os = "macos", windows))]
        let id = {
            static IDS: AtomicU64 = AtomicU64::new(1);
            IDS.fetch_add(1, Ordering::Relaxed)
        };
        #[cfg(not(target_os = "android"))]
        let (out, host) = out::Output::new();
        #[cfg(target_os = "android")]
        let (out, host) = out::Output::new(&context);
        let av = Arc::new(Av {
            out,
            timeline: Mutex::default(),
            alive: AtomicBool::new(true),
            generation: AtomicU64::new(0),
            restart: std::sync::atomic::AtomicU8::new(0),
            extra: AtomicU64::new(0f64.to_bits()),
            levels: Mutex::new(Vec::new()),
            level: std::sync::atomic::AtomicUsize::new(0),
            abr_request: std::sync::atomic::AtomicI8::new(0),
            switched_at: AtomicU64::new(0),
            vod: vod::State::default(),
            paused: AtomicBool::new(false),
            in_ad: AtomicBool::new(false),
            pinned: AtomicBool::new(false),
            recorded: AtomicBool::new(false),
            want: Mutex::new(JsonValue::Null),
            #[cfg(any(target_os = "macos", windows))]
            owner: AtomicU64::new(id),
        });
        let context = Events(Arc::new(Mutex::new(context)));
        start_control(av.clone(), context.clone());
        Self {
            host,
            av,
            context,
            channel: None,
            #[cfg(any(target_os = "macos", windows))]
            id,
            #[cfg(any(target_os = "macos", windows))]
            moved: false,
        }
    }

    /// Pausing stops the feed and keeps the last frame. Playing again starts
    /// at the live edge, as the Tauri app's `startLoad(-1)` does; a rewind
    /// goes on from the paused frame.
    fn set_paused(&self, on: bool) {
        if self.av.paused.swap(on, Ordering::SeqCst) == on {
            return;
        }
        if on {
            self.av.generation.fetch_add(1, Ordering::SeqCst);
            self.av.set_rate(0.0, None);
            return;
        }
        let started = self.av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner).started;
        match self.av.vod.resume(self.av.clock(), started) {
            Some(request) => vod::start(&self.av, &self.context, request),
            None => self.load(),
        }
    }

    /// Pins a rendition, or gives the choice back to adaptive bitrate. The
    /// live feed takes the new level at its next playlist: no reload. A VOD's
    /// has half a minute in hand: it starts again from the picture on screen.
    fn set_quality(&self, want: JsonValue) {
        let found = pick(&self.av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner), &want);
        *self.av.want.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = want;
        let was_pinned = self.av.pinned.swap(found.is_some(), Ordering::SeqCst);
        // Nothing raises the quality of a past broadcast later: auto is the best one.
        let best = (was_pinned && self.av.recorded.load(Ordering::SeqCst)).then_some(0);
        if let Some(i) = found.or(best)
            && self.av.level.swap(i, Ordering::SeqCst) != i
        {
            self.av.abr_request.store(0, Ordering::SeqCst);
            self.av.switched_at.store(now_ms() as u64, Ordering::SeqCst);
            let started = self.av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner).started;
            // Paused, it plays again with the new one.
            if !self.av.paused.load(Ordering::SeqCst)
                && let Some(request) = self.av.vod.resume(self.av.clock(), started)
            {
                vod::start(&self.av, &self.context, request);
            }
        }
    }

    fn load(&self) {
        self.av.vod.leave();
        if self.av.recorded.load(Ordering::SeqCst) {
            // It failed: what is buffered must not be heard under the message.
            self.av.generation.fetch_add(1, Ordering::SeqCst);
            self.av.flush();
            return;
        }
        let Some(channel) = self.channel.clone().filter(|c| !c.is_empty()) else { return };
        let quality = std::env::var("SECOUSSE_QUALITY").ok();
        let av = self.av.clone();
        let context = self.context.clone();
        let generation = av.generation.fetch_add(1, Ordering::SeqCst) + 1;
        av.flush();
        // A new channel starts again from its best rendition.
        av.level.store(0, Ordering::SeqCst);
        av.abr_request.store(0, Ordering::SeqCst);
        av.switched_at.store(now_ms() as u64, Ordering::SeqCst);
        context.emit("status", json!({ "text": format!("Loading {channel}…") }));
        std::thread::spawn(move || {
            let current = || av.alive.load(Ordering::SeqCst) && av.generation.load(Ordering::SeqCst) == generation;
            // A playlist URL expires and a stream can drop: get a new token and go on.
            let mut wait = Duration::from_secs(2);
            while current() {
                let (variants, start) = match twitch::variants(&channel) {
                    Ok(v) => {
                        let pinned = pick(&v, &av.want.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
                        av.pinned.store(pinned.is_some(), Ordering::SeqCst);
                        let start = pinned.or_else(|| quality.as_ref().and_then(|q| v.iter().position(|x| &x.name == q))).unwrap_or(0);
                        (v, start)
                    }
                    Err(e) => {
                        log::info!("{channel}: {e}");
                        context.emit("status", json!({ "text": format!("{channel}: offline, retrying") }));
                        std::thread::sleep(wait);
                        wait = (wait * 2).min(Duration::from_secs(30));
                        continue;
                    }
                };
                wait = Duration::from_secs(2);
                let name = variants.get(start).map_or("", |v| &v.name);
                context.emit("status", json!({ "text": format!("{channel} · auto ({name})") }));
                tell_levels(&context, &variants);
                *av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = variants;
                if av.pinned.load(Ordering::SeqCst) || av.level.load(Ordering::SeqCst) == 0 || !current() {
                    av.level.store(start, Ordering::SeqCst);
                }
                // A parser bug must not end playback for good: a panic in the
                // feed is logged, and the channel reconnects.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| feed(&av, generation)));
                let failure = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(e.to_string()),
                    Err(panic) => Some(format!(
                        "panic: {}",
                        panic.downcast_ref::<String>().map_or_else(|| panic.downcast_ref::<&str>().map_or("?", |s| s), String::as_str)
                    )),
                };
                if let Some(e) = failure {
                    log::warn!("feed {channel}: {e}; reconnecting");
                    context.emit("status", json!({ "text": format!("{channel}: reconnecting") }));
                    av.flush();
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    }
}

/// The rendition `want` names: the first of a height, or a name. None: auto.
fn tell_levels(context: &Events, variants: &[twitch::Variant]) {
    let list: Vec<JsonValue> = variants.iter().map(|v| json!({ "name": v.name, "height": v.height })).collect();
    context.emit("levels", json!({ "levels": list }));
}

fn pick(levels: &[twitch::Variant], want: &JsonValue) -> Option<usize> {
    if let Some(h) = want.as_u64() {
        return levels.iter().position(|v| u64::from(v.height) == h);
    }
    let name = want.as_str()?;
    levels.iter().position(|v| v.name == name)
}

/// One playlist entry: its media sequence, URL, wall-clock start, init segment.
struct Entry {
    seq: u64,
    url: String,
    pdt: Option<f64>,
    map: Option<String>,
    /// `#EXT-X-DISCONTINUITY` before it: a new timeline (ad ↔ live).
    discontinuity: bool,
    /// A piece of an ad, which Twitch titles "Amazon".
    ad: bool,
}

fn parse_playlist(text: &str) -> Vec<Entry> {
    let mut seq = 0u64;
    let mut out = Vec::new();
    let (mut pdt, mut map, mut duration) = (None, None, 2.0_f64);
    let (mut discontinuity, mut ad) = (false, false);
    for line in text.lines() {
        if line.starts_with("#EXT-X-DISCONTINUITY") && !line.starts_with("#EXT-X-DISCONTINUITY-SEQUENCE") {
            discontinuity = true;
        } else if let Some(s) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = s.trim().parse().unwrap_or(0);
        } else if let Some(d) = line.strip_prefix("#EXT-X-PROGRAM-DATE-TIME:") {
            pdt = crate::time::parse_iso_ms(d);
        } else if let Some(m) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            map = m.split('"').next().map(str::to_owned);
        } else if let Some(d) = line.strip_prefix("#EXTINF:") {
            duration = d.split(',').next().and_then(|d| d.parse().ok()).unwrap_or(duration);
            ad = d.split_once(',').is_some_and(|(_, title)| title.starts_with("Amazon"));
        } else if let Some(url) = line.strip_prefix("#EXT-X-TWITCH-PREFETCH:") {
            // Being encoded now: it starts where the last one ended. An ad has none.
            ad = false;
            out.push(Entry { seq, url: url.to_owned(), pdt, map: map.clone(), discontinuity: std::mem::take(&mut discontinuity), ad });
            seq += 1;
            pdt = pdt.map(|p| p + duration * 1000.0);
        } else if !line.starts_with('#') && !line.is_empty() {
            out.push(Entry { seq, url: line.to_owned(), pdt, map: map.clone(), discontinuity: std::mem::take(&mut discontinuity), ad });
            seq += 1;
            pdt = pdt.map(|p| p + duration * 1000.0);
        }
    }
    out
}

static REQUESTS: AtomicU64 = AtomicU64::new(0);

/// `SECOUSSE_THROTTLE`=<Mbit/s>:<ms added per request>:<mean seconds between
/// 1-3 s pauses, 0 for none>: a bad connection, for this app only.
#[derive(Clone, Copy)]
struct Throttle {
    bytes_per_sec: f64,
    delay_ms: u64,
    pause_every: f64,
}

fn throttle() -> Option<Throttle> {
    let v = std::env::var("SECOUSSE_THROTTLE").ok()?;
    let mut it = v.split(':').map(|x| x.parse::<f64>().ok());
    Some(Throttle {
        bytes_per_sec: it.next()??.max(0.1) * 1_000_000.0 / 8.0,
        delay_ms: it.next().flatten().unwrap_or(0.0) as u64,
        pause_every: it.next().flatten().unwrap_or(0.0),
    })
}

/// A cheap random number in 0..1 (xorshift), enough for test pauses.
fn random() -> f64 {
    static STATE: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let mut x = STATE.load(Ordering::Relaxed) ^ (now_ms() as u64);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    STATE.store(x, Ordering::Relaxed);
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// Shared by every request of the app: one link, one bandwidth.
static LINK_FREE_AT: Mutex<f64> = Mutex::new(0.0);

/// Reads at the throttle's bandwidth (shared by all requests), with random pauses.
struct Throttled<R> {
    inner: R,
    t: Throttle,
}

impl<R: std::io::Read> std::io::Read for Throttled<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let want = buf.len().min(16 * 1024);
        let n = self.inner.read(buf.get_mut(..want).unwrap_or_default())?;
        if self.t.pause_every > 0.0 && random() < (want as f64 / self.t.bytes_per_sec) / self.t.pause_every {
            let pause = 1.0 + 2.0 * random();
            log::info!("test: connection pause {pause:.1} s");
            std::thread::sleep(Duration::from_secs_f64(pause));
        }
        let wait = {
            let mut free = LINK_FREE_AT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = now_ms();
            *free = free.max(now) + n as f64 / self.t.bytes_per_sec * 1000.0;
            *free - now
        };
        if wait > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(wait / 1000.0));
        }
        Ok(n)
    }
}
static FROZE: AtomicBool = AtomicBool::new(false);

fn get_once(url: &str) -> Result<(Vec<u8>, f64), twitch::Error> {
    // SECOUSSE_FAIL_EVERY=N: every Nth request fails, to test recovery.
    let n = REQUESTS.fetch_add(1, Ordering::Relaxed) + 1;
    if let Some(every) = std::env::var("SECOUSSE_FAIL_EVERY").ok().and_then(|e| e.parse::<u64>().ok())
        && every > 0
        && n.is_multiple_of(every)
    {
        return Err("injected failure".into());
    }
    let t = throttle();
    if let Some(t) = t {
        std::thread::sleep(Duration::from_millis(t.delay_ms));
    }
    let res = twitch::bounded(ureq::get(url)).header("User-Agent", twitch::CHROME_UA).call()?;
    // Headers in: for a segment still being encoded, about when its first byte left Twitch.
    let first_byte = now_ms();
    let mut body = Vec::new();
    match t {
        Some(t) => std::io::Read::read_to_end(&mut Throttled { inner: res.into_body().into_reader(), t }, &mut body)?,
        None => std::io::Read::read_to_end(&mut res.into_body().into_reader(), &mut body)?,
    };
    Ok((body, first_byte))
}

/// Up to 3 tries, 0.3 s then 0.9 s apart. A 4xx is final at once.
fn get(url: &str) -> Result<(Vec<u8>, f64), twitch::Error> {
    let mut last = None;
    for pause in [0u64, 300, 900] {
        std::thread::sleep(Duration::from_millis(pause));
        match get_once(url) {
            Ok(b) => return Ok(b),
            Err(e) => {
                let client_error = e.downcast_ref::<ureq::Error>().is_some_and(|e| matches!(e, ureq::Error::StatusCode(400..=499)));
                log::debug!("GET failed ({e}){}", if client_error { ", not retried" } else { "" });
                if client_error {
                    return Err(e);
                }
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| "request failed".into()))
}

/// The system's player opens at once. `SECOUSSE_SLOW_OPEN=<ms>`: not before
/// that long after the first live, as on a PC that has played nothing yet.
fn ready() -> bool {
    static SLOW: std::sync::LazyLock<Option<(std::time::Instant, Duration)>> = std::sync::LazyLock::new(|| {
        let ms = std::env::var("SECOUSSE_SLOW_OPEN").ok()?.parse().ok()?;
        Some((std::time::Instant::now(), Duration::from_millis(ms)))
    });
    out::ready() && SLOW.is_none_or(|(since, wait)| since.elapsed() >= wait)
}

/// Puts frames on our clock and hands them to the renderers. Our clock keeps
/// Twitch's own timeline, offset once, so audio and video stay seamless
/// across segments; a discontinuity or a jump re-anchors it.
struct Placer {
    ours: f64,
    offset: Option<f64>,
    formats: (Option<(VideoFormat, out::Format)>, Option<(AudioFormat, out::Format)>),
    /// This segment's shift, once its first video frame is known.
    shift: Option<f64>,
    /// Audio that arrived before this segment's first video frame.
    held_audio: Vec<Frame>,
    /// Length of the previous segment, for the backlog check.
    last_segment: f64,
    segment_first: f64,
}

impl Placer {
    fn new() -> Self {
        Self { ours: 0.0, offset: None, formats: (None, None), shift: None, held_audio: Vec::new(), last_segment: 2.0, segment_first: 0.0 }
    }

    fn reset(&mut self) {
        self.ours = 0.0;
        self.offset = None;
        self.shift = None;
        self.held_audio.clear();
    }

    fn update_formats(&mut self, video: Option<&VideoFormat>, audio: Option<&AudioFormat>) {
        if let Some(v) = video
            && self.formats.0.as_ref().is_none_or(|(old, _)| old != v)
        {
            self.formats.0 = out::Format::video(v).map(|f| (v.clone(), f));
        }
        if let Some(a) = audio
            && self.formats.1.as_ref().is_none_or(|(old, _)| old != a)
        {
            self.formats.1 = out::Format::audio(a).map(|f| (a.clone(), f));
        }
    }

    /// Frames of the current segment, in decode order, as they come.
    fn place(&mut self, av: &Av, current: &dyn Fn() -> bool, entry: &Entry, first_byte: f64, frames: Vec<Frame>) {
        // Checked under the lock `flush` holds: a load or a seek that bumped
        // the generation has flushed, or will flush after these frames.
        let mut tl = av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !current() {
            return;
        }
        let (video, audio): (Vec<Frame>, Vec<Frame>) = frames.into_iter().partition(|f| f.video);
        if self.shift.is_none() {
            let Some(first) = video.iter().map(|f| f.dts).reduce(f64::min) else {
                self.held_audio.extend(audio);
                return;
            };
            let shift = match self.offset {
                Some(o) if !entry.discontinuity && (first + o - self.ours).abs() < 0.5 => o,
                _ => {
                    if self.offset.is_some() {
                        log::info!("timeline re-anchored at {:.3} (jump {:.3} s)", self.ours, first + self.offset.unwrap_or(0.0) - self.ours);
                    }
                    self.ours - first
                }
            };
            self.offset = Some(shift);
            self.shift = Some(shift);
            self.segment_first = first;
            // The live moves on while the system's player loads: only the
            // newest segment is worth keeping for the start.
            if !tl.started && !av.vod.active() && !ready() && tl.begin.take().is_some() {
                av.out.flush();
            }
            // An ad's dates are not the live's.
            if entry.discontinuity {
                tl.edge_gaps.clear();
            }
            if let Some(pdt) = entry.pdt {
                tl.edge_gaps.push_back((first_byte - pdt) / 1000.0);
                if tl.edge_gaps.len() > 15 {
                    tl.edge_gaps.pop_front();
                }
                tl.starts.push_back((first + shift, pdt));
                if tl.starts.len() > 64 {
                    tl.starts.pop_front();
                }
            }
        }
        let shift = self.shift.unwrap_or(0.0);
        if let Some((_, fmt)) = &self.formats.0 {
            for f in &video {
                av.out.show(f, fmt, shift);
            }
        }
        let mut audio_now = std::mem::take(&mut self.held_audio);
        audio_now.extend(audio);
        if let Some((_, fmt)) = &self.formats.1
            && !audio_now.is_empty()
        {
            let refs: Vec<&Frame> = audio_now.iter().collect();
            av.out.play(&refs, fmt, shift);
        }
        if let Some(end) = video.iter().map(|f| f.dts + f.duration).reduce(f64::max) {
            self.ours = self.ours.max(end + shift);
            tl.end = self.ours;
            tl.segment = self.last_segment;
            // Start once a cushion is buffered: frames now arrive as they are
            // encoded, so starting on the first one leaves nothing for jitter.
            let begin = *tl.begin.get_or_insert(self.segment_first + shift);
            let ready = tl.started || av.vod.active() || ready();
            if !tl.started && ready {
                av.out.prepare(begin);
            }
            if !tl.started && ready && self.ours - begin >= START_CUSHION + av.extra() {
                tl.started = true;
                av.set_rate(1.0, Some(begin));
            }
        }
    }

    fn end_segment(&mut self) {
        if let Some(shift) = self.shift.take() {
            self.last_segment = (self.ours - (self.segment_first + shift)).max(0.5);
        }
        self.held_audio.clear();
    }
}

/// Opens a GET, retried like `get`: the body reader and when headers came.
fn open(url: &str) -> Result<(Box<dyn std::io::Read + Send>, f64), twitch::Error> {
    let mut last = None;
    for pause in [0u64, 300, 900] {
        std::thread::sleep(Duration::from_millis(pause));
        let n = REQUESTS.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(every) = std::env::var("SECOUSSE_FAIL_EVERY").ok().and_then(|e| e.parse::<u64>().ok())
            && every > 0
            && n.is_multiple_of(every)
        {
            last = Some("injected failure".into());
            log::debug!("GET failed (injected failure)");
            continue;
        }
        let t = throttle();
        if let Some(t) = t {
            std::thread::sleep(Duration::from_millis(t.delay_ms));
        }
        match twitch::bounded(ureq::get(url)).header("User-Agent", twitch::CHROME_UA).call() {
            Ok(res) => {
                let first_byte = now_ms();
                let reader = res.into_body().into_reader();
                return Ok(match t {
                    Some(t) => (Box::new(Throttled { inner: reader, t }), first_byte),
                    None => (Box::new(reader), first_byte),
                });
            }
            Err(e) => {
                let client_error = matches!(e, ureq::Error::StatusCode(400..=499));
                log::debug!("GET failed ({e})");
                if client_error {
                    return Err(e.into());
                }
                last = Some(e.into());
            }
        }
    }
    Err(last.unwrap_or_else(|| "request failed".into()))
}

/// The link's capacity in bits per second, from the first 768 KB of a
/// complete segment (not one still being encoded, whose pace is the encoder's).
fn probe(url: &str) -> Option<f64> {
    let text = String::from_utf8_lossy(&get(url).ok()?.0).into_owned();
    let complete = text.lines().rfind(|l| !l.starts_with('#') && !l.is_empty())?.to_owned();
    let t = throttle();
    if let Some(t) = t {
        std::thread::sleep(Duration::from_millis(t.delay_ms));
    }
    let started = std::time::Instant::now();
    let res = twitch::bounded(ureq::get(&complete))
        .header("User-Agent", twitch::CHROME_UA)
        .header("Range", "bytes=0-786431")
        .call()
        .ok()?;
    let mut reader: Box<dyn std::io::Read> = match t {
        Some(t) => Box::new(Throttled { inner: res.into_body().into_reader(), t }),
        None => Box::new(res.into_body().into_reader()),
    };
    let mut bytes = 0usize;
    let mut buf = vec![0u8; 64 * 1024];
    while let Ok(n) = reader.read(&mut buf) {
        if n == 0 || bytes >= 786_432 {
            break;
        }
        bytes += n;
    }
    let secs = started.elapsed().as_secs_f64().max(0.001);
    (bytes > 100_000).then(|| bytes as f64 * 8.0 / secs)
}

/// Follows the media playlist and plays every new segment, in order. MPEG-TS
/// is demuxed as it downloads, so each frame reaches the decoder as soon as
/// its bytes arrive; fMP4 is handled whole.
fn feed(av: &Av, generation: u64) -> Result<(), twitch::Error> {
    use std::io::Read;
    let current = || av.alive.load(Ordering::SeqCst) && av.generation.load(Ordering::SeqCst) == generation;
    let mut next: Option<u64> = None;
    let mut init: Option<(String, Vec<u8>)> = None;
    let mut placer = Placer::new();
    let mut processed = 0u64;
    while current() {
        // Adaptive bitrate: change rendition between segments. Twitch's
        // renditions share segment numbers and timestamps, so `next` holds.
        match av.abr_request.swap(0, Ordering::SeqCst) {
            0 => {}
            step => {
                let n = av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len();
                let from = av.level.load(Ordering::SeqCst);
                // `clamp` panics when min > max, as with no rendition loaded yet.
                let to = if step > 0 { (from + 1).min(n.saturating_sub(1)) } else { from.saturating_sub(1) };
                if n > 0 && to != from {
                    av.level.store(to, Ordering::SeqCst);
                    av.switched_at.store(now_ms() as u64, Ordering::SeqCst);
                    let names = av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    let name = |i: usize| names.get(i).map_or("?", |v| v.name.as_str());
                    log::info!("quality {} → {}", name(from), name(to));
                }
            }
        }
        let playlist = {
            let levels = av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(v) = levels.get(av.level.load(Ordering::SeqCst)).or(levels.first()) else { return Err("no rendition".into()) };
            v.url.clone()
        };
        let text = String::from_utf8_lossy(&get(&playlist)?.0).into_owned();
        let entries = parse_playlist(&text);
        // The first segment still being encoded (the first prefetch one),
        // else the newest: frames from it arrive as they are made.
        let live_edge = || {
            let prefetch = text.matches("#EXT-X-TWITCH-PREFETCH:").count() as u64;
            // An ad comes in whole pieces, and the live after it a piece late:
            // one more bridges that.
            let back = if entries.last().is_some_and(|e| e.ad) { 1 } else { prefetch.saturating_sub(1) };
            entries.last().map_or(0, |e| e.seq.saturating_sub(back))
        };
        // Fell out of the playlist's window (a long stall): back to live.
        if let (Some(n), Some(oldest)) = (next, entries.first().map(|e| e.seq))
            && n < oldest
        {
            log::info!("segment {n} left the playlist (oldest {oldest}): back to the live edge");
            next = None;
        }
        // Start at the newest complete segment, before the prefetch ones.
        let start = next.unwrap_or_else(live_edge);
        let pending: Vec<&Entry> = entries.iter().filter(|e| e.seq >= start).collect();
        if pending.is_empty() {
            // Nothing new yet: look again in about a quarter of a segment.
            std::thread::sleep(Duration::from_secs_f64((placer.last_segment / 4.0).clamp(0.25, 1.0)));
            continue;
        }
        let newest = pending.last().map_or(0, |e| e.seq);
        for entry in pending {
            if !current() {
                return Ok(());
            }
            // A mid-roll's first pieces come together: the last two are enough.
            if entry.ad && entry.seq + 1 < newest {
                next = Some(entry.seq + 1);
                continue;
            }
            // Far more buffered than a segment needs (after a freeze, an ad, a
            // stall): skip to the newest segment and restart on its keyframe.
            // Moving the clock instead freezes the picture until a keyframe.
            let buffered = {
                let tl = av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                tl.started.then(|| tl.end - av.clock())
            };
            // Not around an ad, whose last piece is short.
            if !entry.ad && !entry.discontinuity && buffered.is_some_and(|b| b > placer.last_segment + 2.5) {
                if entry.seq < newest {
                    log::debug!("segment {} skipped: {:.1} s buffered", entry.seq, buffered.unwrap_or(0.0));
                    next = Some(entry.seq + 1);
                    continue;
                }
                log::info!("{:.1} s buffered: dropping it, restarting at the newest segment", buffered.unwrap_or(0.0));
                av.flush();
                placer.reset();
            }
            if av.abr_request.load(Ordering::SeqCst) != 0 {
                break;
            }
            if av.restart.swap(0, Ordering::SeqCst) != 0 {
                log::info!("decoder lost: flushing, resuming at the next segment");
                av.flush();
                placer.reset();
            }
            // SECOUSSE_FREEZE_AFTER=n:secs: once, after n segments, stop fetching for secs.
            if let Some((n, secs)) = std::env::var("SECOUSSE_FREEZE_AFTER").ok().and_then(|v| {
                let (a, b) = v.split_once(':')?;
                Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?))
            }) && processed == n
                && !FROZE.swap(true, Ordering::SeqCst)
            {
                log::info!("test: freezing the feed for {secs} s");
                std::thread::sleep(Duration::from_secs(secs));
            }
            if let Some(map) = &entry.map
                && init.as_ref().is_none_or(|(u, _)| u != map)
            {
                init = Some((map.clone(), get(map)?.0));
            }
            next = Some(entry.seq + 1);
            av.in_ad.store(entry.ad, Ordering::SeqCst);
            processed += 1;
            let (mut reader, first_byte) = match open(&entry.url) {
                Ok(r) => r,
                Err(e) => {
                    // One lost segment: skip it, the timeline re-anchors on the next.
                    log::warn!("segment {} lost ({e}), skipped", entry.seq);
                    continue;
                }
            };
            let mut buf = vec![0u8; 64 * 1024];
            let mut head = Vec::new();
            let mut ts: Option<demux::TsStream> = None;
            let mut fmp4: Option<demux::Fmp4Stream> = init.as_ref().filter(|_| entry.map.is_some()).map(|(_, b)| demux::Fmp4Stream::new(b));
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) => {
                        log::warn!("segment {} cut off ({e})", entry.seq);
                        break;
                    }
                };
                // Replaced (a rewind, a channel switch): no frame after the flush.
                if !current() {
                    return Ok(());
                }
                let data = buf.get(..n).unwrap_or_default();
                if ts.is_none() && head.is_empty() && data.first() == Some(&0x47) && entry.map.is_none() {
                    ts = Some(demux::TsStream::default());
                }
                if let Some(stream) = ts.as_mut() {
                    stream.push(data);
                    let frames = stream.take();
                    placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
                    if !frames.is_empty() {
                        placer.place(av, &current, entry, first_byte, frames);
                    }
                } else if let Some(stream) = fmp4.as_mut() {
                    stream.push(data);
                    let frames = stream.take();
                    placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
                    if !frames.is_empty() {
                        placer.place(av, &current, entry, first_byte, frames);
                    }
                } else {
                    head.extend_from_slice(data);
                }
            }
            match ts.as_mut() {
                Some(stream) => {
                    stream.finish();
                    let frames = stream.take();
                    placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
                    placer.place(av, &current, entry, first_byte, frames);
                }
                None if fmp4.is_some() => {}
                None => {
                    let seg = demux::demux(&head, init.as_ref().map(|(_, b)| b.as_slice()));
                    placer.update_formats(seg.video.as_ref(), seg.audio.as_ref());
                    placer.place(av, &current, entry, first_byte, seg.frames);
                }
            }
            placer.end_segment();
        }
    }
    Ok(())
}

/// Every 250 ms: stall handling, catch-up and stats.
fn start_control(av: Arc<Av>, context: Events) {
    let margin: f64 = std::env::var("SECOUSSE_MARGIN").ok().and_then(|m| m.parse().ok()).unwrap_or(0.6);
    std::thread::spawn(move || {
        let mut recent: VecDeque<f64> = VecDeque::new();
        let mut stalls = 0u32;
        let mut stalled = false;
        let mut tick = 0u32;
        // (wall seconds, media seconds received): how fast the stream arrives.
        let mut arrivals: VecDeque<(f64, f64)> = VecDeque::new();
        let mut seen_level = usize::MAX;
        let mut last_end = 0.0f64;
        // When media last arrived, and the last time nothing arrived for over
        // a second (an outage, which no rendition would have survived).
        let mut last_growth_ms = now_ms();
        let mut outage_ms = 0.0f64;
        let mut last_stall_ms = 0.0f64;
        let mut last_probe_ms = 0.0f64;
        let mut was_started = false;
        let probing = Arc::new(AtomicBool::new(false));
        let mut vod_tick = vod::Tick::default();
        while av.alive.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(250));
            tick += 1;
            // Rewound: none of the live-edge work below applies.
            if av.vod.active() {
                vod::tick(&av, &context, &mut vod_tick);
                recent.clear();
                stalled = false;
                continue;
            }
            let (end, started, latency, behind, segment) = {
                let tl = av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let now = av.clock();
                let latency = tl
                    .starts
                    .iter()
                    .rev()
                    .find(|(t, _)| *t <= now)
                    .map(|(t, pdt)| now_ms() / 1000.0 - (pdt / 1000.0 + (now - t)));
                let edge = tl.edge_gaps.iter().copied().fold(f64::INFINITY, f64::min);
                let behind = latency.filter(|_| edge.is_finite()).map(|l| l - edge);
                (tl.end, tl.started, latency, behind, tl.segment)
            };
            // The first frame after a load, a flush or a reconnect ends the loading state.
            if started != was_started {
                was_started = started;
                context.emit("playing", json!({ "playing": started }));
            }
            if !started || av.paused.load(Ordering::SeqCst) {
                continue;
            }
            let ahead = end - av.clock();
            // A stall earns 0.5 s more buffer (up to 3 s more); each stall-free
            // minute gives 0.25 s back, toward the lowest latency.
            if tick.is_multiple_of(240) && !stalled && av.extra() > 0.0 {
                av.set_extra((av.extra() - 0.25).max(0.0));
            }
            // Adaptive bitrate. Down: the stream arrives slower than it plays.
            let now = now_ms();
            // A flush, a restart or a new rendition starts the measure afresh.
            let level_now = av.level.load(Ordering::SeqCst);
            if end < last_end - 0.5 || level_now != seen_level {
                arrivals.clear();
                seen_level = level_now;
            }
            if end > last_end + 1e-6 {
                last_growth_ms = now;
            } else if now - last_growth_ms > 1000.0 {
                outage_ms = now;
            }
            last_end = end;
            arrivals.push_back((now / 1000.0, end));
            while arrivals.front().is_some_and(|(t, _)| now / 1000.0 - t > 8.0) {
                arrivals.pop_front();
            }
            let since_switch = now - av.switched_at.load(Ordering::SeqCst) as f64;
            let arrival = match (arrivals.front(), arrivals.back()) {
                (Some((t0, e0)), Some((t1, e1))) if t1 - t0 > 7.5 => Some((e1 - e0) / (t1 - t0)),
                _ => None,
            };
            let (level, count) = (av.level.load(Ordering::SeqCst), av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len());
            // At the live edge a stream never arrives faster than 1×, and the
            // waits between segments pull the average below it: only a clear
            // shortfall with the buffer under target counts.
            if since_switch > 8000.0
                && now - outage_ms > 8000.0
                && !av.in_ad.load(Ordering::SeqCst)
                && arrival.is_some_and(|a| a < 0.8)
                && ahead < START_CUSHION + av.extra() + 0.5
                && level + 1 < count
                && !av.pinned.load(Ordering::SeqCst)
                && av.abr_request.load(Ordering::SeqCst) == 0
            {
                log::info!("stream arriving at {:.2}× real time: one quality down", arrival.unwrap_or(0.0));
                av.abr_request.store(1, Ordering::SeqCst);
                arrivals.clear();
            }
            // Up: every 20 s of healthy play, probe the next rendition's capacity.
            if level > 0
                && !av.pinned.load(Ordering::SeqCst)
                && since_switch > 20_000.0
                && now - last_stall_ms > 20_000.0
                && now - last_probe_ms > 20_000.0
                && arrival.is_some_and(|a| a > 0.97)
                && !probing.swap(true, Ordering::SeqCst)
            {
                last_probe_ms = now;
                // The list can change under us (a channel switch): no indexing.
                let found = {
                    let levels = av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    match (levels.get(level - 1), levels.get(level)) {
                        (Some(up), Some(now)) => Some((up.url.clone(), up.bandwidth as f64, now.bandwidth as f64)),
                        _ => None,
                    }
                };
                let Some((url, need, current)) = found else { continue };
                let (av, probing) = (av.clone(), probing.clone());
                std::thread::spawn(move || {
                    let got = probe(&url);
                    // The probe shares the link with the stream playing now: the
                    // capacity is about what it got plus what the stream uses.
                    let capacity = got.map(|g| g + current);
                    log::info!("probe: {:.1} Mbit/s spare, link about {:.1}, next quality needs {:.1}", got.unwrap_or(0.0) / 1e6, capacity.unwrap_or(0.0) / 1e6, need / 1e6);
                    if capacity.is_some_and(|c| c > need * 1.25) && av.abr_request.load(Ordering::SeqCst) == 0 {
                        av.abr_request.store(-1, Ordering::SeqCst);
                    }
                    probing.store(false, Ordering::SeqCst);
                });
            }
            if !stalled && ahead < 0.05 {
                // Two stalls within 30 s on one rendition: it does not fit the
                // link, whatever the average says (keyframe bursts).
                let in_ad = av.in_ad.load(Ordering::SeqCst);
                let outage = in_ad || now - outage_ms < 3000.0;
                if outage {
                    log::info!("stall after {}: keeping the quality", if in_ad { "an ad" } else { "a network outage" });
                }
                if !outage
                    && now - last_stall_ms < 30_000.0
                    && since_switch > 8000.0
                    && level + 1 < count
                    && !av.pinned.load(Ordering::SeqCst)
                    && av.abr_request.load(Ordering::SeqCst) == 0
                {
                    log::info!("second stall within 30 s: one quality down");
                    av.abr_request.store(1, Ordering::SeqCst);
                }
                last_stall_ms = now;
                stalled = true;
                stalls += 1;
                if !in_ad {
                    av.set_extra((av.extra() + 0.5).min(3.0));
                }
                tick = 0;
                log::info!("stall: buffer target now +{:.1} s", av.extra());
                av.set_rate(0.0, None);
            } else if stalled && ahead > START_CUSHION + av.extra() {
                stalled = false;
                av.set_rate(1.0, None);
            }
            // The buffer zigzags once per segment (each lands whole): judge its
            // low point over 2.5 segments, at least 4 s.
            let window = ((segment * 2.5).max(4.0) / 0.25).ceil() as usize;
            recent.push_back(ahead);
            while recent.len() > window {
                recent.pop_front();
            }
            if !stalled {
                let low = recent.iter().copied().fold(f64::INFINITY, f64::min);
                // What an ad has in hand bridges the wait for the live after it.
                let late = recent.len() >= window && low > margin + av.extra() + 0.25 && !av.in_ad.load(Ordering::SeqCst);
                let want: f32 = if late { 1.05 } else { 1.0 };
                if (av.rate() - want).abs() > 0.001 {
                    av.set_rate(want, None);
                }
            }
            let (failed, needs_flush) = (av.out.failed(), av.out.needs_flush());
            if (failed || needs_flush) && av.restart.load(Ordering::SeqCst) == 0 {
                av.restart.store(1, Ordering::SeqCst);
            }
            if tick.is_multiple_of(2) {
                let stats = json!({
                    "latency": latency,
                    "behindEdge": behind,
                    "cache": ahead,
                    "rate": av.rate(),
                    "stalls": stalls,
                    "quality": av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(av.level.load(Ordering::SeqCst)).map(|v| v.name.clone()),
                    "arrival": arrival,
                    "extra": av.extra(),
                    "failed": failed,
                    "shown": av.out.shown(),
                    "needsFlush": needs_flush,
                });
                // Several lines a second per stream: at info they would fill the log.
                log::debug!("stats {stats}");
                context.emit("stats", stats);
                if failed && let Some(e) = av.out.error() {
                    log::warn!("video renderer failed: {e}");
                }
            }
        }
    });
}

impl NativeComponent for SbufPlayer {
    #[cfg(target_os = "macos")]
    fn view(&self) -> platform::objc2::rc::Retained<platform::objc2_app_kit::NSView> {
        self.host.view()
    }

    #[cfg(target_os = "linux")]
    fn widget(&self) -> platform::gtk4::Widget {
        self.host.widget()
    }

    #[cfg(target_os = "android")]
    fn view(&self) -> &nsh::jni::objects::GlobalRef {
        self.host.view()
    }

    #[cfg(windows)]
    fn composed(&self) -> bool {
        true
    }

    #[cfg(windows)]
    fn visual(
        &mut self,
        device: &windows::Win32::Graphics::DirectComposition::IDCompositionDesktopDevice,
    ) -> Option<windows::Win32::Graphics::DirectComposition::IDCompositionVisual2> {
        self.host.visual(device)
    }

    #[cfg(windows)]
    fn placed(&mut self, at: Option<platform::Placement>) {
        self.host.placed(at.as_ref());
    }

    #[cfg(target_os = "android")]
    fn set_prop(&mut self, env: &mut nsh::jni::JNIEnv<'_>, name: &str, value: Option<&JsonValue>) {
        let on = value.and_then(JsonValue::as_bool) == Some(true);
        match name {
            "channel" => self.host.playing(env, true),
            "paused" => self.host.playing(env, !on),
            "muted" => self.host.muted(env, on),
            _ => {}
        }
        self.set(name, value);
    }

    #[cfg(not(target_os = "android"))]
    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        self.set(name, value);
    }

    #[cfg(target_os = "android")]
    fn command(&mut self, _: &mut nsh::jni::JNIEnv<'_>, name: &str, _args: &JsonValue) {
        self.order(name);
    }

    #[cfg(not(target_os = "android"))]
    fn command(&mut self, name: &str, _args: &JsonValue) {
        self.order(name);
    }
}

impl SbufPlayer {
    /// Goes on with `channel`'s stream from another window, if it is on its way.
    #[cfg(any(target_os = "macos", windows))]
    fn take_over(&mut self, channel: &str) -> bool {
        let Some(parts) = moving::take(channel) else { return false };
        log::info!("{channel}: goes on in another window");
        let context = self.context.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        *parts.events.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = context;
        parts.av.owner.store(self.id, Ordering::SeqCst);
        self.host.show(parts.picture);
        // Its own never played.
        stop(&self.av);
        self.av = parts.av;
        self.context = parts.events;
        self.channel = Some(channel.to_owned());
        self.moved = true;
        true
    }

    /// Leaves a stream that came from another window as it is. True if `name`
    /// needs nothing more.
    #[cfg(any(target_os = "macos", windows))]
    fn keep(&mut self, name: &str, value: Option<&JsonValue>) -> bool {
        match name {
            "channel" => {
                if !value.and_then(JsonValue::as_str).is_some_and(|channel| self.take_over(channel)) {
                    return false;
                }
                // Not known yet, they come later: an empty list would drop the saved quality.
                let levels = self.av.levels.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                if !levels.is_empty() {
                    tell_levels(&self.context, &levels);
                }
                let started = self.av.timeline.lock().unwrap_or_else(std::sync::PoisonError::into_inner).started;
                self.context.emit("playing", json!({ "playing": started }));
                true
            }
            "rewind" if std::mem::take(&mut self.moved) => vod::Request::parse(value).is_some() == self.av.vod.active(),
            // Of the windows a stream can move between, not a pop-out's.
            "moves" => {
                if let Some(channel) = self.channel.clone() {
                    moving::register(&channel, self.id, self.host.picture(), &self.av, self.context.clone());
                }
                true
            }
            _ => false,
        }
    }

    fn set(&mut self, name: &str, value: Option<&JsonValue>) {
        #[cfg(any(target_os = "macos", windows))]
        if self.keep(name, value) {
            return;
        }
        if name == "rewind" {
            match vod::Request::parse(value) {
                Some(request) => vod::start(&self.av, &self.context, request),
                None if self.av.vod.active() => self.load(),
                None => {}
            }
            return;
        }
        match name {
            "muted" => {
                let on = value.and_then(JsonValue::as_bool).unwrap_or(false);
                self.av.out.set_muted(on);
            }
            "volume" => {
                #[allow(clippy::cast_possible_truncation, reason = "a volume from 0 to 1")]
                let v = value.and_then(JsonValue::as_f64).unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                self.av.out.set_volume(v);
            }
            // Given before the channel, whose live it keeps from loading.
            "recorded" => self.av.recorded.store(value.and_then(JsonValue::as_bool).unwrap_or(false), Ordering::SeqCst),
            "paused" => self.set_paused(value.and_then(JsonValue::as_bool).unwrap_or(false)),
            "quality" => self.set_quality(value.cloned().unwrap_or(JsonValue::Null)),
            "channel" => {
                self.channel = value.and_then(|v| v.as_str()).map(str::to_owned);
                self.av.paused.store(false, Ordering::SeqCst);
                self.load();
            }
            _ => {}
        }
    }

    fn order(&self, name: &str) {
        if name == "reload" {
            self.load();
        }
    }
}

impl Drop for SbufPlayer {
    #[cfg(any(target_os = "macos", windows))]
    fn drop(&mut self) {
        let id = self.id;
        // Its new window has it.
        if self.av.owner.load(Ordering::SeqCst) != id {
            return;
        }
        if !moving::leaves(id) {
            moving::forget(id);
            stop(&self.av);
            return;
        }
        // Its new window opens in a moment, or never does.
        let av = self.av.clone();
        std::thread::spawn(move || {
            std::thread::sleep(moving::WAIT);
            out::on_main(move || {
                if av.owner.load(Ordering::SeqCst) == id {
                    stop(&av);
                }
            });
        });
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn drop(&mut self) {
        stop(&self.av);
    }
}

fn stop(av: &Arc<Av>) {
    av.alive.store(false, Ordering::SeqCst);
    av.set_rate(0.0, None);
    // The feed and control threads hold the AVFoundation objects for a
    // moment more; the last reference is dropped on the main thread.
    let av = av.clone();
    std::thread::spawn(move || {
        for _ in 0..200 {
            if Arc::strong_count(&av) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        out::on_main(move || drop(av));
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn picks_a_quality_by_height_or_name() {
        let v = |name: &str, height| crate::twitch::Variant { name: name.into(), url: String::new(), bandwidth: 0, height };
        let levels = [v("1080p60", 1080), v("720p60", 720), v("720p30", 720)];
        assert_eq!(super::pick(&levels, &serde_json::json!(720)), Some(1));
        assert_eq!(super::pick(&levels, &serde_json::json!("720p30")), Some(2));
        assert_eq!(super::pick(&levels, &serde_json::json!(1440)), None);
        assert_eq!(super::pick(&levels, &serde_json::Value::Null), None);
    }

    #[test]
    fn reads_sequences_discontinuities_and_prefetch() {
        let text = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:10\n#EXT-X-PROGRAM-DATE-TIME:2026-12-20T19:06:46.833Z\n#EXTINF:2.000,Amazon\nhttps://a/ad.ts\n#EXT-X-DISCONTINUITY\n#EXT-X-PROGRAM-DATE-TIME:2026-12-20T19:06:48.833Z\n#EXTINF:2.000,live\nhttps://a/live.ts\n#EXT-X-TWITCH-PREFETCH:https://a/next.ts\n";
        let e = super::parse_playlist(text);
        assert_eq!(e.iter().map(|e| e.seq).collect::<Vec<_>>(), [10, 11, 12]);
        assert_eq!(e.iter().map(|e| e.discontinuity).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(e[2].url, "https://a/next.ts");
        // The prefetch segment starts where the last one ended.
        assert_eq!(e[2].pdt.map(|p| p - e[1].pdt.unwrap()), Some(2000.0));
        assert_eq!(e.iter().map(|e| e.ad).collect::<Vec<_>>(), [true, false, false]);
    }

    /// The same sound at several volumes, set before and while it plays.
    /// `cargo test --lib -- --ignored --nocapture applies_the_volume`.
    #[cfg(windows)]
    #[test]
    #[ignore = "plays a live, with sound"]
    #[allow(clippy::print_stdout, clippy::cast_precision_loss, reason = "its results, and a small index")]
    fn applies_the_volume() {
        use super::{demux, get, out, parse_playlist};
        use std::time::{Duration, Instant};

        let (tx, rx) = std::sync::mpsc::channel();
        secousse_core::spawn(async move { tx.send(secousse_core::client().get_top_streams(10).await) });
        let logins: Vec<String> = secousse_core::model::top_streams(&rx.recv().unwrap().unwrap()).into_iter().map(|c| c.login).collect();
        let segments = logins.iter().find_map(|login| {
            let v = crate::twitch::variants(login).ok()?.into_iter().find(|v| v.height == 360)?;
            let list = parse_playlist(&String::from_utf8(get(&v.url).ok()?.0).ok()?);
            let init = list.iter().find_map(|e| e.map.clone()).and_then(|m| get(&m).ok()).map(|b| b.0);
            let all: Vec<_> = list.iter().take(4).filter_map(|e| get(&e.url).ok()).map(|b| demux::demux(&b.0, init.as_deref())).collect();
            (all.len() == 4).then_some(all)
        });
        let segments = segments.unwrap();
        let video = segments.iter().find_map(|s| s.video.as_ref()).and_then(out::Format::video).unwrap();
        let audio = segments.iter().find_map(|s| s.audio.as_ref()).and_then(out::Format::audio).unwrap();
        let mut frames: Vec<_> = segments.iter().flat_map(|s| &s.frames).collect();
        let first = frames.iter().filter(|f| f.video).map(|f| f.dts).fold(f64::MAX, f64::min);
        frames.retain(|f| f.dts >= first);
        frames.sort_by(|a, b| a.dts.total_cmp(&b.dts));

        // The mean level of the clock's seconds 1 to 5.
        let level = |before: f32, after: Option<f32>| {
            let (player, _host) = out::Output::new();
            player.set_size(640, 360);
            player.set_volume(before);
            for f in &frames {
                if f.video { player.show(f, &video, -first) } else { player.play(&[f], &audio, -first) }
            }
            player.set_rate(1.0, Some(0.0));
            let begin = Instant::now();
            let (mut sum, mut n, mut then) = (0.0_f32, 0.0_f32, after);
            // The loudest reading of each quarter of a second.
            let mut quarters = [0.0_f32; 20];
            while player.clock() < 5.0 && begin.elapsed() < Duration::from_secs(15) {
                if player.clock() > 0.5 && let Some(v) = then.take() {
                    player.set_volume(v);
                }
                let (now, heard) = (player.clock(), out::sound_level());
                if let Some(q) = quarters.iter_mut().enumerate().find(|(i, _)| now < (*i as f64 + 1.0) / 4.0).map(|(_, q)| q) {
                    *q = q.max(heard);
                }
                if now > 1.0 {
                    sum += heard;
                    n += 1.0;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            println!("volume {before} then {after:?}: level {:.4} over {n} readings", sum / n.max(1.0));
            println!("  by quarter of a second: {}", quarters.map(|q| format!("{q:.4}")).join(" "));
            (sum / n.max(1.0), quarters)
        };
        let ((loud, _), (low, _), (_, lowered)) = (level(0.3, None), level(0.001, None), level(0.3, Some(0.001)));
        assert!(loud > 0.0, "no sound");
        assert!(low < loud * 0.3, "set before: {low} against {loud}");
        // The meter falls slowly after a loud sound, whatever plays next: only
        // a rise tells that the old volume still sounds.
        let rise = lowered.windows(2).skip(3).map(|q| q[1] - q[0]).fold(0.0, f32::max);
        assert!(rise < loud * 0.1, "set while playing: up by {rise} against {loud}");
    }

    /// The Windows player alone on a live's segments: how long it takes to
    /// open, and whether it plays at the rate asked for.
    /// `cargo test --lib -- --ignored --nocapture plays_at_the_rate_asked`.
    #[cfg(windows)]
    #[test]
    #[ignore = "plays a live"]
    #[allow(clippy::print_stdout, reason = "its results")]
    fn plays_at_the_rate_asked() {
        use super::{demux, get, out, parse_playlist};
        use std::time::{Duration, Instant};

        env_logger::Builder::new().filter_level(log::LevelFilter::Info).target(env_logger::Target::Stdout).init();
        let (tx, rx) = std::sync::mpsc::channel();
        secousse_core::spawn(async move { tx.send(secousse_core::client().get_top_streams(10).await) });
        let logins: Vec<String> = secousse_core::model::top_streams(&rx.recv().unwrap().unwrap()).into_iter().map(|c| c.login).collect();
        let load = |height: u32| {
            logins.iter().find_map(|login| {
                let v = crate::twitch::variants(login).ok()?.into_iter().find(|v| v.height == height)?;
                let list = parse_playlist(&String::from_utf8(get(&v.url).ok()?.0).ok()?);
                let init = list.iter().find_map(|e| e.map.clone()).and_then(|m| get(&m).ok()).map(|b| b.0);
                let segments: Vec<_> = list.iter().take(6).filter_map(|e| get(&e.url).ok()).map(|b| demux::demux(&b.0, init.as_deref())).collect();
                println!("{login} {}: {} segments", v.name, segments.len());
                (segments.len() > 4).then_some(segments)
            })
        };
        let (large, small) = (load(1080).unwrap(), load(360).unwrap());

        out::warm_up();
        std::thread::sleep(Duration::from_secs(4));
        for (segments, given) in [(&large, 1.0), (&small, 1.0)] {
            println!("=== {given} s given");
            let video = segments.iter().find_map(|s| s.video.as_ref()).and_then(out::Format::video).unwrap();
            let audio = segments.iter().find_map(|s| s.audio.as_ref()).and_then(out::Format::audio).unwrap();
            let mut frames: Vec<_> = segments.iter().flat_map(|s| &s.frames).collect();
            let first = frames.iter().filter(|f| f.video).map(|f| f.dts).fold(f64::MAX, f64::min);
            frames.retain(|f| f.dts >= first);
            frames.sort_by(|a, b| a.dts.total_cmp(&b.dts));
            let (player, _host) = out::Output::new();
            player.set_size(640, 360);
            player.set_muted(true);
            let begin = Instant::now();
            let mut next = 0;
            let mut feed = || {
                while let Some(f) = frames.get(next).filter(|f| f.dts - first < given + begin.elapsed().as_secs_f64()) {
                    if f.video { player.show(f, &video, -first) } else { player.play(&[f], &audio, -first) }
                    next += 1;
                }
            };
            feed();
            player.set_rate(1.0, Some(0.0));
            while player.clock() <= 0.0 && begin.elapsed() < Duration::from_secs(6) {
                feed();
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("clock moves after {} ms, {:?} pictures", begin.elapsed().as_millis(), player.shown());
            for rate in [1.0_f32, 1.05] {
                player.set_rate(rate, None);
                let (at, from, pictures) = (Instant::now(), player.clock(), player.shown().unwrap_or(0));
                while at.elapsed() < Duration::from_millis(1500) {
                    feed();
                    std::thread::sleep(Duration::from_millis(5));
                }
                let real = (player.clock() - from) / at.elapsed().as_secs_f64();
                assert!((real - f64::from(rate)).abs() < 0.03, "asked {rate}, runs at {real}");
                println!("asked {rate}: runs at {real:.3}, {} pictures", player.shown().unwrap_or(0) - pictures);
            }
            assert!(!player.failed(), "{:?}", player.error());
        }
    }
}
