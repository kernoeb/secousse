//! Keeps the app running once its windows are closed, with an icon in the
//! system tray, while the user wants to know who goes live. Without that, or
//! where no desktop shows the icon, closing the last window quits.

#[cfg(target_os = "linux")]
use std::time::Duration;

use nsh_core::desktop::QuitMode;
use nsh_core::element::desktop::{MenuItem, quit, set_quit_mode, set_tray, tray};
use nsh_core::prelude::*;

use crate::i18n::t;
use crate::state::Ctx;

/// The logo in one colour: the system paints it as its other icons.
const ICON: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 128 128'%3E%3Cpath fill-rule='evenodd' d='M38 30h52a14 14 0 0 1 14 14v38a14 14 0 0 1-14 14H76l-12 17-12-17H38a14 14 0 0 1-14-14V44a14 14 0 0 1 14-14zM54 46v34l30-17z'/%3E%3Cpath d='M2 44h16v8H2zM2 59h16v8H2zM2 74h16v8H2zM110 44h16v8h-16zM110 59h16v8h-16zM110 74h16v8h-16z'/%3E%3C/svg%3E";

/// How long the desktop's panel has to come after the app, in seconds.
#[cfg(target_os = "linux")]
const PANEL_WAIT: u64 = 20;

/// Closing the last window leaves the app running.
pub fn on(ctx: Ctx) -> bool {
    ctx.tray_shows.get() && ctx.me.with(Option::is_some) && ctx.prefs.with(|p| p.notify_live)
}

pub fn start(ctx: Ctx) {
    #[cfg(target_os = "linux")]
    {
        look_for_tray(ctx);
        // The desktop's panel can start after the app. Not once the windows
        // are closed: the app stays as they left it.
        set_interval(crate::state::REFRESH_EVERY, move || {
            if ctx.main_open.get_untracked() {
                look_for_tray(ctx);
            }
        });
    }
    if ctx.starts_hidden.get_untracked() {
        start_hidden(ctx);
    }
    // Within reach too while the login is checked, which waits for a network.
    let on = computed(move || on(ctx) || (ctx.tray_shows.get() && ctx.starts_hidden.get()));
    effect(move || {
        if !on.get() {
            set_quit_mode(QuitMode::LastWindowClosed);
            set_tray(None);
            return;
        }
        set_quit_mode(QuitMode::Explicit);
        set_tray(tray().icon(ICON).tooltip("Secousse").on_click(move |_| show(ctx)).menu([
            MenuItem::new(t("tray.open")).on_select(move || show(ctx)),
            MenuItem::separator(),
            MenuItem::new(t("tray.quit")).on_select(quit),
        ]));
    });
}

/// Without the main window at first. It opens if the app would otherwise be
/// left running for nothing, or out of reach.
fn start_hidden(ctx: Ctx) {
    let hidden = ctx.starts_hidden;
    #[cfg(target_os = "macos")]
    {
        let said = crate::login::by_session();
        ctx.spawn(async move {
            let by_session = said.await.unwrap_or(false);
            log::info!("opened with the session: {by_session}");
            if !by_session && hidden.get_untracked() {
                ctx.main_open.set(true);
            }
        });
    }
    #[cfg(target_os = "linux")]
    for s in (1..PANEL_WAIT).step_by(2) {
        set_timeout(Duration::from_secs(s), move || {
            if hidden.get_untracked() && !ctx.tray_shows.get_untracked() {
                look_for_tray(ctx);
            }
        });
    }
    #[cfg(target_os = "linux")]
    set_timeout(Duration::from_secs(PANEL_WAIT), move || {
        if !ctx.tray_shows.get_untracked() {
            ctx.main_open.set(true);
        }
    });
    effect(move || {
        let logged_out = ctx.auth_resolved.get() && ctx.me.with(Option::is_none);
        if ctx.main_open.get() || on(ctx) {
            hidden.set(false);
        } else if hidden.get() && logged_out {
            ctx.main_open.set(true);
        }
    });
}

/// Opens the main window, or brings it to the front.
pub fn show(ctx: Ctx) {
    ctx.main_open.set(true);
    if let Some(w) = ctx.main_window.get() {
        w.restore();
        w.focus();
    }
}

/// GNOME shows no such icon without an extension: an app left running there
/// would be out of reach.
#[cfg(target_os = "linux")]
fn look_for_tray(ctx: Ctx) {
    ctx.spawn(async move {
        let found = secousse_core::spawn(async { tokio::task::spawn_blocking(tray_host).await.unwrap_or(false) }).await.unwrap_or(false);
        if ctx.tray_shows.get_untracked() != found {
            log::info!("system tray: {}", if found { "found" } else { "none" });
            ctx.tray_shows.set(found);
        }
    });
}

/// Whether a panel shows the icons of the apps.
#[cfg(target_os = "linux")]
fn tray_host() -> bool {
    use gio::glib::variant::ToVariant;

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return false };
    let asked = (WATCHER, "IsStatusNotifierHostRegistered").to_variant();
    bus.call_sync(Some(WATCHER), "/StatusNotifierWatcher", "org.freedesktop.DBus.Properties", "Get", Some(&asked), None, gio::DBusCallFlags::NO_AUTO_START, 2000, gio::Cancellable::NONE)
        .ok()
        .and_then(|v| v.child_value(0).as_variant())
        .and_then(|v| v.get::<bool>())
        .unwrap_or(false)
}
