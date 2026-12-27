//! The page with no channel playing: the top live streams as cards.

use nsh_core::prelude::*;
use secousse_core::model::Channel;

use crate::state::Ctx;
use crate::i18n::{t, viewers};
use crate::style::{BASE, ELEVATED, FG, LIVE, MUTED, SURFACE, SURFACE_ALT, TWITCH, WHITE, c, ca, label, tl};
use crate::widgets::{Actions, avatar, bone, channel_actions, play_hint, play_or_add, tip_fn};

/// Cards get narrower down to this, then a column goes: 4 columns at the
/// default window size, as the Tauri app's breakpoints give.
const MIN_CARD_W: f32 = if cfg!(target_os = "android") { 260.0 } else { 180.0 };
const GAP: f32 = 16.0;
const PADDING: f32 = if cfg!(target_os = "android") { 16.0 } else { 24.0 };
const MAX_COLUMNS: f32 = 4.0;
/// The width thumbnails are drawn at, before they are scaled to their card.
/// Twitch sends them at 960 pixels, for screens with two or more per point.
const THUMB_W: f32 = 440.0;
const SKELETON_CARDS: usize = if cfg!(target_os = "android") { 4 } else { 12 };

pub fn browse(ctx: Ctx) -> Scroll {
    let empty = move || {
        view().flex_row().items_center().gap(px(4.0)).child(tl("browse.empty", 14.0, MUTED)).child(retry(ctx))
    };
    page(ctx, ctx.top, move || ctx.top_loading.get(), move || if ctx.me.with(Option::is_some) { "browse.liveChannels" } else { "browse.topLive" }, empty)
}

/// The followed channels that are live, as cards.
#[cfg(target_os = "android")]
pub fn following(ctx: Ctx) -> Scroll {
    let empty = move || view().child(dynamic(move || tl(if ctx.me.with(Option::is_some) { "sidebar.noLiveFollowed" } else { "sidebar.loginForFollowed" }, 14.0, MUTED)));
    page(ctx, ctx.followed, move || ctx.followed_pending(), || "nav.following", empty)
}

fn page(ctx: Ctx, channels: Signal<Vec<Channel>>, loading: impl Fn() -> bool + 'static, title: impl Fn() -> &'static str + 'static, empty: impl Fn() -> View + 'static) -> Scroll {
    // The width the cards are laid out for: it waits for the end of a
    // sidebar slide, as laying them out 60 times a second made the
    // thumbnails flicker. Meanwhile the grid is scaled to fit.
    let measured = signal(0.0_f32);
    let width = signal(0.0_f32);
    effect(move || {
        let now = measured.get();
        if !ctx.sidebar.moving.get() && (width.get_untracked() - now).abs() > 0.5 {
            width.set(now);
        }
    });
    // The cards are made once and only follow this: rebuilding them on each
    // width change (a sliding sidebar) reloaded every thumbnail.
    let card_w = computed(move || {
        let w = width.get();
        let cols = ((w + GAP) / (MIN_CARD_W + GAP)).floor().clamp(1.0, MAX_COLUMNS);
        ((w - GAP * (cols - 1.0)) / cols).floor().max(MIN_CARD_W)
    });
    let loading = computed(loading);
    let body = dynamic(move || {
        if loading.get() {
            return skeleton(card_w);
        }
        let list = channels.get();
        if list.is_empty() {
            return view().h(px(256.0)).items_center().justify_center().child(empty());
        }
        view().flex_row().flex_wrap().gap(px(GAP)).children(list.iter().map(move |s| card(ctx, s, card_w)).collect::<Vec<_>>())
    });
    // The chat's keyboard may still be closing: the first tap opens a stream.
    let list = scroll().keyboard_taps(KeyboardTaps::Handled).flex_1().bg(c(BASE));
    #[cfg(target_os = "android")]
    let list = list.refreshing(move || ctx.pulled.get()).on_refresh(move || ctx.pull());
    list.child(
        view()
            .p(px(PADDING))
            .child(
                text(move || t(title()))
                    .text_size(px(24.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(FG))
                    .mb(px(PADDING)),
            )
            .child(
                view()
                    .on_layout(move |b: &Bounds<Points>| measured.set(b.size.width.0))
                    // During a slide the laid-out grid is scaled to the page's
                    // live width: smooth, and no thumbnail is resized.
                    .child(
                        view()
                            .w(move || px(width.get()))
                            .transform_origin(nsh_core::TransformOrigin { x: px(0.0).into(), y: px(0.0).into(), z: Points(0.0) })
                            .scale(move || {
                                let (laid, live) = (width.get(), measured.get());
                                if ctx.sidebar.moving.get() && laid > 0.0 { live / laid } else { 1.0 }
                            })
                            .child(body),
                    ),
            ),
    )
}

/// The cards' shapes while they load.
fn skeleton(card_w: Memo<f32>) -> View {
    let w = move || px(card_w.get());
    let cards = (0..SKELETON_CARDS).map(move |_| {
        view()
            .w(w)
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(c(SURFACE))
            .child(view().w(w).h(move || px(card_w.get() * 9.0 / 16.0)).bg(c(ELEVATED)))
            .child(
                view().p(px(12.0)).flex_row().gap(px(12.0)).child(avatar("", 40.0)).child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(8.0))
                        .child(bone(14.0).w_full())
                        .child(bone(12.0).w(px(96.0)))
                        .child(bone(10.0).w(px(64.0))),
                ),
            )
    });
    view()
        .test_id("browse-skeleton")
        .flex_row()
        .flex_wrap()
        .gap(px(GAP))
        .accessible(true)
        .label(move || t("browse.loading"))
        .animate_pulse()
        .children(cards.collect::<Vec<_>>())
}

fn card(ctx: Ctx, ch: &Channel, card_w: Memo<f32>) -> View {
    let s = ch.stream.clone().unwrap_or_default();
    let login = ch.login.clone();
    let w = move || px(card_w.get());
    let thumb_h = move || px(card_w.get() * 9.0 / 16.0);
    let hovered = signal(false);
    let (viewer_count, game) = (s.viewers, s.game.clone());
    let button = view()
        .w(w)
        .cursor(Cursor::Pointer)
        .tooltip(tip_fn(move || play_hint(ctx)))
        .on_press(move |e: &PressEvent| play_or_add(ctx, &login, e))
        .child(
            view()
                .w(w)
                .h(thumb_h)
                .bg(c(BASE))
                .overflow_hidden()
                .child((!s.preview.is_empty()).then(|| thumbnail(ctx, &s.preview, card_w)))
                .child(
                    view()
                        .absolute()
                        .left(px(8.0))
                        .bottom(px(8.0))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(view().px(px(6.0)).py(px(2.0)).rounded(px(4.0)).bg(c(LIVE)).child(tl("player.live", 12.0, WHITE).font_weight(FontWeight::BOLD)))
                        .child(
                            view()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(ca(0, 0.7))
                                .child(text(move || viewers(viewer_count)).text_size(px(12.0)).text_color(c(WHITE))),
                        ),
                ),
        )
        .child(
            view()
                .p(px(12.0))
                .flex_row()
                .gap(px(12.0))
                .child(avatar(ch.avatar.clone(), 40.0).bg(c(ELEVATED)))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            text(s.title.clone())
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || c(if hovered.get() { TWITCH } else { FG }))
                                .truncate()
                                .select_text(),
                        )
                        .child(label(ch.display_name.clone(), 14.0, MUTED).truncate().select_text())
                        .child(
                            text(move || if game.is_empty() { t("channel.streaming") } else { game.clone() })
                                .text_size(px(12.0))
                                .text_color(c(MUTED))
                                .truncate(),
                        ),
                ),
        );
    view()
        .test_id(&format!("card-{}", ch.login))
        .w(w)
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(move || c(if hovered.get() { SURFACE_ALT } else { SURFACE }))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .child(button)
        // No pointer on a phone, and no second stream.
        .child((!cfg!(target_os = "android")).then(|| {
            view()
                .absolute()
                .top(px(8.0))
                .right(px(8.0))
                .opacity(move || if hovered.get() { 1.0_f32 } else { 0.0 })
                .child(channel_actions(ctx, ch.login.clone(), Actions::Card))
        }))
}

/// Twitch makes the sharp size when it is asked for, in a second or two, and
/// has the other ready. The sharp one waits for it: NSH loads six pictures at
/// a time, and the slow ones would hold the rest.
fn thumbnail(ctx: Ctx, preview: &str, card_w: Memo<f32>) -> View {
    let (sharp, quick) = (preview.to_owned(), preview.replace("-960x540.", "-640x360."));
    let first = untracked(|| ctx.thumb(&sharp));
    let shown = signal(ctx.thumbs_sharp.with(|s| s.contains(&first)).then_some(first));
    view()
        .absolute()
        .inset(px(0.0))
        // Follows the address by itself: a list that comes back the same draws no card again.
        .child(picture(move || ctx.thumb(&quick), card_w).on_load(move |_: &Size<DevicePixels>| shown.set(Some(untracked(|| ctx.thumb(&sharp))))))
        .child(dynamic(move || {
            shown.get().map(|url| {
                let loaded = url.clone();
                picture(move || url.clone(), card_w).on_load(move |_: &Size<DevicePixels>| {
                    ctx.thumbs_sharp.with(|s| s.insert(loaded.clone()));
                })
            })
        }))
}

/// Always drawn at one size and scaled: a view that grows makes NSH decode
/// the picture again, which flickered all the cards while the sidebar slid.
fn picture(url: impl Fn() -> String + 'static, card_w: Memo<f32>) -> nsh_core::element::Image {
    image(url)
        .absolute()
        .left(px(0.0))
        .top(px(0.0))
        .w(px(THUMB_W))
        .h(px(THUMB_W * 9.0 / 16.0))
        .transform_origin(nsh_core::TransformOrigin { x: px(0.0).into(), y: px(0.0).into(), z: Points(0.0) })
        .scale(move || card_w.get() / THUMB_W)
}

fn retry(ctx: Ctx) -> Text {
    tl("browse.retry", 14.0, TWITCH).cursor(Cursor::Pointer).hover(Styled::underline).on_press(move || ctx.load_top(false))
}
