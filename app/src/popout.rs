//! Channels in windows of their own, as the Tauri app's `PopoutApp.tsx`: the
//! player, a chat to show or hide, and a pin that keeps the window on top.

use std::cell::RefCell;
use std::collections::HashMap;

use nsh_core::desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes, WindowLevel};
use nsh_core::element::desktop::{WindowRef, current_window, window};
use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::chat::{self, Hub, Shown, Source};
use crate::i18n::t;
use crate::state::{Ctx, REFRESH_EVERY};
use crate::style::{BASE, BORDER, FG, HOVER, LIVE, SURFACE, TWITCH, WHITE, c, label};
use crate::widgets::{avatar, lucide, tip_fn};

/// The header's: `py-2` around a 24-point avatar.
const HEADER_HEIGHT: f32 = 40.0;

thread_local! {
    /// The open pop-outs by channel, to bring one forward instead of opening it twice.
    static OPEN: RefCell<HashMap<String, WindowRef>> = RefCell::new(HashMap::new());
}

/// Opens `login` in its own window, or brings its window forward.
pub fn open(ctx: Ctx, login: &str) {
    let login = &login.trim().to_lowercase();
    if login.is_empty() {
        return;
    }
    if ctx.popouts.with_untracked(|p| p.iter().any(|c| c == login)) {
        if let Some(w) = OPEN.with(|o| o.borrow().get(login).cloned()) {
            w.restore();
            w.focus();
        }
        return;
    }
    ctx.popouts.update(|p| p.push(login.to_owned()));
    ctx.load_info(login);
}

/// Every pop-out window. Their channels' info refreshes with the grid's.
pub fn windows(ctx: Ctx, hub: Hub) -> AnyElement {
    set_interval(REFRESH_EVERY, move || {
        for ch in ctx.popouts.get_untracked() {
            ctx.load_info(&ch);
        }
    });
    each(ctx.popouts, String::clone, move |login, _| popout(ctx, hub, login.get_untracked()))
}

/// The chat subscriber id of `login`'s pop-out.
fn subscriber(login: &str) -> String {
    format!("popout-{login}")
}

fn popout(ctx: Ctx, hub: Hub, login: String) -> nsh_core::element::desktop::Window {
    let pinned = signal(false);
    let attributes = move || {
        let mut a = WindowAttributes::default();
        a.min_size = Some(Some(size(px(320.0), px(180.0))));
        a.level = Some(if pinned.get() { WindowLevel::Floating } else { WindowLevel::Normal });
        // The main window's dark bar: the traffic lights sit in the header.
        let mut bar = TitleBarOptions::default();
        bar.style = TitleBarStyle::Hidden;
        if cfg!(target_os = "macos") {
            bar.controls_offset = Some(point(Points(18.0), Points((HEADER_HEIGHT - 14.0) / 2.0)));
        } else {
            // Windows' buttons are as tall as the header.
            bar.height = Some(px(HEADER_HEIGHT));
        }
        a.title_bar = Some(bar);
        a
    };
    let closing = login.clone();
    window()
        .id(format!("popout-{login}"))
        .title(format!("Secousse — {login}"))
        .default_size(size(px(960.0), px(540.0)))
        .attributes(attributes)
        .on_open_change(move |change| {
            if !change.open {
                // As the Tauri app on a window's destroy: its chat goes too.
                hub.release(&subscriber(&closing), None);
                ctx.popouts.update(|p| p.retain(|c| c != &closing));
                ctx.leave_video(true, &closing);
            }
        })
        .content(move || content(ctx, hub, &login, pinned))
}

fn content(ctx: Ctx, hub: Hub, login: &str, pinned: Signal<bool>) -> View {
    let win = current_window();
    OPEN.with(|o| o.borrow_mut().insert(login.to_owned(), win));
    let gone = login.to_owned();
    cleanup(move || {
        OPEN.with(|o| o.borrow_mut().remove(&gone));
    });
    let full = signal(false);
    crate::controls::follow_window_fullscreen(full);
    let chat_open = signal(false);
    let player = crate::controls::player(
        ctx,
        login,
        crate::controls::Options { force_muted: Box::new(|| false), compact: computed(|| false), fullscreen: Some(full), rewind: Some(crate::seekbar::Slot::Popout), focus: None, phone: None },
    );
    view()
        .flex_1()
        .bg(c(BASE))
        .text_color(c(FG))
        .child(dynamic({
            let login = login.to_owned();
            move || (!full.get()).then(|| header(ctx, &login, chat_open, pinned))
        }))
        .child(
            view()
                .flex_1()
                .flex_row()
                .min_h(px(0.0))
                .child(view().flex_1().min_w(px(0.0)).bg(c(BASE)).child(player))
                .child(dynamic({
                    let login = login.to_owned();
                    // Joined only while it shows, as `PopoutApp.tsx`.
                    move || {
                        chat_open.get().then(|| {
                            let ch = login.clone();
                            let source = Source {
                                channel: computed(move || Some(ch.clone())),
                                popout: true,
                                subscriber: subscriber(&login),
                                shown: Shown::Local(chat_open),
                                open_button: None,
                            };
                            chat::panel(ctx, hub, source)
                        })
                    }
                })),
        )
}

fn header(ctx: Ctx, login: &str, chat_open: Signal<bool>, pinned: Signal<bool>) -> View {
    let ch = login.to_owned();
    let info = move || ctx.info.with(|i| i.get(&ch).cloned());
    let fallback = login.to_owned();
    let (left_inset, right_inset) = crate::navbar::insets(12.0);
    view()
        .flex_none()
        .h(px(HEADER_HEIGHT))
        .flex_row()
        .items_center()
        .justify_between()
        .pl(left_inset)
        .pr(right_inset)
        .window_drag(true)
        .bg(c(SURFACE))
        .border_b_1()
        .border_color(c(BORDER))
        .child(dynamic(move || {
            let info = info();
            let name = info.as_ref().map(|c| c.display_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| fallback.clone());
            let live = info.as_ref().is_some_and(|c| c.stream.is_some()) && !ctx.recorded.with(|r| r.contains_key(&(true, fallback.clone())));
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .child(info.map(|c| c.avatar).filter(|a| !a.is_empty()).map(|a| avatar(a, 24.0)))
                .child(label(name, 14.0, FG).font_weight(FontWeight::SEMIBOLD).truncate())
                .child(live.then(|| {
                    view()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(c(LIVE))
                        .child(text(move || t("player.live")).text_size(px(10.0)).font_weight(FontWeight::BOLD).text_color(c(WHITE)))
                }))
        }))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(toggle(chat_open, "popout.toggleChat", |_| Lucide::MessageSquare).test_id("popout-chat"))
                // NSH has no window level on Linux (0.11): the pin would do nothing.
                .child(
                    cfg!(not(target_os = "linux"))
                        .then(|| toggle(pinned, "popout.alwaysOnTop", |on| if on { Lucide::Pin } else { Lucide::PinOff }).test_id("popout-pin")),
                ),
        )
}

fn toggle(on: Signal<bool>, hint: &'static str, icon: fn(bool) -> nsh_icon::Icon) -> View {
    view()
        .p(px(6.0))
        .rounded(px(4.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .tooltip(tip_fn(move || t(hint)))
        .on_press(move || on.update(|v| *v = !*v))
        .child(dynamic(move || {
            let v = on.get();
            lucide(icon(v), 16.0, if v { TWITCH } else { FG })
        }))
}
