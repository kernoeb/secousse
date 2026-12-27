//! The picture and the sound on Android, as `av.rs` on macOS: `MediaCodec`
//! draws the pictures straight on a `SurfaceView`, and `AudioTrack` plays the
//! sound, which our clock follows.
#![allow(clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::cast_sign_loss, reason = "times and sample counts, far from the limits")]
#![allow(clippy::unused_self, clippy::unnecessary_wraps, reason = "the same calls as the other systems' players")]

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ndk::media::media_codec::{DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection, OutputBuffer};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;
use nsh::ComponentContext;
use nsh::jni::objects::{GlobalRef, JObject, JObjectArray, JValue};
use nsh::jni::{JNIEnv, JavaVM};
use nsh::proxy::{self, Proxy};
use nsh::receiver::{self, Receiver};

pub use super::es::Format;
use super::es::{annex_b, specific_config};
use crate::demux::Frame;

type Jni<T> = nsh::jni::errors::Result<T>;
type Result<T> = std::result::Result<T, String>;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `System.nanoTime`'s clock, which the screen and the sound are timed on.
fn nanos() -> i64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec * 1_000_000_000 + t.tv_nsec
}

fn seconds(nanos: i64) -> f64 {
    nanos as f64 / 1e9
}

fn micros(seconds: f64) -> i64 {
    (seconds * 1e6).round() as i64
}

/// Runs `f` where the last reference to a player may be dropped: on any
/// thread Java knows, as it holds views.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    let _ = nsh::with_env(|_| {
        f();
        Ok(())
    });
}

/// `work`, then `inner` let go, on a thread Java knows.
fn attached(inner: Arc<Inner>, work: fn(&Arc<Inner>)) {
    let _ = nsh::with_env(|_| {
        work(&inner);
        drop(inner);
        Ok(())
    });
}

/// The system's decoders open at once.
pub fn ready() -> bool {
    true
}

pub fn warm_up() {}

/// Our time at `at`, running at `rate` from there.
#[derive(Clone, Copy, Debug, Default)]
struct Clock {
    media: f64,
    at: i64,
    rate: f64,
    /// Stands still until the sound is heard, or until this time.
    waits: Option<i64>,
}

impl Clock {
    fn now(&self, nanos: i64) -> f64 {
        if self.waits.is_some_and(|until| nanos < until) {
            return self.media;
        }
        let from = self.waits.unwrap_or(self.at);
        self.media + seconds(nanos - from) * self.rate
    }

    fn set_rate(&mut self, rate: f64, at: Option<f64>, nanos: i64) {
        let starts = self.rate <= 0.0 && rate > 0.0;
        let media = at.unwrap_or_else(|| self.now(nanos));
        *self = Self { media, at: nanos, rate, waits: starts.then_some(nanos + SOUND_WAIT) };
    }

    /// The sound was at `heard` at `nanos`: small gaps close bit by bit, so
    /// that the pictures keep an even pace.
    fn follow(&mut self, heard: f64, nanos: i64) {
        let ours = self.now(nanos);
        let gap = heard - ours;
        let step = if self.waits.is_some() || gap.abs() > 0.06 { gap } else { gap * 0.1 };
        *self = Self { media: ours + step, at: nanos, rate: self.rate, waits: None };
    }
}

/// How long a start waits for the sound before the pictures go alone.
const SOUND_WAIT: i64 = 700_000_000;

struct Unit {
    pts: f64,
    sync: bool,
    data: Vec<u8>,
}

/// The video's units, from the key frame the one on screen needs: a new
/// surface (the app comes back) decodes from there at once.
#[derive(Default)]
struct Pictures {
    units: VecDeque<Arc<Unit>>,
    /// The next one to decode.
    next: usize,
}

impl Pictures {
    fn take(&mut self) -> Option<Arc<Unit>> {
        let unit = self.units.get(self.next).cloned()?;
        self.next += 1;
        Some(unit)
    }

    /// Forgets what comes before the last key frame at or before `now`.
    fn trim(&mut self, now: f64) {
        let keep = self.units.iter().rposition(|u| u.sync && u.pts <= now).unwrap_or(0);
        self.units.drain(..keep);
        self.next = self.next.saturating_sub(keep);
    }

    fn end(&self) -> f64 {
        self.units.back().map_or(0.0, |u| u.pts)
    }
}

#[derive(Default)]
struct State {
    quit: bool,
    /// Counts the flushes.
    epoch: u64,
    clock: Clock,
    video: Pictures,
    audio: VecDeque<Unit>,
    audio_format: Option<(u32, u16)>,
    surface: Option<NativeWindow>,
    /// Counts the surfaces, and the one the decoder draws on.
    surface_id: u64,
    drawn_on: Option<u64>,
    volume: f32,
    muted: bool,
    shown: u32,
    error: Option<String>,
}

struct Inner {
    state: Mutex<State>,
    changed: Condvar,
    screen: Screen,
}

impl Inner {
    fn wait<'a>(&self, state: MutexGuard<'a, State>, at_most: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, at_most).unwrap_or_else(PoisonError::into_inner).0
    }
}

/// The views: a frame, and in its middle the picture at its own shape.
struct Screen {
    vm: JavaVM,
    frame: GlobalRef,
    surface_view: GlobalRef,
    /// The picture's shape, then the frame's size.
    fit: Mutex<((i32, i32), (i32, i32))>,
}

/// The largest size of `picture`'s shape in `room`.
fn fitted(picture: (i32, i32), room: (i32, i32)) -> (i32, i32) {
    let (pw, ph, rw, rh) = (i64::from(picture.0.max(1)), i64::from(picture.1.max(1)), i64::from(room.0), i64::from(room.1));
    let whole = |v: i64| i32::try_from(v).unwrap_or(0);
    if rw * ph <= rh * pw { (whole(rw), whole((rw * ph + pw / 2) / pw)) } else { (whole((rh * pw + ph / 2) / ph), whole(rh)) }
}

impl Screen {
    /// Gives the picture its place. Any thread: the views change on theirs.
    fn place(self: &Screen, inner: &Arc<Inner>) {
        let (picture, room) = *lock(&self.fit);
        if room.0 <= 0 || room.1 <= 0 {
            return;
        }
        let (w, h) = fitted(picture, room);
        let inner = Arc::clone(inner);
        let done = self.vm.attach_current_thread().map_err(text).and_then(|mut env| {
            env.with_local_frame(16, |env| {
                run_on(env, inner.screen.frame.clone(), move |env| {
                    const CENTER: i32 = 17;
                    let size = env.new_object("android/widget/FrameLayout$LayoutParams", "(III)V", &[JValue::Int(w), JValue::Int(h), JValue::Int(CENTER)])?;
                    env.call_method(inner.screen.surface_view.as_obj(), "setLayoutParams", "(Landroid/view/ViewGroup$LayoutParams;)V", &[JValue::Object(&size)])?;
                    Ok(())
                })
            })
            .map_err(text)
        });
        if let Err(e) = done {
            log::warn!("cannot place the picture: {e}");
        }
    }
}

/// Runs `f` once on the window's thread, after what it does now.
fn run_on(env: &mut JNIEnv<'_>, view: GlobalRef, f: impl Fn(&mut JNIEnv<'_>) -> Jni<()> + Send + Sync + 'static) -> Jni<()> {
    // The proxy lives in its own handler until it has run.
    let own: Arc<Mutex<Option<Proxy>>> = Arc::default();
    let held = Arc::clone(&own);
    let runnable = proxy::implement(env, &["java.lang.Runnable"], move |env, _, _| {
        let done = f(env);
        drop(lock(&held).take());
        done.map(|()| None)
    })?;
    let object = env.new_local_ref(runnable.as_obj())?;
    *lock(&own) = Some(runnable);
    env.call_method(view.as_obj(), "post", "(Ljava/lang/Runnable;)Z", &[JValue::Object(&object)])?;
    Ok(())
}

pub struct Output {
    inner: Arc<Inner>,
}

/// The component's side, on the window's thread.
pub struct Host {
    view: GlobalRef,
    surface_view: GlobalRef,
    focus: Option<Focus>,
    playing: bool,
    muted: bool,
    _listeners: Vec<Proxy>,
}

/// The right to play aloud: Android takes it back for a call or another app.
struct Focus {
    manager: GlobalRef,
    request: GlobalRef,
    /// Headphones going away.
    _noisy: Receiver,
    _listener: Proxy,
}

impl Focus {
    fn new(env: &mut JNIEnv<'_>, context: &ComponentContext) -> Jni<Self> {
        const GAIN: i32 = 1;
        // Only lower for a moment, as for a notification: the system does it.
        const DUCK: i32 = -3;
        let told = context.clone();
        let listener = proxy::implement(env, &["android.media.AudioManager$OnAudioFocusChangeListener"], move |env, _, args| {
            let boxed = env.get_object_array_element(args, 0)?;
            let change = env.call_method(&boxed, "intValue", "()I", &[])?.i()?;
            if change < 0 && change != DUCK {
                told.emit("interrupted", serde_json::Value::Null);
            }
            Ok(None)
        })?;
        let told = context.clone();
        let noisy = receiver::register(env, "android.media.AUDIO_BECOMING_NOISY", move |_, _| {
            told.emit("interrupted", serde_json::Value::Null);
            Ok(())
        })?;
        let builder = env.new_object("android/media/AudioFocusRequest$Builder", "(I)V", &[JValue::Int(GAIN)])?;
        env.call_method(
            &builder,
            "setOnAudioFocusChangeListener",
            "(Landroid/media/AudioManager$OnAudioFocusChangeListener;)Landroid/media/AudioFocusRequest$Builder;",
            &[JValue::Object(listener.as_obj())],
        )?;
        let attributes = attributes(env)?;
        env.call_method(&builder, "setAudioAttributes", "(Landroid/media/AudioAttributes;)Landroid/media/AudioFocusRequest$Builder;", &[JValue::Object(&attributes)])?;
        let request = env.call_method(&builder, "build", "()Landroid/media/AudioFocusRequest;", &[])?.l()?;
        let name = env.new_string("audio")?;
        let manager = env
            .call_method(context.android_context().as_obj(), "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&name)])?
            .l()?;
        Ok(Self { manager: env.new_global_ref(manager)?, request: env.new_global_ref(request)?, _noisy: noisy, _listener: listener })
    }

    fn hold(&self, env: &mut JNIEnv<'_>, on: bool) -> Jni<()> {
        let name = if on { "requestAudioFocus" } else { "abandonAudioFocusRequest" };
        env.call_method(self.manager.as_obj(), name, "(Landroid/media/AudioFocusRequest;)I", &[JValue::Object(self.request.as_obj())]).map(drop)
    }
}

/// What the sound is, for Android: a film's.
fn attributes<'e>(env: &mut JNIEnv<'e>) -> Jni<JObject<'e>> {
    const USAGE_MEDIA: i32 = 1;
    const CONTENT_MOVIE: i32 = 3;
    let builder = env.new_object("android/media/AudioAttributes$Builder", "()V", &[])?;
    for (name, value) in [("setUsage", USAGE_MEDIA), ("setContentType", CONTENT_MOVIE)] {
        env.call_method(&builder, name, "(I)Landroid/media/AudioAttributes$Builder;", &[JValue::Int(value)])?;
    }
    env.call_method(&builder, "build", "()Landroid/media/AudioAttributes;", &[])?.l()
}

impl Host {
    pub fn view(&self) -> &GlobalRef {
        &self.view
    }

    /// While a stream plays, the screen stays on and other apps are quiet.
    pub fn playing(&mut self, env: &mut JNIEnv<'_>, on: bool) {
        self.playing = on;
        self.hold(env);
        if let Err(e) = env.call_method(self.surface_view.as_obj(), "setKeepScreenOn", "(Z)V", &[JValue::Bool(on.into())])
        {
            log::warn!("cannot keep the screen on: {e}");
        }
    }

    pub fn muted(&mut self, env: &mut JNIEnv<'_>, on: bool) {
        self.muted = on;
        self.hold(env);
    }

    /// A muted stream leaves the other apps their sound.
    fn hold(&self, env: &mut JNIEnv<'_>) {
        if let Some(focus) = &self.focus
            && let Err(e) = focus.hold(env, self.playing && !self.muted)
        {
            log::warn!("cannot ask for the sound: {e}");
        }
    }
}

impl Output {
    #[allow(clippy::panic, reason = "NSH catches it and shows an empty view")]
    pub fn new(context: &ComponentContext) -> (Self, Host) {
        Self::open(context).unwrap_or_else(|e| panic!("no player view: {e}"))
    }

    fn open(context: &ComponentContext) -> Jni<(Self, Host)> {
        context.with_env(|env| {
            let ctx = context.android_context().as_obj();
            let frame = env.new_object("android/widget/FrameLayout", "(Landroid/content/Context;)V", &[JValue::Object(ctx)])?;
            let surface_view = env.new_object("android/view/SurfaceView", "(Landroid/content/Context;)V", &[JValue::Object(ctx)])?;
            env.call_method(&frame, "addView", "(Landroid/view/View;)V", &[JValue::Object(&surface_view)])?;
            let inner = Arc::new(Inner {
                state: Mutex::new(State { volume: 1.0, ..State::default() }),
                changed: Condvar::new(),
                screen: Screen {
                    vm: env.get_java_vm()?,
                    frame: env.new_global_ref(&frame)?,
                    surface_view: env.new_global_ref(&surface_view)?,
                    fit: Mutex::new(((16, 9), (0, 0))),
                },
            });
            let holder = env.call_method(&surface_view, "getHolder", "()Landroid/view/SurfaceHolder;", &[])?.l()?;
            let heard = Arc::downgrade(&inner);
            let surfaces = proxy::implement(env, &["android.view.SurfaceHolder$Callback"], move |env, method, args| {
                if let Some(inner) = heard.upgrade() {
                    surface_changed(env, &inner, method, args)?;
                }
                Ok(None)
            })?;
            env.call_method(&holder, "addCallback", "(Landroid/view/SurfaceHolder$Callback;)V", &[JValue::Object(surfaces.as_obj())])?;
            let heard = Arc::downgrade(&inner);
            let sizes = proxy::implement(env, &["android.view.View$OnLayoutChangeListener"], move |env, _, args| {
                let Some(inner) = heard.upgrade() else { return Ok(None) };
                let mut side = |i: i32| -> Jni<i32> {
                    let boxed = env.get_object_array_element(args, i)?;
                    env.call_method(&boxed, "intValue", "()I", &[])?.i()
                };
                // The view, then its left, top, right and bottom.
                let room = (side(3)? - side(1)?, side(4)? - side(2)?);
                let changed = std::mem::replace(&mut lock(&inner.screen.fit).1, room) != room;
                if changed {
                    inner.screen.place(&inner);
                }
                Ok(None)
            })?;
            env.call_method(&frame, "addOnLayoutChangeListener", "(Landroid/view/View$OnLayoutChangeListener;)V", &[JValue::Object(sizes.as_obj())])?;
            let focus = Focus::new(env, context).inspect_err(|e| log::warn!("no sound focus: {e}")).ok();
            let host = Host {
                view: inner.screen.frame.clone(),
                surface_view: inner.screen.surface_view.clone(),
                focus,
                playing: false,
                // Until its prop comes: a muted stream must not ask for the sound first.
                muted: true,
                _listeners: vec![surfaces, sizes],
            };
            for (name, work) in [("video", video_thread as fn(&Arc<Inner>)), ("sound", sound_thread)] {
                let inner = Arc::clone(&inner);
                if let Err(e) = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
                    // Java's views may be let go at its end.
                    attached(inner, work);
                }) {
                    log::error!("no {name} thread: {e}");
                }
            }
            Ok((Self { inner }, host))
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.inner.state)
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state());
        self.inner.changed.notify_all();
    }

    pub fn show(&self, frame: &Frame, format: &Format, shift: f64) {
        let Format::Video(sets) = format else { return };
        let unit = Arc::new(Unit { pts: frame.pts + shift, sync: frame.sync, data: annex_b(frame, sets) });
        self.change(|s| s.video.units.push_back(unit));
    }

    pub fn play(&self, frames: &[&Frame], format: &Format, shift: f64) {
        let Format::Audio { sample_rate, channels } = format else { return };
        self.change(|s| {
            s.audio_format = Some((*sample_rate, *channels));
            s.audio.extend(frames.iter().map(|f| Unit { pts: f.pts + shift, sync: true, data: f.data.clone() }));
        });
    }

    /// The decoders work ahead on their own.
    pub fn prepare(&self, _at: f64) {}

    pub fn flush(&self) {
        self.change(|s| {
            s.epoch += 1;
            s.video = Pictures::default();
            s.audio.clear();
            s.audio_format = None;
            s.error = None;
        });
    }

    pub fn clock(&self) -> f64 {
        self.state().clock.now(nanos())
    }

    pub fn rate(&self) -> f32 {
        self.state().clock.rate as f32
    }

    pub fn set_rate(&self, rate: f32, at: Option<f64>) {
        self.change(|s| s.clock.set_rate(f64::from(rate), at, nanos()));
    }

    pub fn set_muted(&self, on: bool) {
        self.change(|s| s.muted = on);
    }

    pub fn set_volume(&self, volume: f32) {
        self.change(|s| s.volume = volume);
    }

    pub fn failed(&self) -> bool {
        self.state().error.is_some()
    }

    pub fn needs_flush(&self) -> bool {
        false
    }

    pub fn error(&self) -> Option<String> {
        self.state().error.clone()
    }

    pub fn shown(&self) -> Option<u32> {
        Some(self.state().shown)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(focus) = &self.focus {
            let _ = nsh::with_env(|env| focus.hold(env, false));
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.change(|s| s.quit = true);
    }
}

fn surface_changed(env: &mut JNIEnv<'_>, inner: &Arc<Inner>, method: &str, args: &JObjectArray<'_>) -> Jni<()> {
    match method {
        "surfaceCreated" => {
            let holder = env.get_object_array_element(args, 0)?;
            let surface = env.call_method(&holder, "getSurface", "()Landroid/view/Surface;", &[])?.l()?;
            let window = window(env, &surface);
            let mut s = lock(&inner.state);
            s.surface = window;
            s.surface_id += 1;
        }
        "surfaceDestroyed" => {
            // Android takes the surface back when this returns: the decoder
            // must have let go of it.
            let mut s = lock(&inner.state);
            s.surface = None;
            inner.changed.notify_all();
            // By the time, not by the wake-ups: each frame that arrives is one.
            let until = Instant::now() + Duration::from_secs(1);
            while s.drawn_on.is_some() && Instant::now() < until {
                s = inner.wait(s, Duration::from_millis(20));
            }
        }
        _ => {}
    }
    inner.changed.notify_all();
    Ok(())
}

#[allow(unsafe_code, reason = "the only way from a Java `Surface` to the decoder's window")]
fn window(env: &JNIEnv<'_>, surface: &JObject<'_>) -> Option<NativeWindow> {
    // SAFETY: the env is this thread's, and `surface` a live `Surface`.
    unsafe { NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast()) }
}

/// Later than this, a picture is not worth showing, seconds.
const LATE: f64 = 0.04;
/// A picture goes to the screen this long before its time.
const AHEAD: f64 = 0.02;

fn open_video(surface: &NativeWindow) -> Result<MediaCodec> {
    let mut format = MediaFormat::new();
    format.set_str("mime", "video/avc");
    format.set_i32("width", 1920);
    format.set_i32("height", 1080);
    // Another quality goes on without a new decoder.
    format.set_i32("max-width", 1920);
    format.set_i32("max-height", 1080);
    format.set_i32("priority", 0);
    format.set_i32("low-latency", 1);
    let codec = MediaCodec::from_decoder_type("video/avc").ok_or("no H.264 decoder")?;
    codec.configure(&format, Some(surface), MediaCodecDirection::Decoder).map_err(text)?;
    codec.start().map_err(text)?;
    Ok(codec)
}

/// One decoder's work, on one surface.
struct Pictured<'c> {
    codec: &'c MediaCodec,
    /// Decoded and not shown yet, with its time.
    held: Option<(OutputBuffer<'c>, f64)>,
    input: Option<Arc<Unit>>,
    /// When the last picture was shown, on `nanos`.
    last: i64,
    any: bool,
}

impl Pictured<'_> {
    fn flush(&mut self) -> Result<()> {
        self.held = None;
        self.input = None;
        self.any = false;
        self.codec.flush().map_err(text)
    }

    /// Hands the decoder what it takes. True when it took something.
    fn feed(&mut self, inner: &Inner, epoch: u64) -> Result<bool> {
        if self.input.is_none() {
            let mut s = lock(&inner.state);
            // After a flush the key frame waits for the decoder's own.
            self.input = if s.epoch == epoch { s.video.take() } else { None };
        }
        let Some(unit) = &self.input else { return Ok(false) };
        let took = put(self.codec, &unit.data, unit.pts)?;
        if took {
            self.input = None;
        }
        Ok(took)
    }

    /// Shows the picture in hand once it is time. Returns how long to wait.
    fn show(&mut self, inner: &Inner) -> Result<Option<Duration>> {
        let Some(pts) = self.held.as_ref().map(|(_, pts)| *pts) else { return Ok(None) };
        let now = nanos();
        let clock = lock(&inner.state).clock;
        let due = pts - clock.now(now);
        // The first one shows before the start: better than a black screen.
        let first = !self.any && due < 1.0;
        if !first && (due > AHEAD || clock.rate <= 0.0) {
            // Paused, its time does not come closer.
            let wait = if clock.rate > 0.0 { (due - AHEAD).clamp(0.001, 0.02) } else { 0.02 };
            return Ok(Some(Duration::from_secs_f64(wait)));
        }
        let Some((buffer, _)) = self.held.take() else { return Ok(None) };
        // Some must pass, or a phone always late would show nothing.
        if !first && due < -LATE && seconds(now - self.last) < 0.25 {
            self.codec.release_output_buffer(buffer, false).map_err(text)?;
            return Ok(Some(Duration::ZERO));
        }
        let at = if first { now } else { now + (due.max(0.0) / clock.rate * 1e9) as i64 };
        self.codec.release_output_buffer_at_time(buffer, at).map_err(text)?;
        self.last = now;
        self.any = true;
        lock(&inner.state).shown += 1;
        Ok(Some(Duration::ZERO))
    }

    /// Takes the next decoded picture, if there is one.
    fn next(&mut self, inner: &Arc<Inner>) -> Result<()> {
        if self.held.is_some() {
            return Ok(());
        }
        match self.codec.dequeue_output_buffer(Duration::from_millis(4)).map_err(text)? {
            DequeuedOutputBufferInfoResult::Buffer(b) => {
                let pts = b.info().presentation_time_us() as f64 / 1e6;
                self.held = Some((b, pts));
            }
            DequeuedOutputBufferInfoResult::OutputFormatChanged => {
                let f = self.codec.output_format();
                let crop = |a: &str, b: &str| f.i32(b).zip(f.i32(a)).map(|(b, a)| b - a + 1);
                let size = (crop("crop-left", "crop-right").or(f.i32("width")), crop("crop-top", "crop-bottom").or(f.i32("height")));
                if let (Some(w), Some(h)) = size {
                    log::info!("video {w}x{h}");
                    let changed = std::mem::replace(&mut lock(&inner.screen.fit).0, (w, h)) != (w, h);
                    if changed {
                        inner.screen.place(inner);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Copies `data` in the decoder's next free buffer. False when it has none.
fn put(codec: &MediaCodec, data: &[u8], pts: f64) -> Result<bool> {
    let DequeuedInputBufferResult::Buffer(mut buffer) = codec.dequeue_input_buffer(Duration::ZERO).map_err(text)? else { return Ok(false) };
    let room = buffer.buffer_mut();
    let fits = data.len().min(room.len());
    if fits < data.len() {
        log::warn!("a frame of {} bytes is cut to {fits}", data.len());
    }
    for (to, from) in room.iter_mut().zip(data) {
        to.write(*from);
    }
    codec.queue_input_buffer(buffer, 0, fits, u64::try_from(micros(pts)).unwrap_or(0), 0).map_err(text)?;
    Ok(true)
}

/// Shows pictures on the surface `id` until it goes. False to end the thread.
fn show_on(inner: &Arc<Inner>, codec: &MediaCodec, id: u64, mut epoch: u64) -> Result<bool> {
    let mut on = Pictured { codec, held: None, input: None, last: 0, any: false };
    loop {
        let flushed = {
            let mut s = lock(&inner.state);
            if s.quit {
                return Ok(false);
            }
            if s.surface.is_none() || s.surface_id != id {
                return Ok(true);
            }
            let now = s.clock.now(nanos());
            s.video.trim(now);
            std::mem::replace(&mut epoch, s.epoch) != s.epoch
        };
        if flushed {
            on.flush()?;
        }
        while on.feed(inner, epoch)? {}
        on.next(inner)?;
        let wait = match on.show(inner)? {
            Some(wait) => wait,
            // Nothing decoded, and nothing to decode: waits for frames.
            None if on.input.is_none() => Duration::from_millis(10),
            None => Duration::ZERO,
        };
        let s = lock(&inner.state);
        if !wait.is_zero() && !s.quit && s.epoch == epoch && s.surface_id == id && s.surface.is_some() {
            drop(inner.wait(s, wait));
        }
    }
}

fn video_thread(inner: &Arc<Inner>) {
    loop {
        let (surface, id, epoch) = {
            let mut s = lock(&inner.state);
            if s.quit {
                return;
            }
            let now = s.clock.now(nanos());
            s.video.trim(now);
            // Without a surface, only the sound plays. After an error, the
            // player flushes.
            let Some(surface) = s.surface.clone().filter(|_| s.error.is_none() && !s.video.units.is_empty()) else {
                drop(inner.wait(s, Duration::from_millis(500)));
                continue;
            };
            s.drawn_on = Some(s.surface_id);
            s.video.next = 0;
            (surface, s.surface_id, s.epoch)
        };
        let done = open_video(&surface).and_then(|codec| {
            let done = show_on(inner, &codec, id, epoch);
            let _ = codec.stop();
            done
        });
        drop(surface);
        lock(&inner.state).drawn_on = None;
        inner.changed.notify_all();
        match done {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                // The surface may be going: the next one starts afresh.
                let mut s = lock(&inner.state);
                if s.surface.is_some() && s.surface_id == id {
                    s.error = Some(e);
                }
            }
        }
    }
}

/// Decoded sound: its time, its samples, and those already written.
struct Pcm {
    pts: f64,
    samples: Vec<i16>,
}

/// An `AudioTrack` and the time of what it plays.
struct Track {
    object: GlobalRef,
    rate: u32,
    channels: usize,
    /// Our time at its first sample.
    origin: f64,
    /// Samples written, per channel.
    written: i64,
    speed: f64,
    playing: bool,
    /// When it last started: what it says of before is stale.
    since: i64,
    volume: Option<f32>,
}

impl Track {
    fn new(env: &mut JNIEnv<'_>, rate: u32, channels: usize, origin: f64) -> Jni<Self> {
        const PCM_16: i32 = 2;
        const STREAM: i32 = 1;
        let mask = if channels == 1 { 4 } else { 12 };
        let hz = i32::try_from(rate).unwrap_or(48_000);
        let attributes = attributes(env)?;
        let format = env.new_object("android/media/AudioFormat$Builder", "()V", &[])?;
        for (name, value) in [("setEncoding", PCM_16), ("setSampleRate", hz), ("setChannelMask", mask)] {
            env.call_method(&format, name, "(I)Landroid/media/AudioFormat$Builder;", &[JValue::Int(value)])?;
        }
        let format = env.call_method(&format, "build", "()Landroid/media/AudioFormat;", &[])?.l()?;
        let least = env.call_static_method("android/media/AudioTrack", "getMinBufferSize", "(III)I", &[JValue::Int(hz), JValue::Int(mask), JValue::Int(PCM_16)])?.i()?;
        // About 0.3 s: few wake-ups, and a new speed is soon heard.
        let bytes = (hz * i32::try_from(channels).unwrap_or(2) * 2 * 3 / 10).max(least * 2);
        let object = env.new_object(
            "android/media/AudioTrack",
            "(Landroid/media/AudioAttributes;Landroid/media/AudioFormat;III)V",
            &[JValue::Object(&attributes), JValue::Object(&format), JValue::Int(bytes), JValue::Int(STREAM), JValue::Int(0)],
        )?;
        Ok(Self { object: env.new_global_ref(object)?, rate, channels, origin, written: 0, speed: 1.0, playing: false, since: 0, volume: None })
    }

    fn call(&self, env: &mut JNIEnv<'_>, name: &str) -> Jni<()> {
        env.call_method(self.object.as_obj(), name, "()V", &[]).map(drop)
    }

    /// The time after the last sample written.
    fn end(&self) -> f64 {
        self.origin + self.written as f64 / f64::from(self.rate)
    }

    fn set_speed(&mut self, env: &mut JNIEnv<'_>, speed: f64) -> Jni<()> {
        if (self.speed - speed).abs() < 0.001 {
            return Ok(());
        }
        let params = env.new_object("android/media/PlaybackParams", "()V", &[])?;
        env.call_method(&params, "setSpeed", "(F)Landroid/media/PlaybackParams;", &[JValue::Float(speed as f32)])?;
        env.call_method(self.object.as_obj(), "setPlaybackParams", "(Landroid/media/PlaybackParams;)V", &[JValue::Object(&params)])?;
        self.speed = speed;
        Ok(())
    }

    fn set_playing(&mut self, env: &mut JNIEnv<'_>, on: bool) -> Jni<()> {
        if self.playing != on {
            self.call(env, if on { "play" } else { "pause" })?;
            self.playing = on;
            self.since = nanos();
        }
        Ok(())
    }

    fn set_volume(&mut self, env: &mut JNIEnv<'_>, volume: f32) -> Jni<()> {
        if self.volume != Some(volume) {
            env.call_method(self.object.as_obj(), "setVolume", "(F)I", &[JValue::Float(volume)])?;
            self.volume = Some(volume);
        }
        Ok(())
    }

    /// Writes what fits. Returns the samples taken, all channels.
    fn write(&mut self, env: &mut JNIEnv<'_>, samples: &[i16]) -> Result<usize> {
        const NON_BLOCKING: i32 = 1;
        let count = i32::try_from(samples.len()).map_err(text)?;
        let array = env.new_short_array(count).map_err(text)?;
        env.set_short_array_region(&array, 0, samples).map_err(text)?;
        let took = env
            .call_method(self.object.as_obj(), "write", "([SIII)I", &[JValue::Object(&array), JValue::Int(0), JValue::Int(count), JValue::Int(NON_BLOCKING)])
            .and_then(|v| v.i())
            .map_err(text)?;
        // Negative: the output died, as when headphones go.
        let took = usize::try_from(took).map_err(|_| format!("the sound output refuses: {took}"))?;
        self.written += i64::try_from(took / self.channels.max(1)).unwrap_or(0);
        Ok(took)
    }

    /// Our time of what is heard now, when the system knows.
    fn heard(&self, env: &mut JNIEnv<'_>) -> Jni<Option<(f64, i64)>> {
        let stamp = env.new_object("android/media/AudioTimestamp", "()V", &[])?;
        if !env.call_method(self.object.as_obj(), "getTimestamp", "(Landroid/media/AudioTimestamp;)Z", &[JValue::Object(&stamp)])?.z()? {
            return Ok(None);
        }
        let frames = env.get_field(&stamp, "framePosition", "J")?.j()?;
        let at = env.get_field(&stamp, "nanoTime", "J")?.j()?;
        Ok((frames > 0 && at >= self.since).then(|| (self.origin + frames as f64 / f64::from(self.rate), at)))
    }
}

/// What to write so that `pcm` is heard at its time, after what is written up
/// to `end`: silence before it, or less of it.
fn aligned(pcm: Pcm, end: f64, rate: u32, channels: usize, slack: f64) -> Vec<i16> {
    let gap = pcm.pts - end;
    if gap.abs() <= slack {
        return pcm.samples;
    }
    // A longer hole comes back at the next piece.
    let count = (gap.abs().min(1.0) * f64::from(rate)).round() as usize * channels;
    if gap < 0.0 {
        return pcm.samples.get(count..).unwrap_or_default().to_vec();
    }
    let mut out = vec![0; count];
    out.extend(pcm.samples);
    out
}

struct Sound {
    codec: Option<(MediaCodec, (u32, u16))>,
    /// Decoded, in order.
    pcm: VecDeque<Pcm>,
    /// Aligned, not taken by the track yet.
    ready: Vec<i16>,
    /// What the decoder really gives: its rate and channels.
    format: (u32, usize),
    track: Option<Track>,
    measured: i64,
}

/// Sound decoded ahead of the track, seconds.
const DECODED: f64 = 0.5;

impl Sound {
    fn new() -> Self {
        Self { codec: None, pcm: VecDeque::new(), ready: Vec::new(), format: (0, 0), track: None, measured: 0 }
    }

    fn reset(&mut self, env: &mut JNIEnv<'_>) {
        if let Some(t) = self.track.take() {
            let _ = t.call(env, "release");
        }
        self.codec = None;
        self.pcm.clear();
        self.ready.clear();
    }

    fn decode(&mut self, inner: &Inner, epoch: u64) -> Result<()> {
        let format = lock(&inner.state).audio_format;
        let Some(want) = format else { return Ok(()) };
        if self.codec.as_ref().is_none_or(|(_, f)| *f != want) {
            let (rate, channels) = want;
            let mut f = MediaFormat::new();
            f.set_str("mime", "audio/mp4a-latm");
            f.set_i32("sample-rate", i32::try_from(rate).unwrap_or(48_000));
            f.set_i32("channel-count", i32::from(channels));
            f.set_buffer("csd-0", &specific_config(rate, channels));
            let codec = MediaCodec::from_decoder_type("audio/mp4a-latm").ok_or("no AAC decoder")?;
            codec.configure(&f, None, MediaCodecDirection::Decoder).map_err(text)?;
            codec.start().map_err(text)?;
            self.format = (rate, usize::from(channels));
            self.codec = Some((codec, want));
        }
        let Some((codec, _)) = &self.codec else { return Ok(()) };
        while self.pcm.len() < (DECODED * 47.0) as usize {
            let Some(unit) = lock(&inner.state).audio.pop_front() else { break };
            if !put(codec, &unit.data, unit.pts)? {
                let mut s = lock(&inner.state);
                // Flushed since: it belongs to what was played before.
                if s.epoch == epoch {
                    s.audio.push_front(unit);
                }
                break;
            }
        }
        loop {
            match codec.dequeue_output_buffer(Duration::ZERO).map_err(text)? {
                DequeuedOutputBufferInfoResult::Buffer(b) => {
                    let info = b.info();
                    let from = usize::try_from(info.offset()).unwrap_or(0);
                    let len = usize::try_from(info.size()).unwrap_or(0);
                    let pts = info.presentation_time_us() as f64 / 1e6;
                    let bytes = b.buffer().get(from..from + len).unwrap_or_default();
                    let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
                    codec.release_output_buffer(b, false).map_err(text)?;
                    if !samples.is_empty() {
                        self.pcm.push_back(Pcm { pts, samples });
                    }
                }
                DequeuedOutputBufferInfoResult::OutputFormatChanged => {
                    let f = codec.output_format();
                    let rate = f.i32("sample-rate").and_then(|r| u32::try_from(r).ok()).unwrap_or(self.format.0);
                    let channels = f.i32("channel-count").and_then(|c| usize::try_from(c).ok()).unwrap_or(self.format.1);
                    self.format = (rate, channels.max(1));
                }
                DequeuedOutputBufferInfoResult::OutputBuffersChanged => {}
                DequeuedOutputBufferInfoResult::TryAgainLater => break,
            }
        }
        Ok(())
    }

    /// Plays what is decoded, and tells the clock what is heard.
    fn play(&mut self, env: &mut JNIEnv<'_>, inner: &Inner, epoch: u64) -> Result<()> {
        let (clock, volume, video_end, waiting) = {
            let s = lock(&inner.state);
            (s.clock, if s.muted { 0.0 } else { s.volume }, s.video.end(), s.audio.len())
        };
        if clock.rate <= 0.0 {
            if let Some(t) = &mut self.track {
                t.set_playing(env, false).map_err(text)?;
            }
            return Ok(());
        }
        let (rate, channels) = self.format;
        // Another sound format takes another track, from now on.
        if self.track.as_ref().is_some_and(|t| (t.rate, t.channels) != (rate, channels))
            && let Some(t) = self.track.take()
        {
            let _ = t.call(env, "release");
            self.ready.clear();
        }
        let track = match &mut self.track {
            Some(t) => t,
            None if self.pcm.is_empty() => return Ok(()),
            None => {
                self.track.insert(Track::new(env, rate, channels, clock.now(nanos())).map_err(text)?)
            }
        };
        loop {
            if self.ready.is_empty() {
                let end = track.end();
                match self.pcm.pop_front() {
                    Some(p) => {
                        let slack = if track.written == 0 { 0.0 } else { 0.03 };
                        if p.pts - end > 1.0 {
                            self.pcm.push_front(Pcm { pts: p.pts, samples: p.samples });
                            self.ready = vec![0; rate as usize / 10 * channels];
                        } else {
                            self.ready = aligned(p, end, rate, channels, slack);
                        }
                    }
                    // Pictures without sound: silence keeps the clock going.
                    None if waiting == 0 && end < clock.now(nanos()) + 0.1 && video_end > end + 1.0 => self.ready = vec![0; rate as usize / 10 * channels],
                    None => break,
                }
                if self.ready.is_empty() {
                    continue;
                }
            }
            let took = track.write(env, &self.ready)?;
            self.ready.drain(..took);
            if !self.ready.is_empty() {
                break;
            }
        }
        track.set_volume(env, volume).map_err(text)?;
        track.set_speed(env, clock.rate).map_err(text)?;
        track.set_playing(env, true).map_err(text)?;
        let now = nanos();
        // Often until it is first heard, then twice a second.
        if (clock.waits.is_some() || now - self.measured > 500_000_000)
            && let Some((heard, at)) = track.heard(env).map_err(text)?
        {
            self.measured = now;
            let mut s = lock(&inner.state);
            if s.clock.rate > 0.0 && s.epoch == epoch {
                let rate = s.clock.rate;
                s.clock.follow(heard + seconds(now - at) * rate, now);
            }
        }
        Ok(())
    }
}

fn sound_thread(inner: &Arc<Inner>) {
    let mut env = match inner.screen.vm.attach_current_thread() {
        Ok(env) => env,
        Err(e) => {
            log::error!("no sound: {e}");
            return;
        }
    };
    let mut sound = Sound::new();
    let mut epoch = 0;
    loop {
        let (flushed, wait) = {
            let s = lock(&inner.state);
            if s.quit {
                break;
            }
            let flushed = std::mem::replace(&mut epoch, s.epoch) != s.epoch;
            (flushed, if s.clock.rate <= 0.0 { 200 } else if s.clock.waits.is_some() { 10 } else { 40 })
        };
        let done: std::result::Result<Result<()>, nsh::jni::errors::Error> = env.with_local_frame(64, |env| {
            if flushed {
                sound.reset(env);
            }
            Ok(sound.decode(inner, epoch).and_then(|()| sound.play(env, inner, epoch)))
        });
        if let Err(e) = done.map_err(text).and_then(|r| r) {
            // The next output starts from what is played then.
            log::warn!("sound: {e}");
            let _ = env.exception_clear();
            sound.reset(&mut env);
            drop(inner.wait(lock(&inner.state), Duration::from_millis(300)));
            continue;
        }
        let s = lock(&inner.state);
        if !s.quit && s.epoch == epoch {
            drop(inner.wait(s, Duration::from_millis(wait)));
        }
    }
    sound.reset(&mut env);
}
