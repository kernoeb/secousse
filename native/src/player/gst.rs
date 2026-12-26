//! The picture and the sound on Linux, as `av.rs` on macOS: `GStreamer`
//! decodes the frames we hand it, on the graphics card where it can, and GTK
//! shows the pictures, straight from the card's memory where it can.
//!
//! All calls that may wait are made on a thread of the player's own: some of
//! them wait for the window's thread, which must then never wait for them.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use gst::prelude::*;
use nsh_platform_linux::gtk4::{self as gtk, gdk};

pub use super::es::Format;
use super::es::{adts, annex_b};
use crate::demux::Frame;

type Result<T> = std::result::Result<T, String>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn time(seconds: f64) -> gst::ClockTime {
    gst::ClockTime::from_seconds_f64(seconds.max(0.0))
}

/// Runs `f` where the last reference to a player may be dropped: anywhere here.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    f();
}

/// From `ours` on, our clock runs at `rate`; the pipeline's shows `run` there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    ours: f64,
    run: f64,
    rate: f64,
}

/// Our clock against the pipeline's, which always runs at 1x: a piece for
/// each change of rate.
#[derive(Debug)]
struct Map(Vec<Piece>);

impl Map {
    fn starting(at: f64, rate: f64) -> Self {
        Self(vec![Piece { ours: at, run: 0.0, rate }])
    }

    fn piece(&self, ours: f64) -> Option<Piece> {
        self.0.iter().rev().find(|p| p.ours <= ours).copied()
    }

    /// None before the start.
    fn run(&self, ours: f64) -> Option<f64> {
        self.piece(ours).map(|p| p.run + (ours - p.ours) / p.rate)
    }

    fn ours(&self, run: f64) -> f64 {
        let piece = self.0.iter().rev().find(|p| p.run <= run).or(self.0.first());
        piece.map_or(0.0, |p| p.ours + (run - p.run).max(0.0) * p.rate)
    }

    fn rate(&self) -> f64 {
        self.0.last().map_or(1.0, |p| p.rate)
    }

    fn change(&mut self, ours: f64, rate: f64) {
        let Some(run) = self.run(ours) else { return };
        self.0.push(Piece { ours, run, rate });
        // Far more than what is on its way to the screen.
        if self.0.len() > 16 {
            self.0.remove(0);
        }
    }
}

/// What one pipeline plays. Another one replaces it at each flush.
struct Playing {
    pipeline: gst::Pipeline,
    video: gst_app::AppSrc,
    audio: Option<gst_app::AppSrc>,
    volume: Option<gst::Element>,
    /// The sound's branch: its errors say nothing of the decoder.
    sound: Vec<gst::Element>,
    /// Pictures shown before the last pause: the sink counts from 0 after it.
    shown: u64,
    map: Arc<Mutex<Map>>,
    /// Our time after the last frames past the decoders: a new rate starts there.
    reached: Arc<Mutex<f64>>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// What the player's callers read without waiting for its thread.
#[derive(Default)]
struct Shared {
    /// Counts the flushes: what an older pipeline reports is dropped.
    epoch: AtomicUsize,
    clock: Mutex<Clock>,
    /// The rate last asked for, as f32 bits.
    rate: AtomicU32,
    volume: Mutex<(f32, bool)>,
    failed: AtomicBool,
    error: Mutex<Option<String>>,
}

#[derive(Default)]
struct Clock {
    /// The time until the pipeline runs.
    at: f64,
    /// The pipeline does not play: its clock may be the system's, which goes on.
    held: bool,
    running: Option<(gst::Pipeline, Arc<Mutex<Map>>)>,
}

impl Shared {
    fn fail(&self, epoch: usize, what: String) {
        if self.epoch.load(Ordering::SeqCst) == epoch {
            *lock(&self.error) = Some(what);
            self.failed.store(true, Ordering::SeqCst);
        }
    }
}

enum Command {
    Frames(Vec<gst::Buffer>, Format),
    Prepare(f64),
    Rate(f32, Option<f64>),
    Volume,
    Flush(usize),
    /// From the pipeline of this number.
    Message(usize, gst::Message),
    Quit,
}

/// The way from the decoder to the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    /// The card's own memory, handed to GTK as it is.
    Direct,
    /// Through a texture of the card's.
    Texture,
    /// Converted by the processor.
    Copy,
}

/// The decoders to try, best first: on Intel's and AMD's cards, on Nvidia's,
/// on small ARM computers, then on the processor.
const DECODERS: [(&str, &[Route]); 6] = [
    ("vah264dec", &[Route::Direct, Route::Texture]),
    ("nvh264dec", &[Route::Texture]),
    ("v4l2slh264dec", &[Route::Direct, Route::Texture]),
    ("v4l2h264dec", &[Route::Direct, Route::Texture]),
    ("avdec_h264", &[Route::Texture, Route::Copy]),
    ("openh264dec", &[Route::Texture, Route::Copy]),
];

/// The first of `ways` that has not failed on this computer.
static WAY: AtomicUsize = AtomicUsize::new(0);

fn ways(sink: &gst::Element, texture: bool) -> Vec<(&'static str, Route)> {
    let direct = sink
        .static_pad("sink")
        .is_some_and(|p| p.query_caps(None).iter_with_features().any(|(_, f)| f.contains("memory:DMABuf")));
    let only = std::env::var("SECOUSSE_DECODER").ok();
    DECODERS
        .iter()
        .filter(|(name, _)| only.as_ref().is_none_or(|o| o == name) && gst::ElementFactory::find(name).is_some())
        .flat_map(|(name, routes)| routes.iter().map(|r| (*name, *r)))
        .filter(|(_, route)| match route {
            Route::Direct => direct,
            Route::Texture => texture,
            Route::Copy => true,
        })
        .collect()
}

fn make(name: &str) -> Result<gst::Element> {
    gst::ElementFactory::make(name).build().map_err(|_| format!("GStreamer has no `{name}` here"))
}

fn source(caps: &gst::Caps) -> gst_app::AppSrc {
    let src = gst_app::AppSrc::builder().caps(caps).format(gst::Format::Time).build();
    // We buffer ourselves.
    src.set_max_bytes(0);
    src
}

/// The player's thread and what it works on.
struct Worker {
    sink: gst::Element,
    /// GTK shares its textures with `GStreamer`.
    texture: bool,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    epoch: usize,
    /// Counts the pipelines: what a replaced one reports is dropped.
    opened: usize,
    playing: Option<Playing>,
    /// Frames that came before the pipeline.
    waiting: (Vec<gst::Buffer>, Vec<gst::Buffer>),
    audio: Option<Format>,
    way: usize,
    /// Nothing opens here: waits for a flush.
    broken: bool,
}

impl Worker {
    fn run(mut self, commands: &Receiver<Command>) {
        while let Ok(command) = commands.recv() {
            if matches!(command, Command::Quit) {
                break;
            }
            if let Err(e) = self.take(command) {
                self.shared.fail(self.epoch, e);
            }
        }
    }

    fn take(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Frames(frames, format) => self.push(frames, format),
            // The pipeline needs both streams from the start.
            Command::Prepare(at) if !self.broken && self.playing.is_none() && self.audio.is_some() && !self.waiting.0.is_empty() => {
                self.open(at)?;
                self.set_state(gst::State::Paused)?;
            }
            Command::Rate(rate, at) => self.set_rate(f64::from(rate), at)?,
            Command::Volume => self.set_volume(),
            Command::Flush(epoch) => {
                self.playing = None;
                self.waiting = Default::default();
                self.audio = None;
                self.epoch = epoch;
                self.broken = false;
            }
            Command::Message(from, message) if from == self.opened && self.playing.is_some() => self.hear(&message)?,
            Command::Prepare(_) | Command::Message(..) | Command::Quit => {}
        }
        Ok(())
    }

    fn push(&mut self, frames: Vec<gst::Buffer>, format: Format) {
        let video = matches!(format, Format::Video(_));
        if !video {
            self.audio = Some(format);
        }
        let to = match &self.playing {
            Some(p) if video => Some(&p.video),
            // Without a sound branch, nobody would take it.
            Some(p) => match &p.audio {
                Some(a) => Some(a),
                None => return,
            },
            None => None,
        };
        match to {
            // Refused after an error, which the bus tells.
            Some(src) => frames.into_iter().for_each(|f| {
                let _ = src.push_buffer(f);
            }),
            None if video => self.waiting.0.extend(frames),
            None => self.waiting.1.extend(frames),
        }
    }

    fn set_state(&self, state: gst::State) -> Result<()> {
        let Some(p) = &self.playing else { return Ok(()) };
        p.pipeline.set_state(state).map(drop).map_err(|e| format!("{state:?}: {e}"))
    }

    fn set_rate(&mut self, rate: f64, at: Option<f64>) -> Result<()> {
        if rate <= 0.0 {
            if let Some(p) = &mut self.playing {
                p.shown += shown(&self.sink);
            }
            self.set_state(gst::State::Paused)?;
            lock(&self.shared.clock).held = true;
            return Ok(());
        }
        if let Some(at) = at
            && !self.broken
            && self.playing.as_ref().is_none_or(|p| lock(&p.map).0.first().is_none_or(|f| (f.ours - at).abs() > 0.001))
        {
            self.open(at)?;
        }
        if let Some(p) = &self.playing {
            // The same order as the probes, which hold both.
            let reached = lock(&p.reached);
            let mut map = lock(&p.map);
            if (map.rate() - rate).abs() > 0.001 {
                let from = reached.max(map.0.last().map_or(0.0, |l| l.ours));
                map.change(from, rate);
            }
        }
        self.set_state(gst::State::Playing)
    }

    fn set_volume(&self) {
        if let Some(v) = self.playing.as_ref().and_then(|p| p.volume.as_ref()) {
            let (volume, muted) = *lock(&self.shared.volume);
            v.set_property("volume", f64::from(volume));
            v.set_property("mute", muted);
        }
    }

    fn hear(&mut self, message: &gst::Message) -> Result<()> {
        match message.view() {
            gst::MessageView::Latency(_) => {
                if let Some(p) = &self.playing {
                    let _ = p.pipeline.recalculate_latency();
                }
            }
            gst::MessageView::Error(e) => {
                let what = format!("{}: {} ({})", e.src().map_or_default(|s| s.name().to_string()), e.error(), e.debug().unwrap_or_default());
                // Broken from the start: this way does not work here.
                let started = self.playing.as_ref().is_some_and(|p| p.shown + shown(&self.sink) >= 30);
                let of_sound = self.playing.as_ref().is_some_and(|p| e.src().is_some_and(|s| p.sound.iter().any(|a| s == a || s.has_as_ancestor(a))));
                if !started && !of_sound {
                    self.next_way();
                }
                return Err(what);
            }
            _ => {}
        }
        Ok(())
    }

    /// Opens the first way that starts here. The ones before it are not tried again.
    fn open(&mut self, at: f64) -> Result<()> {
        let ways = ways(&self.sink, self.texture);
        let mut error = "no H.264 decoder works here: is GStreamer's libav plug-in installed?".to_owned();
        loop {
            self.way = WAY.load(Ordering::SeqCst);
            let Some(&(decoder, route)) = ways.get(self.way) else {
                // Until the next flush, the frames that come would all try again.
                self.broken = true;
                // What failed may be back by then, such as the sound output.
                WAY.store(0, Ordering::SeqCst);
                return Err(error);
            };
            match self.open_with(decoder, route, at) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    log::warn!("{decoder}, {route:?}: {e}");
                    self.playing = None;
                    error = e;
                    self.next_way();
                }
            }
        }
    }

    /// Another player may have moved on from it already.
    fn next_way(&self) {
        let _ = WAY.compare_exchange(self.way, self.way + 1, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// A pipeline over what waits, its clock at 0 when ours is at `at`.
    fn open_with(&mut self, decoder: &str, route: Route, at: f64) -> Result<()> {
        self.playing = None;
        self.opened += 1;
        log::info!("playing with {decoder}, {route:?}");

        let pipeline = gst::Pipeline::new();
        let map = Arc::new(Mutex::new(Map::starting(at, 1.0)));
        let reached = Arc::new(Mutex::new(at));
        let caps = gst::Caps::builder("video/x-h264").field("stream-format", "byte-stream").field("alignment", "au").build();
        let video = source(&caps);
        let last = self.show_with(&pipeline, &video, decoder, route)?;
        retime(&pipeline, &last, &map, &reached);

        let (audio, volume, sound) = match &self.audio {
            Some(Format::Audio { sample_rate, channels }) => {
                let (src, volume, chain) = sound(&pipeline, *sample_rate, *channels, &map, &reached)?;
                (Some(src), Some(volume), chain)
            }
            _ => (None, None, Vec::new()),
        };
        // Told on the threads that stream: heard on ours.
        let (to, from, shared) = (Mutex::new(self.commands.clone()), self.opened, Arc::downgrade(&self.shared));
        if let Some(bus) = pipeline.bus() {
            bus.set_sync_handler(move |_, message| {
                match message.view() {
                    gst::MessageView::Error(_) | gst::MessageView::Latency(_) => {
                        let _ = lock(&to).send(Command::Message(from, message.clone()));
                    }
                    // Only now does its clock count from where it was held.
                    gst::MessageView::StateChanged(s) if s.current() == gst::State::Playing && message.src().is_some_and(ObjectExt::is::<gst::Pipeline>) => {
                        if let Some(shared) = shared.upgrade() {
                            lock(&shared.clock).held = false;
                        }
                    }
                    _ => {}
                }
                gst::BusSyncReply::Drop
            });
        }
        {
            let mut clock = lock(&self.shared.clock);
            if self.shared.epoch.load(Ordering::SeqCst) == self.epoch {
                *clock = Clock { at, held: true, running: Some((pipeline.clone(), Arc::clone(&map))) };
            }
        }
        self.playing = Some(Playing { pipeline, video, audio, volume, sound, shown: 0, map, reached });
        self.set_volume();
        // Sources take frames from this state on.
        self.set_state(gst::State::Ready)?;
        if let Some(p) = &self.playing {
            p.pipeline.set_state(gst::State::Paused).map_err(|e| e.to_string())?;
            for f in self.waiting.0.drain(..) {
                let _ = p.video.push_buffer(f);
            }
            for f in self.waiting.1.drain(..) {
                if let Some(a) = &p.audio {
                    let _ = a.push_buffer(f);
                }
            }
        }
        Ok(())
    }

    /// The video's branch. Returns the pad its decoded pictures leave by.
    fn show_with(&self, pipeline: &gst::Pipeline, src: &gst_app::AppSrc, decoder: &str, route: Route) -> Result<gst::Pad> {
        // Out of the pipeline before, stopped with it.
        if let Some(bin) = self.sink.parent().and_downcast::<gst::Bin>() {
            let _ = bin.remove(&self.sink);
        }
        let decoder = make(decoder)?;
        // Decodes a little ahead, on a thread apart from the one that shows.
        let queue = make("queue")?;
        queue.set_property("max-size-buffers", 3_u32);
        queue.set_property("max-size-bytes", 0_u32);
        queue.set_property("max-size-time", 0_u64);
        let mut chain = vec![src.clone().upcast(), make("h264parse")?, decoder, queue.clone()];
        match route {
            Route::Direct => {
                let only = make("capsfilter")?;
                only.set_property("caps", gst::Caps::builder("video/x-raw").features(["memory:DMABuf"]).build());
                chain.push(only);
            }
            Route::Texture => chain.extend([make("glupload")?, make("glcolorconvert")?]),
            Route::Copy => chain.push(make("videoconvert")?),
        }
        chain.push(self.sink.clone());
        pipeline.add_many(&chain).map_err(|e| e.to_string())?;
        gst::Element::link_many(&chain).map_err(|e| e.to_string())?;
        queue.static_pad("src").ok_or_else(|| "no pad".to_owned())
    }
}

/// A picture this late is not worth preparing for the screen, seconds.
const LATE: f64 = 0.03;

/// Gives the pictures the pipeline's time. Drops those before the start, and
/// late ones: on a slow computer, preparing them would make the next ones late.
fn retime(pipeline: &gst::Pipeline, pad: &gst::Pad, map: &Arc<Mutex<Map>>, reached: &Arc<Mutex<f64>>) {
    let (map, reached, pipeline) = (Arc::clone(map), Arc::clone(reached), pipeline.downgrade());
    let kept = Mutex::new(0.0);
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        let Some(buffer) = info.buffer_mut() else { return gst::PadProbeReturn::Ok };
        let Some(pts) = buffer.pts().map(gst::ClockTime::seconds_f64) else { return gst::PadProbeReturn::Ok };
        let end = pts + buffer.duration().map_or(0.0, gst::ClockTime::seconds_f64);
        let mut reached = lock(&reached);
        let Some(run) = lock(&map).run(pts) else { return gst::PadProbeReturn::Drop };
        *reached = reached.max(end);
        drop(reached);
        let now = pipeline.upgrade().and_then(|p| p.current_running_time()).map_or(0.0, gst::ClockTime::seconds_f64);
        let mut kept = lock(&kept);
        // Some must pass, or a computer always late would show nothing.
        if run < now - LATE && run - *kept < 0.2 {
            return gst::PadProbeReturn::Drop;
        }
        *kept = run;
        buffer.make_mut().set_pts(time(run));
        gst::PadProbeReturn::Ok
    });
}

/// The sound's branch: its source, its volume, and all its parts.
fn sound(pipeline: &gst::Pipeline, sample_rate: u32, channels: u16, map: &Arc<Mutex<Map>>, reached: &Arc<Mutex<f64>>) -> Result<(gst_app::AppSrc, gst::Element, Vec<gst::Element>)> {
    let caps = gst::Caps::builder("audio/mpeg")
        .field("mpegversion", 4)
        .field("stream-format", "adts")
        .field("framed", true)
        .field("rate", i32::try_from(sample_rate).unwrap_or(48_000))
        .field("channels", i32::from(channels))
        .build();
    let src = source(&caps);
    let decoder = ["avdec_aac", "fdkaacdec", "faad"].into_iter().find_map(|d| make(d).ok()).ok_or("no AAC decoder: is GStreamer's libav plug-in installed?")?;
    let convert = make("audioconvert")?;
    let volume = make("volume")?;
    // `scaletempo` keeps the voices' pitch at 1.05x.
    let chain = [
        src.clone().upcast(),
        make("aacparse")?,
        decoder,
        convert.clone(),
        make("scaletempo")?,
        make("audioconvert")?,
        make("audioresample")?,
        volume.clone(),
        make("autoaudiosink")?,
    ];
    pipeline.add_many(&chain).map_err(|e| e.to_string())?;
    gst::Element::link_many(&chain).map_err(|e| e.to_string())?;

    // Each piece of the map is a segment: `scaletempo` follows its rate.
    let pad = convert.static_pad("src").ok_or("no pad")?;
    let (map, reached) = (Arc::clone(map), Arc::clone(reached));
    let current = Mutex::new(lock(&map).0.first().copied());
    pad.add_probe(gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_DOWNSTREAM, move |pad, info| {
        if let Some(event) = info.event_mut() {
            if event.type_() == gst::EventType::Segment
                && let Some(piece) = *lock(&current)
            {
                *event = gst::event::Segment::builder(&segment(piece)).seqnum(event.seqnum()).build();
            }
            return gst::PadProbeReturn::Ok;
        }
        let Some(buffer) = info.buffer() else { return gst::PadProbeReturn::Ok };
        let Some(pts) = buffer.pts().map(gst::ClockTime::seconds_f64) else { return gst::PadProbeReturn::Ok };
        let end = pts + buffer.duration().map_or(0.0, gst::ClockTime::seconds_f64);
        let piece = {
            let mut reached = lock(&reached);
            let map = lock(&map);
            if map.0.first().is_none_or(|p| end <= p.ours) {
                return gst::PadProbeReturn::Drop;
            }
            *reached = reached.max(end);
            map.piece(pts).or(map.0.first().copied())
        };
        let changed = {
            let mut current = lock(&current);
            std::mem::replace(&mut *current, piece) != piece
        };
        if changed && let Some(piece) = piece {
            // Passes the branch above, which makes the same segment.
            pad.push_event(gst::event::Segment::new(&segment(piece)));
        }
        gst::PadProbeReturn::Ok
    });
    Ok((src, volume, chain.into()))
}

fn segment(piece: Piece) -> gst::Segment {
    let mut segment = gst::FormattedSegment::<gst::ClockTime>::new();
    segment.set_rate(piece.rate);
    segment.set_start(time(piece.ours));
    segment.set_position(time(piece.ours));
    segment.set_time(time(piece.ours));
    segment.set_base(time(piece.run));
    segment.upcast()
}

/// How many pictures `sink` showed since its pipeline started.
fn shown(sink: &gst::Element) -> u64 {
    sink.property::<Option<gst::Structure>>("stats").and_then(|s| s.get("rendered").ok()).unwrap_or(0)
}

/// The video and audio renderers on one clock. Without `GStreamer`'s parts,
/// it reports the failure instead.
pub struct Output {
    shared: Arc<Shared>,
    commands: Option<Sender<Command>>,
    sink: Option<gst::Element>,
}

/// `GStreamer`, with the part that shows pictures in GTK.
fn start() -> Result<()> {
    static STARTED: OnceLock<Result<()>> = OnceLock::new();
    STARTED
        .get_or_init(|| {
            gst::init().map_err(|e| e.to_string())?;
            gstgtk4::plugin_register_static().map_err(|e| e.to_string())
        })
        .clone()
}

impl Output {
    /// The renderers, and what shows the picture.
    pub fn new() -> (Self, Host) {
        match start().and_then(|()| make("gtk4paintablesink")) {
            Ok(sink) => {
                let paintable = sink.property::<gdk::Paintable>("paintable");
                let texture = paintable.property::<Option<gdk::GLContext>>("gl-context").is_some();
                (Self::over(sink, texture), Host::showing(&paintable))
            }
            Err(e) => {
                log::error!("no media player: {e}");
                let shared = Shared::default();
                *lock(&shared.error) = Some(e);
                (Self { shared: Arc::new(shared), commands: None, sink: None }, Host(gtk::Box::default().upcast()))
            }
        }
    }

    fn over(sink: gst::Element, texture: bool) -> Self {
        // Our pictures are not on the decoder's clock: it would drop the wrong ones.
        sink.set_property("qos", false);
        let shared = Arc::new(Shared::default());
        *lock(&shared.volume) = (1.0, std::env::var_os("SECOUSSE_MUTE").is_some());
        let (commands, received) = channel();
        let worker = Worker {
            sink: sink.clone(),
            texture,
            shared: Arc::clone(&shared),
            commands: commands.clone(),
            epoch: 0,
            opened: 0,
            playing: None,
            waiting: Default::default(),
            audio: None,
            way: 0,
            broken: false,
        };
        std::thread::spawn(move || worker.run(&received));
        Self { shared, commands: Some(commands), sink: Some(sink) }
    }

    fn tell(&self, command: Command) {
        if let Some(c) = &self.commands {
            let _ = c.send(command);
        }
    }

    fn push(&self, frames: &[&Frame], format: &Format, shift: f64) {
        let buffers = frames.iter().map(|f| {
            let mut buffer = gst::Buffer::from_slice(match format {
                Format::Video(sets) => annex_b(f, sets),
                Format::Audio { sample_rate, channels } => adts(&f.data, *sample_rate, *channels),
            });
            if let Some(b) = buffer.get_mut() {
                b.set_pts(time(f.pts + shift));
                b.set_dts(time(f.dts + shift));
                b.set_duration(time(f.duration));
                if !f.sync {
                    b.set_flags(gst::BufferFlags::DELTA_UNIT);
                }
            }
            buffer
        });
        self.tell(Command::Frames(buffers.collect(), format.clone()));
    }

    /// Decodes and shows a video frame at its time.
    pub fn show(&self, frame: &Frame, format: &Format, shift: f64) {
        self.push(&[frame], format, shift);
    }

    /// Plays audio frames at their time.
    pub fn play(&self, frames: &[&Frame], format: &Format, shift: f64) {
        self.push(frames, format, shift);
    }

    /// Opens the decoders while the buffer fills.
    pub fn prepare(&self, at: f64) {
        self.tell(Command::Prepare(at));
    }

    /// Drops what is queued.
    pub fn flush(&self) {
        let epoch = {
            let mut clock = lock(&self.shared.clock);
            *clock = Clock::default();
            self.shared.epoch.fetch_add(1, Ordering::SeqCst) + 1
        };
        self.shared.failed.store(false, Ordering::SeqCst);
        self.tell(Command::Flush(epoch));
    }

    /// The clock's time, in seconds.
    pub fn clock(&self) -> f64 {
        let clock = lock(&self.shared.clock);
        let run = clock.running.as_ref().and_then(|(p, map)| {
            // GStreamer keeps the time of the last pause as the start time.
            let run = if clock.held { p.start_time() } else { p.current_running_time() }?;
            Some((run.seconds_f64(), map))
        });
        run.map_or(clock.at, |(run, map)| lock(map).ours(run))
    }

    pub fn rate(&self) -> f32 {
        f32::from_bits(self.shared.rate.load(Ordering::Relaxed))
    }

    /// Runs the clock at `rate`, from `at` seconds when given.
    pub fn set_rate(&self, rate: f32, at: Option<f64>) {
        self.shared.rate.store(rate.to_bits(), Ordering::Relaxed);
        if let Some(at) = at {
            lock(&self.shared.clock).at = at;
        }
        self.tell(Command::Rate(rate, at));
    }

    pub fn set_muted(&self, on: bool) {
        lock(&self.shared.volume).1 = on || std::env::var_os("SECOUSSE_MUTE").is_some();
        self.tell(Command::Volume);
    }

    /// From 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        lock(&self.shared.volume).0 = volume;
        self.tell(Command::Volume);
    }

    /// The player failed: only a flush brings the picture back.
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::SeqCst)
    }

    /// The sound server moves the sound to a new output by itself.
    #[allow(clippy::unused_self, reason = "as the other systems' players")]
    pub fn needs_flush(&self) -> bool {
        false
    }

    /// Why the player failed.
    pub fn error(&self) -> Option<String> {
        lock(&self.shared.error).clone()
    }

    /// How many pictures were shown so far.
    pub fn shown(&self) -> Option<u32> {
        self.sink.as_ref().map(|s| u32::try_from(shown(s)).unwrap_or(u32::MAX))
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        *lock(&self.shared.clock) = Clock::default();
        self.tell(Command::Quit);
    }
}

/// `GStreamer` reads the list of its plug-ins: slow only the first time ever.
pub fn warm_up() {
    std::thread::spawn(start);
}

pub fn ready() -> bool {
    true
}

/// The picture's widget. On the window's thread only.
pub struct Host(gtk::Widget);

impl Host {
    fn showing(paintable: &gdk::Paintable) -> Self {
        let picture = gtk::Picture::for_paintable(paintable);
        picture.set_content_fit(gtk::ContentFit::Contain);
        // Lets the desktop show the pictures without GTK drawing them.
        let offload = gtk::GraphicsOffload::new(Some(&picture));
        // GTK 4.16: also with black bars around the picture.
        if offload.has_property("black-background") {
            offload.set_property("black-background", true);
        }
        Self(offload.upcast())
    }

    pub fn widget(&self) -> gtk::Widget {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::Map;

    #[test]
    #[allow(clippy::float_cmp, reason = "exact values")]
    fn maps_our_clock_through_the_rates() {
        let mut map = Map::starting(10.0, 1.0);
        assert_eq!(map.run(9.9), None);
        assert_eq!(map.run(12.0), Some(2.0));
        map.change(12.0, 2.0);
        assert_eq!(map.run(11.0), Some(1.0));
        assert_eq!(map.run(16.0), Some(4.0));
        assert_eq!(map.ours(4.0), 16.0);
        map.change(16.0, 1.0);
        assert_eq!((map.ours(5.0), map.ours(3.0), map.ours(1.0)), (17.0, 14.0, 11.0));
    }
}
