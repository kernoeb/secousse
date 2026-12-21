//! The left column: followed channels, or the top streams.

use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;
use secousse_core::model::Channel;

use crate::state::{Ctx, Tab};
use crate::i18n::{compact, t, tf};
use crate::style::{BORDER, ELEVATED, FG, HOVER, MUTED, SURFACE, c, label, tl};
use crate::widgets::{avatar, live_dot, lucide, tip};

const OPEN_W: f32 = 240.0;
const CLOSED_W: f32 = 48.0;

pub fn sidebar(ctx: Ctx) -> View {
    let open = move || ctx.prefs.with(|p| p.sidebar_open);
    let tab = move || ctx.prefs.with(|p| p.active_tab);
    let header = view()
        .flex_row()
        .items_center()
        .p(px(12.0))
        .justify_between()
        .child(dynamic(move || {
            open().then(|| {
                let title = if tab() == Tab::Following { "sidebar.followed" } else { "sidebar.topStreams" };
                text(move || t(title).to_uppercase()).text_size(px(13.0)).text_color(c(MUTED)).font_weight(FontWeight::BOLD)
            })
        }))
        .child(
            view()
                .p(px(4.0))
                .rounded(px(6.0))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER)))
                .on_press(move || ctx.prefs.update(|p| p.sidebar_open = !p.sidebar_open))
                .child(lucide(Lucide::PanelLeft, 16.0, FG)),
        );
    let rows = dynamic(move || {
        let following = tab() == Tab::Following;
        let (list, loading) = if following {
            (ctx.followed.get(), ctx.followed_loading.get())
        } else {
            (ctx.top.get(), ctx.top_loading.get())
        };
        if loading || list.is_empty() {
            let words = if loading {
                if following { "sidebar.loading" } else { "sidebar.loadingTop" }
            } else if !following {
                "browse.empty"
            } else if ctx.me.with(Option::is_some) {
                "sidebar.noLiveFollowed"
            } else {
                "sidebar.loginForFollowed"
            };
            return view()
                .child(dynamic(move || open().then(|| view().p(px(16.0)).items_center().child(tl(words, 14.0, MUTED)))))
                .into_element();
        }
        scroll().flex_1().children(list.into_iter().map(move |ch| row(ctx, ch))).into_element()
    });
    view()
        .w(move || px(if open() { OPEN_W } else { CLOSED_W }))
        .flex_none()
        .bg(c(SURFACE))
        .border_r_1()
        .border_color(c(BORDER))
        .child(header)
        .child(view().flex_1().child(rows))
}

fn row(ctx: Ctx, ch: Channel) -> View {
    let open = move || ctx.prefs.with(|p| p.sidebar_open);
    let login = ch.login.clone();
    let active = {
        let login = login.clone();
        move || ctx.focused().as_deref() == Some(login.as_str())
    };
    let stream = ch.stream.clone().unwrap_or_default();
    let guests = ctx.collabs.with(|m| m.get(&ch.id).cloned()).unwrap_or_default();
    let mut hint = stream.title.clone();
    if !guests.is_empty() {
        let names: Vec<&str> = guests.iter().map(|g| g.display_name.as_str()).collect();
        hint = format!("{hint}\n{}", tf("collab.liveWith", &[("names", &names.join(", "))]));
    }
    let pic = view()
        .size(px(32.0))
        .flex_none()
        .child(avatar(ch.avatar.clone(), 32.0).border_1().border_color(c(BORDER)))
        .child(guests.first().map(|g| {
            avatar(g.avatar.clone(), 16.0).absolute().right(px(-1.0)).bottom(px(-1.0)).border(px(2.0)).border_color(c(SURFACE))
        }));
    let game = if stream.game.is_empty() { t("channel.streaming") } else { stream.game.clone() };
    let (name, count) = (ch.display_name.clone(), compact(stream.viewers));
    view()
        .flex_row()
        .items_center()
        .p(px(8.0))
        .cursor(Cursor::Pointer)
        .bg(move || if active() { c(ELEVATED) } else { rgb(0).opacity(0.0).into() })
        .hover(|s| s.bg(c(HOVER)))
        .tooltip(tip(hint))
        .on_press(move |e: &PressEvent| {
            if e.modifiers.shift {
                ctx.add_to_grid(&login);
            } else {
                ctx.select(Some(&login));
            }
        })
        .child(pic)
        .child(dynamic(move || {
            open().then(|| {
                view()
                    .flex_1()
                    .flex_row()
                    .items_center()
                    .child(
                        view()
                            .ml(px(12.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(label(name.clone(), 13.0, FG).font_weight(FontWeight::SEMIBOLD).truncate())
                            .child(label(game.clone(), 11.0, MUTED).italic().truncate()),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .ml(px(8.0))
                            .child(live_dot(8.0))
                            .child(label(count.clone(), 11.0, MUTED).font_weight(FontWeight::MEDIUM)),
                    )
            })
        }))
}
