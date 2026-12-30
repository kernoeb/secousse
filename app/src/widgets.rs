//! Small pieces the views share: icons, avatars, the live dot, tooltips,
//! the add-to-grid and pop-out buttons.

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::i18n::t;
use crate::state::Ctx;
use crate::style::{BORDER, ELEVATED, FG, HOVER, LIVE, MUTED, SURFACE, TWITCH, WHITE, c, ca};

pub fn icon(src: impl IntoReactive<ImageSrc>, size: f32, color: AdaptiveColor) -> Svg {
    svg(src).size(px(size)).text_color(color)
}

pub fn lucide(i: nsh_icon::Icon, size: f32, color: u32) -> Svg {
    icon(i, size, c(color))
}

/// A round profile picture, grey until it loads.
pub fn avatar(url: impl Into<String>, size: f32) -> View {
    let url: String = url.into();
    let v = view().size(px(size)).flex_none().rounded(px(size / 2.0)).overflow_hidden().bg(c(ELEVATED));
    // The picture fills what is inside the border: a fixed size would push it
    // off centre by the border's width when one is added.
    if url.is_empty() { v } else { v.child(image(url).w_full().h_full()) }
}

/// A grey shape where something loads. Its parent pulses, so all beat as one.
pub fn bone(height: f32) -> View {
    view().h(px(height)).rounded(px(4.0)).bg(c(ELEVATED))
}

pub fn live_dot(size: f32) -> View {
    view().size(px(size)).flex_none().rounded(px(size / 2.0)).bg(c(LIVE))
}

/// A hint whose text follows the language or the app's state.
pub fn tip_fn(s: impl Fn() -> String + 'static) -> AnyElement {
    view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(c(BORDER))
        .bg(c(ELEVATED))
        .child(text(s).text_size(px(12.0)).text_color(c(FG)))
        .into_element()
}

/// The hint of a channel that can be clicked: Shift adds it to the grid, or
/// opens a window once the grid is full.
pub fn play_hint(ctx: Ctx) -> String {
    t(if ctx.can_add() { "hint.playOrAdd" } else { "hint.playOrPopout" })
}

/// A click on a channel: Shift adds it to the grid, else it plays alone.
pub fn play_or_add(ctx: Ctx, login: &str, e: &PressEvent) {
    if e.modifiers.shift {
        ctx.add_to_grid(login);
    } else {
        ctx.select(Some(login));
    }
}

pub fn in_grid(ctx: Ctx, login: &str) -> bool {
    ctx.prefs.with(|p| p.grid_channels.iter().any(|c| c == login))
}

/// Where the channel buttons sit: a list row, or over a card's thumbnail.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Actions {
    Row,
    Card,
}

/// The + (add to grid) and pop-out buttons of a channel
/// (`ChannelActionButtons`). The + hides once the grid is full or holds
/// the channel.
pub fn channel_actions(ctx: Ctx, login: String, kind: Actions) -> View {
    let add_login = login.clone();
    let show_add = move || ctx.can_add() && (kind == Actions::Card || !in_grid(ctx, &add_login));
    let add = {
        let login = login.clone();
        dynamic(move || {
            let login = login.clone();
            show_add().then(|| {
                button(kind, true)
                    .test_id(&format!("add-{login}"))
                    .tooltip(tip_fn(|| t("actions.addToGrid")))
                    .on_press(move || ctx.add_to_grid(&login))
                    .child(match kind {
                        Actions::Row => lucide(Lucide::Plus, 14.0, TWITCH),
                        Actions::Card => lucide(Lucide::Plus, 16.0, WHITE),
                    })
            })
        })
    };
    let hovered = signal(false);
    let pop = button(kind, false)
        .test_id(&format!("pop-{login}"))
        .tooltip(tip_fn(|| t("actions.popout")))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || crate::popout::open(ctx, &login))
        .child(match kind {
            Actions::Row => icon(Lucide::ExternalLink, 14.0, c(MUTED))
                .text_color(move || c(if hovered.get() { WHITE } else { MUTED })),
            Actions::Card => lucide(Lucide::ExternalLink, 16.0, WHITE),
        });
    let wrap = view().flex_row().items_center().gap(px(4.0));
    let wrap = match kind {
        Actions::Row => wrap.bg(ca(SURFACE, 0.8)).rounded(px(4.0)),
        Actions::Card => wrap,
    };
    wrap.child(add).child(pop)
}

fn button(kind: Actions, add: bool) -> View {
    let b = view().rounded(px(4.0)).cursor(Cursor::Pointer);
    match kind {
        Actions::Row => b.p(px(4.0)).hover(|s| s.bg(c(HOVER))),
        Actions::Card => b
            .p(px(6.0))
            .bg(ca(0, 0.8))
            .hover(move |s| s.bg(if add { c(TWITCH) } else { c(0) })),
    }
}

/// The app's icon, small (`tools/make-icon.swift` draws it).
pub fn app_icon(size: f32) -> nsh_core::element::Image {
    static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let url = URL.get_or_init(|| {
        use base64::Engine as _;
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(include_bytes!("../assets/logo.png")))
    });
    image(url.clone()).size(px(size))
}
