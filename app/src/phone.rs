//! The app on a phone: the lists full screen, then one stream with its chat
//! under it, or the video alone when the phone is on its side.

use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::i18n::{compact, day, views};
use crate::state::{Ctx, Tab};
use crate::style::{BASE, BORDER, FG, LIVE, MUTED, SURFACE, SURFACE_ALT, TWITCH, WHITE, c, ca, label, tl};
use crate::widgets::{avatar, lucide};
use crate::{browse, chat, controls, navbar, seekbar};

/// The phone is on its side.
fn sideways() -> bool {
    let w = window();
    w.width.0 > w.height.0
}

/// In Android's small window, over the other apps: no screen on its side is
/// this low.
fn floating() -> bool {
    sideways() && window().height.0 < 260.0
}

/// The height of the bar of tabs, over the system's own.
const TABS: f32 = 56.0;
const MARGIN: f32 = 12.0;
/// How far the finger goes sideways to close the small player.
const CLOSE: f32 = 90.0;

/// The player between its place on top and the corner. Everything follows
/// `drag`, how far down it is: the finger moves it without going through us.
#[derive(Clone, Copy)]
struct Dock {
    ctx: Ctx,
    drag: AnimatedValue,
    /// Sideways, once in the corner: to close it.
    slide: AnimatedValue,
    /// From its place on top to the corner, and how much smaller it gets.
    right: AnimatedValue,
    down: AnimatedValue,
    shrink: AnimatedValue,
    /// Not at rest: the lists and the chat are both drawn.
    moving: Signal<bool>,
    /// Counts the moves: only the last one says it is at rest.
    moves: Signal<u32>,
    playing: Signal<bool>,
    /// Counts the presses of the small window's button.
    presses: Signal<u32>,
    /// The screen's: what ends a move must outlive the view that began it.
    owner: Owner,
}

/// Where the player is in the corner, for this window.
struct Corner {
    right: f32,
    down: f32,
    scale: f32,
    /// The player's width and top once there.
    width: f32,
    top: f32,
}

fn corner() -> Corner {
    let (w, safe) = (window(), safe_area());
    let width = (w.width.0 * 0.55).min(280.0);
    let top = w.height.0 - safe.bottom.0 - TABS - MARGIN - width * 9.0 / 16.0;
    Corner {
        right: w.width.0 - safe.right.0 - MARGIN - width,
        down: (top - safe.top.0).max(1.0),
        scale: width / w.width.0.max(1.0),
        width,
        top,
    }
}

impl Dock {
    fn new(ctx: Ctx) -> Dock {
        let dock = Dock {
            ctx,
            drag: animated_value(0.0),
            slide: animated_value(0.0),
            right: animated_value(0.0),
            down: animated_value(1.0),
            shrink: animated_value(0.0),
            moving: signal(false),
            moves: signal(0),
            playing: signal(false),
            presses: signal(0),
            owner: Owner::current(),
        };
        // A new window size (a turn, the small window) moves it at once; the
        // rest of the time it springs.
        let was = stored(false);
        effect(move || {
            let at = corner();
            let mini = ctx.mini.get() && !floating();
            untracked(|| {
                dock.right.set(at.right);
                dock.down.set(at.down);
                dock.shrink.set(at.scale - 1.0);
                if was.replace(mini) == mini || floating() {
                    dock.drag.set(if mini { at.down } else { 0.0 });
                } else {
                    dock.settle(None);
                }
            });
        });
        dock
    }

    /// 0 on top, 1 in the corner.
    fn part(self) -> AnimatedNode {
        self.drag.div(&self.down).interpolate(&[0.0, 1.0], &[0.0, 1.0])
    }

    /// How much of its shrinking is done: ahead of the way down, so that the
    /// finger sees it, and little is left once it lets go.
    fn shrunk(self) -> AnimatedNode {
        self.part().interpolate(&[0.0, 0.3, 0.6, 1.0], &[0.0, 0.5, 0.85, 1.0])
    }

    /// Springs to where `mini` says, from the speed the finger left it at.
    fn settle(self, speed: Option<f32>) {
        let to = if self.ctx.mini.get_untracked() { corner().down } else { 0.0 };
        let turn = self.start();
        let done = self.drag.spring(to, Spring { velocity: speed, ..Spring::new(320.0).damping_ratio(0.9) });
        self.owner.run(|| {
            spawn(async move {
                // Cut short: a newer move has the last word.
                let _ = done.await;
                if self.moves.get_untracked() == turn {
                    self.moving.set(false);
                }
            });
        });
    }

    fn start(self) -> u32 {
        self.moving.set(true);
        self.moves.update(|n| *n += 1);
        self.moves.get_untracked()
    }

    /// The finger left: goes on the way it went, or to the nearest place.
    fn drop(self, down: f32, speed: f32) {
        let mini = if speed.abs() > 400.0 { speed > 0.0 } else { down > corner().down / 3.0 };
        if self.ctx.mini.get_untracked() != mini {
            self.ctx.mini.set(mini);
        }
        self.settle(Some(speed));
    }

    /// The layer over the video, on top: a drag down sends it to the corner.
    fn draggable(self, layer: View, off: Memo<bool>) -> View {
        layer
            .claim_touches(TouchClaim::on_pan(PanActivation::default().active_offset_y(px(12.0)).fail_offset_x(px(60.0))))
            .pan_values(None, Some(&self.drag))
            .pan_enabled(move || !off.get())
            .on_pan_start(move |_: &PanEvent| {
                dismiss_keyboard();
                self.start();
            })
            .on_pan_end(move |e: &PanEvent| self.drop(e.translation.y.0, if e.cancelled { 0.0 } else { e.velocity_y }))
    }

    /// Over the small player: a tap or a drag up opens it, a drag to a side
    /// or the cross closes it. Each drag keeps to its line: the first points
    /// say which one it is.
    fn cover(self) -> View {
        view()
            .absolute()
            .inset(px(0.0))
            .claim_touches(TouchClaim::on_pan(PanActivation::default().active_offset_x(px(12.0)).fail_offset_y(px(12.0))))
            .pan_values(Some(&self.slide), None)
            .on_pan_start(move |_: &PanEvent| {
                self.start();
            })
            .on_pan_end(move |e: &PanEvent| {
                let x = e.translation.x.0;
                if e.cancelled || (x.abs() <= CLOSE && e.velocity_x.abs() <= 800.0) {
                    drop(self.slide.spring(0.0, Spring::new(320.0).damping_ratio(0.9)));
                    self.settle(None);
                    return;
                }
                let away = self.slide.timing(window().width.0.copysign(x), 160.0, Easing::EaseOut);
                self.owner.run(|| {
                    spawn(async move {
                        let _ = away.await;
                        // A stream opened meanwhile stays.
                        if self.ctx.mini.get_untracked() {
                            self.ctx.select(None);
                        }
                        self.slide.set(0.0);
                    });
                });
            })
            .child(self.lift())
    }

    /// The part of `cover` that goes up, with what can be tapped.
    fn lift(self) -> View {
        let scale = corner().scale.max(0.1);
        view()
            .absolute()
            .inset(px(0.0))
            .test_id("mini-player")
            .claim_touches(TouchClaim::on_pan(PanActivation::default().active_offset_y(px(12.0)).fail_offset_x(px(12.0)).direction(PanDirection::Up)))
            .pan_values(None, Some(&self.drag))
            .on_pan_start(move |_: &PanEvent| {
                self.start();
            })
            .on_pan_end(move |e: &PanEvent| {
                let y = e.translation.y.0;
                if y < 0.0 && !e.cancelled { self.drop(corner().down + y * 2.0, e.velocity_y) } else { self.settle(None) }
            })
            .on_press(move || self.ctx.mini.set(false))
            .child(
                view()
                    .absolute()
                    .top(px(0.0))
                    .right(px(0.0))
                    .size(px(40.0 / scale))
                    .items_center()
                    .justify_center()
                    .test_id("mini-close")
                    .on_press(move || self.ctx.select(None))
                    .child(view().size(px(26.0 / scale)).rounded(px(13.0 / scale)).items_center().justify_center().bg(ca(0, 0.7)).child(lucide(Lucide::X, 16.0 / scale, WHITE))),
            )
    }
}

pub fn root(ctx: Ctx) -> impl IntoElement {
    // Nothing starts on a second screen: it would take the chat over.
    let first = signal(false);
    let hub = chat::Hub::new(ctx);
    let full = ctx.fullscreen;
    let watching = computed(move || ctx.focused().filter(|_| first.get()));
    let dock = Dock::new(ctx);
    spawn(async move {
        if crate::android::close_if_second().await {
            return;
        }
        first.set(true);
        loop {
            crate::android::PRESSED.notified().await;
            dock.presses.update(|n| *n += 1);
        }
    });
    effect(move || {
        let playing = dock.playing.get();
        if watching.with(Option::is_some) {
            crate::android::pause_button(playing);
        }
    });
    // Back leaves fullscreen, then sends the stream to the corner, then
    // leaves the app.
    on_back_press(move || {
        if full.get_untracked() {
            full.set(false);
            return true;
        }
        let open = watching.with_untracked(Option::is_some) && !ctx.mini.get_untracked();
        if open {
            ctx.mini.set(true);
        }
        open
    });
    // One stream at a time here.
    untracked(|| {
        if ctx.prefs.with(|p| p.grid_channels.len() > 1) {
            let ch = ctx.focused();
            ctx.select(ch.as_deref());
        }
    });
    let over = computed(move || watching.with(Option::is_some) && (floating() || (!ctx.mini.get() && (full.get() || sideways()))));
    // The fullscreen button turns the phone's screen, then gives it back.
    // Each turn shows the bars again: they are hidden after it.
    effect(move || {
        let _ = window();
        crate::android::turn(full.get(), over.get());
    });
    // Nothing to type in once the chat is gone, by Back too.
    effect(move || {
        if ctx.mini.get() {
            dismiss_keyboard();
        }
    });
    // Leaving the app while a stream plays keeps it over the others.
    effect(move || {
        let (on, w, at) = (dock.playing.get() && watching.with(Option::is_some), window(), corner());
        if floating() {
            return;
        }
        let place = if over.get() {
            [0.0, 0.0, w.width.0, w.height.0]
        } else if ctx.mini.get() {
            let left = at.right;
            [left, at.top, left + at.width, at.top + at.width * 9.0 / 16.0]
        } else {
            let top = safe_area().top.0;
            [0.0, top, w.width.0, top + w.width.0 * 9.0 / 16.0]
        };
        crate::android::float(on, place);
    });
    // Under an open stream, the lists are not drawn. Not `hidden`: they would
    // lose their place.
    let covered = computed(move || watching.with(Option::is_some) && (floating() || (!ctx.mini.get() && !dock.moving.get())));
    view()
        .flex_1()
        .bg(c(BASE))
        .text_color(c(FG))
        .child(dynamic(move || first.get().then(|| home(ctx).style_when(move || covered.get(), Styled::invisible))))
        .child(dynamic(move || watching.get().map(|channel| watch(ctx, hub, dock, over, &channel))))
}

fn home(ctx: Ctx) -> View {
    let update = crate::apk_update::start();
    let tab = computed(move || ctx.prefs.with(|p| p.active_tab));
    view()
        .flex_1()
        .pl(move || safe_area().left)
        .pr(move || safe_area().right)
        .child(
            view()
                .bg(c(SURFACE_ALT))
                .border_b_1()
                .border_color(c(BORDER))
                .pt(move || safe_area().top)
                .child(
                    view()
                        .h(px(56.0))
                        .flex_row()
                        .items_center()
                        .pl(px(12.0))
                        .pr(px(12.0))
                        .child(crate::widgets::app_icon(30.0))
                        .child(navbar::search(ctx))
                        .child(dynamic(move || {
                            update.get().map(|apk| {
                                view()
                                    .test_id("update")
                                    .size(px(32.0))
                                    .mr(px(12.0))
                                    .rounded(px(16.0))
                                    .items_center()
                                    .justify_center()
                                    .bg(c(TWITCH))
                                    .on_press(move || crate::android::install(&apk))
                                    .child(lucide(Lucide::Download, 18.0, WHITE))
                            })
                        }))
                        .child(navbar::account(ctx)),
                ),
        )
        .child(dynamic(move || match tab.get() {
            Tab::Browse => browse::browse(ctx),
            Tab::Following => browse::following(ctx),
        }))
        .child(
            view()
                .flex_row()
                .bg(c(SURFACE_ALT))
                .border_t_1()
                .border_color(c(BORDER))
                .pb(move || safe_area().bottom)
                .child(tab_button(ctx, Tab::Following, Lucide::Heart, "nav.following"))
                .child(tab_button(ctx, Tab::Browse, Lucide::Compass, "nav.browse")),
        )
}

fn tab_button(ctx: Ctx, which: Tab, icon: nsh_icon::Icon, name: &'static str) -> View {
    let color = move || if ctx.prefs.with(|p| p.active_tab == which) { TWITCH } else { MUTED };
    view()
        .flex_1()
        .h(px(TABS))
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .test_id(name)
        .on_press(move || ctx.set_tab(which))
        .child(dynamic(move || lucide(icon, 20.0, color())))
        .child(tl(name, 12.0, MUTED).font_weight(FontWeight::SEMIBOLD).text_color(move || c(color())))
}

fn watch(ctx: Ctx, hub: chat::Hub, dock: Dock, over: Memo<bool>, channel: &str) -> View {
    let mini = ctx.mini;
    let bare = computed(move || mini.get() || floating());
    let player = controls::player(
        ctx,
        channel,
        controls::Options {
            force_muted: Box::new(|| false),
            compact: computed(|| false),
            fullscreen: Some(ctx.fullscreen),
            rewind: Some(seekbar::Slot::Grid),
            focus: None,
            phone: Some(controls::Phone {
                drag: std::rc::Rc::new(move |layer| dock.draggable(layer, over)),
                bare,
                playing: dock.playing,
                presses: dock.presses,
            }),
        },
    );
    let source = chat::Source {
        channel: computed(move || ctx.focused()),
        popout: false,
        subscriber: format!("{}-{}", chat::MAIN, chat::next_key()),
        shown: chat::Shown::Saved(ctx),
        open_button: None,
    };
    let login = channel.to_owned();
    // The channel's past broadcasts, over the chat: there at once when it is offline.
    let videos = signal(false);
    let offline = {
        let login = login.clone();
        computed(move || {
            let playing = ctx.recorded.with(|r| r.contains_key(&(false, login.clone())));
            !playing && ctx.info.with(|i| i.get(&login).is_some_and(|c| c.stream.is_none()))
        })
    };
    effect(move || videos.set(offline.get()));
    on_back_press(move || {
        let close = videos.get_untracked() && !offline.get_untracked() && !mini.get_untracked() && !over.get_untracked();
        if close {
            videos.set(false);
        }
        close
    });
    let (part, shrunk) = (dock.part(), dock.shrunk());
    let faded = part.interpolate(&[0.0, 0.8], &[1.0, 0.0]);
    let gone = computed(move || mini.get() && !dock.moving.get());
    // While these two fade, a tap is already for the list under them.
    let through = |s: nsh_core::element::StyleRefinement| s.pointer_events(PointerEvents::None);
    let top = move || if over.get() { px(0.0) } else { safe_area().top };
    let video_h = move || {
        let w = window();
        if over.get() { w.height } else { px(w.width.0 * 9.0 / 16.0) }
    };
    view()
        .absolute()
        .inset(px(0.0))
        .pointer_events(PointerEvents::BoxNone)
        // Hides the lists while the stream is open, and fades with the chat.
        .child(view().absolute().inset(px(0.0)).bg(c(BASE)).bind_opacity(&faded).style_when(move || mini.get(), through).style_when(move || gone.get(), Styled::hidden))
        // Kept while the video is alone: the chat goes on where it was.
        .child(
            view()
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .bottom(px(0.0))
                .top(move || px(top().0 + video_h().0))
                .style_when(move || mini.get(), through)
                .style_when(move || over.get() || gone.get(), Styled::hidden)
                .bind_opacity(&faded)
                .bind_translate_y(&part.mul(&dock.down))
                .pb(move || px(keyboard_height().0.max(safe_area().bottom.0)))
                .bg(c(SURFACE))
                .child({
                    let login = login.clone();
                    dynamic(move || info(ctx, &login, videos))
                })
                .child(view().flex_1().min_h(px(0.0)).child(chat::fill(ctx, hub, source, over)).child(dynamic(move || {
                    videos.get().then(|| {
                        dismiss_keyboard();
                        let list = crate::videos::list(ctx, false, &login, move || videos.set(false));
                        view().absolute().inset(px(0.0)).bg(c(SURFACE)).child(scroll().flex_1().child(view().p(px(4.0)).child(list)))
                    })
                }))),
        )
        // The same player in every place: a move must not start it again.
        .child(
            view()
                .absolute()
                .left(px(0.0))
                .top(top)
                .w(move || window().width)
                .h(video_h)
                .test_id("video-box")
                .bg(c(0))
                .transform_origin(nsh_core::TransformOrigin { x: px(0.0).into(), y: px(0.0).into(), z: Points(0.0) })
                .bind_translate_x(&shrunk.mul(&dock.right).add(&dock.slide))
                .bind_translate_y(&part.mul(&dock.down))
                .bind_scale(&shrunk.mul(&dock.shrink).add(1.0))
                .child(player)
                .child(dynamic(move || (mini.get() && !floating()).then(|| dock.cover()))),
        )
}

/// Who is live, with what, for how many people, and the button of its past broadcasts.
fn info(ctx: Ctx, login: &str, videos: Signal<bool>) -> View {
    let ch = ctx.info.with(|i| i.get(login).cloned());
    let name = ch.as_ref().map_or_else(|| login.to_owned(), |c| c.display_name.clone());
    let stream = ch.as_ref().and_then(|c| c.stream.clone());
    let video = ctx.recorded.with(|r| r.get(&(false, login.to_owned())).map(|r| r.video.clone()));
    let button = view()
        .test_id("videos")
        .size(px(36.0))
        .rounded(px(18.0))
        .items_center()
        .justify_center()
        .on_press(move || videos.update(|v| *v = !*v))
        .child(dynamic(move || lucide(Lucide::ListVideo, 20.0, if videos.get() { TWITCH } else { FG })));
    let row = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(c(BORDER))
        .child(avatar(ch.map_or_default(|c| c.avatar), 40.0));
    if let Some(v) = video {
        let words = view()
            .flex_1()
            .min_w(px(0.0))
            .child(label(v.title, 14.0, FG).font_weight(FontWeight::SEMIBOLD).truncate())
            .child(
                view().flex_row().gap(px(6.0)).child(label(name, 12.0, TWITCH).font_weight(FontWeight::BOLD)).child(
                    text(move || format!("{} • {}", day(&v.started_at), views(v.views))).text_size(px(12.0)).text_color(c(MUTED)).flex_shrink(1.0).truncate(),
                ),
            );
        return row.child(words).child(button);
    }
    let Some(s) = stream else {
        return row.child(label(name, 14.0, TWITCH).font_weight(FontWeight::BOLD).flex_1()).child(button);
    };
    let viewers = s.viewers;
    row.child(
        view()
            .flex_1()
            .min_w(px(0.0))
            .child(label(s.title, 14.0, FG).font_weight(FontWeight::SEMIBOLD).truncate())
            .child(
                view()
                    .flex_row()
                    .gap(px(6.0))
                    .child(label(name, 12.0, TWITCH).font_weight(FontWeight::BOLD))
                    .child(label(s.game, 12.0, MUTED).flex_shrink(1.0).truncate()),
            ),
    )
    .child(
        view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(lucide(Lucide::Video, 14.0, LIVE))
            .child(text(move || compact(viewers)).text_size(px(12.0)).text_color(c(LIVE)).font_weight(FontWeight::SEMIBOLD)),
    )
    .child(button)
}
