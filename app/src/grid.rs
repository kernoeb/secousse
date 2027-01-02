//! The players: one channel, or up to 4 side by side. Sound comes from the
//! focused tile only.

use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::state::Ctx;
use crate::i18n::{t, tf};
use crate::style::{BASE, BORDER, FG, HOVER, LIVE, MUTED, SURFACE_ALT, TWITCH, WHITE, c, ca, label};
use crate::widgets::{lucide, tip_fn};

pub fn grid(ctx: Ctx) -> View {
    let count = move || ctx.prefs.with(|p| p.grid_channels.len());
    let bar = dynamic(move || {
        (count() > 1).then(|| {
            view()
                .h(px(36.0))
                .flex_none()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .bg(c(SURFACE_ALT))
                .border_b_1()
                .border_color(c(BORDER))
                .child(label(tf("grid.streamCount", &[("count", &count().to_string())]), 12.0, MUTED))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        // The closed chat's button lives here with several
                        // streams, next to fullscreen, off the tiles' icons.
                        .child(dynamic(move || {
                            (!ctx.prefs.with(|p| p.chat_open)).then(|| {
                                bar_button(Lucide::PanelLeft, "chat.open")
                                    .test_id("grid-chat-open")
                                    .on_press(move || ctx.prefs.update(|p| p.chat_open = true))
                            })
                        }))
                        .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .cursor(Cursor::Pointer)
                        .hover(|s| s.bg(c(HOVER)))
                        .tooltip(tip_fn(move || t(if ctx.fullscreen.get() { "grid.exitFullscreen" } else { "grid.fullscreenAll" })))
                        .on_press(move || ctx.fullscreen.update(|f| *f = !*f))
                        .child(lucide(if ctx.fullscreen.get() { Lucide::Minimize } else { Lucide::Maximize }, 14.0, FG))
                        .child(label(t(if ctx.fullscreen.get() { "grid.exitFullscreen" } else { "grid.fullscreen" }), 12.0, FG)),
                        ),
                )
        })
    });
    // Tiles are keyed by channel, as `StreamGrid.tsx`: adding or removing one
    // keeps the other players (and their rewinds) as they are.
    let channels = computed(move || ctx.prefs.with(|p| p.grid_channels.clone()));
    let multi = computed(move || count() > 1);
    let (cols, rows) = (move || layout(count()).0, move || layout(count()).1);
    let tiles = view()
        .flex_1()
        .min_h(px(0.0))
        .grid()
        .grid_cols(cols)
        .grid_rows(rows)
        .gap(px(4.0))
        .child(each(move || channels.get(), String::clone, move |ch, index| tile(ctx, &ch.get_untracked(), index, multi)));
    view().flex_1().min_h(px(0.0)).child(bar).child(view().flex_1().bg(c(BASE)).child(tiles))
}

/// Columns and rows for `n` tiles, as `StreamGrid.tsx`'s `LAYOUTS`.
fn layout(n: usize) -> (u16, u16) {
    match n {
        0 | 1 => (1, 1),
        2 => (2, 1),
        3 => (3, 1),
        _ => (2, 2),
    }
}

fn tile(ctx: Ctx, channel: &str, index: ReadSignal<usize>, multi: Memo<bool>) -> View {
    let focused = move || ctx.prefs.with(|p| p.focused_index) == index.get();
    let player = crate::controls::player(
        ctx,
        channel,
        crate::controls::Options {
            force_muted: Box::new(move || multi.get() && !focused()),
            compact: multi,
            fullscreen: Some(ctx.fullscreen),
            rewind: Some(crate::seekbar::Slot::Grid),
            focus: Some(std::rc::Rc::new(move || ctx.focus(index.get_untracked()))),
            phone: None,
        },
    );
    let hovered = signal(false);
    let width = signal(f32::MAX);
    let tiny = computed(move || width.get() < crate::controls::TINY);
    let wide = computed(move || width.get() >= crate::controls::WIDE);
    let name = {
        let ch = channel.to_owned();
        move || ctx.info.with(|i| i.get(&ch).map(|c| c.display_name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| ch.clone())
    };
    let login = channel.to_owned();
    view()
        .test_id(&format!("tile-{channel}"))
        .on_layout(move |b: &Bounds<Points>| width.set(b.size.width.0))
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(c(0))
        .on_press_down(move |_: &PressEvent| ctx.focus(index.get_untracked()))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .child(player)
        // The focus ring sits over the video, as the Tauri app's `ring-inset`.
        .child(
            view()
                .absolute()
                .inset(px(0.0))
                .border(px(2.0))
                .border_color(move || if multi.get() && focused() { c(TWITCH) } else { ca(0, 0.0) })
                .pointer_events(PointerEvents::None),
        )
        .child(dynamic(move || {
            let (login, name) = (login.clone(), name.clone());
            (multi.get() && hovered.get()).then(|| {
                view()
                    .absolute()
                    .top(px(8.0))
                    .right(px(8.0))
                    // After the LIVE badge, and the viewer count when it shows.
                    .left(move || px(if wide.get() { 250.0 } else { 108.0 }))
                    .pointer_events(PointerEvents::BoxNone)
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(dynamic(move || {
                        let name = name.clone();
                        (!tiny.get()).then(|| view().flex_shrink(1.0).min_w(px(0.0)).px(px(8.0)).py(px(4.0)).rounded(px(4.0)).bg(ca(0, 0.7)).child(text(name).truncate().text_size(px(12.0)).text_color(c(WHITE))))
                    }))
                    .child(overlay_button(Lucide::ExternalLink, "actions.popout", ca(0, 0.9), {
                        let login = login.clone();
                        // The window takes the stream: no second copy in the grid.
                        move || {
                            crate::seekbar::video_to_popout(ctx, &login);
                            crate::popout::open(ctx, &login);
                            ctx.remove_tile(index.get_untracked());
                            #[cfg(not(target_os = "android"))]
                            if untracked(|| crate::pip::away(ctx, &login)) {
                                ctx.pip.update(|p| p.forget(&login));
                            }
                        }
                    }).test_id(&format!("popout-{login}")))
                    .child(overlay_button(Lucide::X, "actions.removeTile", c(LIVE), move || ctx.remove_tile(index.get_untracked())).test_id(&format!("remove-{login}")))
            })
        }))
}

/// `ChannelActionButtons`' overlay style: a dark square that lights up on hover.
pub fn overlay_button(icon: nsh_icon::Icon, hint: &'static str, hover: AdaptiveColor, press: impl Fn() + 'static) -> View {
    view()
        .p(px(6.0))
        .rounded(px(4.0))
        .bg(ca(0, 0.7))
        .cursor(Cursor::Pointer)
        .hover(move |s| s.bg(hover))
        .tooltip(tip_fn(move || t(hint)))
        .on_press(press)
        .child(lucide(icon, 14.0, WHITE))
}

/// A button of the grid's bar: an icon and its words, as fullscreen's.
fn bar_button(icon: nsh_icon::Icon, key: &'static str) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .child(lucide(icon, 14.0, FG))
        .child(crate::style::tl(key, 12.0, FG))
}
