//! The picture and the sound on Windows, as `av.rs` on macOS: the system's
//! `MediaPlayer` decodes the frames we hand it through a `MediaStreamSource`
//! and copies each picture into a swap chain NSH stacks under the controls.
#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nsh_platform_windows::Placement;
use windows::Foundation::{IReference, PropertyValue, Rect, TimeSpan, TypedEventHandler};
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Media::Core::{
    AudioStreamDescriptor, MediaSource, MediaStreamSample, MediaStreamSource, MediaStreamSourceSampleRequest, MediaStreamSourceSampleRequestDeferral,
    MediaStreamSourceSampleRequestedEventArgs, MediaStreamSourceStartingEventArgs, VideoStreamDescriptor,
};
use windows::Media::Devices::{AudioDeviceRole, MediaDevice};
use windows::Media::MediaProperties::{AudioEncodingProperties, VideoEncodingProperties};
use windows::Media::Playback::{MediaPlaybackSession, MediaPlayer, MediaPlayerFailedEventArgs};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11Multithread,
};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDesktopDevice, IDCompositionVisual2, IDCompositionVisual3};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface;
use windows::core::{IInspectable, Interface, Result};

use super::es::{adts, annex_b};
pub use super::es::Format;
use crate::demux::Frame;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn span(seconds: f64) -> TimeSpan {
    #[allow(clippy::cast_possible_truncation, reason = "100 ns ticks of a stream's clock, far below i64's range")]
    let duration = (seconds.max(0.0) * 1e7).round() as i64;
    TimeSpan { Duration: duration }
}

/// Faster than we ever ask for: a source plays at 1x only unless it says so.
const MAX_RATE: f64 = 2.0;

/// Without a sound output the player looks for one for 2 s before it opens.
fn has_sound() -> bool {
    MediaDevice::GetDefaultAudioRenderId(AudioDeviceRole::Default).is_ok_and(|id| !id.is_empty())
}

/// Runs `f` where the last reference to a player may be dropped: anywhere here.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    f();
}

/// A frame ready for the player, on our clock.
struct Queued {
    data: Vec<u8>,
    pts: f64,
    dts: f64,
    duration: f64,
    sync: bool,
}

impl Queued {
    fn end(&self) -> f64 {
        self.pts + self.duration
    }

    /// `base` is our time where the player's own clock starts.
    fn sample(&self, base: f64) -> Result<MediaStreamSample> {
        let sample = MediaStreamSample::CreateFromBuffer(&CryptographicBuffer::CreateFromByteArray(&self.data)?, span(self.pts - base))?;
        sample.SetDecodeTimestamp(span(self.dts - base))?;
        sample.SetDuration(span(self.duration))?;
        sample.SetKeyFrame(self.sync)?;
        Ok(sample)
    }
}

/// One stream's frames, and the request waiting for one.
#[derive(Default)]
struct Lane {
    queue: VecDeque<Queued>,
    waiting: Option<(MediaStreamSourceSampleRequest, MediaStreamSourceSampleRequestDeferral)>,
}

/// What one source plays: replaced, with its source, at each flush.
#[derive(Default)]
struct Feed {
    video: Mutex<Lane>,
    audio: Mutex<Lane>,
    base: Mutex<f64>,
    /// Where the source was asked to start: `base` may be a little before.
    asked: Mutex<f64>,
    /// The player has a source over this feed.
    open: AtomicBool,
    /// That source has no audio stream: nobody would take audio frames.
    silent: AtomicBool,
    /// It has none because the computer had no sound output.
    no_output: AtomicBool,
    /// Flushed: its source may still ask, and gets nothing.
    closed: AtomicBool,
}

impl Feed {
    fn push(&self, lane: &Mutex<Lane>, frame: Queued) -> Result<()> {
        let mut lane = lock(lane);
        if let Some((request, deferral)) = lane.waiting.take() {
            request.SetSample(&frame.sample(*lock(&self.base))?)?;
            return deferral.Complete();
        }
        lane.queue.push_back(frame);
        Ok(())
    }

    /// The source would play audio from before its start too, late: it is
    /// dropped.
    fn push_audio(&self, frame: Queued) -> Result<()> {
        if self.open.load(Ordering::SeqCst) && (self.silent.load(Ordering::SeqCst) || frame.end() <= *lock(&self.base)) {
            return Ok(());
        }
        self.push(&self.audio, frame)
    }

    /// The video up to `at` is queued: the picture to start on is known.
    fn reaches(&self, at: f64) -> bool {
        lock(&self.video).queue.back().is_some_and(|f| f.end() > at)
    }

    /// The source starts at `at`, with an audio stream or without: on the last
    /// key frame before it. Given the frames before its start, the player
    /// takes them for late ones, and shows only key frames from then on.
    fn start_at(&self, at: f64, silent: bool) {
        *lock(&self.asked) = at;
        let at = {
            let queue = &mut lock(&self.video).queue;
            // A restart asks for the time of the key frame it was on, give or
            // take a rounding: not a reason to go back one more.
            let key = queue.iter().rposition(|f| f.sync && f.pts <= at + 0.001);
            queue.drain(..key.unwrap_or(0));
            key.and_then(|_| queue.front()).map_or(at, |f| f.pts)
        };
        *lock(&self.base) = at;
        self.silent.store(silent, Ordering::SeqCst);
        self.open.store(true, Ordering::SeqCst);
        lock(&self.audio).queue.retain(|f| !silent && f.end() > at);
    }

    fn answer(&self, request: MediaStreamSourceSampleRequest) -> Result<()> {
        let video = request.StreamDescriptor()?.cast::<VideoStreamDescriptor>().is_ok();
        let mut lane = lock(if video { &self.video } else { &self.audio });
        // Read under the lane's lock: `close` sets it, then ends the waits.
        if self.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        if let Some(frame) = lane.queue.pop_front() {
            return request.SetSample(&frame.sample(*lock(&self.base))?);
        }
        let deferral = request.GetDeferral()?;
        lane.waiting = Some((request, deferral));
        Ok(())
    }

    /// Ends the source's waits: answered with nothing, it stops asking.
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        for lane in [&self.video, &self.audio] {
            let mut lane = lock(lane);
            lane.queue.clear();
            if let Some((_, deferral)) = lane.waiting.take() {
                let _ = deferral.Complete();
            }
        }
    }
}

/// The swap chain the frames land in, as large as the view.
struct Screen {
    device: ID3D11Device,
    swap: IDXGISwapChain1,
    /// The swap chain's size, locked while a frame is drawn.
    size: Mutex<(u32, u32)>,
    /// The view's size, in pixels: width in the high half.
    wanted: AtomicU64,
    /// The host that shows it, and sizes it: another window's can take it.
    host: AtomicU64,
    /// Frames shown, for the tests.
    shown: AtomicU32,
    /// When the source was opened, until its first picture.
    opened: Mutex<Option<Instant>>,
}

impl Screen {
    fn new() -> Result<Self> {
        let device = device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| device(D3D_DRIVER_TYPE_WARP))?;
        let size = (16, 9);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        // SAFETY: the player draws from its own thread, so the device takes its
        // lock; then plain creation with a valid description.
        let swap = unsafe {
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            factory.CreateSwapChainForComposition(&device, &desc, None)?
        };
        Ok(Self { device, swap, size: Mutex::new(size), wanted: AtomicU64::new(0), host: AtomicU64::new(0), shown: AtomicU32::new(0), opened: Mutex::default() })
    }

    /// Copies the player's current picture, fitted in the view.
    fn draw(&self, player: &MediaPlayer) -> Result<()> {
        let mut size = lock(&self.size);
        let wanted = self.wanted.load(Ordering::Relaxed);
        #[allow(clippy::cast_possible_truncation, reason = "two halves")]
        let wanted = ((wanted >> 32) as u32, wanted as u32);
        if wanted.0 == 0 || wanted.1 == 0 {
            return Ok(());
        }
        if wanted != *size {
            // SAFETY: no buffer of the swap chain is held here.
            unsafe {
                self.device.GetImmediateContext()?.ClearState();
                self.swap.ResizeBuffers(0, wanted.0, wanted.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            }
            *size = wanted;
        }
        let session = player.PlaybackSession()?;
        let picture = (session.NaturalVideoWidth()?, session.NaturalVideoHeight()?);
        if picture.0 == 0 || picture.1 == 0 {
            return Ok(());
        }
        // SAFETY: the back buffer of our swap chain, released before it is shown.
        unsafe {
            let back: IDXGISurface = self.swap.GetBuffer(0)?;
            let target: IDirect3DSurface = CreateDirect3D11SurfaceFromDXGISurface(&back)?.cast()?;
            player.CopyFrameToVideoSurfaceWithTargetRectangle(&target, fit(picture, wanted))?;
            drop((back, target));
            self.swap.Present(0, DXGI_PRESENT(0)).ok()?;
        }
        self.shown.fetch_add(1, Ordering::Relaxed);
        if let Some(at) = lock(&self.opened).take() {
            log::info!("first picture after {} ms", at.elapsed().as_millis());
        }
        Ok(())
    }
}

fn device(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    // SAFETY: plain creation into a local.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            None,
        )?;
    }
    device.ok_or_else(windows::core::Error::empty)
}

/// The largest rectangle of `picture`'s shape centred in `view`.
#[allow(clippy::cast_precision_loss, reason = "sizes in pixels")]
fn fit(picture: (u32, u32), view: (u32, u32)) -> Rect {
    let (pw, ph, vw, vh) = (picture.0 as f32, picture.1 as f32, view.0 as f32, view.1 as f32);
    let scale = (vw / pw).min(vh / ph);
    let (w, h) = ((pw * scale).round(), (ph * scale).round());
    Rect { X: ((vw - w) / 2.0).floor(), Y: ((vh - h) / 2.0).floor(), Width: w, Height: h }
}

/// The player, and what it plays.
struct Engine {
    player: MediaPlayer,
    session: MediaPlaybackSession,
    screen: Arc<Screen>,
    feed: Mutex<Arc<Feed>>,
    formats: Mutex<(Option<Format>, Option<Format>)>,
    /// The rate last asked for, as f32 bits.
    rate: AtomicU32,
    failed: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
}

/// The video and audio renderers on one clock. Without the system's media
/// components (an "N" edition of Windows), it reports the failure instead.
pub struct Output {
    engine: std::result::Result<Engine, String>,
}

impl Engine {
    fn new() -> Result<Self> {
        let screen = Arc::new(Screen::new()?);
        let player = MediaPlayer::new()?;
        player.SetAutoPlay(false)?;
        player.SetRealTimePlayback(true)?;
        player.SetIsVideoFrameServerEnabled(true)?;
        // Not a media app of its own in the volume panel and for media keys.
        player.CommandManager()?.SetIsEnabled(false)?;
        let to = Arc::clone(&screen);
        player.VideoFrameAvailable(&TypedEventHandler::<MediaPlayer, IInspectable>::new(move |player, _| {
            if let Err(e) = to.draw(player.ok()?) {
                log::debug!("frame not drawn: {e}");
            }
            Ok(())
        }))?;
        let since = Arc::clone(&screen);
        player.MediaOpened(&TypedEventHandler::<MediaPlayer, IInspectable>::new(move |_, _| {
            READY.store(true, Ordering::SeqCst);
            if let Some(at) = *lock(&since.opened) {
                log::info!("source open after {} ms", at.elapsed().as_millis());
            }
            Ok(())
        }))?;
        let failed = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let (flag, text) = (Arc::clone(&failed), Arc::clone(&error));
        player.MediaFailed(&TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, e| {
            let e = e.ok()?;
            *lock(&text) = Some(format!("{:?} {} {}", e.Error()?, e.ExtendedErrorCode()?, e.ErrorMessage()?));
            flag.store(true, Ordering::SeqCst);
            Ok(())
        }))?;
        Ok(Self {
            session: player.PlaybackSession()?,
            player,
            screen,
            feed: Mutex::default(),
            formats: Mutex::default(),
            rate: AtomicU32::new(0),
            failed,
            error,
        })
    }

    /// A new source over what is queued, its clock at 0 when ours is at `at`.
    fn open(&self, at: f64) -> Result<()> {
        let feed = Arc::clone(&lock(&self.feed));
        let sound = has_sound();
        feed.no_output.store(!sound, Ordering::SeqCst);
        feed.start_at(at, !sound || lock(&self.formats).1.is_none());
        *lock(&self.screen.opened) = Some(Instant::now());
        let video = VideoStreamDescriptor::Create(&VideoEncodingProperties::CreateH264()?)?;
        log::info!("opening, sound output: {sound}");
        let source = match lock(&self.formats).1 {
            Some(Format::Audio { sample_rate, channels }) if sound => {
                let audio = AudioEncodingProperties::CreateAacAdts(sample_rate, u32::from(channels), 160_000)?;
                MediaStreamSource::CreateFromDescriptors(&video, &AudioStreamDescriptor::Create(&audio)?)?
            }
            _ => MediaStreamSource::CreateFromDescriptor(&video)?,
        };
        source.SetIsLive(true)?;
        source.SetCanSeek(false)?;
        // We buffer ourselves: the player starts on what it is given.
        source.SetBufferTime(span(0.0))?;
        source.SetMaxSupportedPlaybackRate(&PropertyValue::CreateDouble(MAX_RATE)?.cast::<IReference<f64>>()?)?;
        source.Starting(&TypedEventHandler::<MediaStreamSource, MediaStreamSourceStartingEventArgs>::new(|_, e| {
            e.ok()?.Request()?.SetActualStartPosition(span(0.0))
        }))?;
        source.SampleRequested(&TypedEventHandler::<MediaStreamSource, MediaStreamSourceSampleRequestedEventArgs>::new(move |_, e| {
            feed.answer(e.ok()?.Request()?)
        }))?;
        self.player.SetSource(&MediaSource::CreateFromMediaStreamSource(&source)?)
    }

    /// Plays from `at`, from the source [`Output::prepare`] opened there if any.
    fn start(&self, rate: f32, at: f64) -> Result<()> {
        let ready = {
            let feed = lock(&self.feed);
            feed.open.load(Ordering::SeqCst) && (*lock(&feed.asked) - at).abs() < 0.001
        };
        if !ready {
            self.open(at)?;
        }
        self.session.SetPlaybackRate(f64::from(rate))?;
        self.player.Play()
    }

    fn set_rate(&self, rate: f32, at: Option<f64>) -> Result<()> {
        self.rate.store(rate.to_bits(), Ordering::Relaxed);
        match at {
            Some(at) if rate > 0.0 => self.start(rate, at),
            Some(at) => {
                *lock(&lock(&self.feed).base) = at;
                self.player.Pause()
            }
            None if rate > 0.0 => {
                self.session.SetPlaybackRate(f64::from(rate))?;
                self.player.Play()
            }
            None => self.player.Pause(),
        }
    }

    fn fail(&self, what: &str, e: &windows::core::Error) {
        *lock(&self.error) = Some(format!("{what}: {e}"));
        self.failed.store(true, Ordering::SeqCst);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        lock(&self.feed).close();
        let _ = self.player.Close();
    }
}

impl Output {
    /// The renderers, and what shows the picture.
    pub fn new() -> (Self, Host) {
        let engine = Engine::new().map_err(|e| format!("no media player: {e}"));
        if let Err(e) = &engine {
            log::error!("{e}");
        }
        let picture = Picture(engine.as_ref().ok().map(|e| (Arc::clone(&e.screen), e.player.clone())));
        (Self { engine }, Host::new(picture))
    }

    fn push(&self, frames: &[&Frame], format: &Format, shift: f64) {
        let Ok(engine) = &self.engine else { return };
        let feed = Arc::clone(&lock(&engine.feed));
        {
            let mut formats = lock(&engine.formats);
            match format {
                Format::Video(_) => formats.0 = Some(format.clone()),
                Format::Audio { .. } => formats.1 = Some(format.clone()),
            }
        }
        for f in frames {
            let queued = |data| Queued { data, pts: f.pts + shift, dts: f.dts + shift, duration: f.duration, sync: f.sync };
            let pushed = match format {
                Format::Video(sets) => feed.push(&feed.video, queued(annex_b(f, sets))),
                Format::Audio { sample_rate, channels } => feed.push_audio(queued(adts(&f.data, *sample_rate, *channels))),
            };
            if let Err(e) = pushed {
                engine.fail("sample", &e);
            }
        }
    }

    /// Decodes and shows a video frame at its time.
    pub fn show(&self, frame: &Frame, format: &Format, shift: f64) {
        self.push(&[frame], format, shift);
    }

    /// Plays audio frames at their time.
    pub fn play(&self, frames: &[&Frame], format: &Format, shift: f64) {
        self.push(frames, format, shift);
    }

    /// Opens the player on what is queued while the buffer fills: opening takes
    /// it a while, and the live moves on meanwhile.
    pub fn prepare(&self, at: f64) {
        let Ok(engine) = &self.engine else { return };
        // The source needs both streams from the start.
        let feed = Arc::clone(&lock(&engine.feed));
        if feed.open.load(Ordering::SeqCst) || lock(&engine.formats).1.is_none() || !feed.reaches(at) {
            return;
        }
        if let Err(e) = engine.open(at) {
            engine.fail("open", &e);
        }
    }

    /// Drops what is queued.
    pub fn flush(&self) {
        let Ok(engine) = &self.engine else { return };
        let _ = engine.player.Pause();
        std::mem::take(&mut *lock(&engine.feed)).close();
        // The next source may have another sound format: `prepare` waits for it.
        *lock(&engine.formats) = (None, None);
        engine.failed.store(false, Ordering::SeqCst);
    }

    /// The clock's time, in seconds.
    pub fn clock(&self) -> f64 {
        let Ok(engine) = &self.engine else { return 0.0 };
        let base = *lock(&lock(&engine.feed).base);
        #[allow(clippy::cast_precision_loss, reason = "a stream's clock, far below 2^52 ticks")]
        let position = engine.session.Position().map_or(0.0, |p| p.Duration as f64 / 1e7);
        base + position
    }

    pub fn rate(&self) -> f32 {
        self.engine.as_ref().map_or(0.0, |e| f32::from_bits(e.rate.load(Ordering::Relaxed)))
    }

    /// Runs the clock at `rate`, from `at` seconds when given.
    pub fn set_rate(&self, rate: f32, at: Option<f64>) {
        if let Ok(engine) = &self.engine
            && let Err(e) = engine.set_rate(rate, at)
        {
            engine.fail("rate", &e);
        }
    }

    pub fn set_muted(&self, on: bool) {
        if let Ok(engine) = &self.engine {
            let _ = engine.player.SetIsMuted(on || std::env::var_os("SECOUSSE_MUTE").is_some());
        }
    }

    /// From 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        if let Ok(engine) = &self.engine {
            let _ = engine.player.SetVolume(f64::from(volume));
        }
    }

    /// The player failed: only a flush brings the picture back.
    pub fn failed(&self) -> bool {
        self.engine.as_ref().is_ok_and(|e| e.failed.load(Ordering::SeqCst))
    }

    /// A sound output came after the source opened without one: only a new
    /// source has sound. After a sleep the player resumes by itself.
    pub fn needs_flush(&self) -> bool {
        let Ok(engine) = &self.engine else { return false };
        let no_output = lock(&engine.feed).no_output.load(Ordering::SeqCst);
        no_output && has_sound()
    }

    /// Why the player failed.
    pub fn error(&self) -> Option<String> {
        self.engine.as_ref().map_or_else(|e| Some(e.clone()), |e| lock(&e.error).clone())
    }

    /// The view's size, as [`Host::placed`] sets it.
    #[cfg(test)]
    pub fn set_size(&self, w: u32, h: u32) {
        if let Ok(e) = &self.engine {
            e.screen.wanted.store((u64::from(w) << 32) | u64::from(h), Ordering::Relaxed);
        }
    }

    /// How many pictures were shown so far.
    pub fn shown(&self) -> Option<u32> {
        self.engine.as_ref().ok().map(|e| e.screen.shown.load(Ordering::Relaxed))
    }
}

/// The system's media components are loaded: a source opens at once.
static READY: AtomicBool = AtomicBool::new(false);

pub fn ready() -> bool {
    READY.load(Ordering::SeqCst)
}

/// Opens and drops a player that plays nothing: the first one of the app
/// spends from one to several seconds loading the system's media components.
pub fn warm_up() {
    std::thread::spawn(|| {
        // However it ends, the lives must not wait for it any longer.
        let begin = Instant::now();
        let done = || READY.store(true, Ordering::SeqCst);
        let (out, _) = Output::new();
        let Ok(engine) = &out.engine else { return done() };
        lock(&engine.formats).1 = Some(Format::Audio { sample_rate: 48_000, channels: 2 });
        if let Err(e) = engine.open(0.0).and_then(|()| engine.player.Play()) {
            log::warn!("player warm-up: {e}");
            return done();
        }
        while !ready() && !out.failed() && begin.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        log::info!("player ready after {} ms", begin.elapsed().as_millis());
        done();
    });
}

/// What a player shows, which can move from a [`Host`] to another.
#[derive(Clone)]
pub struct Picture(Option<(Arc<Screen>, MediaPlayer)>);

/// The picture's place in the window. On the window's thread only.
pub struct Host {
    id: u64,
    picture: Picture,
    /// The clip and opacity of what holds the view, then its own place.
    visuals: Option<(IDCompositionVisual2, IDCompositionVisual2)>,
}

impl Host {
    fn new(picture: Picture) -> Self {
        static IDS: AtomicU64 = AtomicU64::new(1);
        let host = Self { id: IDS.fetch_add(1, Ordering::Relaxed), picture, visuals: None };
        host.own();
        host
    }

    fn own(&self) {
        if let Some((screen, _)) = &self.picture.0 {
            screen.host.store(self.id, Ordering::SeqCst);
        }
    }

    pub fn picture(&self) -> Picture {
        self.picture.clone()
    }

    /// Shows `picture`, taken from another window, in place of its own. The
    /// next [`Self::placed`] gives it this view's size.
    pub fn show(&mut self, picture: Picture) {
        self.picture = picture;
        self.own();
        if let (Some((screen, _)), Some((_, inner))) = (&self.picture.0, &self.visuals) {
            // SAFETY: a plain call on a live visual, on its thread.
            if let Err(e) = unsafe { inner.SetContent(&screen.swap) } {
                log::warn!("the picture stays behind: {e}");
            }
        }
    }

    pub fn visual(&mut self, device: &IDCompositionDesktopDevice) -> Option<IDCompositionVisual2> {
        let (screen, _) = self.picture.0.as_ref()?;
        // SAFETY: plain calls on the window's composition device.
        let visuals = unsafe {
            let outer = device.CreateVisual().ok()?;
            let inner = device.CreateVisual().ok()?;
            inner.SetContent(&screen.swap).ok()?;
            outer.AddVisual(&inner, true, None).ok()?;
            (outer, inner)
        };
        let outer = visuals.0.clone();
        self.visuals = Some(visuals);
        Some(outer)
    }

    pub fn placed(&mut self, at: Option<&Placement>) {
        let (Some((screen, player)), Some((outer, inner)), Some(at)) = (&self.picture.0, &self.visuals, at) else { return };
        // SAFETY: plain calls on live visuals, on their thread.
        unsafe {
            let _ = inner.SetTransform2(&at.matrix);
            let _ = outer.SetClip2(&at.clip);
            if let Ok(v) = outer.cast::<IDCompositionVisual3>() {
                let _ = v.SetOpacity2(at.alpha.clamp(0.0, 1.0));
            }
        }
        // The window it left may draw once more.
        if screen.host.load(Ordering::SeqCst) != self.id {
            return;
        }
        let (w, h) = (at.size.0.max(0).unsigned_abs(), at.size.1.max(0).unsigned_abs());
        let wanted = (u64::from(w) << 32) | u64::from(h);
        if screen.wanted.swap(wanted, Ordering::Relaxed) != wanted {
            // A paused picture follows the view's size too.
            let _ = screen.draw(player);
        }
    }
}

/// How loud this computer's sound is right now, from 0 to 1.
#[cfg(test)]
pub fn sound_level() -> f32 {
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    // SAFETY: plain COM calls on interfaces held here.
    let read = || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)?.GetPeakValue()
    };
    read().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(sync: bool, data: Vec<u8>) -> Frame {
        Frame { video: true, sync, pts: 0.0, dts: 0.0, duration: 0.02, data }
    }

    #[test]
    fn writes_start_codes_and_parameter_sets() {
        let data = vec![0, 0, 0, 2, 9, 1, 0, 0, 0, 1, 7];
        assert_eq!(annex_b(&frame(false, data.clone()), &[5]), [0, 0, 0, 1, 9, 1, 0, 0, 0, 1, 7]);
        assert_eq!(annex_b(&frame(true, data), &[5])[..2], [5, 0]);
        // A length past the end is dropped, not read.
        assert_eq!(annex_b(&frame(false, vec![0, 0, 0, 9, 1]), &[]), Vec::<u8>::new());
    }

    #[test]
    fn writes_adts_headers() {
        // 48 kHz stereo, a 10-byte frame.
        let out = adts(&[0; 10], 48_000, 2);
        assert_eq!(out[..7], [0xff, 0xf1, 0x4c, 0x80, 0x02, 0x3f, 0xfc]);
        assert_eq!(out.len(), 17);
    }

    #[test]
    fn keeps_only_the_sound_the_source_plays() {
        let at = |pts| Queued { data: Vec::new(), pts, dts: pts, duration: 1.0, sync: true };
        let feed = Feed::default();
        for pts in [0.0, 1.0, 2.0] {
            feed.push_audio(at(pts)).unwrap();
            feed.push(&feed.video, at(pts)).unwrap();
        }
        feed.start_at(2.0, false);
        feed.push_audio(at(0.5)).unwrap();
        feed.push_audio(at(3.0)).unwrap();
        assert_eq!(lock(&feed.audio).queue.iter().map(|f| f.pts).collect::<Vec<_>>(), [2.0, 3.0]);
        assert_eq!(lock(&feed.video).queue.iter().map(|f| f.pts).collect::<Vec<_>>(), [2.0]);

        feed.start_at(2.0, true);
        feed.push_audio(at(4.0)).unwrap();
        assert!(lock(&feed.audio).queue.is_empty());
    }

    #[test]
    fn starts_on_the_key_frame_before() {
        let at = |pts, sync| Queued { data: Vec::new(), pts, dts: pts, duration: 1.0, sync };
        let feed = Feed::default();
        for (pts, sync) in [(0.5, true), (1.5, false), (2.5, true), (3.5, false)] {
            feed.push(&feed.video, at(pts, sync)).unwrap();
        }
        assert!(feed.reaches(4.0) && !feed.reaches(4.5));
        // Nothing to start on before the first key frame: all stays.
        feed.start_at(0.0, false);
        assert_eq!((*lock(&feed.base), lock(&feed.video).queue.len()), (0.0, 4));
        feed.start_at(4.0, false);
        assert_eq!((*lock(&feed.base), *lock(&feed.asked)), (2.5, 4.0));
        assert_eq!(lock(&feed.video).queue.iter().map(|f| f.pts).collect::<Vec<_>>(), [2.5, 3.5]);

        // Asked for that key frame again, a rounding below it.
        let feed = Feed::default();
        for (pts, sync) in [(0.5, true), (1.5, false), (2.5, true), (3.5, false)] {
            feed.push(&feed.video, at(pts, sync)).unwrap();
        }
        feed.start_at(2.5 - 1e-9, false);
        assert_eq!(*lock(&feed.base), 2.5);
    }

    #[test]
    fn fits_the_picture() {
        let r = fit((1920, 1080), (1000, 1000));
        assert_eq!((r.X, r.Y, r.Width, r.Height), (0.0, 218.0, 1000.0, 563.0));
    }
}
