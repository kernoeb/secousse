//! The left column: followed channels, or the top streams.

use std::time::Duration;

use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;
use secousse_core::model::{Channel, Guest};

use crate::i18n::{compact, t, tf};
use crate::state::{Ctx, Tab};
use crate::style::{BORDER, ELEVATED, FG, HOVER, MUTED, SURFACE, WHITE, c, ca, label, tl};
use crate::widgets::{Actions, avatar, bone, channel_actions, live_dot, lucide, play_hint, play_or_add};

const OPEN_W: f32 = 240.0;
const CLOSED_W: f32 = 48.0;
const SKELETON_ROWS: usize = 8;

pub fn width(open: bool) -> f32 {
    if open { OPEN_W } else { CLOSED_W }
}
/// How long the pointer rests on a row before its card shows.
const CARD_DELAY: Duration = Duration::from_millis(400);

pub fn sidebar(ctx: Ctx) -> View {
    let open = move || ctx.prefs.with(|p| p.sidebar_open);
    let tab = move || ctx.prefs.with(|p| p.active_tab);
    let header = view()
        .flex_row()
        .items_center()
        .p(px(12.0))
        // Closed, the toggle fills the 24 points between the padding: centred.
        .justify_between()
        .child(dynamic(move || {
            open().then(|| {
                let title = if tab() == Tab::Following { "sidebar.followed" } else { "sidebar.topStreams" };
                text(move || t(title).to_uppercase())
                    .text_size(px(13.0))
                    .letter_spacing(px(0.325))
                    .text_color(c(MUTED))
                    .font_weight(FontWeight::BOLD)
            })
        }))
        .child(
            view()
                .p(px(4.0))
                .rounded(px(6.0))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER)))
                .test_id("sidebar-toggle")
                .on_press(move || ctx.set_sidebar(!open()))
                .child(lucide(Lucide::PanelLeft, 16.0, FG)),
        );
    let loading = computed(move || if tab() == Tab::Following { ctx.followed_pending() } else { ctx.top_loading.get() });
    let rows = dynamic(move || {
        let following = tab() == Tab::Following;
        if loading.get() {
            return skeleton(ctx, if following { "sidebar.loading" } else { "sidebar.loadingTop" }).into_element();
        }
        let list = if following { ctx.followed.get() } else { ctx.top.get() };
        if list.is_empty() {
            // The top streams list shows nothing when empty: the browse page says it.
            let words = if !following {
                None
            } else if ctx.me.with(Option::is_some) {
                Some("sidebar.noLiveFollowed")
            } else {
                Some("sidebar.loginForFollowed")
            };
            return view()
                .child(dynamic(move || {
                    words.filter(|_| open()).map(|w| view().p(px(16.0)).items_center().child(tl(w, 14.0, MUTED).text_center()))
                }))
                .into_element();
        }
        scroll().flex_1().children(list.into_iter().map(move |ch| row(ctx, ch))).into_element()
    });
    view()
        .w(move || px(ctx.sidebar.width.get()))
        .overflow_hidden()
        .flex_none()
        .bg(c(SURFACE))
        .border_r_1()
        .border_color(c(BORDER))
        .child(header)
        .child(view().flex_1().min_h(px(0.0)).child(rows))
}

/// The rows' shapes while they load. `words` is for screen readers.
fn skeleton(ctx: Ctx, words: &'static str) -> View {
    let open = move || ctx.prefs.with(|p| p.sidebar_open);
    let rows = (0..SKELETON_ROWS).map(move |_| {
        view().flex_row().items_center().p(px(8.0)).child(avatar("", 32.0)).child(dynamic(move || {
            open().then(|| {
                view().ml(px(12.0)).flex_1().gap(px(6.0)).child(bone(12.0).w(px(110.0))).child(bone(10.0).w(px(70.0)))
            })
        }))
    });
    view()
        .test_id("sidebar-skeleton")
        .flex_1()
        .overflow_hidden()
        .accessible(true)
        .label(move || t(words))
        .animate_pulse()
        .children(rows.collect::<Vec<_>>())
}

fn row(ctx: Ctx, ch: Channel) -> View {
    let open = move || ctx.prefs.with(|p| p.sidebar_open);
    let login = ch.login.clone();
    let active = {
        let login = login.clone();
        move || ctx.focused().as_deref() == Some(login.as_str())
    };
    let hovered = signal(false);
    let guests = ctx.collabs.with(|m| m.get(&ch.id).cloned()).unwrap_or_default();
    let stream = ch.stream.clone();
    let game = stream.as_ref().map(|s| s.game.clone()).filter(|g| !g.is_empty());
    let viewers = stream.as_ref().map(|s| s.viewers);
    let guest_ring = {
        let active = active.clone();
        move || c(if hovered.get() { HOVER } else if active() { ELEVATED } else { SURFACE })
    };
    let pic = view()
        .size(px(32.0))
        .flex_none()
        .child(avatar(ch.avatar.clone(), 32.0).border_1().border_color(c(BORDER)))
        .child(guests.first().map(|g| {
            // The ring takes the row colour, so it reads as a gap cut into the main avatar.
            avatar(g.avatar.clone(), 16.0).absolute().right(px(-1.0)).bottom(px(-1.0)).ring(px(2.0)).ring_color(guest_ring)
        }));
    let details = {
        let (name, game) = (ch.display_name.clone(), game.clone());
        dynamic(move || {
            open().then(|| {
                let game = game.clone().unwrap_or_else(|| t("channel.streaming"));
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .child(
                        view()
                            .ml(px(12.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(label(name.clone(), 13.0, FG).font_weight(FontWeight::SEMIBOLD).truncate())
                            .child(label(game, 11.0, MUTED).italic().truncate()),
                    )
                    .child(viewers.map(|v| {
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .ml(px(8.0))
                            .flex_none()
                            // The row's buttons take its place: the Tauri app
                            // laid them over it, half hiding the count.
                            .opacity(move || if hovered.get() { 0.0_f32 } else { 1.0 })
                            .child(live_dot(8.0))
                            .child(text(move || compact(v)).text_size(px(11.0)).text_color(c(MUTED)).font_weight(FontWeight::MEDIUM))
                    }))
            })
        })
    };
    let card = hover_card(ctx, &ch, &guests);
    let button = view()
        .test_id(&format!("row-{}", ch.login))
        .flex_row()
        .items_center()
        .p(px(8.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .on_press(move |e: &PressEvent| play_or_add(ctx, &login, e))
        .child(pic)
        .child(details)
        .child(card);
    let actions = dynamic(move || {
        let login = ch.login.clone();
        open().then(|| {
            view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .right(px(4.0))
                .justify_center()
                .opacity(move || if hovered.get() { 1.0_f32 } else { 0.0 })
                .child(channel_actions(ctx, login, Actions::Row))
        })
    });
    view()
        .bg(move || if active() { c(ELEVATED) } else { ca(0, 0.0) })
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .child(button)
        .child(actions)
}

/// The card beside a row: the stream's title and who is live with it. A
/// collapsed sidebar shows no names, so its card says whose row it is.
fn hover_card(ctx: Ctx, ch: &Channel, guests: &[Guest]) -> AnyElement {
    let open = move || ctx.prefs.with(|p| p.sidebar_open);
    let title = ch.stream.as_ref().map(|s| s.title.clone()).filter(|s| !s.is_empty());
    let game = ch.stream.as_ref().map(|s| s.game.clone()).filter(|s| !s.is_empty());
    let viewers = ch.stream.as_ref().map(|s| s.viewers);
    let name = ch.display_name.clone();
    let names = (!guests.is_empty()).then(|| guests.iter().map(|g| g.display_name.as_str()).collect::<Vec<_>>().join(", "));
    let body = dynamic(move || {
        let open = open();
        let card_title = if open {
            title.clone()
        } else {
            Some(title.clone().or_else(|| game.clone()).unwrap_or_else(|| t("channel.streaming")))
        };
        let has_text = card_title.is_some() || names.is_some();
        let mut v = view()
            .max_w(px(280.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(c(BORDER))
            .bg(c(ELEVATED))
            .shadow_lg()
            .child(card_title.map(|s| label(s, 12.0, WHITE).font_weight(FontWeight::SEMIBOLD).number_of_lines(2)));
        if !open {
            let mut line = name.clone();
            if let Some(n) = viewers {
                line = format!("{line} • {}", compact(n));
            }
            v = v.child(label(line, 12.0, MUTED).mt(px(2.0)));
        }
        if let Some(n) = &names {
            let s = if open { tf("collab.liveWith", &[("names", n)]) } else { format!("{} {n}", t("collab.with")) };
            v = v.child(label(s, 12.0, MUTED).mt(px(2.0)));
        }
        if open {
            v = v.child(label(play_hint(ctx), 11.0, MUTED).mt(px(if has_text { 4.0 } else { 0.0 })));
        }
        v
    });
    overlay()
        .hint(CARD_DELAY)
        .placement(Placement::Right)
        .offset(px(8.0))
        .pointer_events(PointerEvents::None)
        .child(body)
        .into_element()
}
