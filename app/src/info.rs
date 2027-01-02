//! The bar under the player: who is live, what, for how long.

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;

use crate::i18n::{compact, day, t, tf, views};
use crate::state::Ctx;
use crate::style::{BORDER, ELEVATED, FG, HOVER, LIVE, MUTED, SURFACE, TWITCH, TWITCH_DARK, WHITE, c, label};
use crate::widgets::{avatar, icon, lucide, play_or_add, tip_fn};

/// Tailwind's red-500: the heart of a followed channel.
const HEART: u32 = 0xef_44_44;

pub fn info(ctx: Ctx) -> View {
    let buttons = element_ref();
    view()
        .flex_none()
        .flex_row()
        .items_start()
        .gap(px(16.0))
        .p(px(16.0))
        .bg(c(SURFACE))
        .border_t_1()
        .border_color(c(BORDER))
        .child(dynamic(move || {
            let Some(login) = ctx.focused() else { return view() };
            let ch = ctx.info.with(|i| i.get(&login).cloned());
            let name = ch.as_ref().map_or(login.clone(), |c| c.display_name.clone());
            let video = ctx.recorded.with(|r| r.get(&(false, login.clone())).map(|r| r.video.clone()));
            let stream = ch.as_ref().and_then(|c| c.stream.clone()).filter(|_| video.is_none());
            // Not translated in the Tauri app either.
            let title = video.as_ref().map(|v| v.title.clone()).or_else(|| stream.as_ref().map(|s| s.title.clone())).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{login} - Streaming"));
            let game = video.as_ref().map(|v| v.game.clone()).or_else(|| stream.as_ref().map(|s| s.game.clone())).filter(|g| !g.is_empty()).unwrap_or_else(|| "Just Chatting".to_owned());
            let guests = ch.as_ref().filter(|_| video.is_none()).map_or_else(Vec::new, |c| c.guests.clone());
            let pic = avatar(ch.as_ref().map_or_else(String::new, |c| c.avatar.clone()), 64.0)
                .border(px(2.0))
                .border_color(c(TWITCH))
                .shadow_lg();
            let mut line = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .mt(px(4.0))
                .child(label(name, 14.0, TWITCH).font_weight(FontWeight::BOLD).cursor(Cursor::Pointer).hover(Styled::underline).select_text());
            if !guests.is_empty() {
                line = line.child(text(|| t("collab.with")).text_size(px(14.0)).text_color(c(MUTED)));
                for g in guests {
                    let (l, shown) = (g.login.clone(), g.display_name.clone());
                    line = line.child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .cursor(Cursor::Pointer)
                            .tooltip(tip_fn(move || tf("collab.watch", &[("name", &shown)])))
                            .on_press(move |e: &PressEvent| play_or_add(ctx, &l, e))
                            .child(avatar(g.avatar.clone(), 16.0))
                            .child(label(g.display_name.clone(), 14.0, TWITCH).font_weight(FontWeight::BOLD).hover(Styled::underline)),
                    );
                }
            }
            line = line
                .child(label("•", 14.0, MUTED).opacity(0.5))
                .child(label(game, 14.0, TWITCH).font_weight(FontWeight::SEMIBOLD).cursor(Cursor::Pointer).hover(Styled::underline));
            view()
                .flex_1()
                .flex_row()
                .items_start()
                .gap(px(16.0))
                .child(pic)
                .child(view().flex_1().min_w(px(0.0)).child(label(title, 18.0, FG).font_weight(FontWeight::BOLD).truncate().select_text()).child(line))
        }))
        .child(
            view()
                .flex_none()
                .items_end()
                .gap(px(12.0))
                .child(
                    view()
                        .element_ref(&buttons)
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(videos_button(ctx, buttons))
                        .child(dynamic(move || {
                            let login = ctx.focused()?;
                            Some(follow(ctx, ctx.info.with(|i| i.get(&login).map(|c| c.id.clone()))))
                        })),
                )
                .child(dynamic(move || figures(ctx))),
        )
}

/// Under the buttons: the viewers and the uptime of a live, the date and the
/// views of a past broadcast.
fn figures(ctx: Ctx) -> Option<View> {
    let login = ctx.focused()?;
    if let Some(v) = ctx.recorded.with(|r| r.get(&(false, login.clone())).map(|r| r.video.clone())) {
        return Some(view().child(text(move || format!("{} • {}", day(&v.started_at), views(v.views))).text_size(px(14.0)).text_color(c(MUTED))));
    }
    let s = ctx.info.with(|i| i.get(&login).and_then(|c| c.stream.clone()))?;
    let viewers = s.viewers;
    Some(
        view()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(lucide(Lucide::Video, 16.0, LIVE))
                    .child(text(move || compact(viewers)).text_size(px(14.0)).text_color(c(LIVE)).font_weight(FontWeight::SEMIBOLD)),
            )
            .child(crate::time::parse_iso_ms(&s.started_at).map(uptime)),
    )
}

/// Opens the list of the channel's past broadcasts. Not in a `dynamic`:
/// each refresh of the info would close the list. The list ends on the right
/// edge of `anchor`, the row of buttons.
fn videos_button(ctx: Ctx, anchor: ElementRef) -> View {
    let open = signal(false);
    let channel = computed(move || ctx.focused());
    // Another channel's list is another list.
    effect(move || {
        channel.get();
        if open.get_untracked() {
            open.set(false);
        }
    });
    let button = view()
        .test_id("videos")
        .p(px(6.0))
        .rounded(px(6.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .tooltip(tip_fn(|| t("videos.title")))
        .on_press(move || open.update(|o| *o = !*o))
        .child(lucide(Lucide::ListVideo, 18.0, MUTED));
    view().flex_none().child(button).child(dynamic(move || {
        let login = channel.get().filter(|_| open.get())?;
        Some(
            overlay()
                .anchor(&anchor)
                .placement(Placement::Top)
                .align(Align::End)
                .offset(px(8.0))
                .on_press_outside(move |_: &Point<Points>| open.set(false))
                .on_cancel(move || open.set(false))
                .child(
                    view()
                        .test_id("videos-menu")
                        .w(px(440.0))
                        .rounded(px(8.0))
                        .overflow_hidden()
                        .bg(c(SURFACE))
                        .border_1()
                        .border_color(c(BORDER))
                        .shadow_lg()
                        .child(scroll().max_h(px(420.0)).child(view().p(px(8.0)).child(crate::videos::list(ctx, false, &login, move || open.set(false))))),
                ),
        )
    }))
}

/// Twitch refuses our follow mutation (see CLAUDE.md), so the button shows
/// the state and does nothing. Logged out, it is greyed out as in the Tauri app.
fn follow(ctx: Ctx, channel_id: Option<String>) -> AnyElement {
    dynamic(move || {
        let logged_in = ctx.me.with(Option::is_some);
        let on = logged_in && channel_id.as_ref().is_some_and(|id| ctx.followed.with(|f| f.iter().any(|c| &c.id == id)));
        let heart = if on { icon(filled_heart(), 16.0, c(HEART)) } else { lucide(Lucide::Heart, 16.0, WHITE) };
        let b = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .child(heart)
            .child(text(move || t(if on { "info.following" } else { "info.follow" })).text_size(px(14.0)).text_color(c(WHITE)).font_weight(FontWeight::BOLD));
        let b = if on {
            b.bg(c(ELEVATED)).hover(|s| s.bg(c(HOVER)))
        } else {
            b.bg(c(TWITCH)).hover(|s| s.bg(c(TWITCH_DARK))).shadow_lg()
        };
        if logged_in { b } else { b.opacity(0.5).cursor(Cursor::NotAllowed).hover(|s| s.bg(c(TWITCH))) }
    })
    .into_element()
}

/// Lucide's heart drawn filled, as the Tauri app's `fill-current`.
fn filled_heart() -> ImageSrc {
    static URI: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let uri = URI.get_or_init(|| Lucide::Heart.data_uri().replacen("fill='none'", "fill='currentColor'", 1));
    ImageSrc::from(uri.clone())
}

fn uptime(start_ms: f64) -> View {
    let now = signal(crate::time::now_ms());
    set_interval(std::time::Duration::from_secs(1), move || now.set(crate::time::now_ms()));
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .tooltip(tip_fn(|| t("info.uptime")))
        .child(lucide(Lucide::Clock, 12.0, MUTED))
        .child(
            text(move || {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a non-negative number of seconds")]
                let total = ((now.get() - start_ms) / 1000.0).max(0.0) as u64;
                format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
            })
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .tabular_nums()
            .text_color(c(MUTED)),
        )
}
