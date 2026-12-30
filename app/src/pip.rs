//! Picture-in-picture: one stream in a small window that stays above the other
//! apps. Our own on every desktop: macOS's refuses our sample buffer layer.

use nsh_core::desktop::{TitleBarControls, TitleBarOptions, TitleBarStyle, WindowAttributes, WindowLevel, WindowPosition, Workspaces};
use nsh_core::element::desktop::{current_window, displays, window};
use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::controls::{Idle, Options};
use crate::grid::overlay_button;
use crate::i18n::t;
use crate::seekbar::{self, Slot};
use crate::state::Ctx;
use crate::style::{BASE, LIVE, MUTED, WHITE, c, ca, tl};
use crate::widgets::{lucide, tip_fn};

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 225.0;
/// From the screen's edges, the first time.
const MARGIN: f32 = 24.0;

/// NSH has no window level on Linux (0.11): the window would go behind.
pub const AVAILABLE: bool = cfg!(any(target_os = "macos", windows));

/// The stream sent to the small window.
#[derive(Clone, Debug, PartialEq)]
pub struct Pip {
    login: String,
    /// False once closed: its tile then waits for a click, without sound.
    open: bool,
}

pub fn open(ctx: Ctx, login: &str) {
    // The stream it takes the place of goes back to its tile, if it has one.
    let before = ctx.pip.with_untracked(|p| p.as_ref().filter(|p| p.open).map(|p| p.login.clone()));
    if let Some(before) = before.filter(|b| b != login && ctx.channels_now().contains(b)) {
        send(&before, Slot::Pip);
    }
    send(login, Slot::Grid);
    ctx.fullscreen.set(false);
    ctx.pip.set(Some(Pip { login: login.to_owned(), open: true }));
}

/// The next player of `login` goes on from where the one at `from` is.
fn send(login: &str, from: Slot) {
    seekbar::hand_over(login, from);
    #[cfg(any(target_os = "macos", windows))]
    crate::player::moving::announce(login);
}

/// Plays the stream in the main window again.
fn back(ctx: Ctx, login: &str) {
    send(login, Slot::Pip);
    // A tile without the focus would come back muted.
    match ctx.channels_now().iter().position(|c| c == login) {
        Some(at) => ctx.focus(at),
        // Several other streams stay: it joins them.
        None if ctx.channels_now().len() > 1 => ctx.add_to_grid(login),
        None => ctx.select(Some(login)),
    }
    ctx.pip.set(None);
    // A full grid gives it a pop-out, which must not end up behind.
    if !ctx.channels_now().iter().any(|c| c == login) {
        return;
    }
    ctx.main_open.set(true);
    if let Some(w) = ctx.main_window.get() {
        w.restore();
        w.focus();
    }
}

/// Whether `login` left its tile for the small window.
pub fn away(ctx: Ctx, login: &str) -> bool {
    ctx.pip.with(|p| p.as_ref().is_some_and(|p| p.login == login))
}

/// What the tile shows meanwhile. A click brings the stream back.
pub fn placeholder(ctx: Ctx, login: &str) -> View {
    let open = computed(move || ctx.pip.with(|p| p.as_ref().is_some_and(|p| p.open)));
    let channel = login.to_owned();
    let gone = login.to_owned();
    // Closed, then left for another channel: coming back plays as usual.
    cleanup(move || {
        if ctx.pip.with_untracked(|p| p.as_ref().is_some_and(|p| p.login == gone && !p.open)) {
            ctx.pip.set(None);
        }
    });
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .bg(c(BASE))
        .cursor(Cursor::Pointer)
        .test_id("pip-away")
        .tooltip(tip_fn(|| t("player.pipBack")))
        .on_press(move || back(ctx, &channel))
        .child(dynamic(move || lucide(if open.get() { Lucide::PictureInPicture2 } else { Lucide::Play }, 40.0, MUTED)))
        .child(dynamic(move || open.get().then(|| tl("player.pipPlaying", 14.0, MUTED))))
}

/// The small window, while a stream is in it.
pub fn windows(ctx: Ctx) -> AnyElement {
    let shown = computed(move || ctx.pip.with(|p| p.as_ref().filter(|p| p.open).map(|p| p.login.clone())));
    set_interval(crate::state::REFRESH_EVERY, move || {
        if let Some(ch) = shown.get_untracked() {
            ctx.load_info(&ch);
        }
    });
    dynamic(move || shown.get().map(|login| pip(ctx, login))).into_element()
}

fn pip(ctx: Ctx, login: String) -> nsh_core::element::desktop::Window {
    let mut bar = TitleBarOptions::default();
    bar.style = TitleBarStyle::Hidden;
    bar.controls = TitleBarControls::App;
    let mut a = WindowAttributes::default();
    a.title_bar = Some(bar);
    a.min_size = Some(Some(size(px(256.0), px(144.0))));
    a.aspect_ratio = Some(Some(16.0 / 9.0));
    a.level = Some(WindowLevel::Floating);
    a.workspaces = Some(Workspaces::All);
    a.minimizable = Some(false);
    a.maximizable = Some(false);
    a.taskbar = Some(false);
    a.activate = Some(false);
    let mut w = window().id("pip").title(format!("Secousse — {login}")).default_size(size(px(WIDTH), px(HEIGHT))).restore_bounds(true).attributes(a);
    // On the main window's screen.
    let on = ctx.main_window.get().and_then(|w| untracked(|| w.state())).and_then(|s| s.display);
    let screens = untracked(displays);
    if let Some(d) = screens.iter().find(|d| Some(d.id) == on).or_else(|| screens.iter().find(|d| d.primary)) {
        let b = d.visible_bounds;
        let corner = point(Points(b.origin.x.0 + b.size.width.0 - WIDTH - MARGIN), Points(b.origin.y.0 + b.size.height.0 - HEIGHT - MARGIN));
        w = w.default_position(WindowPosition::At(corner));
    }
    w.on_open_change(move |change| {
        if !change.open {
            close(ctx);
        }
    })
    .content(move || content(ctx, &login))
}

fn close(ctx: Ctx) {
    let tiles = ctx.channels_now();
    ctx.pip.update(|pip| match pip {
        Some(p) if tiles.contains(&p.login) => p.open = false,
        // No tile waits for a click: its channel plays as usual next time.
        _ => *pip = None,
    });
}

fn content(ctx: Ctx, login: &str) -> View {
    let idle = Idle::new();
    let win = current_window();
    let player = crate::controls::player(
        ctx,
        login,
        Options { force_muted: Box::new(|| false), compact: computed(|| false), fullscreen: None, rewind: Some(Slot::Pip), focus: None, phone: None },
    );
    let login = login.to_owned();
    view()
        .flex_1()
        .bg(c(0))
        .on_mouse_move(move |_: &MouseEvent| idle.mark())
        .on_mouse_leave(move |_: &MouseEvent| idle.reset())
        .child(player)
        .child(dynamic(move || {
            let (login, win) = (login.clone(), win.clone());
            idle.active.get().then(|| {
                view()
                    .absolute()
                    .top(px(8.0))
                    .right(px(8.0))
                    .flex_row()
                    .gap(px(4.0))
                    .child(overlay_button(Lucide::PictureInPicture2, "player.pipBack", ca(WHITE, 0.2), move || back(ctx, &login)).test_id("pip-back"))
                    .child(overlay_button(Lucide::X, "player.pipClose", c(LIVE), move || win.close()).test_id("pip-close"))
            })
        }))
}
