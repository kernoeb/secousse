//! Rewind controls of a player tile, as the Tauri app's `SeekBar` and
//! `VideoPlayer`: a timeline from the stream's start to now, back 30 s and
//! 10 s, forward 10 s, back to live, and the Left and Right arrows. The
//! player plays the VOD Twitch records during the broadcast (`player/vod.rs`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use nsh_core::JsonValue;
use nsh_core::prelude::*;
use nsh_core::{TouchEvent, TouchPhase};
use nsh_icon_lucide::Lucide;
use serde_json::json;

use crate::controls::Idle;
use crate::i18n::{t, tf};
use crate::replay::Playing;
use crate::state::{Ctx, Recorded};
use crate::style::{BORDER, ELEVATED, TWITCH, WHITE, c, ca, label, tl};
use crate::widgets::{lucide, tip_fn};

/// A seek this close to the VOD's end goes back to live.
const VOD_EDGE_MARGIN: f64 = 15.0;
/// Seeks go no earlier: the VOD's first seconds can be missing.
const VOD_START_MARGIN: f64 = 30.0;
/// A click on the timeline this close to now stays live.
const LIVE_SNAP: f64 = 15.0;
/// A seek goes no closer to the end of a past broadcast.
const END_MARGIN: f64 = 5.0;
/// How often a past broadcast that plays saves its place.
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// What the arrows and the small buttons skip, seconds.
const SKIP: f64 = 10.0;

/// A rewind in progress: the VOD's playlist and where to play it from.
#[derive(Clone, Debug, PartialEq)]
struct Session {
    /// The broadcast it belongs to: a new one is back to live.
    stream: String,
    vod: String,
    url: String,
    at: f64,
    /// Counts seeks, so a seek to the same point is still a change.
    seq: u64,
}

/// Why a past broadcast does not play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Twitch refuses it: sub-only, or deleted.
    Refused,
    Network,
}

/// What a tile's player shows of its broadcast: its id, VOD id, start (Unix ms).
#[derive(Clone, Debug, PartialEq)]
struct Broadcast {
    id: String,
    vod: Option<String>,
    started_ms: f64,
}

#[derive(Clone, Copy)]
pub struct Rewind {
    ctx: Ctx,
    id: u64,
    channel: Signal<String>,
    /// A past broadcast plays, not the live: the whole timeline is its own.
    recorded: Stored<Option<Recorded>>,
    popout: bool,
    /// It was played to its end.
    finished: Signal<bool>,
    failed: Signal<Option<Failure>>,
    /// When its place was last saved, and the place. None until it plays.
    saved: Stored<Option<(Instant, f64)>>,
    session: Signal<Option<Session>>,
    /// Waiting for the VOD's token.
    entering: Signal<bool>,
    /// Seconds since the stream started, and the VOD's length.
    position: Signal<f64>,
    edge: Signal<f64>,
    /// How far behind live, as shown.
    lag: Signal<f64>,
    /// The VOD plays (its first frames are on screen).
    started: Signal<bool>,
    /// The timeline's thumb is held: the controls stay while it is.
    held: Signal<bool>,
    /// The broadcast whose VOD Twitch refused (sub-only, deleted).
    blocked: Signal<Option<String>>,
    /// The player's: a seek from the keyboard shows its controls.
    idle: Idle,
    now: Signal<f64>,
    /// The tile's, which owns these signals: the VOD token loads under it, not
    /// under the timeline, which an info refresh rebuilds.
    owner: Owner,
}

thread_local! {
    /// The grid's tiles by channel: the main window's arrows seek the focused one.
    static TILES: RefCell<HashMap<String, Rewind>> = RefCell::new(HashMap::new());
    /// The small window's player.
    static PIP: RefCell<Option<Rewind>> = const { RefCell::new(None) };
    /// The rewinds on their way to another window, by channel.
    static MOVING: RefCell<HashMap<String, Session>> = RefCell::new(HashMap::new());
    /// Where each past broadcast that plays is: its id and seconds, by the key
    /// of [`Ctx::recorded`]. A player made again goes on from there.
    static PLACES: RefCell<HashMap<(bool, String), (String, f64)>> = RefCell::new(HashMap::new());
}

/// The past broadcast of `key` was picked or left: the next one starts anew.
pub fn forget_place(key: &(bool, String)) {
    PLACES.with(|p| p.borrow_mut().remove(key));
}

/// Keeps [`PLACES`] up to date. Once played to its end, it starts again.
fn keep_place(rw: Rewind, key: (bool, String), id: String) {
    effect(move || {
        let at = if rw.finished.get() { 0.0 } else { rw.position.get() };
        PLACES.with(|p| p.borrow_mut().insert(key.clone(), (id.clone(), at)));
    });
}

/// Plays `id` again if it is the past broadcast of `login` in the main or the
/// small window, and it ended or failed there.
pub fn play_again(login: &str, id: &str) {
    let small = || PIP.with(|p| *p.borrow()).filter(|rw| rw.channel.with_untracked(|c| c == login));
    let Some(rw) = TILES.with(|t| t.borrow().get(login).copied()).or_else(small) else { return };
    if !rw.recorded.with(|r| r.as_ref().is_some_and(|r| r.video.id == id)) {
        return;
    }
    if rw.failed.get_untracked().is_some() {
        rw.retry();
    } else if rw.finished.get_untracked() {
        rw.replay();
    }
}

/// Where a player with rewind sits. Only grid tiles go in [`TILES`]: a
/// pop-out's arrows seek its own player, so the two never clash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Grid,
    Popout,
    Pip,
}

/// Before `login`'s stream leaves its window: the player that takes it goes on
/// from the same place.
pub fn hand_over(login: &str, from: Slot) {
    let rw = match from {
        Slot::Grid => TILES.with(|t| t.borrow().get(login).copied()),
        Slot::Pip => PIP.with(|p| *p.borrow()),
        Slot::Popout => None,
    };
    let session = rw.and_then(|rw| rw.session.get_untracked().map(|s| Session { at: rw.position.get_untracked(), ..s }));
    MOVING.with(|m| match session {
        Some(s) => m.borrow_mut().insert(login.to_owned(), s),
        None => m.borrow_mut().remove(login),
    });
}

/// Before `login`'s tile becomes a pop-out: its past broadcast goes on there.
pub fn video_to_popout(ctx: Ctx, login: &str) {
    let Some(now) = ctx.recorded.with_untracked(|r| r.get(&(false, login.to_owned())).cloned()) else { return };
    let small = || PIP.with(|p| *p.borrow()).filter(|rw| rw.channel.with_untracked(|c| c == login));
    let at = TILES.with(|t| t.borrow().get(login).copied()).or_else(small).map_or(now.from, |rw| rw.position.get_untracked());
    ctx.play_video(true, login, now.video, at);
}

impl Rewind {
    fn new(ctx: Ctx, popout: bool, channel: &str, idle: Idle, recorded: Option<Recorded>) -> Rewind {
        static IDS: AtomicU64 = AtomicU64::new(0);
        let now = signal(crate::time::now_ms());
        set_interval(Duration::from_secs(1), move || now.set(crate::time::now_ms()));
        let rw = Rewind {
            ctx,
            id: IDS.fetch_add(1, Ordering::Relaxed),
            channel: signal(channel.to_owned()),
            popout,
            finished: signal(false),
            failed: signal(None),
            saved: stored(None),
            session: signal(None),
            entering: signal(false),
            position: signal(recorded.as_ref().map_or(0.0, |r| r.from)),
            edge: signal(recorded.as_ref().map_or(0.0, |r| r.video.length)),
            recorded: stored(recorded),
            lag: signal(0.0),
            started: signal(false),
            held: signal(false),
            blocked: signal(None),
            idle,
            now,
            owner: Owner::current(),
        };
        // The clock itself, not `now`: it ticks out of step with the position,
        // and their difference would jump back and forth.
        effect(move || {
            now.get();
            let position = rw.position.get();
            if let Some(b) = rw.broadcast() {
                let lag = (crate::time::now_ms() - b.started_ms) / 1000.0 - position;
                rw.lag.set(steady(rw.lag.get_untracked(), lag));
            }
        });
        // A new broadcast (or none) ends a rewind of the previous one.
        effect(move || {
            let id = rw.broadcast().map(|b| b.id);
            if rw.session.with_untracked(|s| s.as_ref().is_some_and(|s| Some(&s.stream) != id.as_ref())) {
                rw.session.set(None);
            }
        });
        rw
    }

    fn broadcast(self) -> Option<Broadcast> {
        if let Some(id) = self.recorded.with(|r| r.as_ref().map(|r| r.video.id.clone())) {
            return Some(Broadcast { id: format!("video {id}"), vod: Some(id), started_ms: 0.0 });
        }
        let login = self.channel.get();
        let stream = self.ctx.info.with(|i| i.get(&login).and_then(|c| c.stream.clone()))?;
        Some(Broadcast { id: stream.id, vod: stream.archive_id, started_ms: crate::time::parse_iso_ms(&stream.started_at)? })
    }

    fn is_video(self) -> bool {
        self.recorded.with(|r| r.is_some())
    }

    /// Saves the place of a past broadcast that played, if it moved.
    fn save_place(self) {
        let Some((_, before)) = self.saved.get() else { return };
        let at = if self.finished.get_untracked() { self.edge.get_untracked() } else { self.position.get_untracked() };
        let Some(id) = self.recorded.with(|r| r.as_ref().map(|r| r.video.id.clone())) else { return };
        self.saved.replace(Some((Instant::now(), at)));
        #[allow(clippy::float_cmp, reason = "the same number, not a computed one")]
        if at != before {
            self.ctx.history.update(|h| h.watched(&id, at));
            self.ctx.history.with_untracked(crate::history::History::save);
        }
    }

    pub fn failure(self) -> Option<Failure> {
        self.failed.get()
    }

    /// The past broadcast was played to its end.
    pub fn finished(self) -> bool {
        self.finished.get()
    }

    pub fn replay(self) {
        self.seek(0.0);
    }

    /// Tries a past broadcast again from where it failed.
    pub fn retry(self) {
        self.failed.set(None);
        self.seek(self.position.get_untracked());
    }

    /// Changes with each seek. None while live.
    pub fn seeks(self) -> Option<u64> {
        self.session.with(|s| s.as_ref().map(|s| s.seq))
    }

    /// Seconds from the stream's start to now, or a past broadcast's length.
    fn elapsed(self, b: &Broadcast) -> f64 {
        if self.is_video() {
            return self.edge.get();
        }
        ((self.now.get() - b.started_ms) / 1000.0).max(0.0)
    }

    pub fn rewound(self) -> bool {
        self.session.with(Option::is_some)
    }

    pub fn dragging(self) -> bool {
        self.held.get()
    }

    pub fn visible(self) -> bool {
        if self.is_video() {
            return self.failed.get().is_none();
        }
        self.rewound() || self.broadcast().is_some_and(|b| b.vod.is_some() && self.blocked.with(|x| x.as_ref() != Some(&b.id)))
    }

    /// The channel has a live to go back to.
    fn channel_live(self) -> bool {
        let login = self.channel.get();
        self.ctx.info.with(|i| i.get(&login).is_some_and(|c| c.stream.is_some()))
    }

    /// Where the timeline's thumb is, 0 to 1.
    fn fraction(self) -> f32 {
        let Some(b) = self.broadcast() else { return 1.0 };
        let elapsed = self.elapsed(&b);
        if elapsed <= 0.0 || !(self.is_video() || self.rewound()) {
            return if self.is_video() { 0.0 } else { 1.0 };
        }
        #[allow(clippy::cast_possible_truncation, reason = "a fraction")]
        let f = (self.position.get() / elapsed).clamp(0.0, 1.0) as f32;
        f
    }

    /// `target` is in seconds from the stream's start, which is also the VOD's own time.
    fn seek(self, target: f64) {
        let Some(b) = untracked(|| self.broadcast()) else { return };
        let video = self.is_video();
        let (first, margin) = if video { (0.0, END_MARGIN) } else { (VOD_START_MARGIN, VOD_EDGE_MARGIN) };
        if self.session.get_untracked().is_none() {
            let Some(vod) = b.vod else { return };
            self.position.set(target.max(first));
            // More seeks while the token loads only move the target.
            if self.entering.get_untracked() {
                return;
            }
            self.entering.set(true);
            let task = async move {
                let id = vod.clone();
                let res = secousse_core::spawn(async move { secousse_core::client().get_vod_playback(&id).await }).await;
                self.entering.set(false);
                match res {
                    Ok(Ok(data)) => {
                        let Some(url) = data.get("url").and_then(JsonValue::as_str).map(str::to_owned) else { return };
                        let length = data.get("lengthSeconds").and_then(JsonValue::as_f64).unwrap_or(0.0);
                        let latest = if length > 0.0 { length - margin } else { f64::INFINITY };
                        let at = self.position.get_untracked().min(latest).max(first);
                        log::info!("rewind {vod}: {length:.0} s recorded, from {at:.0} s");
                        if length > 0.0 {
                            self.edge.set(length);
                        }
                        self.start_at(b.id, vod, url, at);
                    }
                    Ok(Err(e)) => {
                        let e = format!("{e:#}");
                        log::warn!("rewind {vod}: {e}");
                        let refused = e.contains("restricted") || e.contains("No VOD token");
                        if video {
                            self.failed.set(Some(if refused { Failure::Refused } else { Failure::Network }));
                        } else if refused {
                            // Sub-only or missing: hide the timeline for this broadcast.
                            self.blocked.set(Some(b.id));
                        }
                    }
                    Err(e) => {
                        log::warn!("rewind {vod}: {e}");
                        if video {
                            self.failed.set(Some(Failure::Network));
                        }
                    }
                }
            };
            self.owner.run(|| {
                spawn(task);
            });
            return;
        }
        if video {
            if let Some(s) = self.session.get_untracked() {
                let latest = (self.edge.get_untracked() - END_MARGIN).max(0.0);
                self.start_at(s.stream, s.vod, s.url, target.clamp(0.0, latest));
            }
            return;
        }
        // The edge is stale until the VOD plays, so it cannot end a rewind yet.
        if self.started.get_untracked() && target >= self.edge.get_untracked() - VOD_EDGE_MARGIN {
            self.go_live();
            return;
        }
        if let Some(s) = self.session.get_untracked() {
            self.start_at(s.stream, s.vod, s.url, target.max(VOD_START_MARGIN));
        }
    }

    fn start_at(self, stream: String, vod: String, url: String, at: f64) {
        let seq = self.session.with_untracked(|s| s.as_ref().map_or(0, |s| s.seq + 1));
        // At once: the chat must not take the new position for the old seek's.
        batch(|| {
            self.position.set(at);
            self.started.set(false);
            self.finished.set(false);
            self.session.set(Some(Session { stream, vod, url, at, seq }));
        });
    }

    /// From a past broadcast, back to the channel: its live, or its offline page.
    pub fn go_live(self) {
        if self.is_video() {
            let login = self.channel.get_untracked();
            self.ctx.leave_video(self.popout, &login);
            return;
        }
        self.session.set(None);
        self.started.set(false);
    }

    fn skip(self, seconds: f64) {
        let Some(b) = untracked(|| self.broadcast()) else { return };
        let from = if self.is_video() || self.session.with_untracked(Option::is_some) || self.entering.get_untracked() {
            self.position.get_untracked()
        } else {
            untracked(|| self.elapsed(&b))
        };
        self.seek(from + seconds);
    }

    /// The player's `rewind` prop.
    pub fn prop(self) -> JsonValue {
        self.session.with(|s| s.as_ref().map_or(JsonValue::Null, |s| json!({ "url": s.url, "at": s.at, "seq": s.seq })))
    }

    pub fn on_player_event(self, e: &NativeEvent) {
        match &*e.name {
            // Sent before the last seek, it tells the old place.
            "vod" if e.data.get("seq").and_then(JsonValue::as_u64).is_some_and(|n| self.session.with_untracked(|s| s.as_ref().is_some_and(|s| s.seq != n))) => {}
            "vod" if self.rewound() => {
                if let Some(p) = e.data.get("position").and_then(JsonValue::as_f64) {
                    self.position.set(p);
                }
                if let Some(edge) = e.data.get("edge").and_then(JsonValue::as_f64).filter(|x| *x > 0.0) {
                    self.edge.set(edge);
                }
                let is = |key: &str| e.data.get(key).and_then(JsonValue::as_bool).unwrap_or(false);
                self.started.set(is("started"));
                if self.is_video() && is("finished") && !self.finished.get_untracked() {
                    self.finished.set(true);
                    self.save_place();
                }
                if self.is_video() && is("started") {
                    match self.saved.get() {
                        // Its first pictures: none of it is saved yet.
                        None => {
                            self.saved.replace(Some((Instant::now(), f64::NAN)));
                            self.save_place();
                        }
                        Some((when, _)) if when.elapsed() >= SAVE_EVERY => self.save_place(),
                        Some(_) => {}
                    }
                }
            }
            "vodError" => {
                let refused = e.data.get("status").and_then(JsonValue::as_u64).is_some_and(|s| (400..500).contains(&s));
                if self.is_video() {
                    self.failed.set(Some(if refused { Failure::Refused } else { Failure::Network }));
                    self.session.set(None);
                    self.started.set(false);
                    return;
                }
                if refused && let Some(s) = self.session.get_untracked() {
                    self.blocked.set(Some(s.stream));
                }
                self.go_live();
            }
            _ => {}
        }
    }
}

/// What to show for a delay now of `lag`: the player tells its position every
/// half second, so a smaller change than that is no change.
fn steady(shown: f64, lag: f64) -> f64 {
    if (lag - shown).abs() > 0.8 { lag } else { shown }
}

/// `-h:mm:ss`: how far behind live.
fn behind(seconds: f64) -> String {
    format!("-{}", crate::time::hms(seconds))
}

/// The rewind state of a player on `channel`. The player's `rewind` prop
/// reads [`Rewind::prop`] and its events go to [`Rewind::on_player_event`].
/// With a `recorded` broadcast, it plays that from the start.
pub fn attach(ctx: Ctx, slot: Slot, channel: &str, idle: Idle, recorded: Option<Recorded>) -> Rewind {
    let key = (slot == Slot::Popout, channel.to_owned());
    let video = recorded.as_ref().map(|r| r.video.id.clone());
    let place = PLACES.with(|p| p.borrow().get(&key).filter(|(id, _)| Some(id) == video.as_ref()).map(|(_, at)| *at));
    let from = recorded.as_ref().map(|r| place.unwrap_or(r.from));
    let rw = Rewind::new(ctx, slot == Slot::Popout, channel, idle, recorded);
    let moved = MOVING.with(|m| m.borrow_mut().remove(channel));
    // Only of what plays now: another broadcast can have been picked since.
    if let Some(s) = moved.filter(|s| from.is_none() || untracked(|| rw.broadcast()).is_some_and(|b| b.id == s.stream)) {
        rw.position.set(s.at);
        rw.session.set(Some(s));
    } else if let Some(from) = from {
        rw.seek(from);
    }
    if let Some(id) = video {
        keep_place(rw, key, id);
        // When it is left or changes window, and when the app quits.
        cleanup(move || rw.save_place());
        nsh_core::element::desktop::on_app_quit(move || {
            rw.save_place();
            async {}
        });
    }
    tell_chat(ctx, slot, channel, rw);
    match slot {
        Slot::Grid => {
            let key = channel.to_owned();
            TILES.with(|t| t.borrow_mut().insert(key.clone(), rw));
            cleanup(move || {
                TILES.with(|t| {
                    let mut t = t.borrow_mut();
                    if t.get(&key).is_some_and(|x| x.id == rw.id) {
                        t.remove(&key);
                    }
                });
            });
            bind_arrows(move || ctx.focused().and_then(|ch| TILES.with(|t| t.borrow().get(&ch).copied())));
            if ctx.prefs.with_untracked(|p| p.grid_channels.first().is_some_and(|c| c == channel)) {
                test_seeks(rw);
            }
        }
        // Bound in the pop-out's window, so its arrows act there only.
        Slot::Popout => bind_arrows(move || Some(rw)),
        Slot::Pip => {
            PIP.with(|p| *p.borrow_mut() = Some(rw));
            cleanup(move || {
                PIP.with(|p| {
                    p.borrow_mut().take_if(|x| x.id == rw.id);
                });
            });
            bind_arrows(move || Some(rw));
        }
    }
    rw
}

/// Keeps [`Ctx::replays`] up to date, which the channel's chat follows. The
/// small window's stream has its chat in the main one.
fn tell_chat(ctx: Ctx, slot: Slot, channel: &str, rw: Rewind) {
    let key = (slot == Slot::Popout, channel.to_owned());
    let of = key.clone();
    effect(move || {
        let playing = rw.session.with(|s| s.as_ref().map(|s| Playing { player: rw.id, vod: s.vod.clone(), seq: s.seq, at: rw.position.get() }));
        untracked(|| match playing {
            Some(p) => ctx.replays.update(|r| {
                r.insert(of.clone(), p);
            }),
            None => end_replay(ctx, &of, rw.id),
        });
    });
    cleanup(move || end_replay(ctx, &key, rw.id));
}

fn end_replay(ctx: Ctx, key: &(bool, String), player: u64) {
    if ctx.replays.with_untracked(|r| r.get(key).is_some_and(|p| p.player == player)) {
        ctx.replays.update(|r| {
            r.remove(key);
        });
    }
}

/// Binds the arrows in the current window. Every grid tile binds them and
/// only the newest binding fires, so each one seeks the focused tile.
fn bind_arrows(target: impl Fn() -> Option<Rewind> + Copy + 'static) {
    let focused_tile = move || untracked(target).filter(|rw| untracked(|| rw.visible()));
    let options = KeyOptions { repeat: true, ..KeyOptions::default() };
    on_key_with("left", options, move |_: &str| {
        if let Some(rw) = focused_tile() {
            rw.idle.mark();
            rw.skip(-SKIP);
        }
    });
    // Live is already the furthest point: only a rewound player moves forward.
    on_key_with("right", options, move |_: &str| {
        if let Some(rw) = focused_tile().filter(|rw| untracked(|| rw.rewound())) {
            rw.idle.mark();
            rw.skip(SKIP);
        }
    });
}

/// `SECOUSSE_TEST_SEEKS=20:-10,40:-300,60:live`: at 20 s after start, back
/// 10 s; at 40 s, back 300 s; at 60 s, live. Tests rewind with no keyboard.
fn test_seeks(rw: Rewind) {
    let Ok(script) = std::env::var("SECOUSSE_TEST_SEEKS") else { return };
    for step in script.split(',') {
        let Some((secs, what)) = step.split_once(':') else { continue };
        let Ok(secs) = secs.trim().parse::<f64>() else { continue };
        let what = what.trim().to_owned();
        set_timeout(Duration::from_secs_f64(secs), move || {
            log::info!("test: seek {what}");
            match what.parse::<f64>() {
                Ok(delta) => rw.skip(delta),
                Err(_) => rw.go_live(),
            }
        });
    }
}

/// The timeline from the stream's start to now, at the top of the control
/// bar. The seek fires on release, not while dragging.
pub fn timeline(rw: Rewind) -> View {
    let dragging = rw.held;
    let width = signal(0.0_f32);
    let drag = signal(None::<f32>);
    let hover = signal(None::<f32>);
    let fraction_at = move |x: f32| (x / width.get_untracked().max(1.0)).clamp(0.0, 1.0);
    let fraction = move || drag.get().unwrap_or_else(|| rw.fraction());
    let tooltip = dynamic(move || {
        let f = drag.get().or_else(|| hover.get())?;
        let b = rw.broadcast()?;
        let w = width.get();
        Some(
            view()
                .absolute()
                .bottom(px(18.0))
                .left(px((f * w - 32.0).clamp(0.0, (w - 64.0).max(0.0))))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(c(BORDER))
                .bg(c(ELEVATED))
                .pointer_events(PointerEvents::None)
                .child(label(
                    if rw.is_video() { crate::time::hms(rw.elapsed(&b) * f64::from(f)) } else { behind(rw.elapsed(&b) * f64::from(1.0 - f)) },
                    12.0,
                    WHITE,
                )),
        )
    });
    // As `SeekBar.tsx`: the track thickens and the thumb shows on hover.
    let active = move || hover.get().is_some() || drag.get().is_some();
    // Gone mid-drag (the VOD was refused), it never hears the release.
    cleanup(move || {
        dragging.try_set(false);
    });
    view()
        .test_id("timeline")
        .h(px(16.0))
        .justify_center()
        .cursor(Cursor::Pointer)
        .on_layout(move |b: &Bounds<Points>| width.set(b.size.width.0))
        .on_mouse_move(move |e: &MouseEvent| hover.set(Some(fraction_at(e.position.x.0))))
        .on_mouse_leave(move |_: &MouseEvent| hover.set(None))
        // Touches, not mouse moves: they go on once the mouse is off the bar.
        .on_touch(move |e: &TouchEvent| {
            if let (TouchPhase::Start | TouchPhase::Move, Some(p)) = (e.phase, e.points.first()) {
                drag.set(Some(fraction_at(p.location.x.0)));
                dragging.set(true);
                return;
            }
            dragging.set(false);
            let Some(f) = drag.get_untracked() else { return };
            drag.set(None);
            if e.phase == TouchPhase::Cancel {
                return;
            }
            let Some(b) = untracked(|| rw.broadcast()) else { return };
            let elapsed = untracked(|| rw.elapsed(&b));
            let target = f64::from(f) * elapsed;
            if rw.is_video() || untracked(|| rw.rewound()) || target < elapsed - LIVE_SNAP {
                rw.seek(target);
            }
        })
        .child(
            view()
                .h(move || px(if active() { 6.0 } else { 4.0 }))
                .rounded(px(3.0))
                .bg(ca(WHITE, 0.3))
                .pointer_events(PointerEvents::None)
                .child(view().flex_1().rounded(px(3.0)).bg(c(TWITCH)).w(move || px(fraction() * width.get()))),
        )
        .child(
            view()
                .absolute()
                .top(px(2.0))
                .left(move || px(fraction() * width.get() - 6.0))
                .size(px(12.0))
                .rounded(px(6.0))
                .bg(c(WHITE))
                .opacity(move || if active() { 1.0_f32 } else { 0.0 })
                .pointer_events(PointerEvents::None),
        )
        .child(tooltip)
}

fn button(content: View, hint: impl Fn() -> String + 'static, on_press: impl Fn() + 'static) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(8.0))
        .rounded(px(4.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(ca(WHITE, 0.2)))
        .tooltip(tip_fn(hint))
        .on_press(on_press)
        .child(content)
}

/// Back 30 and 10 s; while rewound, forward 10 s, how far behind, and live.
/// Only the way back to live without room for `skips`: the timeline and the
/// arrow keys do the rest. `backs` keeps the skips back on their own.
pub fn buttons(rw: Rewind, skips: Memo<bool>, backs: Memo<bool>) -> View {
    let back = move |seconds: u32| {
        button(
            view().flex_row().items_center().gap(px(2.0)).child(lucide(Lucide::RotateCcw, 16.0, WHITE)).child(label(seconds.to_string(), 12.0, WHITE)),
            move || tf("player.rewind", &[("seconds", &seconds.to_string())]),
            move || rw.skip(-f64::from(seconds)),
        )
        .test_id(&format!("rewind-{seconds}"))
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(dynamic(move || backs.get().then(|| view().flex_row().items_center().gap(px(4.0)).child(back(30)).child(back(10)))))
        .child(dynamic(move || {
            (rw.is_video() || rw.rewound()).then(|| {
                let behind_now = move || {
                    if rw.is_video() {
                        let length = rw.edge.get();
                        format!("{} / {}", crate::time::hms(rw.position.get().min(length)), crate::time::hms(length))
                    } else {
                        behind(rw.lag.get())
                    }
                };
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(dynamic(move || {
                        skips.get().then(|| {
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(button(
                                    view().flex_row().items_center().gap(px(2.0)).child(label("10", 12.0, WHITE)).child(lucide(Lucide::RotateCw, 16.0, WHITE)),
                                    || tf("player.forward", &[("seconds", "10")]),
                                    move || rw.skip(SKIP),
                                ))
                                .child(text(behind_now).text_size(px(12.0)).text_color(c(WHITE)).whitespace_nowrap().px(px(4.0)))
                        })
                    }))
                    .child(dynamic(move || {
                        if !rw.channel_live() {
                            return button(view().child(lucide(Lucide::X, 16.0, WHITE)), || t("videos.leave"), move || rw.go_live()).test_id("leave-video");
                        }
                        button(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(view().size(px(8.0)).rounded(px(4.0)).bg(ca(WHITE, 0.5)))
                                .child(tl("player.live", 12.0, WHITE).font_weight(FontWeight::BOLD)),
                            || t("player.backToLive"),
                            move || rw.go_live(),
                        )
                        .px(px(8.0))
                        .py(px(4.0))
                        .test_id("back-to-live")
                    }))
            })
        }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_a_constant_delay_still() {
        let mut shown = 0.0;
        let mut texts = Vec::new();
        // Playing 312 s behind, the position up to half a second old.
        for late in [0.0, 0.5, 0.02, 0.49, 0.1] {
            shown = super::steady(shown, 311.9 + late);
            texts.push(super::behind(shown));
        }
        assert_eq!(texts, ["-0:05:11"; 5]);
        // Paused, it grows with each second.
        assert_eq!(super::behind(super::steady(shown, 312.9)), "-0:05:12");
    }

    #[test]
    fn writes_how_far_behind_live() {
        assert_eq!(super::behind(0.0), "-0:00:00");
        assert_eq!(super::behind(-3.0), "-0:00:00");
        assert_eq!(super::behind(3725.9), "-1:02:05");
    }
}
