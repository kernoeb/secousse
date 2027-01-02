//! Secousse on NSH: Twitch live streams in a native window, without a web view.

#![cfg_attr(target_os = "android", allow(dead_code, reason = "a phone has no windows, no grid and no side column"))]

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod apk_update;
#[cfg(not(target_os = "android"))]
mod background;
mod browse;
mod chat;
mod controls;
mod demo;
mod demux;
#[cfg(target_os = "android")]
mod emote_view;
mod grid;
mod history;
mod i18n;
mod info;
pub mod logging;
#[cfg(not(target_os = "android"))]
mod login;
mod menu;
mod mp4;
mod navbar;
#[cfg(not(target_os = "android"))]
mod notify;
#[cfg(windows)]
mod pin;
#[cfg(target_os = "android")]
mod phone;
#[cfg(not(target_os = "android"))]
mod pip;
mod player;
mod popout;
mod replay;
mod seekbar;
mod sidebar;
mod slide;
mod state;
mod style;
mod threads;
mod time;
mod twitch;
mod update;
mod videos;
mod widgets;

use nsh_core::prelude::*;

use crate::state::Ctx;

#[native_module("secousse-nsh/native")]
fn ui_set(registry: &mut Registry) {
    #[cfg(target_os = "android")]
    android::start();
    // Here, as a packaged app's runner sets its own logger right after this.
    logging::init();
    registry.register::<App>();
}

#[cfg(target_os = "macos")]
#[native_components(macos)]
pub fn components(components: &nsh_platform_macos::Components) {
    logging::init();
    player::register(components);
}

#[cfg(windows)]
#[native_components(windows)]
pub fn components(components: &nsh_platform_windows::Components) {
    logging::init();
    pin::start();
    player::register(components);
}

#[cfg(target_os = "linux")]
#[native_components(linux)]
pub fn components(components: &nsh_platform_linux::Components) {
    logging::init();
    player::register(components);
}

#[cfg(target_os = "android")]
#[native_components(android)]
pub fn components(components: &nsh::Components) {
    android::start();
    logging::init();
    emote_view::register(components);
    player::register(components);
}

#[cfg(target_os = "android")]
#[component]
pub fn App() -> impl IntoElement {
    let ctx = Ctx::new();
    i18n::set(ctx.prefs.with_untracked(|p| i18n::Lang::from_code(&p.language)));
    ctx.start();
    phone::root(ctx)
}

#[cfg(not(target_os = "android"))]
#[component]
pub fn App() -> impl IntoElement {
    use nsh_core::desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes};
    use nsh_core::element::desktop::window as app_window;

    use crate::style::{BASE, FG, c};

    let ctx = Ctx::new();
    i18n::set(ctx.prefs.with_untracked(|p| i18n::Lang::from_code(&p.language)));
    ctx.start();
    // Only macOS has a menu bar, as in the Tauri app.
    if cfg!(target_os = "macos") {
        menu::install();
    }
    update::start();
    notify::listen(ctx);
    let hub = chat::Hub::new(ctx);
    let full = ctx.fullscreen;
    let content = move || {
        ctx.main_window.replace(Some(nsh_core::element::desktop::current_window()));
        controls::follow_window_fullscreen(full);
        // Bound in the main window: Escape in a pop-out leaves this fullscreen alone.
        // Bound only while fullscreen: a binding takes the key, and Escape
        // must otherwise reach overlays such as the search results.
        effect(move || {
            if full.get() {
                on_key("escape", move |_: &str| full.set(false));
            }
        });
        // A memo: any other change of the preferences (volume, quality)
        // must not rebuild the players.
        let empty = computed(move || ctx.prefs.with(|p| p.grid_channels.is_empty()));
        let main = dynamic(move || {
            if empty.get() {
                browse::browse(ctx).into_element()
            } else {
                view()
                    .flex_1()
                    .child(grid::grid(ctx))
                    .child(dynamic(move || (!full.get()).then(|| info::info(ctx))))
                    .into_element()
            }
        });
        // As the Tauri app, the chat stays in fullscreen, and its open button
        // hides once the pointer rests.
        let idle = controls::Idle::new();
        let chat = chat::Source {
            channel: computed(move || ctx.focused()),
            popout: false,
            subscriber: chat::MAIN.to_owned(),
            shown: chat::Shown::Saved(ctx),
            // With several streams, the grid's bar has the button instead: here
            // it would sit on the right tile's own icons.
            open_button: Some(computed(move || idle.active.get() && ctx.prefs.with(|p| p.grid_channels.len() <= 1))),
        };
        view()
            .flex_1()
            .bg(c(BASE))
            .text_color(c(FG))
            .child(dynamic(move || (!full.get()).then(|| navbar::navbar(ctx))))
            .child(
                view()
                    .flex_1()
                    .flex_row()
                    .min_h(px(0.0))
                    .test_id("stage")
                    .on_mouse_move(move |_: &MouseEvent| idle.mark())
                    .on_mouse_leave(move |_: &MouseEvent| idle.reset())
                    .child(dynamic(move || (!full.get()).then(|| sidebar::sidebar(ctx))))
                    .child(view().flex_1().min_w(px(0.0)).child(main))
                    // The browse page plays nothing, so it has no chat.
                    .child(dynamic(move || (!empty.get()).then(|| chat::panel(ctx, hub, chat.clone())))),
            )
    };
    let mut bar = TitleBarOptions::default();
    bar.style = TitleBarStyle::Hidden;
    bar.height = Some(px(navbar::HEIGHT));
    // The traffic lights, centred in the 48-point bar. Windows' buttons fill
    // the corner: an offset would shrink them.
    if cfg!(target_os = "macos") {
        bar.controls_offset = Some(point(Points(18.0), Points(17.0)));
    }
    let mut attributes = WindowAttributes::default();
    attributes.title_bar = Some(bar);
    attributes.min_size = Some(Some(size(px(900.0), px(700.0))));
    let shown = ctx.main_open;
    // As the Tauri app: closing the last window quits, rather than macOS's
    // usual app left running with no window. Unless it waits for lives.
    background::start(ctx);
    nsh_core::element::desktop::on_reopen(move || shown.set(true));
    let main = app_window()
        .id("main")
        .restore_bounds(true)
        .attributes(attributes)
        .open(shown)
        .on_open_change(move |change| shown.set(change.open))
        .content(content);
    view().child(main).child(popout::windows(ctx, hub)).child(pip::windows(ctx))
}
