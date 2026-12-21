//! The bar under the player: who is live, what, for how long.

use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::state::Ctx;
use crate::i18n::{compact, t, tf};
use crate::style::{BORDER, ELEVATED, FG, HOVER, LIVE, MUTED, SURFACE, TWITCH, TWITCH_DARK, WHITE, c, label, tl};
use crate::widgets::{avatar, lucide, tip};

pub fn info(ctx: Ctx) -> View {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(16.0))
        .p(px(16.0))
        .bg(c(SURFACE))
        .border_t_1()
        .border_color(c(BORDER))
        .child(dynamic(move || {
            let Some(login) = ctx.focused() else { return view() };
            let ch = ctx.info.with(|i| i.get(&login).cloned());
            let name = ch.as_ref().map_or(login.clone(), |c| c.display_name.clone());
            let stream = ch.as_ref().and_then(|c| c.stream.clone());
            let title = stream.as_ref().map_or(String::new(), |s| s.title.clone());
            let game = stream.as_ref().map(|s| s.game.clone()).filter(|g| !g.is_empty()).unwrap_or_else(|| "Just Chatting".to_owned());
            let guests = ch.as_ref().map(|c| c.guests.clone()).unwrap_or_default();
            let pic = avatar(ch.as_ref().map(|c| c.avatar.clone()).unwrap_or_default(), 64.0)
                .border(px(2.0))
                .border_color(c(if stream.is_some() { TWITCH } else { BORDER }));
            let mut line = view().flex_row().flex_wrap().items_center().gap(px(8.0)).mt(px(4.0))
                .child(label(name, 14.0, TWITCH).font_weight(FontWeight::BOLD));
            if !guests.is_empty() {
                line = line.child(tl("collab.with", 14.0, MUTED));
                for g in guests {
                    let l = g.login.clone();
                    line = line.child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .cursor(Cursor::Pointer)
                            .tooltip(tip(tf("collab.watch", &[("name", &g.display_name)])))
                            .on_press(move |e: &PressEvent| if e.modifiers.shift { ctx.add_to_grid(&l) } else { ctx.select(Some(&l)) })
                            .child(avatar(g.avatar.clone(), 16.0))
                            .child(label(g.display_name.clone(), 14.0, TWITCH).font_weight(FontWeight::BOLD)),
                    );
                }
            }
            line = line.child(label("•", 14.0, MUTED).opacity(0.5)).child(label(game, 14.0, TWITCH).font_weight(FontWeight::SEMIBOLD));
            let right = view().items_end().gap(px(12.0)).child(follow(ctx, ch.as_ref().map(|c| c.id.clone()))).child(stream.map(|s| {
                let started = crate::time::parse_iso_ms(&s.started_at);
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(16.0))
                    .child(view().flex_row().items_center().gap(px(6.0)).child(lucide(Lucide::Video, 16.0, LIVE)).child(label(compact(s.viewers), 14.0, LIVE).font_weight(FontWeight::SEMIBOLD)))
                    .child(started.map(uptime))
            }));
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .child(pic)
                .child(view().flex_1().min_w(px(0.0)).child(label(title, 18.0, FG).font_weight(FontWeight::BOLD).truncate()).child(line))
                .child(right)
        }))
}

/// Twitch's follow mutation refuses our login, so the button only shows the state.
fn follow(ctx: Ctx, channel_id: Option<String>) -> View {
    let following = move || {
        channel_id.as_ref().is_some_and(|id| ctx.followed.with(|f| f.iter().any(|c| &c.id == id)))
    };
    let on = following();
    view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(c(if on { ELEVATED } else { TWITCH }))
        .hover(move |s| s.bg(c(if on { HOVER } else { TWITCH_DARK })))
        .opacity(move || if ctx.me.with(Option::is_some) { 1.0_f32 } else { 0.5 })
        .child(lucide(Lucide::Heart, 16.0, if on { 0xef_44_44 } else { WHITE }))
        .child(tl(if on { "info.following" } else { "info.follow" }, 14.0, WHITE).font_weight(FontWeight::BOLD))
}

fn uptime(start_ms: f64) -> View {
    let now = signal(crate::time::now_ms());
    set_interval(std::time::Duration::from_secs(1), move || now.set(crate::time::now_ms()));
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .tooltip(tip(t("info.uptime")))
        .child(lucide(Lucide::Clock, 12.0, MUTED))
        .child(
            text(move || {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a non-negative number of seconds")]
                let total = ((now.get() - start_ms) / 1000.0).max(0.0) as u64;
                format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
            })
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c(MUTED)),
        )
}
