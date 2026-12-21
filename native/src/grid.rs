//! The players: one channel, or up to 4 side by side. Sound comes from the
//! focused tile only.

use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::state::Ctx;
use crate::i18n::{t, tf};
use crate::style::{BASE, BORDER, FG, HOVER, LIVE, MUTED, SURFACE_ALT, TWITCH, WHITE, c, ca, label};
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
                        .tooltip(tip(t(if ctx.fullscreen.get() { "grid.exitFullscreen" } else { "grid.fullscreenAll" })))
                        .on_press(move || ctx.fullscreen.update(|f| *f = !*f))
                        .child(lucide(if ctx.fullscreen.get() { Lucide::Minimize } else { Lucide::Maximize }, 14.0, FG))
                        .child(label(t(if ctx.fullscreen.get() { "grid.exitFullscreen" } else { "grid.fullscreen" }), 12.0, FG)),
                )
        })
    });
    // Rebuilt only when the list of channels changes, so focus moves keep the players.
    let channels = computed(move || ctx.prefs.with(|p| p.grid_channels.clone()));
    let tiles = dynamic(move || {
        let list = channels.get();
        let tile = |(i, ch): (usize, String)| tile(ctx, i, &ch, list.len() > 1);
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

fn tile(ctx: Ctx, at: usize, channel: &str, multi: bool) -> View {
    let focused = move || ctx.prefs.with(|p| p.focused_index == at);
    let player = crate::controls::player(
        ctx,
        channel,
        crate::controls::Options {
            force_muted: Box::new(move || multi && ctx.prefs.with(|p| p.focused_index != at)),
            compact: multi,
            // In a grid, only the bar's button goes fullscreen.
            fullscreen: (!multi).then_some(ctx.fullscreen),
            rewind_at: Some(at),
        },
    );
    let mut tile = view().flex_1().bg(c(0)).on_press_down(move |_: &PressEvent| ctx.focus(at)).child(player);
    if multi {
        let hovered = signal(false);
        let name = {
            let ch = channel.to_owned();
            move || ctx.info.with(|i| i.get(&ch).map(|c| c.display_name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| ch.clone())
        };
        let login = channel.to_owned();
        tile = tile
            .border(px(2.0))
            .border_color(move || if focused() { c(TWITCH) } else { ca(0, 0.0) })
            .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
            .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
            .child(dynamic(move || {
                let login = login.clone();
                hovered.get().then(|| {
                    view()
                        .absolute()
                        .top(px(8.0))
                        .right(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(view().px(px(8.0)).py(px(4.0)).rounded(px(4.0)).bg(ca(0, 0.7)).child(text(name.clone()).text_size(px(12.0)).text_color(c(WHITE))))
                        .child(overlay_button(Lucide::ExternalLink, "actions.popout", ca(0, 0.9), {
                            let login = login.clone();
                            move || crate::popout::open(ctx, &login)
                        }).test_id(&format!("popout-{login}")))
                        .child(overlay_button(Lucide::X, "actions.removeTile", c(LIVE), move || ctx.remove_tile(at)))
                })
            }));
    }
    tile
}

/// `ChannelActionButtons`' overlay style: a dark square that lights up on hover.
fn overlay_button(icon: nsh_icon::Icon, hint: &'static str, hover: AdaptiveColor, press: impl Fn() + 'static) -> View {
    view()
        .p(px(6.0))
        .rounded(px(4.0))
        .bg(ca(0, 0.7))
        .cursor(Cursor::Pointer)
        .hover(move |s| s.bg(hover))
        .tooltip(tip(t(hint)))
        .on_press(press)
        .child(lucide(icon, 14.0, WHITE))
}
