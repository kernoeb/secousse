//! `secousse.player` on AVPlayer: Apple's own HLS player, decoding with
//! VideoToolbox and shown by Core Animation through an `AVPlayerLayer`.
//!
//! The only code between AVPlayer and Twitch is an `AVAssetResourceLoaderDelegate`
//! for the media playlist: it turns `#EXT-X-TWITCH-PREFETCH` lines into normal
//! segments. Segments themselves go from Twitch's CDN to AVPlayer.

use std::ffi::{c_char, c_void};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use nsh_core::JsonValue;
use nsh_platform_macos::{
    ComponentContext, Components, NativeComponent,
    objc2::{
        encode::{Encode, Encoding},
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool, NSObject},
    },
    objc2_app_kit::NSView,
    objc2_foundation::{NSPoint, NSRect, NSSize, NSString},
};
use objc2::{ClassType, define_class};
use serde_json::json;

use crate::proxy::now_ms;
use crate::twitch;

const SCHEME: &str = "secousse-hls";

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: the layout and encoding of CoreMedia's CMTime.
unsafe impl Encode for CMTime {
    const ENCODING: Encoding =
        Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CMTimeRange {
    start: CMTime,
    duration: CMTime,
}

// SAFETY: the layout and encoding of CoreMedia's CMTimeRange.
unsafe impl Encode for CMTimeRange {
    const ENCODING: Encoding = Encoding::Struct("?", &[CMTime::ENCODING, CMTime::ENCODING]);
}

impl CMTime {
    fn secs(self) -> f64 {
        self.value as f64 / f64::from(self.timescale.max(1))
    }

    fn seconds(s: f64) -> Self {
        Self { value: (s * 1000.0) as i64, timescale: 1000, flags: 1, epoch: 0 }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; no Drop.
    #[unsafe(super(NSObject))]
    #[name = "SecoussePlaylistLoader"]
    struct Loader;

    impl Loader {
        /// AVPlayer asks for a `secousse-hls:` URL: the media playlist, rewritten.
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn should_wait(&self, _loader: &AnyObject, request: &AnyObject) -> Bool {
            // SAFETY: AVAssetResourceLoadingRequest's documented API, on our queue.
            unsafe { load_playlist(request) };
            Bool::YES
        }
    }
);

/// Fetches the real playlist named in the URL and answers the request with it.
unsafe fn load_playlist(request: &AnyObject) {
    // SAFETY: AVAssetResourceLoadingRequest.request is an NSURLRequest.
    let ns_request: Retained<AnyObject> = unsafe { msg_send![request, request] };
    // SAFETY: NSURLRequest.URL is an optional NSURL.
    let url: Option<Retained<AnyObject>> = unsafe { msg_send![&*ns_request, URL] };
    // SAFETY: NSURL.absoluteString is an optional NSString.
    let absolute: Option<Retained<NSString>> = url.and_then(|u| unsafe { msg_send![&*u, absoluteString] });
    let absolute = absolute.map(|s| s.to_string()).unwrap_or_default();
    let real = absolute
        .split_once("?u=")
        .and_then(|(_, u)| urlencoding::decode(u).ok())
        .map(|u| u.into_owned());
    let body = real.ok_or("no upstream URL".into()).and_then(|u| fetch_playlist(&u));
    match body {
        // SAFETY: the loading request's documented API, answered once, on the
        // loader's queue that called us.
        Ok(text) => unsafe {
            let info: Option<Retained<AnyObject>> = msg_send![request, contentInformationRequest];
            if let Some(info) = info {
                let _: () = msg_send![&*info, setContentType: &*NSString::from_str("public.m3u-playlist")];
                let _: () = msg_send![&*info, setContentLength: text.len() as i64];
                let _: () = msg_send![&*info, setByteRangeAccessSupported: false];
            }
            let data_class = AnyClass::get(c"NSData").expect("Foundation has NSData");
            let data: Retained<AnyObject> =
                msg_send![data_class, dataWithBytes: text.as_ptr().cast::<c_void>(), length: text.len()];
            let data_request: Option<Retained<AnyObject>> = msg_send![request, dataRequest];
            if let Some(dr) = data_request {
                let _: () = msg_send![&*dr, respondWithData: &*data];
            }
            let _: () = msg_send![request, finishLoading];
        },
        // SAFETY: as above, finished once with an error.
        Err(e) => unsafe {
            log::warn!("playlist {absolute}: {e}");
            let error_class = AnyClass::get(c"NSError").expect("Foundation has NSError");
            let domain = NSString::from_str("SecousseHLS");
            let error: Retained<AnyObject> =
                msg_send![error_class, errorWithDomain: &*domain, code: -1isize, userInfo: std::ptr::null::<AnyObject>()];
            let _: () = msg_send![request, finishLoadingWithError: &*error];
        },
    }
}

fn fetch_playlist(url: &str) -> Result<String, twitch::Error> {
    let text = ureq::get(url)
        .header("User-Agent", twitch::CHROME_UA)
        .call()?
        .body_mut()
        .read_to_string()?;
    Ok(promote_prefetch(&text))
}

/// `#EXT-X-TWITCH-PREFETCH:url` → `#EXTINF:<last duration>,live` + `url`.
/// Twitch also declares a 5 s target duration for its 2 s segments, and
/// players stay 3 target durations from the end: state the real one.
fn promote_prefetch(text: &str) -> String {
    let longest = text
        .lines()
        .filter_map(|l| l.strip_prefix("#EXTINF:"))
        .filter_map(|r| r.split(',').next()?.parse::<f64>().ok())
        .fold(0.0_f64, f64::max);
    let mut out = String::with_capacity(text.len() + 256);
    let mut duration = "2.000".to_owned();
    for line in text.lines() {
        if line.starts_with("#EXT-X-TARGETDURATION:") && longest > 0.0 && std::env::var_os("SECOUSSE_KEEP_TARGET").is_none() {
            let target = std::env::var("SECOUSSE_TD").ok().and_then(|t| t.parse::<u64>().ok()).unwrap_or(longest.ceil() as u64);
            out.push_str(&format!("#EXT-X-TARGETDURATION:{target}\n"));
            if let Ok(hold) = std::env::var("SECOUSSE_HOLDBACK") {
                out.push_str(&format!("#EXT-X-SERVER-CONTROL:HOLD-BACK={hold}\n"));
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            duration = rest.split(',').next().unwrap_or("2.000").to_owned();
        } else if let Some(url) = line.strip_prefix("#EXT-X-TWITCH-PREFETCH:") {
            out.push_str(&format!("#EXTINF:{duration},live\n{url}\n"));
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

unsafe extern "C" {
    static _dispatch_main_q: u8;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: unsafe extern "C" fn(*mut c_void));
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut AnyObject;
}

type Job = Box<dyn FnOnce() + Send>;

/// Runs `f` on the main thread, later.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    unsafe extern "C" fn run(ctx: *mut c_void) {
        // SAFETY: made below, run once.
        let job = unsafe { Box::from_raw(ctx.cast::<Job>()) };
        job();
    }
    let job: Box<Job> = Box::new(Box::new(f));
    // SAFETY: the main queue runs `run` once, which frees the job.
    unsafe { dispatch_async_f((&raw const _dispatch_main_q).cast(), Box::into_raw(job).cast(), run) };
}

/// AVFoundation objects, only touched on the main thread.
struct Av {
    player: Retained<AnyObject>,
    loader: Retained<Loader>,
    queue: *mut AnyObject,
    alive: AtomicBool,
    generation: AtomicU64,
}

// SAFETY: moved between threads only to be used on the main thread.
unsafe impl Send for Av {}
// SAFETY: as above; only atomics are read off the main thread.
unsafe impl Sync for Av {}

struct AvPlayer {
    view: Retained<AnyObject>,
    av: Arc<Av>,
    context: ComponentContext,
    channel: Option<String>,
    quality: Option<String>,
}

pub fn register(components: &Components) {
    components.register(
        crate::player::NAME,
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> { Box::new(AvPlayer::new(context)) }),
    );
}

impl AvPlayer {
    fn new(context: ComponentContext) -> Self {
        // SAFETY: AppKit and AVFoundation's documented API, on the main thread.
        let (view, player) = unsafe {
            let player: Retained<AnyObject> = msg_send![AnyClass::get(c"AVPlayer").expect("AVFoundation"), new];
            if std::env::var_os("SECOUSSE_NO_WAIT").is_some() {
                let _: () = msg_send![&*player, setAutomaticallyWaitsToMinimizeStalling: false];
            }
            if std::env::var_os("SECOUSSE_MUTE").is_some() {
                let _: () = msg_send![&*player, setMuted: true];
            }
            let layer: Retained<AnyObject> =
                msg_send![AnyClass::get(c"AVPlayerLayer").expect("AVFoundation"), playerLayerWithPlayer: &*player];
            let view: Allocated<AnyObject> = msg_send![AnyClass::get(c"NSView").expect("AppKit"), alloc];
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(16.0, 9.0));
            let view: Retained<AnyObject> = msg_send![view, initWithFrame: frame];
            // A layer-hosting view: the player layer is the view's own layer.
            if let Ok(filter) = std::env::var("SECOUSSE_FILTER") {
                let f = nsh_platform_macos::objc2_foundation::NSString::from_str(&filter);
                let _: () = msg_send![&*layer, setMinificationFilter: &*f];
                let _: () = msg_send![&*layer, setMagnificationFilter: &*f];
            }
            let _: () = msg_send![&*view, setLayer: &*layer];
            let _: () = msg_send![&*view, setWantsLayer: true];
            (view, player)
        };
        // SAFETY: `new` on our NSObject subclass, which has no init of its own.
        let loader: Retained<Loader> = unsafe { msg_send![Loader::class(), new] };
        // SAFETY: a serial queue for the loader's callbacks; never freed (one per player).
        let queue = unsafe { dispatch_queue_create(c"secousse.playlist".as_ptr(), std::ptr::null()) };
        let av = Arc::new(Av { player, loader, queue, alive: AtomicBool::new(true), generation: AtomicU64::new(0) });
        start_stats(av.clone(), context.clone());
        Self { view, av, context, channel: None, quality: None }
    }

    fn load(&self) {
        let Some(channel) = self.channel.clone().filter(|c| !c.is_empty()) else { return };
        let quality = self.quality.clone();
        let av = self.av.clone();
        let context = self.context.clone();
        let generation = av.generation.fetch_add(1, Ordering::SeqCst) + 1;
        context.emit("status", json!({ "text": format!("Loading {channel}…") }));
        std::thread::spawn(move || {
            let variants = match twitch::variants(&channel) {
                Ok(v) => v,
                Err(e) => return context.emit("status", json!({ "text": e.to_string() })),
            };
            let variant = quality
                .and_then(|q| variants.iter().find(|v| v.name == q).cloned())
                .unwrap_or_else(|| variants[0].clone());
            let url = format!("{SCHEME}://media/playlist.m3u8?u={}", urlencoding::encode(&variant.url));
            context.emit("status", json!({ "text": format!("{channel} · {} · AVPlayer", variant.name) }));
            on_main(move || {
                if av.generation.load(Ordering::SeqCst) != generation || !av.alive.load(Ordering::SeqCst) {
                    return;
                }
                // SAFETY: AVFoundation's documented API, on the main thread.
                unsafe { start_item(&av, &url) };
            });
        });
    }
}

unsafe fn start_item(av: &Av, url: &str) {
    let offset: f64 = std::env::var("SECOUSSE_OFFSET").ok().and_then(|o| o.parse().ok()).unwrap_or(3.0);
    // SAFETY: Foundation and AVFoundation's documented API, on the main
    // thread (the caller's contract).
    unsafe {
        let ns_url: Retained<AnyObject> =
            msg_send![AnyClass::get(c"NSURL").expect("Foundation"), URLWithString: &*NSString::from_str(url)];
        let asset: Retained<AnyObject> = msg_send![
            AnyClass::get(c"AVURLAsset").expect("AVFoundation"),
            URLAssetWithURL: &*ns_url,
            options: std::ptr::null::<AnyObject>()
        ];
        let loader: Retained<AnyObject> = msg_send![&*asset, resourceLoader];
        let _: () = msg_send![&*loader, setDelegate: &*av.loader, queue: av.queue];
        let item: Retained<AnyObject> =
            msg_send![AnyClass::get(c"AVPlayerItem").expect("AVFoundation"), playerItemWithAsset: &*asset];
        // Sit `offset` seconds behind the playlist's end and let AVPlayer adjust
        // its rate to stay there.
        if std::env::var_os("SECOUSSE_NO_OFFSET").is_none() {
            let _: () = msg_send![&*item, setConfiguredTimeOffsetFromLive: CMTime::seconds(offset)];
            // Our own catch-up (SECOUSSE_TARGET) steers the rate instead.
            let preserve = std::env::var_os("SECOUSSE_TARGET").is_none();
            let _: () = msg_send![&*item, setAutomaticallyPreservesTimeOffsetFromLive: preserve];
        }
        if let Some(b) = std::env::var("SECOUSSE_FORWARD").ok().and_then(|b| b.parse::<f64>().ok()) {
            let _: () = msg_send![&*item, setPreferredForwardBufferDuration: b];
        }
        let _: () = msg_send![&*av.player, replaceCurrentItemWithPlayerItem: &*item];
        let _: () = msg_send![&*av.player, play];
    }
}

impl NativeComponent for AvPlayer {
    fn view(&self) -> Retained<NSView> {
        // SAFETY: `new` made an NSView.
        unsafe { Retained::cast_unchecked(self.view.clone()) }
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        if name == "muted" {
            let on = value.and_then(JsonValue::as_bool).unwrap_or(false);
            // SAFETY: main thread.
            unsafe { let _: () = msg_send![&*self.av.player, setMuted: on]; }
            return;
        }
        let value = value.and_then(|v| v.as_str()).map(str::to_owned);
        match name {
            "channel" => self.channel = value,
            "quality" => self.quality = value,
            _ => return,
        }
        self.load();
    }

    fn command(&mut self, name: &str, _args: &JsonValue) {
        if name == "reload" {
            self.load();
        }
    }
}

impl Drop for AvPlayer {
    fn drop(&mut self) {
        self.av.alive.store(false, Ordering::SeqCst);
        // SAFETY: main thread.
        unsafe {
            let _: () = msg_send![&*self.av.player, pause];
            let _: () = msg_send![&*self.av.player, replaceCurrentItemWithPlayerItem: std::ptr::null::<AnyObject>()];
        }
    }
}

/// Every half second, on the main thread: latency from `currentDate`, and
/// AVPlayer's own counters, as a `stats` event.
fn start_stats(av: Arc<Av>, context: ComponentContext) {
    std::thread::spawn(move || {
        while av.alive.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(500));
            let av = av.clone();
            let context = context.clone();
            on_main(move || {
                if !av.alive.load(Ordering::SeqCst) {
                    return;
                }
                // SAFETY: AVFoundation's documented API, on the main thread.
                let stats = unsafe { read_stats(&av.player) };
                // Our catch-up, as with mpv: a little faster while behind the target.
                if let (Some(target), Some(latency)) = (
                    std::env::var("SECOUSSE_TARGET").ok().and_then(|t| t.parse::<f64>().ok()),
                    stats["latency"].as_f64(),
                ) {
                    let ahead = stats["ahead"].as_f64().unwrap_or(0.0);
                    let rate: f32 = if latency > target + 0.15 && ahead > 1.2 { 1.05 } else { 1.0 };
                    // SAFETY: main thread.
                    unsafe {
                        let now: f32 = msg_send![&*av.player, rate];
                        if (now - rate).abs() > 0.001 {
                            // Also resumes a player that paused itself.
                            let _: () = msg_send![&*av.player, setRate: rate];
                        }
                    }
                }
                log::info!("stats {stats}");
                context.emit("stats", stats);
            });
        }
    });
}

unsafe fn read_stats(player: &AnyObject) -> JsonValue {
    // SAFETY: AVPlayer and AVPlayerItem getters, on the main thread (the
    // caller's contract); every optional result is checked.
    unsafe {
        let item: Option<Retained<AnyObject>> = msg_send![player, currentItem];
        let Some(item) = item else { return json!({}) };
        let date: Option<Retained<AnyObject>> = msg_send![&*item, currentDate];
        let latency = date.map(|d| {
            let t: f64 = msg_send![&*d, timeIntervalSince1970];
            now_ms() / 1000.0 - t
        });
        let size: NSSize = msg_send![&*item, presentationSize];
        let rate: f32 = msg_send![player, rate];
        let now: CMTime = msg_send![&*item, currentTime];
        let position = now.secs();
        let log: Option<Retained<AnyObject>> = msg_send![&*item, accessLog];
        let (mut dropped, mut bitrate, mut stalls) = (None, None, None);
        if let Some(log) = log {
            let events: Retained<AnyObject> = msg_send![&*log, events];
            let last: Option<Retained<AnyObject>> = msg_send![&*events, lastObject];
            if let Some(e) = last {
                let d: isize = msg_send![&*e, numberOfDroppedVideoFrames];
                let b: f64 = msg_send![&*e, indicatedBitrate];
                let s: isize = msg_send![&*e, numberOfStalls];
                (dropped, bitrate, stalls) = (Some(d), Some(b), Some(s));
            }
        }
        let control: isize = msg_send![player, timeControlStatus];
        let reason: Option<Retained<NSString>> = msg_send![player, reasonForWaitingToPlay];
        let status: isize = msg_send![&*item, status];
        let ranges: Retained<AnyObject> = msg_send![&*item, loadedTimeRanges];
        let n_ranges: usize = msg_send![&*ranges, count];
        let last: Option<Retained<AnyObject>> = msg_send![&*ranges, lastObject];
        let ahead = last.map(|v| {
            let r: CMTimeRange = msg_send![&*v, CMTimeRangeValue];
            r.start.secs() + r.duration.secs() - position
        });
        let likely: bool = msg_send![&*item, isPlaybackLikelyToKeepUp];
        let error: Option<Retained<AnyObject>> = msg_send![&*item, error];
        let error = error.map(|e| {
            let d: Retained<NSString> = msg_send![&*e, localizedDescription];
            d.to_string()
        });
        json!({
            "latency": latency,
            "width": format!("{}", size.width as i64),
            "height": format!("{}", size.height as i64),
            "rate": rate,
            "position": position,
            "ahead": ahead,
            "dropped": dropped.map(|d| d.to_string()),
            "decoderDropped": "-",
            "stalls": stalls,
            "bitrate": bitrate.map(|b| format!("{b}")),
            "hwdec": "AVPlayer",
            "error": error,
            "control": control,
            "waiting": reason.map(|r| r.to_string()),
            "status": status,
            "ranges": n_ranges,
            "keepUp": likely,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn promotes_prefetch_lines() {
        let text = "#EXTM3U\n#EXTINF:2.000,live\nhttps://a/1.mp4\n#EXT-X-TWITCH-PREFETCH:https://a/2.mp4\n";
        assert_eq!(
            super::promote_prefetch(text),
            "#EXTM3U\n#EXTINF:2.000,live\nhttps://a/1.mp4\n#EXTINF:2.000,live\nhttps://a/2.mp4\n"
        );
    }
}
