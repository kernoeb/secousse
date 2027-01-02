//! One player with its controls, as the Tauri app's `VideoPlayer.tsx`: play
//! and pause, sound, quality, fullscreen, the LIVE badge, the loading and
//! offline states. The controls show while the pointer moves, then hide.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use nsh_core::desktop::WindowMode;
use nsh_core::element::desktop::current_window;
use std::rc::Rc;

use nsh_core::prelude::*;
use nsh_core::{TouchEvent, TouchPhase};
use nsh_icon_lucide::Lucide;
use serde_json::json;

use crate::i18n::{t, tf, viewers};
use crate::state::{Ctx, Recorded};
use crate::style::{BASE, BORDER, ELEVATED, HOVER, LIVE, MUTED, TWITCH, WHITE, c, ca, label, tl};
use crate::widgets::{avatar, lucide, tip_fn};

/// As the Tauri app's `useIdleTimer(2500)`, in 500 ms ticks.
const IDLE_TICKS: u32 = 5;
/// From this width the viewer count and a grid tile's name fit side by side.
pub const WIDE: f32 = 440.0;
/// Below this a tile has no room for its name, nor, rewound, for the quality.
pub const TINY: f32 = 300.0;
/// The widths the skip buttons need: live, and rewound, when more of them show.
const SKIPS_LIVE: f32 = 360.0;
const SKIPS_REWOUND: f32 = 500.0;
/// The small window's button and its gap, which the widths above leave out.
const PIP_BUTTON: f32 = 40.0;
/// Below this a phone, once rewound, has room for the skips back or the quality.
const PHONE_QUALITY: f32 = 384.0;
/// The quality menu's title and borders, above its list.
const MENU_TITLE: f32 = 40.0;
const TICK: Duration = Duration::from_millis(500);
const SLIDER_WIDTH: f32 = 80.0;
const THUMB: f32 = 12.0;

/// The player's part in a phone's screen: it can be dragged to a corner.
#[derive(Clone)]
pub struct Phone {
    /// Makes the layer over the video take the drag.
    pub drag: Rc<dyn Fn(View) -> View>,
    /// Too small for controls: in the corner, or over another app.
    pub bare: Memo<bool>,
    /// Set by the player: a stream is on, and not paused.
    pub playing: Signal<bool>,
    /// Counts the presses of the small window's button.
    pub presses: Signal<u32>,
}

pub struct Options {
    /// Muted because another tile has the focus.
    pub force_muted: Box<dyn Fn() -> bool>,
    /// A tile of a grid of several: sound settings are not saved, and only
    /// the grid's bar goes fullscreen.
    pub compact: Memo<bool>,
    /// The fullscreen state the button and a double click toggle, if any.
    pub fullscreen: Option<Signal<bool>>,
    /// What a phone adds to it.
    pub phone: Option<Phone>,
    /// Where the player is, for its rewind controls.
    pub rewind: Option<crate::seekbar::Slot>,
    /// A click on the video: a grid tile takes the focus.
    pub focus: Option<Rc<dyn Fn()>>,
}

/// Shows the controls while the pointer moves, hides them about 2.5 s after
/// it stops. One timer ticks while they show, however often the pointer moves.
#[derive(Clone, Copy)]
pub struct Idle {
    pub active: Signal<bool>,
    moved: Signal<bool>,
    still: Signal<u32>,
}

/// `SECOUSSE_KEEP_CONTROLS`: once shown they stay, for the tests.
fn kept() -> bool {
    std::env::var_os("SECOUSSE_KEEP_CONTROLS").is_some()
}

impl Idle {
    pub fn new() -> Self {
        Idle { active: signal(false), moved: signal(false), still: signal(0) }
    }

    pub fn mark(self) {
        self.moved.set(true);
        if !self.active.get_untracked() {
            self.active.set(true);
            self.still.set(0);
            self.tick();
        }
    }

    fn tick(self) {
        set_timeout(TICK, move || {
            if !self.active.get_untracked() {
                return;
            }
            if self.moved.get_untracked() {
                self.moved.set(false);
                self.still.set(0);
            } else {
                self.still.update(|n| *n += 1);
            }
            if self.still.get_untracked() >= IDLE_TICKS && !kept() {
                self.active.set(false);
            } else {
                self.tick();
            }
        });
    }

    pub fn reset(self) {
        if kept() {
            return;
        }
        self.active.set(false);
    }
}

/// What one player shows and asks for.
#[derive(Clone, Copy)]
struct State {
    paused: Signal<bool>,
    muted: Signal<bool>,
    volume: Signal<f64>,
    volume_hover: Signal<bool>,
    /// The volume thumb is held, wherever the mouse is.
    volume_held: Signal<bool>,
    /// The renditions (name, height), best first.
    levels: Signal<Vec<(String, u32)>>,
    /// The quality picked: None for Auto.
    choice: Signal<Option<String>>,
    /// The saved height was tried against the first list of renditions.
    initialized: Signal<bool>,
    menu: Signal<bool>,
    loading: Signal<bool>,
    /// A frame was shown: a later wait shows only the spinner, not the dim
    /// "Loading stream..." overlay.
    shown_frame: Signal<bool>,
}

thread_local! {
    /// The quality picked in each tile and in the small window, by channel:
    /// the saved one is only the last pick, whatever its stream.
    static PICKED: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
    /// Those of the streams on their way to another window.
    static MOVING: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
}

/// Before `login`'s stream leaves its window: the player that takes it keeps
/// its quality.
#[cfg(not(target_os = "android"))]
pub fn hand_over(login: &str) {
    let picked = PICKED.with(|p| p.borrow().get(login).cloned());
    MOVING.with(|m| match picked {
        Some(choice) => m.borrow_mut().insert(login.to_owned(), choice),
        None => m.borrow_mut().remove(login),
    });
}

impl State {
    /// Back from the small window: what was changed there is in the preferences.
    fn reload(self, ctx: Ctx, force: Memo<bool>, compact: Memo<bool>) {
        let (volume, muted) = ctx.prefs.with(|p| (p.volume, p.muted));
        self.volume.set(volume);
        self.muted.set(force.get() || (!compact.get() && muted));
        self.paused.set(false);
        self.choice.set(None);
        self.initialized.set(false);
    }
}

pub fn player(ctx: Ctx, channel: &str, opts: Options) -> View {
    let Options { force_muted, compact, fullscreen, rewind, focus, phone } = opts;
    let force = computed(force_muted);
    let volume = ctx.prefs.with_untracked(|p| p.volume);
    let s = State {
        paused: signal(false),
        muted: signal(false),
        volume: signal(volume),
        volume_hover: signal(false),
        volume_held: signal(false),
        levels: signal(Vec::new()),
        choice: signal(None),
        initialized: signal(false),
        menu: signal(false),
        loading: signal(true),
        shown_frame: signal(false),
    };
    // In a grid the focused tile has the sound whatever was saved, so focus
    // moves hold no surprise; alone, the saved mute holds.
    effect(move || {
        let on = force.get() || (!compact.get() && ctx.prefs.with_untracked(|p| p.muted));
        untracked(|| s.muted.set(on));
    });
    let offline = {
        let ch = channel.to_owned();
        computed(move || ctx.info.with(|i| i.get(&ch).is_some_and(|c| c.stream.is_none())))
    };
    let ch = channel.to_owned();
    #[cfg(not(target_os = "android"))]
    let away = {
        let ch = channel.to_owned();
        computed(move || rewind == Some(crate::seekbar::Slot::Grid) && crate::pip::away(ctx, &ch))
    };
    let popout = rewind == Some(crate::seekbar::Slot::Popout);
    let recorded = {
        let key = (popout, channel.to_owned());
        computed(move || ctx.recorded.with(|r| r.get(&key).cloned()))
    };
    // The past broadcast of the last player shown, if it was one.
    let before = stored(None::<String>);
    #[cfg(not(target_os = "android"))]
    let left = stored(false);
    view().flex_1().min_h(px(0.0)).min_w(px(0.0)).bg(c(0)).child(dynamic(move || {
        #[cfg(not(target_os = "android"))]
        if away.get() {
            left.replace(true);
            return crate::pip::placeholder(ctx, &ch).into_element();
        }
        #[cfg(not(target_os = "android"))]
        if left.replace(false) {
            untracked(|| s.reload(ctx, force, compact));
        }
        let video = recorded.get();
        let id = video.as_ref().map(|r| r.video.id.clone());
        if before.replace(id.clone()) != id {
            // The live's renditions have other names, and its pause is over.
            untracked(|| {
                s.choice.set(None);
                s.initialized.set(false);
                s.levels.set(Vec::new());
                s.paused.set(false);
            });
        }
        if video.is_none() && offline.get() {
            // A phone lists them under the player, and the small window has no room.
            let list = phone.is_none() && rewind != Some(crate::seekbar::Slot::Pip);
            let page = offline_view(ctx, &ch, list.then_some(popout), focus.clone());
            match &phone {
                Some(p) => (p.drag)(page),
                None => page.when(rewind == Some(crate::seekbar::Slot::Pip), |v| v.window_drag(true)),
            }
            .into_element()
        } else {
            live_view(ctx, &ch, s, force, compact, fullscreen, rewind, focus.clone(), phone.clone(), video).into_element()
        }
    }))
}

/// With `videos` (whether it is a pop-out's), the past broadcasts are listed below.
fn offline_view(ctx: Ctx, channel: &str, videos: Option<bool>, focus: Option<Rc<dyn Fn()>>) -> View {
    let info = ctx.info.with_untracked(|i| i.get(channel).cloned());
    let name = info.as_ref().map(|c| c.display_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| channel.to_owned());
    let pic = info.map(|c| c.avatar).filter(|a| !a.is_empty());
    let page = view().flex_1().bg(c(BASE));
    let head = view()
        .items_center()
        .gap(px(16.0))
        .child(pic.map(|a| avatar(a, 96.0).border(px(4.0)).border_color(c(BORDER))))
        .child(
            view()
                .items_center()
                .child(label(name, 20.0, WHITE).font_weight(FontWeight::BOLD))
                .child(tl("channel.offlineLong", 16.0, MUTED).mt(px(4.0))),
        );
    let Some(popout) = videos else {
        return page.items_center().justify_center().child(head);
    };
    page.child(
        scroll().flex_1().min_h(px(0.0)).child(
            view().items_center().gap(px(24.0)).px(px(16.0)).py(px(32.0)).child(head).child(view().w_full().max_w(px(640.0)).child(crate::videos::list(ctx, popout, channel, move || {
                if let Some(focus) = &focus {
                    focus();
                }
            }))),
        ),
    )
}

/// Plays or pauses, or plays a past broadcast that ended from its start.
fn toggle_play(s: State, rewind: Option<crate::seekbar::Rewind>) {
    match rewind.filter(|rw| untracked(|| rw.finished())) {
        Some(rw) => rw.replay(),
        None => s.paused.update(|p| *p = !*p),
    }
}

#[allow(clippy::too_many_arguments, reason = "the player's parts, passed once")]
fn live_view(
    ctx: Ctx,
    channel: &str,
    s: State,
    force: Memo<bool>,
    compact: Memo<bool>,
    fullscreen: Option<Signal<bool>>,
    slot: Option<crate::seekbar::Slot>,
    focus: Option<Rc<dyn Fn()>>,
    phone: Option<Phone>,
    recorded: Option<Recorded>,
) -> View {
    let is_video = recorded.is_some();
    let bare = phone.as_ref().map(|p| p.bare);
    let focus_layer = focus.clone();
    let idle = Idle::new();
    let rewind = slot.map(|slot| crate::seekbar::attach(ctx, slot, channel, idle, recorded));
    if let Some(rw) = rewind {
        follow_video(s, rw);
    }
    if let Some((playing, presses)) = phone.as_ref().map(|p| (p.playing, p.presses)) {
        effect(move || {
            let on = !s.paused.get();
            playing.set(on);
        });
        let seen = stored(presses.get_untracked());
        effect(move || {
            let n = presses.get();
            if seen.replace(n) != n {
                toggle_play(s, rewind);
            }
        });
        cleanup(move || playing.set(false));
    }
    // A grid of several goes fullscreen from its bar only.
    let fullscreen = move || fullscreen.filter(|_| !compact.get());
    // A new player: back from offline, or a new broadcast.
    untracked(|| {
        s.loading.set(true);
        s.shown_frame.set(false);
        if let Some(choice) = MOVING.with(|m| m.borrow_mut().remove(channel)) {
            s.choice.set(choice);
            s.initialized.set(true);
        }
    });
    if matches!(slot, Some(crate::seekbar::Slot::Grid | crate::seekbar::Slot::Pip)) {
        let ch = channel.to_owned();
        effect(move || {
            let picked = s.initialized.get().then(|| s.choice.get());
            PICKED.with(|p| match picked {
                Some(choice) => p.borrow_mut().insert(ch.clone(), choice),
                // Not known yet: the saved one applies.
                None => p.borrow_mut().remove(&ch),
            });
        });
    }
    let dragging = move || rewind.is_some_and(crate::seekbar::Rewind::dragging);
    // A memo: controls rebuilt while they stay shown would drop a drag on the timeline.
    let shown = computed(move || !bare.is_some_and(|b| b.get()) && (idle.active.get() || s.paused.get() || s.menu.get() || s.volume_held.get() || dragging()));
    let show = move || shown.get();
    let rewound = move || rewind.is_some_and(crate::seekbar::Rewind::rewound);
    let saved_height = ctx.prefs.with_untracked(|p| p.preferred_quality_height);
    let quality = move || match s.choice.get() {
        Some(name) => json!(name),
        None if !s.initialized.get() && saved_height > 0 => json!(saved_height),
        None => serde_json::Value::Null,
    };
    // A phone app out of sight plays nothing; back, it is live again.
    let away = || cfg!(target_os = "android") && lifecycle() == nsh_core::element::Lifecycle::Background;
    let player = native(crate::player::NAME)
        .test_id(&format!("video-{channel}"))
        .when(is_video, |v| v.prop("recorded", json!(true)))
        .prop("channel", json!(channel))
        .when(cfg!(any(target_os = "macos", windows)) && matches!(slot, Some(crate::seekbar::Slot::Grid | crate::seekbar::Slot::Pip)), |v| v.prop("moves", json!(true)))
        .prop("muted", move || json!(s.muted.get()))
        .prop("volume", move || json!(s.volume.get()))
        .prop("paused", move || json!(s.paused.get() || away()))
        .prop("quality", quality)
        .prop("rewind", move || rewind.map_or(serde_json::Value::Null, super::seekbar::Rewind::prop))
        .on_native_event(move |e: &NativeEvent| {
            match &*e.name {
                "playing" => {
                    let playing = e.data.get("playing").and_then(serde_json::Value::as_bool).unwrap_or(false);
                    s.loading.set(!playing);
                    if playing && !s.shown_frame.get_untracked() {
                        s.shown_frame.set(true);
                    }
                }
                // Rewound from its first frame, a player says nothing else.
                "vod" if s.loading.get_untracked() && e.data.get("started").and_then(serde_json::Value::as_bool) == Some(true) => {
                    s.loading.set(false);
                    s.shown_frame.set(true);
                }
                "levels" => take_levels(ctx, s, &e.data),
                // A call, another app's sound, unplugged headphones.
                "interrupted" => s.paused.set(true),
                _ => {}
            }
            if let Some(r) = rewind {
                r.on_player_event(e);
            }
        })
        .flex_1();
    #[cfg(target_os = "android")]
    let pip: Option<Rc<dyn Fn()>> = None;
    #[cfg(not(target_os = "android"))]
    let pip: Option<Rc<dyn Fn()>> = (crate::pip::AVAILABLE && slot == Some(crate::seekbar::Slot::Grid)).then(|| {
        let ch = channel.to_owned();
        Rc::new(move || {
            // The small window starts from the saved sound, which a tile of several leaves alone.
            if compact.get_untracked() {
                let (volume, muted) = (s.volume.get_untracked(), s.muted.get_untracked());
                let forced = force.get_untracked();
                ctx.prefs.update(|p| {
                    p.volume = volume;
                    p.muted = if forced { p.muted } else { muted };
                });
            }
            crate::pip::open(ctx, &ch);
        }) as Rc<dyn Fn()>
    });
    let stream = {
        let ch = channel.to_owned();
        computed(move || ctx.info.with(|i| i.get(&ch).and_then(|c| c.stream.as_ref().map(|s| s.viewers))))
    };
    let width = signal(f32::MAX);
    let wide = computed(move || width.get() >= WIDE);
    view()
        .test_id(&format!("player-{channel}"))
        .on_layout(move |b: &Bounds<Points>| width.set(b.size.width.0))
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .bg(c(0))
        .overflow_hidden()
        // Hidden over the small window, it could stay so over the app behind.
        .cursor(move || if show() || slot == Some(crate::seekbar::Slot::Pip) { Cursor::Default } else { Cursor::None })
        .on_mouse_move(move |_: &MouseEvent| idle.mark())
        .on_mouse_leave(move |_: &MouseEvent| idle.reset())
        .child(view().flex_1().child(player))
        // Over the video: a click focuses a grid tile, a double click toggles
        // fullscreen. This layer takes the press, so the tile around it never
        // hears it: the focus is done here.
        .child({
            let focus = focus_layer;
            let layer = view()
                .absolute()
                .inset(px(0.0))
                .test_id(&format!("video-layer-{channel}"))
                .on_press_down(move |_: &PressEvent| {
                    if let Some(focus) = &focus {
                        focus();
                    }
                })
                .on_press(move |e: &PressEvent| {
                    // A finger has no pointer to move: a tap shows the
                    // controls, another one hides them.
                    if cfg!(target_os = "android") && e.clicks < 2 {
                        if idle.active.get_untracked() { idle.reset() } else { idle.mark() }
                    }
                    if e.clicks == 2
                        && let Some(full) = untracked(fullscreen)
                    {
                        full.update(|f| *f = !*f);
                    }
                });
            match &phone {
                Some(p) => (p.drag)(layer),
                // The small window has no bar: its picture moves it.
                None if slot == Some(crate::seekbar::Slot::Pip) => view().absolute().inset(px(0.0)).window_drag(true).test_id("pip-drag"),
                None => layer,
            }
        })
        // Dimmed with its text before the first frame; a stall after it shows
        // only the spinner, as `VideoPlayer.tsx`.
        .child(dynamic(move || {
            if !s.loading.get() || rewind.is_some_and(|rw| rw.failure().is_some()) {
                return None;
            }
            // The video under it still takes the clicks and the drags.
            let v = view().absolute().inset(px(0.0)).items_center().justify_center().pointer_events(PointerEvents::None);
            Some(if s.shown_frame.get() {
                v.child(lucide(Lucide::LoaderCircle, 40.0, TWITCH).animate_spin())
            } else {
                v.bg(ca(0, 0.5))
                    .gap(px(12.0))
                    .child(lucide(Lucide::LoaderCircle, 40.0, TWITCH).animate_spin())
                    .child(tl("player.loading", 14.0, WHITE))
            })
        }))
        .child(dynamic(move || rewind.and_then(|rw| rw.failure().map(|why| video_failed(rw, why)))))
        .child(dynamic(move || {
            if is_video {
                return show().then(video_badge);
            }
            let n = stream.get()?;
            show().then(|| live_badge(n, rewound, move || !compact.get() || wide.get()))
        }))
        .child(dynamic(move || {
            show().then(|| {
                let bar = controls(ctx, s, force, compact, fullscreen, rewind, width, pip.clone());
                // A finger does not hover: only its touches say that the bar is in use.
                bar.when(cfg!(target_os = "android"), |v| v.on_touch(move |_: &TouchEvent| idle.mark()))
            })
        }))
}

/// A seek plays again whatever was paused, and the end of a past broadcast
/// is a pause.
fn follow_video(s: State, rw: crate::seekbar::Rewind) {
    let seeks = stored(untracked(|| rw.seeks()));
    effect(move || {
        let now = rw.seeks();
        if seeks.replace(now) != now && now.is_some() {
            s.paused.set(false);
        }
    });
    effect(move || {
        if rw.finished() {
            s.paused.set(true);
        }
    });
}

/// Over the picture when Twitch refuses a past broadcast, or the network fails.
fn video_failed(rw: crate::seekbar::Rewind, why: crate::seekbar::Failure) -> View {
    let refused = why == crate::seekbar::Failure::Refused;
    let choice = |key: &'static str, press: fn(crate::seekbar::Rewind)| {
        view().px(px(12.0)).py(px(6.0)).rounded(px(6.0)).bg(c(ELEVATED)).cursor(Cursor::Pointer).hover(|st| st.bg(c(HOVER))).on_press(move || press(rw)).child(tl(key, 14.0, WHITE))
    };
    view()
        .test_id("video-failed")
        .absolute()
        .inset(px(0.0))
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .p(px(16.0))
        .bg(c(BASE))
        .pointer_events(PointerEvents::BoxNone)
        .child(tl(if refused { "videos.refused" } else { "videos.failedPlay" }, 14.0, WHITE).text_center())
        .child(
            view()
                .flex_row()
                .gap(px(8.0))
                .child((!refused).then(|| choice("browse.retry", crate::seekbar::Rewind::retry).test_id("video-retry")))
                .child(choice("videos.leave", crate::seekbar::Rewind::go_live).test_id("video-leave")),
        )
}

/// In the place of LIVE for a past broadcast.
fn video_badge() -> View {
    view().test_id("video-badge").absolute().top(px(16.0)).left(px(16.0)).px(px(8.0)).py(px(4.0)).rounded(px(4.0)).bg(ca(0, 0.7)).child(tl("videos.badge", 12.0, WHITE).font_weight(FontWeight::BOLD))
}

/// LIVE and the viewer count, top left; grey with a dim dot while rewound.
fn live_badge(n: u64, rewound: impl Fn() -> bool + Copy + 'static, count: impl Fn() -> bool + 'static) -> View {
    view()
        .absolute()
        .top(px(16.0))
        .left(px(16.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .bg(move || if rewound() { ca(0, 0.7) } else { c(LIVE) })
                .child(dynamic(move || {
                    let dot = view().size(px(8.0)).rounded(px(4.0)).bg(c(WHITE));
                    if rewound() { dot.opacity(0.5) } else { dot.animate_pulse() }
                }))
                .child(tl("player.live", 12.0, WHITE).font_weight(FontWeight::BOLD)),
        )
        .child(dynamic(move || {
            count().then(|| view().test_id("viewer-count").px(px(8.0)).py(px(4.0)).rounded(px(4.0)).bg(ca(0, 0.7)).child(text(move || viewers(n)).text_size(px(12.0)).text_color(c(WHITE))))
        }))
}

/// The list of renditions; the first one also applies the saved height.
fn take_levels(ctx: Ctx, s: State, data: &serde_json::Value) {
    let mut list: Vec<(String, u32)> = data
        .get("levels")
        .and_then(serde_json::Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(|l| Some((l.get("name")?.as_str()?.to_owned(), u32::try_from(l.get("height")?.as_u64()?).ok()?)))
                .collect()
        });
    list.sort_by_key(|l| std::cmp::Reverse(l.1));
    if !s.initialized.get_untracked() {
        let h = ctx.prefs.with_untracked(|p| p.preferred_quality_height);
        if let Some((name, _)) = list.iter().find(|(_, lh)| i64::from(*lh) == h) {
            s.choice.set(Some(name.clone()));
        }
        s.initialized.set(true);
    }
    if s.levels.with_untracked(|l| *l != list) {
        s.levels.set(list);
    }
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments, reason = "one overlay, in the order the Tauri app lays it out")]
fn controls(
    ctx: Ctx,
    s: State,
    force: Memo<bool>,
    compact: Memo<bool>,
    fullscreen: impl Fn() -> Option<Signal<bool>> + Copy + 'static,
    rewind: Option<crate::seekbar::Rewind>,
    width: Signal<f32>,
    pip: Option<Rc<dyn Fn()>>,
) -> View {
    let set_volume = move |v: f64| {
        // A drag reports every move: only a new step is applied and saved.
        if force.get_untracked() || (s.volume.get_untracked() == v && s.muted.get_untracked() == (v == 0.0)) {
            return;
        }
        s.volume.set(v);
        let muted = v == 0.0;
        if s.muted.get_untracked() != muted {
            s.muted.set(muted);
        }
        if !compact.get_untracked() {
            ctx.prefs.update(|p| {
                p.volume = v;
                p.muted = muted;
            });
        }
    };
    let toggle_mute = move || {
        if force.get_untracked() {
            return;
        }
        let next = !s.muted.get_untracked();
        s.muted.set(next);
        if !compact.get_untracked() {
            ctx.prefs.update(|p| p.muted = next);
        }
    };
    let play = view()
        .test_id("play")
        .p(px(8.0))
        .rounded(px(4.0))
        .cursor(Cursor::Pointer)
        .hover(|st| st.bg(ca(WHITE, 0.2)))
        .on_press(move || toggle_play(s, rewind))
        .child(dynamic(move || lucide(if rewind.is_some_and(crate::seekbar::Rewind::finished) { Lucide::RotateCcw } else if s.paused.get() { Lucide::Play } else { Lucide::Pause }, 20.0, WHITE)));
    let volume_open = move || s.volume_hover.get() || s.volume_held.get();
    let hint = dynamic(move || {
        volume_open().then(|| {
            let text = if force.get() {
                t("player.mutedUnfocused")
            } else if s.muted.get() {
                t("player.muted")
            } else {
                #[allow(clippy::cast_possible_truncation, reason = "0 to 100")]
                let percent = (s.volume.get() * 100.0).round() as i64;
                tf("player.volume", &[("percent", &percent.to_string())])
            };
            view()
                .absolute()
                .bottom(px(44.0))
                .left(px(0.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(4.0))
                .bg(c(ELEVATED))
                .border_1()
                .border_color(c(BORDER))
                .child(label(text, 12.0, WHITE).whitespace_nowrap())
        })
    });
    let mute = view()
        .test_id("mute")
        .p(px(8.0))
        .rounded(px(4.0))
        .cursor(move || if force.get() { Cursor::NotAllowed } else { Cursor::Pointer })
        .opacity(move || if force.get() { 0.5_f32 } else { 1.0 })
        .hover(|st| st.bg(ca(WHITE, 0.2)))
        .on_press(toggle_mute)
        .child(dynamic(move || {
            let off = s.muted.get() || s.volume.get() == 0.0;
            lucide(if off { Lucide::VolumeX } else { Lucide::Volume2 }, 20.0, WHITE)
        }));
    let slider = dynamic(move || (volume_open() && !force.get()).then(|| slider(s, set_volume)));
    let volume = view()
        .flex_row()
        .items_center()
        .on_mouse_enter(move |_: &MouseEvent| s.volume_hover.set(true))
        .on_mouse_leave(move |_: &MouseEvent| s.volume_hover.set(false))
        .child(hint)
        .child(mute)
        .child(slider);
    let anchor = element_ref();
    let quality = move || view().child(view()
        .test_id("quality")
        .element_ref(&anchor)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .p(px(8.0))
        .rounded(px(4.0))
        .cursor(Cursor::Pointer)
        .hover(|st| st.bg(ca(WHITE, 0.2)))
        .on_press(move || s.menu.update(|m| *m = !*m))
        .child(lucide(Lucide::Settings, 20.0, WHITE))
        .child(text(move || s.choice.get().unwrap_or_else(|| t("player.auto"))).text_size(px(12.0)).text_color(c(WHITE))))
        .child(dynamic(move || s.menu.get().then(|| quality_menu(ctx, s, &anchor))));
    let full = dynamic(move || {
        fullscreen().map(|f| {
            view()
            .p(px(8.0))
            .rounded(px(4.0))
            .cursor(Cursor::Pointer)
            .hover(|st| st.bg(ca(WHITE, 0.2)))
            .test_id("fullscreen")
            .on_press(move || f.update(|v| *v = !*v))
            .child(dynamic(move || lucide(if f.get() { Lucide::Minimize } else { Lucide::Maximize }, 20.0, WHITE)))
        })
    });
    // In a grid of several it takes the place of the fullscreen button.
    let has_pip = pip.is_some();
    let room = move || width.get() - if has_pip && fullscreen().is_some() { PIP_BUTTON } else { 0.0 };
    let pip = pip.map(|open| {
        view()
            .p(px(8.0))
            .rounded(px(4.0))
            .cursor(Cursor::Pointer)
            .hover(|st| st.bg(ca(WHITE, 0.2)))
            .tooltip(tip_fn(|| t("player.pip")))
            .test_id("pip")
            .on_press(move || open())
            .child(lucide(Lucide::PictureInPicture2, 20.0, WHITE))
    });
    // A memo: each info refresh would rebuild the timeline, even under a drag.
    let seekable = rewind.map(|rw| (rw, computed(move || rw.visible())));
    let phone = cfg!(target_os = "android");
    let tiny = computed(move || room() < if phone { PHONE_QUALITY } else { TINY } && rewind.is_some_and(crate::seekbar::Rewind::rewound));
    let skips = computed(move || room() >= if rewind.is_some_and(crate::seekbar::Rewind::rewound) { SKIPS_REWOUND } else { SKIPS_LIVE });
    // A phone has no arrow keys. Were they to go, a second tap on "30" would land on "LIVE".
    let backs = computed(move || skips.get() || (phone && width.get() >= SKIPS_LIVE));
    view()
        .absolute()
        .bottom(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .p(px(8.0))
        .bg_linear_to_t()
        .gradient_from(ca(0, 0.8))
        .gradient_to(ca(0, 0.0))
        .child(seekable.map(|(rw, on)| dynamic(move || on.get().then(|| view().px(px(8.0)).child(crate::seekbar::timeline(rw))))))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(play)
                .child(volume)
                .child(seekable.map(|(rw, on)| dynamic(move || on.get().then(|| crate::seekbar::buttons(rw, skips, backs)))))
                .child(view().flex_1())
                .child(dynamic(move || (!tiny.get()).then(quality)))
                .child(pip)
                .child(full),
        )
}

/// The volume slider: a 4-point track and a 12-point thumb, in steps of 5 %.
fn slider(s: State, set: impl Fn(f64) + Copy + 'static) -> View {
    let at = move |x: f32| {
        let f = f64::from(((x - THUMB / 2.0) / (SLIDER_WIDTH - THUMB)).clamp(0.0, 1.0));
        (f * 20.0).round() / 20.0
    };
    #[allow(clippy::cast_possible_truncation, reason = "0 to 1")]
    let left = move || px(if s.muted.get() { 0.0 } else { s.volume.get() as f32 } * (SLIDER_WIDTH - THUMB));
    // Gone while held, it never hears the release.
    cleanup(move || {
        s.volume_held.try_set(false);
    });
    view()
        .test_id("volume-slider")
        .w(px(SLIDER_WIDTH))
        .h(px(28.0))
        .justify_center()
        .cursor(Cursor::Pointer)
        // Touches, not mouse moves: they go on once the mouse is off the slider.
        .on_touch(move |e: &TouchEvent| {
            s.volume_held.set(matches!(e.phase, TouchPhase::Start | TouchPhase::Move));
            if let (true, Some(p)) = (s.volume_held.get_untracked(), e.points.first()) {
                set(at(p.location.x.0));
            }
        })
        .child(view().h(px(4.0)).rounded(px(2.0)).bg(ca(WHITE, 0.3)).pointer_events(PointerEvents::None))
        .child(
            view()
                .absolute()
                .top(px(8.0))
                .left(left)
                .size(px(THUMB))
                .rounded(px(THUMB / 2.0))
                .bg(c(WHITE))
                .pointer_events(PointerEvents::None),
        )
}

fn quality_menu(ctx: Ctx, s: State, anchor: &ElementRef) -> Overlay {
    let pick = move |level: Option<(String, u32)>| {
        let height = level.as_ref().map_or(-1, |(_, h)| i64::from(*h));
        s.choice.set(level.map(|(n, _)| n));
        ctx.prefs.update(|p| p.preferred_quality_height = height);
        s.menu.set(false);
    };
    let item = move |name: String, level: Option<(String, u32)>| {
        let on = s.choice.with_untracked(|c| c.as_ref() == level.as_ref().map(|(n, _)| n));
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .py(px(8.0))
            .cursor(Cursor::Pointer)
            .hover(|st| st.bg(c(HOVER)))
            .on_press(move || pick(level.clone()))
            .child(label(name, 14.0, if on { TWITCH } else { WHITE }))
            .child(on.then(|| label("✓", 12.0, TWITCH)))
    };
    let levels = s.levels.get();
    // The small window can be shorter than the whole list.
    let window = untracked(|| current_window().state()).map_or(f32::MAX, |w| w.content_bounds.size.height.0);
    overlay()
        .anchor(anchor)
        .placement(Placement::Top)
        .align(Align::End)
        // Above the timeline.
        .offset(px(16.0))
        .on_press_outside(move |_: &Point<Points>| s.menu.set(false))
        .on_cancel(move || s.menu.set(false))
        .child(
            view()
                .test_id("quality-menu")
                .min_w(px(140.0))
                .rounded(px(8.0))
                .overflow_hidden()
                .bg(c(ELEVATED))
                .border_1()
                .border_color(c(BORDER))
                .child(view().p(px(8.0)).border_b_1().border_color(c(BORDER)).child(tl("player.quality", 12.0, MUTED).font_weight(FontWeight::SEMIBOLD)))
                .child(
                    scroll()
                        .max_h(px((window - MENU_TITLE).clamp(0.0, 256.0)))
                        .child(item(t("player.auto"), None))
                        .children(levels.into_iter().map(move |l| item(l.0.clone(), Some(l)))),
                ),
        )
}

/// Keeps the window's real fullscreen and `full` in step, both ways: the
/// green button and the system's shortcuts change it too.
pub fn follow_window_fullscreen(full: Signal<bool>) {
    let win = current_window();
    let last = signal(full.get_untracked());
    // What to go back to: a maximized window stays so.
    let windowed = signal(WindowMode::Normal);
    let w = win.clone();
    effect(move || {
        let on = full.get();
        if untracked(|| last.get()) != on {
            last.set(on);
            if on && let Some(state) = untracked(|| w.state()).filter(|s| s.mode != WindowMode::FullScreen) {
                windowed.set(state.mode);
            }
            // macOS gives back the maximized window itself: asked for it, NSH
            // unzooms then zooms it again, and the window jumps.
            let back = if cfg!(target_os = "macos") { WindowMode::Normal } else { windowed.get_untracked() };
            w.set_mode(if on { WindowMode::FullScreen } else { back });
        }
    });
    win.on_mode_change(move |mode, _| {
        let on = mode == WindowMode::FullScreen;
        if !on {
            windowed.set(mode);
        }
        last.set(on);
        if full.get_untracked() != on {
            full.set(on);
        }
    });
}
