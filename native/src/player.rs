//! `secousse.player` on `AVSampleBufferDisplayLayer`: our Rust code fetches
//! and demuxes Twitch's segments, and AVFoundation decodes (VideoToolbox) and
//! shows them (Core Animation), audio through `AVSampleBufferAudioRenderer`,
//! both on one `AVSampleBufferRenderSynchronizer` clock. We own the buffer,
//! so the catch-up is ours.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nsh_core::JsonValue;
use nsh_platform_macos::{
    ComponentContext, Components, NativeComponent,
    objc2::{
        encode::{Encode, Encoding, RefEncode},
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject},
        ClassType, DefinedClass,
    },
    objc2_app_kit::NSView,
    objc2_foundation::{NSPoint, NSRect, NSSize},
};
use serde_json::json;

use crate::demux::{self, AudioFormat, Frame, VideoFormat};
use crate::time::now_ms;
use crate::twitch;

mod vod;

type CFRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: CoreMedia's CMTime.
unsafe impl Encode for CMTime {
    const ENCODING: Encoding =
        Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}

impl CMTime {
    fn at(s: f64) -> Self {
        Self { value: (s * 90_000.0).round() as i64, timescale: 90_000, flags: 1, epoch: 0 }
    }
    fn secs(self) -> f64 {
        self.value as f64 / f64::from(self.timescale.max(1))
    }
}

#[repr(C)]
struct CMSampleTimingInfo {
    duration: CMTime,
    pts: CMTime,
    dts: CMTime,
}

#[repr(C)]
struct AudioStreamBasicDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

/// A CMSampleBufferRef, for `enqueueSampleBuffer:`.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct SampleBuffer(CFRef);

// SAFETY: a pointer to CoreMedia's opaque sample buffer struct.
unsafe impl Encode for SampleBuffer {
    const ENCODING: Encoding = Encoding::Pointer(&Encoding::Struct("opaqueCMSampleBuffer", &[]));
}
// SAFETY: a pointer to the pointer above, as Objective-C encodes `CMSampleBufferRef *`.
unsafe impl RefEncode for SampleBuffer {
    const ENCODING_REF: Encoding = Encoding::Pointer(&<Self as Encode>::ENCODING);
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        alloc: CFRef,
        count: usize,
        pointers: *const *const u8,
        sizes: *const usize,
        nal_header_length: i32,
        out: *mut CFRef,
    ) -> i32;
    fn CMAudioFormatDescriptionCreate(
        alloc: CFRef,
        asbd: *const AudioStreamBasicDescription,
        layout_size: usize,
        layout: *const c_void,
        cookie_size: usize,
        cookie: *const c_void,
        extensions: CFRef,
        out: *mut CFRef,
    ) -> i32;
    fn CMBlockBufferCreateWithMemoryBlock(
        alloc: CFRef,
        block: *mut c_void,
        length: usize,
        block_allocator: CFRef,
        source: *const c_void,
        offset: usize,
        data_length: usize,
        flags: u32,
        out: *mut CFRef,
    ) -> i32;
    fn CMBlockBufferReplaceDataBytes(src: *const c_void, dest: CFRef, offset: usize, length: usize) -> i32;
    fn CMSampleBufferCreateReady(
        alloc: CFRef,
        data: CFRef,
        format: CFRef,
        samples: isize,
        timing_entries: isize,
        timing: *const CMSampleTimingInfo,
        size_entries: isize,
        sizes: *const usize,
        out: *mut CFRef,
    ) -> i32;
    fn CMSampleBufferGetSampleAttachmentsArray(buffer: CFRef, create: u8) -> CFRef;
    static kCMSampleAttachmentKey_NotSync: CFRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(r: CFRef);
    fn CFArrayGetValueAtIndex(array: CFRef, index: isize) -> CFRef;
    fn CFDictionarySetValue(dict: CFRef, key: CFRef, value: CFRef);
    static kCFBooleanTrue: CFRef;
}

/// A CoreFoundation object we own, released on drop.
struct Cf(CFRef);
// SAFETY: format descriptions and sample buffers are immutable and thread-safe.
unsafe impl Send for Cf {}
// SAFETY: as above, shared references only read them.
unsafe impl Sync for Cf {}
impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn video_format(f: &VideoFormat) -> Option<Cf> {
    let ptrs = [f.sps.as_ptr(), f.pps.as_ptr()];
    let sizes = [f.sps.len(), f.pps.len()];
    let mut out = std::ptr::null();
    // SAFETY: two parameter sets, 4-byte NAL lengths in the samples.
    let status = unsafe {
        CMVideoFormatDescriptionCreateFromH264ParameterSets(std::ptr::null(), 2, ptrs.as_ptr(), sizes.as_ptr(), 4, &mut out)
    };
    (status == 0).then_some(Cf(out))
}

fn audio_format(f: &AudioFormat) -> Option<Cf> {
    let asbd = AudioStreamBasicDescription {
        sample_rate: f64::from(f.sample_rate),
        format_id: u32::from_be_bytes(*b"aac "),
        format_flags: 0,
        bytes_per_packet: 0,
        frames_per_packet: 1024,
        bytes_per_frame: 0,
        channels_per_frame: u32::from(f.channels),
        bits_per_channel: 0,
        reserved: 0,
    };
    let mut out = std::ptr::null();
    // SAFETY: the ES_Descriptor is AAC's magic cookie.
    let status = unsafe {
        CMAudioFormatDescriptionCreate(
            std::ptr::null(),
            &asbd,
            0,
            std::ptr::null(),
            f.cookie.len(),
            f.cookie.as_ptr().cast(),
            std::ptr::null(),
            &mut out,
        )
    };
    (status == 0).then_some(Cf(out))
}

/// One sample buffer holding `frames` (all of one kind), timed on our clock.
fn sample_buffer(frames: &[&Frame], format: &Cf, shift: f64) -> Option<Cf> {
    let total: usize = frames.iter().map(|f| f.data.len()).sum();
    let mut block = std::ptr::null();
    // SAFETY: CoreMedia allocates `total` bytes, then we copy the frames in.
    unsafe {
        if CMBlockBufferCreateWithMemoryBlock(std::ptr::null(), std::ptr::null_mut(), total, std::ptr::null(), std::ptr::null(), 0, total, 1, &mut block) != 0 {
            return None;
        }
        let block = Cf(block);
        let mut at = 0;
        for f in frames {
            CMBlockBufferReplaceDataBytes(f.data.as_ptr().cast(), block.0, at, f.data.len());
            at += f.data.len();
        }
        let timing: Vec<CMSampleTimingInfo> = frames
            .iter()
            .map(|f| CMSampleTimingInfo {
                duration: CMTime::at(f.duration),
                pts: CMTime::at(f.pts + shift),
                dts: CMTime::at(f.dts + shift),
            })
            .collect();
        let sizes: Vec<usize> = frames.iter().map(|f| f.data.len()).collect();
        let mut out = std::ptr::null();
        if CMSampleBufferCreateReady(
            std::ptr::null(),
            block.0,
            format.0,
            isize::try_from(frames.len()).ok()?,
            isize::try_from(timing.len()).ok()?,
            timing.as_ptr(),
            isize::try_from(sizes.len()).ok()?,
            sizes.as_ptr(),
            &mut out,
        ) != 0
        {
            return None;
        }
        let buffer = Cf(out);
        if frames.len() == 1 && frames[0].video && !frames[0].sync {
            let attachments = CMSampleBufferGetSampleAttachmentsArray(buffer.0, 1);
            if !attachments.is_null() {
                CFDictionarySetValue(CFArrayGetValueAtIndex(attachments, 0), kCMSampleAttachmentKey_NotSync, kCFBooleanTrue);
            }
        }
        Some(buffer)
    }
}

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

/// The AVFoundation objects; enqueue and rate calls are thread-safe.
struct Av {
    layer: Retained<AnyObject>,
    video: Retained<AnyObject>,
    audio: Retained<AnyObject>,
    sync: Retained<AnyObject>,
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
    /// A quality the user picked: adaptive bitrate leaves it alone.
    pinned: AtomicBool,
    /// The `quality` prop: null for auto, a height, or a rendition's name.
    want: Mutex<JsonValue>,
}

impl Av {
    fn extra(&self) -> f64 {
        f64::from_bits(self.extra.load(Ordering::Relaxed))
    }
    fn set_extra(&self, v: f64) {
        self.extra.store(v.to_bits(), Ordering::Relaxed);
    }
}

// SAFETY: AVSampleBuffer renderers and the synchronizer may be used from any thread.
unsafe impl Send for Av {}
// SAFETY: as above; the Rust state in it is behind atomics and mutexes.
unsafe impl Sync for Av {}

impl Av {
    fn enqueue(&self, renderer: &AnyObject, buffer: &Cf) {
        // SAFETY: a valid sample buffer; renderers retain what they keep.
        unsafe { let _: () = msg_send![renderer, enqueueSampleBuffer: SampleBuffer(buffer.0)]; }
    }

    fn clock(&self) -> f64 {
        // SAFETY: the synchronizer's documented API.
        let t: CMTime = unsafe { msg_send![&*self.sync, currentTime] };
        t.secs()
    }

    fn rate(&self) -> f32 {
        // SAFETY: as above.
        unsafe { msg_send![&*self.sync, rate] }
    }

    fn set_rate(&self, rate: f32, at: Option<f64>) {
        // SAFETY: as above.
        unsafe {
            match at {
                Some(t) => {
                    let _: () = msg_send![&*self.sync, setRate: rate, time: CMTime::at(t)];
                }
                None => {
                    let _: () = msg_send![&*self.sync, setRate: rate];
                }
            }
        }
    }

    fn flush(&self) {
        // Held throughout: `Placer::place` enqueues under this lock, so a
        // replaced feed cannot slip a frame in after the flush.
        let mut tl = self.timeline.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: renderers' documented API.
        unsafe {
            let _: () = msg_send![&*self.video, flush];
            let _: () = msg_send![&*self.audio, flush];
        }
        self.set_rate(0.0, Some(0.0));
        *tl = Timeline::default();
    }
}

struct SbufPlayer {
    view: Retained<AnyObject>,
    av: Arc<Av>,
    context: ComponentContext,
    channel: Option<String>,
}

pub const NAME: &str = "secousse.player";

/// The video view's link to its component, for the clicks it reports.
#[derive(Default)]
struct ViewIvars {
    context: std::cell::RefCell<Option<ComponentContext>>,
}

nsh_platform_macos::objc2::define_class!(
    /// The video's view. NSH hands a hosted view its own mouse events, past
    /// the NSH views around it, so it reports its clicks: the tile focuses
    /// on any of them, and a double click toggles fullscreen.
    // SAFETY: NSView may be subclassed; only `mouseDown:` is overridden, with
    // its documented signature, and the ivars are only touched on the main
    // thread, as the view is.
    #[unsafe(super(NSView))]
    #[thread_kind = nsh_platform_macos::objc2::MainThreadOnly]
    #[name = "SecoussePlayerView"]
    #[ivars = ViewIvars]
    struct PlayerView;

    impl PlayerView {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &nsh_platform_macos::objc2_app_kit::NSEvent) {
            let clicks = event.clickCount();
            if let Some(context) = self.ivars().context.borrow().as_ref() {
                context.emit("press", json!({ "clicks": clicks }));
            }
        }
    }
);

unsafe extern "C" {
    static _dispatch_main_q: u8;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: unsafe extern "C" fn(*mut c_void));
}

type Job = Box<dyn FnOnce() + Send>;

/// Runs `f` on the main thread, later.
fn on_main(f: impl FnOnce() + Send + 'static) {
    unsafe extern "C" fn run(ctx: *mut c_void) {
        // SAFETY: made below, run once.
        let job = unsafe { Box::from_raw(ctx.cast::<Job>()) };
        job();
    }
    let job: Box<Job> = Box::new(Box::new(f));
    // SAFETY: the main queue runs `run` once, which frees the job.
    unsafe { dispatch_async_f((&raw const _dispatch_main_q).cast(), Box::into_raw(job).cast(), run) };
}

pub fn register(components: &Components) {
    components.register(
        NAME,
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> { Box::new(SbufPlayer::new(context)) }),
    );
}

impl SbufPlayer {
    fn new(context: ComponentContext) -> Self {
        let class = |name: &std::ffi::CStr| AnyClass::get(name).expect("AVFoundation");
        // SAFETY: AppKit and AVFoundation's documented API, on the main thread.
        let (view, layer, video, audio, sync) = unsafe {
            let layer: Retained<AnyObject> = msg_send![class(c"AVSampleBufferDisplayLayer"), new];
            let video: Retained<AnyObject> = msg_send![&*layer, sampleBufferRenderer];
            let audio: Retained<AnyObject> = msg_send![class(c"AVSampleBufferAudioRenderer"), new];
            if std::env::var_os("SECOUSSE_MUTE").is_some() {
                let _: () = msg_send![&*audio, setMuted: true];
            }
            // Keep sound locked to the picture during the 1.05× catch-up.
            let algorithm = nsh_platform_macos::objc2_foundation::NSString::from_str("TimeDomain");
            let _: () = msg_send![&*audio, setAudioTimePitchAlgorithm: &*algorithm];
            let sync: Retained<AnyObject> = msg_send![class(c"AVSampleBufferRenderSynchronizer"), new];
            let _: () = msg_send![&*sync, addRenderer: &*video];
            let _: () = msg_send![&*sync, addRenderer: &*audio];
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(16.0, 9.0));
            #[allow(clippy::expect_used, reason = "NSH makes components on the main thread")]
            let mtm = nsh_platform_macos::objc2::MainThreadMarker::new().expect("a component is made on the main thread");
            let view = mtm.alloc::<PlayerView>().set_ivars(ViewIvars { context: std::cell::RefCell::new(Some(context.clone())) });
            let view: Retained<PlayerView> = msg_send![super(view), initWithFrame: frame];
            let view: Retained<AnyObject> = Retained::into_super(Retained::into_super(Retained::into_super(view))).into();
            if let Ok(filter) = std::env::var("SECOUSSE_FILTER") {
                let f = nsh_platform_macos::objc2_foundation::NSString::from_str(&filter);
                let _: () = msg_send![&*layer, setMinificationFilter: &*f];
                let _: () = msg_send![&*layer, setMagnificationFilter: &*f];
            }
            let _: () = msg_send![&*view, setLayer: &*layer];
            let _: () = msg_send![&*view, setWantsLayer: true];
            (view, layer, video, audio, sync)
        };
        let av = Arc::new(Av {
            layer,
            video,
            audio,
            sync,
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
            pinned: AtomicBool::new(false),
            want: Mutex::new(JsonValue::Null),
        });
        start_control(av.clone(), context.clone());
        Self { view, av, context, channel: None }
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
        let started = self.av.timeline.lock().unwrap_or_else(|e| e.into_inner()).started;
        match self.av.vod.resume(self.av.clock(), started) {
            Some(request) => vod::start(&self.av, &self.context, request),
            None => self.load(),
        }
    }

    /// Pins a rendition, or gives the choice back to adaptive bitrate. The
    /// feed takes the new level at its next playlist: no reload.
    fn set_quality(&self, want: JsonValue) {
        let found = pick(&self.av.levels.lock().unwrap_or_else(|e| e.into_inner()), &want);
        *self.av.want.lock().unwrap_or_else(|e| e.into_inner()) = want;
        self.av.pinned.store(found.is_some(), Ordering::SeqCst);
        if let Some(i) = found
            && self.av.level.swap(i, Ordering::SeqCst) != i
        {
            self.av.abr_request.store(0, Ordering::SeqCst);
            self.av.switched_at.store(now_ms() as u64, Ordering::SeqCst);
        }
    }

    fn load(&self) {
        self.av.vod.leave();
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
                        let pinned = pick(&v, &av.want.lock().unwrap_or_else(|e| e.into_inner()));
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
                context.emit("status", json!({ "text": format!("{channel} · auto ({})", variants[start].name) }));
                let list: Vec<JsonValue> = variants.iter().map(|v| json!({ "name": v.name, "height": v.height })).collect();
                context.emit("levels", json!({ "levels": list }));
                *av.levels.lock().unwrap_or_else(|e| e.into_inner()) = variants;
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
}

fn parse_playlist(text: &str) -> Vec<Entry> {
    let mut seq = 0u64;
    let mut out = Vec::new();
    let (mut pdt, mut map, mut duration) = (None, None, 2.0_f64);
    let mut discontinuity = false;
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
        } else if let Some(url) = line.strip_prefix("#EXT-X-TWITCH-PREFETCH:") {
            // Being encoded now: it starts where the last one ended.
            out.push(Entry { seq, url: url.to_owned(), pdt, map: map.clone(), discontinuity: std::mem::take(&mut discontinuity) });
            seq += 1;
            pdt = pdt.map(|p| p + duration * 1000.0);
        } else if !line.starts_with('#') && !line.is_empty() {
            out.push(Entry { seq, url: line.to_owned(), pdt, map: map.clone(), discontinuity: std::mem::take(&mut discontinuity) });
            seq += 1;
            pdt = pdt.map(|p| p + duration * 1000.0);
        }
    }
    out
}

static REQUESTS: AtomicU64 = AtomicU64::new(0);

/// SECOUSSE_THROTTLE=<Mbit/s>:<ms added per request>:<mean seconds between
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
        let n = self.inner.read(&mut buf[..want])?;
        if self.t.pause_every > 0.0 && random() < (want as f64 / self.t.bytes_per_sec) / self.t.pause_every {
            let pause = 1.0 + 2.0 * random();
            log::info!("test: connection pause {pause:.1} s");
            std::thread::sleep(Duration::from_secs_f64(pause));
        }
        let wait = {
            let mut free = LINK_FREE_AT.lock().unwrap_or_else(|e| e.into_inner());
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
        && n % every == 0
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

/// Puts frames on our clock and hands them to the renderers. Our clock keeps
/// Twitch's own timeline, offset once, so audio and video stay seamless
/// across segments; a discontinuity or a jump re-anchors it.
struct Placer {
    ours: f64,
    offset: Option<f64>,
    formats: (Option<(VideoFormat, Cf)>, Option<(AudioFormat, Cf)>),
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
            self.formats.0 = video_format(v).map(|cf| (v.clone(), cf));
        }
        if let Some(a) = audio
            && self.formats.1.as_ref().is_none_or(|(old, _)| old != a)
        {
            self.formats.1 = audio_format(a).map(|cf| (a.clone(), cf));
        }
    }

    /// Frames of the current segment, in decode order, as they come.
    fn place(&mut self, av: &Av, current: &dyn Fn() -> bool, entry: &Entry, first_byte: f64, frames: Vec<Frame>) {
        // Checked under the lock `flush` holds: a load or a seek that bumped
        // the generation has flushed, or will flush after these frames.
        let mut tl = av.timeline.lock().unwrap_or_else(|e| e.into_inner());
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
                if let Some(b) = sample_buffer(&[f], fmt, shift) {
                    av.enqueue(&av.video, &b);
                }
            }
        }
        let mut audio_now = std::mem::take(&mut self.held_audio);
        audio_now.extend(audio);
        if let Some((_, fmt)) = &self.formats.1
            && !audio_now.is_empty()
        {
            let refs: Vec<&Frame> = audio_now.iter().collect();
            if let Some(b) = sample_buffer(&refs, fmt, shift) {
                av.enqueue(&av.audio, &b);
            }
        }
        if let Some(end) = video.iter().map(|f| f.dts + f.duration).reduce(f64::max) {
            self.ours = self.ours.max(end + shift);
            tl.end = self.ours;
            tl.segment = self.last_segment;
            // Start once a cushion is buffered: frames now arrive as they are
            // encoded, so starting on the first one leaves nothing for jitter.
            let begin = *tl.begin.get_or_insert(self.segment_first + shift);
            if !tl.started && self.ours - begin >= START_CUSHION + av.extra() {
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
            && n % every == 0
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
    let complete = text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).last()?.to_owned();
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
                let n = av.levels.lock().unwrap_or_else(|e| e.into_inner()).len();
                let from = av.level.load(Ordering::SeqCst);
                // `clamp` panics when min > max, as with no rendition loaded yet.
                let to = if step > 0 { (from + 1).min(n.saturating_sub(1)) } else { from.saturating_sub(1) };
                if n > 0 && to != from {
                    av.level.store(to, Ordering::SeqCst);
                    av.switched_at.store(now_ms() as u64, Ordering::SeqCst);
                    let names = av.levels.lock().unwrap_or_else(|e| e.into_inner());
                    let name = |i: usize| names.get(i).map_or("?", |v| v.name.as_str());
                    log::info!("quality {} → {}", name(from), name(to));
                }
            }
        }
        let playlist = {
            let levels = av.levels.lock().unwrap_or_else(|e| e.into_inner());
            let Some(v) = levels.get(av.level.load(Ordering::SeqCst)).or(levels.first()) else { return Err("no rendition".into()) };
            v.url.clone()
        };
        let text = String::from_utf8_lossy(&get(&playlist)?.0).into_owned();
        let entries = parse_playlist(&text);
        // The first segment still being encoded (the first prefetch one),
        // else the newest: frames from it arrive as they are made.
        let live_edge = || {
            let prefetch = text.matches("#EXT-X-TWITCH-PREFETCH:").count() as u64;
            entries.last().map_or(0, |e| e.seq.saturating_sub(prefetch.saturating_sub(1)))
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
            // Far more buffered than a segment needs (after a freeze, an ad, a
            // stall): skip to the newest segment and restart on its keyframe.
            // Moving the clock instead freezes the picture until a keyframe.
            let buffered = {
                let tl = av.timeline.lock().unwrap_or_else(|e| e.into_inner());
                tl.started.then(|| tl.end - av.clock())
            };
            if buffered.is_some_and(|b| b > placer.last_segment + 2.5) {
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
                if ts.is_none() && head.is_empty() && buf[0] == 0x47 && entry.map.is_none() {
                    ts = Some(demux::TsStream::default());
                }
                if let Some(stream) = ts.as_mut() {
                    stream.push(&buf[..n]);
                    let frames = stream.take();
                    placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
                    if !frames.is_empty() {
                        placer.place(av, &current, entry, first_byte, frames);
                    }
                } else if let Some(stream) = fmp4.as_mut() {
                    stream.push(&buf[..n]);
                    let frames = stream.take();
                    placer.update_formats(stream.seg.video.as_ref(), stream.seg.audio.as_ref());
                    if !frames.is_empty() {
                        placer.place(av, &current, entry, first_byte, frames);
                    }
                } else {
                    head.extend_from_slice(&buf[..n]);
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
fn start_control(av: Arc<Av>, context: ComponentContext) {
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
                let tl = av.timeline.lock().unwrap_or_else(|e| e.into_inner());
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
            if tick % 240 == 0 && !stalled && av.extra() > 0.0 {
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
            let (level, count) = (av.level.load(Ordering::SeqCst), av.levels.lock().unwrap_or_else(|e| e.into_inner()).len());
            // At the live edge a stream never arrives faster than 1×, and the
            // waits between segments pull the average below it: only a clear
            // shortfall with the buffer under target counts.
            if since_switch > 8000.0
                && now - outage_ms > 8000.0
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
                    let levels = av.levels.lock().unwrap_or_else(|e| e.into_inner());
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
                let outage = now - outage_ms < 3000.0;
                if outage {
                    log::info!("stall after a network outage: keeping the quality");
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
                av.set_extra((av.extra() + 0.5).min(3.0));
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
                let want: f32 = if recent.len() >= window && low > margin + av.extra() + 0.25 { 1.05 } else { 1.0 };
                if (av.rate() - want).abs() > 0.001 {
                    av.set_rate(want, None);
                }
            }
            // SAFETY: the renderer's documented API.
            let (status, failed, needs_flush): (isize, bool, bool) = unsafe {
                let s: isize = msg_send![&*av.video, status];
                let f: bool = msg_send![&*av.video, requiresFlushToResumeDecoding];
                (s, s == 2, f)
            };
            if (failed || needs_flush) && av.restart.load(Ordering::SeqCst) == 0 {
                av.restart.store(1, Ordering::SeqCst);
            }
            if tick % 2 == 0 {
                let stats = json!({
                    "latency": latency,
                    "behindEdge": behind,
                    "cache": ahead,
                    "rate": av.rate(),
                    "stalls": stalls,
                    "quality": av.levels.lock().unwrap_or_else(|e| e.into_inner()).get(av.level.load(Ordering::SeqCst)).map(|v| v.name.clone()),
                    "arrival": arrival,
                    "extra": av.extra(),
                    "videoStatus": status,
                    "failed": failed,
                    "needsFlush": needs_flush,
                });
                log::info!("stats {stats}");
                context.emit("stats", stats);
                if failed {
                    // SAFETY: the renderer's documented API.
                    unsafe {
                        let e: Option<Retained<AnyObject>> = msg_send![&*av.video, error];
                        if let Some(e) = e {
                            let d: Retained<nsh_platform_macos::objc2_foundation::NSString> = msg_send![&*e, localizedDescription];
                            log::warn!("video renderer failed: {d}");
                        }
                    }
                }
            }
        }
    });
}

impl NativeComponent for SbufPlayer {
    fn view(&self) -> Retained<NSView> {
        // SAFETY: `new` made an NSView.
        unsafe { Retained::cast_unchecked(self.view.clone()) }
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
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
                // SAFETY: the audio renderer's documented API.
                unsafe { let _: () = msg_send![&*self.av.audio, setMuted: on]; }
            }
            "volume" => {
                #[allow(clippy::cast_possible_truncation, reason = "a volume from 0 to 1")]
                let v = value.and_then(JsonValue::as_f64).unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                // SAFETY: as above.
                unsafe { let _: () = msg_send![&*self.av.audio, setVolume: v]; }
            }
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

    fn command(&mut self, name: &str, _args: &JsonValue) {
        if name == "reload" {
            self.load();
        }
    }
}

impl Drop for SbufPlayer {
    fn drop(&mut self) {
        self.av.alive.store(false, Ordering::SeqCst);
        self.av.set_rate(0.0, None);
        // The feed and control threads hold the AVFoundation objects for a
        // moment more; the last reference is dropped on the main thread.
        let av = self.av.clone();
        std::thread::spawn(move || {
            for _ in 0..200 {
                if Arc::strong_count(&av) == 1 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            on_main(move || drop(av));
        });
    }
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
    }
}
