//! The players: one channel, or up to 4 side by side. Sound comes from the
//! focused tile only.

use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;
use serde_json::json;

use crate::state::Ctx;
use crate::i18n::{t, tf};
use crate::style::{BASE, BORDER, FG, HOVER, MUTED, SURFACE_ALT, TWITCH, WHITE, c, ca, label};
use crate::widgets::{lucide, tip};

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
                        .gap(px(6.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(4.0))
                        .cursor(Cursor::Pointer)
                        .hover(|s| s.bg(c(HOVER)))
                        .on_press(move || ctx.fullscreen.update(|f| *f = !*f))
                        .child(lucide(if ctx.fullscreen.get() { Lucide::Minimize } else { Lucide::Maximize }, 14.0, FG))
                        .child(label(t(if ctx.fullscreen.get() { "grid.exitFullscreen" } else { "grid.fullscreenAll" }), 12.0, FG)),
                )
        })
    });
    // Rebuilt only when the list of channels changes, so focus moves keep the players.
    let channels = computed(move || ctx.prefs.with(|p| p.grid_channels.clone()));
    let tiles = dynamic(move || {
        let list = channels.get();
        let tile = |(i, ch): (usize, String)| tile(ctx, i, ch, list.len() > 1);
        let mut it = list.clone().into_iter().enumerate();
        match list.len() {
            0 => view(),
            1 | 2 | 3 => view().flex_1().flex_row().gap(px(4.0)).children(it.map(tile)),
            _ => {
                let top: Vec<_> = it.by_ref().take(2).map(tile).collect();
                let bottom: Vec<_> = it.map(tile).collect();
                view()
                    .flex_1()
                    .gap(px(4.0))
                    .child(view().flex_1().flex_row().gap(px(4.0)).children(top))
                    .child(view().flex_1().flex_row().gap(px(4.0)).children(bottom))
            }
        }
    });
    view().flex_1().min_h(px(0.0)).child(bar).child(view().flex_1().bg(c(BASE)).child(tiles))
}

fn tile(ctx: Ctx, at: usize, channel: String, multi: bool) -> View {
    let focused = move || ctx.prefs.with(|p| p.focused_index == at);
    let muted = move || ctx.prefs.with(|p| p.muted || (multi && p.focused_index != at));
    let player = native(crate::player::NAME)
        .prop("channel", json!(channel))
        .prop("muted", move || json!(muted()))
        .flex_1();
    let mut tile = view()
        .flex_1()
        .bg(c(0))
        .on_press_down(move |_: &PressEvent| ctx.focus(at))
        .child(crate::seekbar::with_rewind(ctx, at, &channel, player));
    if multi {
        tile = tile
            .border(px(2.0))
            .border_color(move || if focused() { c(TWITCH) } else { ca(0, 0.0) })
            .child(
                view()
                    .absolute()
                    .top(px(8.0))
                    .right(px(8.0))
                    .flex_row()
                    .gap(px(4.0))
                    .child(view().px(px(8.0)).py(px(4.0)).rounded(px(4.0)).bg(ca(0, 0.7)).child(label(channel.clone(), 12.0, WHITE)))
                    .child(
                        view()
                            .p(px(4.0))
                            .rounded(px(4.0))
                            .bg(ca(0, 0.7))
                            .cursor(Cursor::Pointer)
                            .hover(|s| s.bg(ca(WHITE, 0.2)))
                            .tooltip(tip(t("actions.removeTile")))
                            .on_press(move || ctx.remove_tile(at))
                            .child(lucide(Lucide::X, 14.0, WHITE)),
                    ),
            );
    }
    tile
}
