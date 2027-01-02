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

/// The streams that left their tile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pip {
    /// The one in the small window.
    playing: Option<String>,
    /// Those closed there: their tiles wait for a click, without sound.
    closed: Vec<String>,
}

impl Pip {
    fn plays(&self, login: &str) -> bool {
        self.playing.as_deref() == Some(login)
    }

    /// The stream a minute is reported for: the focused tile's, or the small
    /// window's when that tile plays nothing.
    pub fn watched<'a>(&'a self, focused: Option<&'a str>) -> Option<&'a str> {
        focused.filter(|f| !self.closed.iter().any(|c| c == f)).or(self.playing.as_deref())
    }

    /// `login` was closed there: its tile waits for a click.
    pub fn waits(&self, login: &str) -> bool {
        self.closed.iter().any(|c| c == login)
    }

    /// `login` plays as usual again.
    pub fn forget(&mut self, login: &str) {
        self.playing.take_if(|p| p == login);
        self.closed.retain(|c| c != login);
    }
}

pub fn open(ctx: Ctx, login: &str) {
    // The stream it takes the place of goes back to its tile, if it has one.
    let before = ctx.pip.with_untracked(|p| p.playing.clone());
    if let Some(before) = before.filter(|b| b != login && ctx.channels_now().contains(b)) {
        send(&before, Slot::Pip);
    }
    send(login, Slot::Grid);
    ctx.fullscreen.set(false);
    ctx.pip.update(|p| {
        p.forget(login);
        p.playing = Some(login.to_owned());
    });
}

/// The next player of `login` goes on from where the one at `from` is.
fn send(login: &str, from: Slot) {
    seekbar::hand_over(login, from);
    crate::controls::hand_over(login);
    #[cfg(any(target_os = "macos", windows))]
    crate::player::moving::announce(login);
}

/// Plays the stream in the main window again.
fn back(ctx: Ctx, login: &str) {
    let tiles = ctx.channels_now();
    // Its pop-out plays already, and a full grid opens nothing else: no player
    // would take the stream, which would be heard without a window.
    let taken = tiles.iter().any(|c| c == login) || tiles.len() <= 1 || ctx.can_add() || !ctx.popouts.with_untracked(|p| p.iter().any(|c| c == login));
    if taken && ctx.pip.with_untracked(|p| p.plays(login)) {
        send(login, Slot::Pip);
    }
    // A tile without the focus would come back muted.
    match tiles.iter().position(|c| c == login) {
        Some(at) => ctx.focus(at),
        // Several other streams stay: it joins them.
        None if tiles.len() > 1 => {
            // A full grid gives it a pop-out: its past broadcast goes on there.
            if !ctx.can_add() && !ctx.popouts.with_untracked(|p| p.iter().any(|c| c == login)) {
                seekbar::video_to_popout(ctx, login);
            }
            ctx.add_to_grid(login);
        }
        None => ctx.select(Some(login)),
    }
    ctx.pip.update(|p| p.forget(login));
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
    ctx.pip.with(|p| p.plays(login) || p.closed.iter().any(|c| c == login))
}

/// What the tile shows meanwhile. A click brings the stream back.
pub fn placeholder(ctx: Ctx, login: &str) -> View {
    let open = {
        let login = login.to_owned();
        computed(move || ctx.pip.with(|p| p.plays(&login)))
    };
    let channel = login.to_owned();
    let gone = login.to_owned();
    // Closed, then left for another channel: coming back plays as usual.
    cleanup(move || {
        if ctx.pip.with_untracked(|p| p.closed.contains(&gone)) {
            ctx.pip.update(|p| p.closed.retain(|c| *c != gone));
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
    let shown = computed(move || ctx.pip.with(|p| p.playing.clone()));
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
    ctx.pip.update(|p| {
        // Without a tile to wait for a click, its channel plays as usual next time.
        if let Some(login) = p.playing.take().filter(|l| tiles.contains(l)) {
            p.closed.push(login);
        }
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

#[cfg(test)]
mod tests {
    use super::Pip;

    #[test]
    fn reports_a_stream_that_plays() {
        let pip = |playing: Option<&str>, closed: &[&str]| Pip { playing: playing.map(str::to_owned), closed: closed.iter().map(|c| (*c).to_owned()).collect() };
        assert_eq!(pip(None, &[]).watched(Some("a")), Some("a"));
        assert_eq!(pip(Some("a"), &[]).watched(Some("b")), Some("b"));
        // Closed in the small window, a tile plays nothing.
        assert_eq!(pip(None, &["a"]).watched(Some("a")), None);
        assert_eq!(pip(Some("b"), &["a"]).watched(Some("a")), Some("b"));
        // The browse page, or no main window.
        assert_eq!(pip(Some("a"), &[]).watched(None), Some("a"));
    }
}
