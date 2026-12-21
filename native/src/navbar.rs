//! The bar on top: home, the Following and Browse tabs, search, login.

use std::time::Duration;

use nsh_core::element::input;
use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;
use secousse_core::model::{self, Channel};

use crate::state::{Ctx, Tab};
use crate::i18n::{Lang, compact, t, tf};
use crate::style::{BORDER, ELEVATED, FG, HOVER, MUTED, SURFACE, SURFACE_ALT, TWITCH, TWITCH_DARK, WHITE, c, label, tl};
use crate::widgets::{avatar, live_dot, lucide, tip};

/// The macOS traffic lights sit in the bar: its content starts after them.
const CONTROLS_INSET: f32 = 78.0;
pub const HEIGHT: f32 = 48.0;

pub fn navbar(ctx: Ctx) -> View {
    view()
        .h(px(HEIGHT))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .pl(px(if cfg!(target_os = "macos") { CONTROLS_INSET } else { 16.0 }))
        .pr(px(16.0))
        .bg(c(SURFACE_ALT))
        .border_b_1()
        .border_color(c(BORDER))
        .window_drag(true)
        .child(left(ctx))
        .child(search(ctx))
        .child(right(ctx))
}

fn left(ctx: Ctx) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .h_full()
        .child(
            view()
                .size(px(32.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .cursor(Cursor::Pointer)
                .hover(|s| s.opacity(0.8))
                .tooltip(tip(t("nav.home")))
                .on_press(move || {
                    ctx.select(None);
                    ctx.set_tab(Tab::Browse);
                })
                .child(crate::widgets::app_icon(32.0)),
        )
        .child(tab(ctx, Tab::Following, "nav.following"))
        .child(tab(ctx, Tab::Browse, "nav.browse"))
}

fn tab(ctx: Ctx, which: Tab, name: &'static str) -> View {
    let on = move || ctx.prefs.with(|p| p.active_tab == which);
    view()
        .h_full()
        .px(px(12.0))
        .justify_center()
        .cursor(Cursor::Pointer)
        .border_b(px(2.0))
        .border_color(move || if on() { c(TWITCH) } else { rgb(0).opacity(0.0).into() })
        .on_press(move || {
            ctx.set_tab(which);
            if which == Tab::Following {
                ctx.prefs.update(|p| p.sidebar_open = true);
            }
        })
        .child(
            text(move || t(name))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || if on() { c(TWITCH) } else { c(MUTED) }),
        )
}

fn search(ctx: Ctx) -> View {
    let query = signal(String::new());
    let results = signal(Vec::<Channel>::new());
    let shown = signal(false);
    // Each keystroke bumps this: only the newest search may land.
    let asked = signal(0u64);
    let run = move |q: String| {
        let n = asked.get_untracked() + 1;
        asked.set(n);
        if q.trim().is_empty() {
            results.set(Vec::new());
            return;
        }
        set_timeout(Duration::from_millis(300), move || {
            if asked.get_untracked() != n {
                return;
            }
            spawn(async move {
                let res = secousse_core::spawn(async move { secousse_core::client().search_channels(q.trim()).await }).await;
                if asked.get_untracked() == n
                    && let Ok(Ok(data)) = res
                {
                    results.set(model::search_results(&data));
                    shown.set(true);
                }
            });
        });
    };
    let field = input()
        .flex_1()
        .h(px(30.0))
        .px(px(12.0))
        .text_size(px(14.0))
        .text_color(c(FG))
        .bg(c(SURFACE))
        .border_1()
        .border_color(c(BORDER))
        .rounded_l(px(6.0))
        .placeholder(move || t("nav.search"))
        .value(move || query.get())
        .on_change(move |t: &str| {
            query.set(t.to_owned());
            run(t.to_owned());
        });
    let dropdown = dynamic(move || {
        (shown.get() && results.with(|r| !r.is_empty())).then(|| {
            view()
                .absolute()
                .top(px(36.0))
                .left(px(0.0))
                .right(px(0.0))
                .max_h(px(384.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(c(BORDER))
                .bg(c(ELEVATED))
                .child(
                    scroll().flex_1().children(results.get().into_iter().map(move |r| {
                        result_row(ctx, r, move || {
                            shown.set(false);
                            query.set(String::new());
                        })
                    })),
                )
        })
    });
    view()
        .flex_1()
        .max_w(px(448.0))
        .mx(px(16.0))
        .child(
            view()
                .flex_row()
                .child(field)
                .child(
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
                        .child(lucide(Lucide::Search, 16.0, FG)),
                ),
        )
        .child(dropdown)
}

fn result_row(ctx: Ctx, r: Channel, done: impl Fn() + Copy + 'static) -> View {
    let login = r.login.clone();
    let sub = match &r.stream {
        Some(s) => view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(live_dot(8.0))
            .child(label(compact(s.viewers), 12.0, MUTED))
            .child(label(if s.game.is_empty() { t("channel.streaming") } else { s.game.clone() }, 12.0, MUTED).truncate()),
        None => view().child(tl("channel.offline", 12.0, MUTED)),
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .p(px(12.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .on_press(move |e: &PressEvent| {
            if e.modifiers.shift {
                ctx.add_to_grid(&login);
            } else {
                ctx.select(Some(&login));
            }
            done();
        })
        .child(avatar(r.avatar.clone(), 40.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(label(r.display_name.clone(), 14.0, FG).font_weight(FontWeight::SEMIBOLD).truncate())
                .child(sub),
        )
}

fn right(ctx: Ctx) -> View {
    let me = ctx.me;
    view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(language_menu(ctx))
        .child(dynamic(move || {
            if me.with(Option::is_some) {
                view()
                    .px(px(12.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(c(ELEVATED))
                    .hover(|s| s.bg(c(HOVER)))
                    .cursor(Cursor::Pointer)
                    .on_press(move || ctx.logout())
                    .child(tl("nav.logout", 14.0, WHITE).font_weight(FontWeight::SEMIBOLD))
            } else {
                view()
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
                    .child(tl("nav.login", 14.0, WHITE).font_weight(FontWeight::SEMIBOLD))
            }
        }))
        .child(dynamic(move || match me.get() {
            Some(m) if !m.avatar.is_empty() => avatar(m.avatar, 32.0).border_1().border_color(c(BORDER)),
            _ => view()
                .size(px(32.0))
                .rounded(px(16.0))
                .items_center()
                .justify_center()
                .bg(c(ELEVATED))
                .border_1()
                .border_color(c(BORDER))
                .child(lucide(Lucide::User, 20.0, FG).opacity(0.5)),
        }))
}

fn language_menu(ctx: Ctx) -> View {
    let open = signal(false);
    let pick = move |lang: Option<Lang>| {
        crate::i18n::set(lang);
        ctx.prefs.update(|p| p.language = lang.map_or("system", Lang::code).to_owned());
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
    view()
        .child(
            view()
                .p(px(6.0))
                .rounded(px(6.0))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER)))
                .tooltip(tip(t("nav.language")))
                .on_press(move || open.update(|o| *o = !*o))
                .child(lucide(Lucide::Languages, 16.0, MUTED)),
        )
        .child(dynamic(move || {
            open.get().then(|| {
                view()
                    .absolute()
                    .top(px(34.0))
                    .right(px(0.0))
                    .min_w(px(180.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(c(BORDER))
                    .bg(c(ELEVATED))
                    .child(item(None))
                    .children(crate::i18n::LANGS.map(|l| item(Some(l))))
            })
        }))
}
