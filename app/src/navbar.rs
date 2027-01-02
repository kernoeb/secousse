//! The bar on top: home, the Following and Browse tabs, search, login.

use std::time::Duration;

use nsh_core::element::{desktop::title_bar, input};
use nsh_core::platform::Os;
use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;
use secousse_core::model::{self, Channel};

use crate::state::{Ctx, Tab};
use crate::i18n::{Lang, compact, t, tf};
use crate::style::{BORDER, ELEVATED, FG, HOVER, MUTED, SURFACE, SURFACE_ALT, TWITCH, TWITCH_DARK, WHITE, c, label, tl};
use crate::widgets::{Actions, avatar, channel_actions, icon, live_dot, lucide, play_hint, tip_fn};

/// The room a bar keeps on its left and right: the window's buttons lie over
/// it. macOS has them on the left, Windows on the right, 46 points each, and
/// Linux where the desktop's settings say.
pub fn insets(margin: f32) -> (impl Fn() -> Points + 'static, impl Fn() -> Points + 'static) {
    let left = move || match os() {
        Os::MacOs => px(90.0),
        Os::Linux => px(margin) + title_bar().left,
        _ => px(margin),
    };
    let right = move || match os() {
        Os::Windows => px(margin + 3.0 * 46.0),
        Os::Linux => px(margin) + title_bar().right,
        _ => px(margin),
    };
    (left, right)
}

pub const HEIGHT: f32 = 48.0;

pub fn navbar(ctx: Ctx) -> View {
    let (left_inset, right_inset) = insets(16.0);
    view()
        .h(px(HEIGHT))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .pl(left_inset)
        .pr(right_inset)
        .bg(c(SURFACE_ALT))
        .border_b_1()
        .border_color(c(BORDER))
        .window_drag(true)
        .child(left(ctx))
        .child(search(ctx))
        .child(right(ctx))
}

fn left(ctx: Ctx) -> View {
    // 20 pt from the traffic lights to the logo, and 24 pt from the logo to
    // the first tab's text (its own 12 pt padding plus this gap), as between
    // the two tabs' texts.
    view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .h_full()
        .child(
            view()
                .size(px(30.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .cursor(Cursor::Pointer)
                .hover(|s| s.opacity(0.8))
                .test_id("home")
                .tooltip(tip_fn(|| t("nav.home")))
                .on_press(move || {
                    ctx.select(None);
                    ctx.set_tab(Tab::Browse);
                })
                .child(crate::widgets::app_icon(30.0)),
        )
        .child(tab(ctx, Tab::Following, "nav.following"))
        .child(tab(ctx, Tab::Browse, "nav.browse"))
}

fn tab(ctx: Ctx, which: Tab, name: &'static str) -> View {
    let on = move || ctx.prefs.with(|p| p.active_tab == which);
    let hovered = signal(false);
    view()
        .h_full()
        .px(px(12.0))
        .justify_center()
        .cursor(Cursor::Pointer)
        .border_b(px(2.0))
        .border_color(move || if on() { c(TWITCH) } else { rgb(0).opacity(0.0).into() })
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || {
            ctx.set_tab(which);
            if which == Tab::Following {
                ctx.set_sidebar(true);
            }
        })
        .child(
            text(move || t(name))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || c(if on() { TWITCH } else if hovered.get() { FG } else { MUTED })),
        )
}

pub fn search(ctx: Ctx) -> View {
    let query = signal(String::new());
    let results = signal(Vec::<Channel>::new());
    let shown = signal(false);
    let width = signal(0.0_f32);
    let anchor = element_ref();
    // Each keystroke bumps this: only the newest search may land.
    let asked = signal(0u64);
    let clear = move || {
        asked.update(|n| *n += 1);
        query.set(String::new());
        results.set(Vec::new());
        shown.set(false);
    };
    let run = move |q: String| {
        let n = asked.get_untracked() + 1;
        asked.set(n);
        if q.trim().is_empty() {
            results.set(Vec::new());
            shown.set(false);
            return;
        }
        set_timeout(Duration::from_millis(300), move || {
            if asked.get_untracked() != n {
                return;
            }
            spawn(async move {
                let res = secousse_core::spawn(async move { secousse_core::client().search_channels(q.trim()).await }).await;
                if asked.get_untracked() != n {
                    return;
                }
                let found = match res {
                    Ok(Ok(data)) => model::search_results(&data),
                    Ok(Err(e)) => {
                        log::warn!("search: {e:#}");
                        Vec::new()
                    }
                    Err(e) => {
                        log::warn!("search: {e}");
                        Vec::new()
                    }
                };
                shown.set(!found.is_empty());
                results.set(found);
            });
        });
    };
    let field = input()
        .test_id("search")
        .flex_1()
        .h(px(30.0))
        .pl(px(12.0))
        .pr(px(28.0))
        .text_size(px(14.0))
        .text_color(c(FG))
        .placeholder_color(rgb(MUTED).opacity(0.5))
        .bg(c(SURFACE))
        .border_1()
        .border_color(c(BORDER))
        .focus(|s| s.border_color(c(TWITCH)))
        .rounded_l(px(6.0))
        .auto_correct(false)
        .auto_capitalize(AutoCapitalize::None)
        .placeholder(move || t("nav.search"))
        .value(move || query.get())
        .on_focus(move || {
            if query.with_untracked(|q| !q.is_empty()) {
                shown.set(true);
            }
        })
        .on_change(move |t: &str| {
            query.set(t.to_owned());
            run(t.to_owned());
        });
    let clear_button = clear_button(query, clear);
    let dropdown = dropdown(ctx, anchor, width, shown, results, clear);
    view()
        .flex_1()
        .max_w(px(448.0))
        .mx(px(16.0))
        .element_ref(&anchor)
        .on_layout(move |b: &Bounds<Points>| {
            if (width.get_untracked() - b.size.width.0).abs() > 0.5 {
                width.set(b.size.width.0);
            }
        })
        .child(
            view()
                .flex_row()
                .child(field)
                .child(clear_button)
                .child(search_button()),
        )
        .child(dropdown)
}

/// The X inside the field while it holds text.
fn clear_button(query: Signal<String>, clear: impl Fn() + Copy + 'static) -> AnyElement {
    dynamic(move || {
        query.with(|q| !q.is_empty()).then(|| {
            view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .right(px(40.0))
                .justify_center()
                .child(
                    view()
                        .p(px(4.0))
                        .rounded(px(4.0))
                        .cursor(Cursor::Pointer)
                        .hover(|s| s.bg(c(HOVER)))
                        .test_id("search-clear")
                        .on_press(clear)
                        .child(lucide(Lucide::X, 12.0, MUTED)),
                )
        })
    })
    .into_element()
}

/// Searching starts as one types: the button only completes the field's look.
fn search_button() -> View {
    view()
        .w(px(34.0))
        .h(px(30.0))
        .items_center()
        .justify_center()
        .bg(c(ELEVATED))
        .border_1()
        .border_color(c(BORDER))
        .rounded_r(px(6.0))
        .hover(|s| s.bg(c(HOVER)))
        .child(lucide(Lucide::Search, 16.0, FG))
}

/// The results under the field. A press outside it or Escape closes it.
fn dropdown(
    ctx: Ctx,
    anchor: ElementRef,
    width: Signal<f32>,
    shown: Signal<bool>,
    results: Signal<Vec<Channel>>,
    clear: impl Fn() + Copy + 'static,
) -> AnyElement {
    dynamic(move || {
        (shown.get() && results.with(|r| !r.is_empty())).then(|| {
            overlay()
                .anchor(&anchor)
                .placement(Placement::Bottom)
                .align(Align::Start)
                .offset(px(4.0))
                .on_press_outside(move |_: &Point<Points>| shown.set(false))
                .on_cancel(move || shown.set(false))
                .child(
                    view()
                        .test_id("search-results")
                        .w(move || px(width.get()))
                        .max_h(px(384.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(c(BORDER))
                        .bg(c(ELEVATED))
                        .shadow_lg()
                        .overflow_hidden()
                        .child(
                            // The keyboard is up while one searches: the first tap must open the channel.
                            scroll().keyboard_taps(KeyboardTaps::Handled).flex_shrink(1.0).min_h(px(0.0)).children(
                                results.with(|list| list.iter().map(|r| result_row(ctx, r, clear)).collect::<Vec<_>>()),
                            ),
                        ),
                )
        })
    })
    .into_element()
}

/// A search result. Shift+click adds it to the grid and keeps the list
/// open; a plain click plays it and closes the search, as in the Tauri app.
fn result_row(ctx: Ctx, r: &Channel, done: impl Fn() + Copy + 'static) -> View {
    let login = r.login.clone();
    let sub = match &r.stream {
        Some(s) => {
            let (viewers, game) = (s.viewers, s.game.clone());
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .flex_none()
                        .child(live_dot(8.0))
                        .child(text(move || compact(viewers)).text_size(px(12.0)).text_color(c(MUTED))),
                )
                .child(
                    text(move || if game.is_empty() { t("channel.streaming") } else { game.clone() })
                        .text_size(px(12.0))
                        .text_color(c(MUTED))
                        .truncate(),
                )
        }
        None => view().child(tl("channel.offline", 12.0, MUTED)),
    };
    let row = view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .p(px(12.0))
        .pr(px(64.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .tooltip(tip_fn(move || play_hint(ctx)))
        .on_press(move |e: &PressEvent| {
            if e.modifiers.shift {
                ctx.add_to_grid(&login);
            } else {
                ctx.select(Some(&login));
                done();
                if cfg!(target_os = "android") {
                    dismiss_keyboard();
                }
            }
        })
        .child(avatar(r.avatar.clone(), 40.0).bg(c(SURFACE)))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(label(r.display_name.clone(), 14.0, FG).font_weight(FontWeight::SEMIBOLD).truncate())
                .child(sub),
        );
    // No second stream on a phone.
    if cfg!(target_os = "android") {
        return row.pr(px(12.0));
    }
    view().child(row).child(
        view()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .right(px(8.0))
            .justify_center()
            .child(channel_actions(ctx, r.login.clone(), Actions::Row)),
    )
}

fn right(ctx: Ctx) -> View {
    view().flex_row().items_center().gap(px(12.0)).child(language_menu(ctx)).child(account(ctx))
}

/// The login button, or the picture of who is logged in, which opens a menu.
pub fn account(ctx: Ctx) -> View {
    let me = ctx.me;
    view().flex_row().items_center().gap(px(12.0)).child(dynamic(move || {
        if let Some(m) = me.get() {
            return account_menu(ctx, m);
        }
        // Not the login button yet: most of the time, someone is logged in.
        if !ctx.auth_resolved.get() {
            return avatar("", 32.0).animate_pulse();
        }
        view()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(
                view()
                    .test_id("login")
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(c(TWITCH))
                    .hover(|s| s.bg(c(TWITCH_DARK)))
                    .cursor(Cursor::Pointer)
                    .on_press(move || ctx.login())
                    .child(lucide(Lucide::LogIn, 16.0, WHITE))
                    .child(tl("nav.login", 14.0, WHITE).font_weight(FontWeight::SEMIBOLD)),
            )
            .child(picture(""))
    }))
}

/// A user's picture, or a plain figure without one.
fn picture(url: &str) -> View {
    if !url.is_empty() {
        return avatar(url, 32.0).border_1().border_color(c(BORDER));
    }
    view()
        .size(px(32.0))
        .rounded(px(16.0))
        .items_center()
        .justify_center()
        .bg(c(ELEVATED))
        .border_1()
        .border_color(c(BORDER))
        .child(lucide(Lucide::User, 20.0, FG).opacity(0.5))
}

fn account_menu(ctx: Ctx, me: model::Me) -> View {
    let open = signal(false);
    let anchor = element_ref();
    let button = view()
        .test_id("account")
        .element_ref(&anchor)
        .cursor(Cursor::Pointer)
        .on_press(move || open.update(|o| *o = !*o))
        .child(picture(&me.avatar));
    view().child(button).child(dynamic(move || {
        open.get().then(|| {
            choices(anchor, open, view()
                .child(
                    label(me.display_name.clone(), 14.0, FG)
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .px(px(12.0))
                        .py(px(6.0)),
                )
                .child(notify_item(ctx))
                .child(
                    view()
                        .test_id("logout")
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .py(px(6.0))
                        .cursor(Cursor::Pointer)
                        .hover(|s| s.bg(c(HOVER)))
                        .on_press(move || {
                            open.set(false);
                            ctx.logout();
                        })
                        .child(lucide(Lucide::LogOut, 14.0, MUTED))
                        .child(tl("nav.logout", 14.0, FG)),
                ))
        })
    }))
}

/// Android stops an app nobody sees: it would notify of nothing there.
#[cfg(target_os = "android")]
fn notify_item(_: Ctx) -> View {
    view()
}

/// The switch of the notifications, and why it stays off when it does.
#[cfg(not(target_os = "android"))]
fn notify_item(ctx: Ctx) -> View {
    let on = move || ctx.prefs.with(|p| p.notify_live);
    let item = view()
        .test_id("notify-live")
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(6.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .on_press(move || crate::notify::toggle(ctx))
        .child(lucide(Lucide::Bell, 14.0, MUTED))
        .child(tl("notify.setting", 14.0, FG).flex_1())
        .child(dynamic(move || on().then(|| lucide(Lucide::Check, 14.0, TWITCH).test_id("notify-on"))));
    let note = |key: &'static str| view().w(px(220.0)).px(px(12.0)).pb(px(6.0)).child(tl(key, 12.0, MUTED));
    view()
        .child(item)
        .child(dynamic(move || ctx.notify_refused.get().then(|| note("notify.refused"))))
        .child(dynamic(move || crate::background::on(ctx).then(|| note("notify.background"))))
        .child(login_item(ctx, note))
}

/// Opens the app with the session: for the notifications, so shown with them,
/// or while it is on.
#[cfg(not(target_os = "android"))]
fn login_item(ctx: Ctx, note: impl Fn(&'static str) -> View + Copy + 'static) -> View {
    use nsh_core::element::desktop::{launch_at_login, set_launch_at_login};

    let (on, refused) = (signal(false), signal(false));
    // The user may have changed it in the system's settings.
    spawn(async move { on.set(launch_at_login().await) });
    let toggle = move || {
        let want = !on.get_untracked();
        spawn(async move {
            if let Err(e) = set_launch_at_login(want).await {
                log::warn!("launch at login: {e}");
            }
            let now = launch_at_login().await;
            on.set(now);
            refused.set(now != want);
        });
    };
    let shown = computed(move || on.get() || ctx.prefs.with(|p| p.notify_live));
    view().child(dynamic(move || {
        shown.get().then(|| {
            view()
                .test_id("launch-at-login")
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER)))
                .on_press(toggle)
                .child(lucide(Lucide::Power, 14.0, MUTED))
                .child(tl("login.launch", 14.0, FG).flex_1())
                .child(dynamic(move || on.get().then(|| lucide(Lucide::Check, 14.0, TWITCH))))
        })
    }))
    .child(dynamic(move || refused.get().then(|| note("login.refused"))))
}

fn language_menu(ctx: Ctx) -> View {
    let open = signal(false);
    let pick = move |lang: Option<Lang>| {
        crate::i18n::set(lang);
        ctx.prefs.update(|p| lang.map_or("system", Lang::code).clone_into(&mut p.language));
        open.set(false);
    };
    let item = move |lang: Option<Lang>| {
        let on = move || crate::i18n::chosen() == lang;
        let name = move || match lang {
            Some(l) => l.name().to_owned(),
            None => tf("language.system", &[("language", crate::i18n::system().name())]),
        };
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .px(px(12.0))
            .py(px(6.0))
            .cursor(Cursor::Pointer)
            .hover(|s| s.bg(c(HOVER)))
            .on_press(move || pick(lang))
            .child(text(name).text_size(px(14.0)).text_color(move || c(if on() { TWITCH } else { FG })))
            .child(dynamic(move || on().then(|| lucide(Lucide::Check, 14.0, TWITCH))))
    };
    let anchor = element_ref();
    let hovered = signal(false);
    let button = view()
        .test_id("language")
        .element_ref(&anchor)
        .p(px(6.0))
        .rounded(px(6.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .tooltip(tip_fn(|| t("nav.language")))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(move || open.update(|o| *o = !*o))
        .child(icon(Lucide::Languages, 16.0, c(MUTED)).text_color(move || c(if hovered.get() { WHITE } else { MUTED })));
    view().child(button).child(dynamic(move || {
            open.get().then(|| {
                choices(anchor, open, view().child(item(None)).children(crate::i18n::LANGS.map(|l| item(Some(l)))))
            })
        }))
}

/// A list of choices under the button that opens it.
fn choices(anchor: ElementRef, open: Signal<bool>, items: View) -> impl IntoElement {
    overlay()
        .anchor(&anchor)
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(px(4.0))
        .on_press_outside(move |_: &Point<Points>| open.set(false))
        .on_cancel(move || open.set(false))
        .child(items.min_w(px(180.0)).py(px(4.0)).rounded(px(6.0)).border_1().border_color(c(BORDER)).bg(c(ELEVATED)).shadow_lg())
}
