//! A channel's past broadcasts (VODs), as a list to pick from. The one picked
//! plays in place of the live (`Ctx::recorded`).

use std::rc::Rc;

use nsh_core::prelude::*;
use secousse_core::model::{self, Video};

use crate::i18n::{day, views};
use crate::state::Ctx;
use crate::style::{BASE, ELEVATED, FG, HOVER, MUTED, TWITCH, WHITE, c, ca, label, tl};
use crate::time::hms;
use crate::widgets::bone;

const THUMB_W: f32 = 144.0;
const THUMB_H: f32 = THUMB_W * 9.0 / 16.0;
const SKELETON_ROWS: usize = 4;

#[derive(Clone, PartialEq)]
enum Loaded {
    Loading,
    Failed,
    Videos(Vec<Video>),
}

/// The list of `login`'s, read from Twitch each time it is made. The video
/// picked plays in the pop-out of `login`, or in its tile; `picked` runs then.
pub fn list(ctx: Ctx, popout: bool, login: &str, picked: impl Fn() + 'static) -> View {
    let found = signal(Loaded::Loading);
    let picked: Rc<dyn Fn()> = Rc::new(picked);
    let login = login.to_owned();
    // This view's: a list that is gone has nothing left to load.
    let owner = Owner::current();
    let load = {
        let login = login.clone();
        move || {
            let login = login.clone();
            owner.run(|| {
                spawn(async move {
                    let l = login.clone();
                    let res = secousse_core::spawn(async move { secousse_core::client().get_videos(&l).await }).await;
                    found.set(match res {
                        Ok(Ok(data)) => Loaded::Videos(model::videos(&data)),
                        Ok(Err(e)) => {
                            log::warn!("videos of {login}: {e:#}");
                            Loaded::Failed
                        }
                        Err(e) => {
                            log::warn!("videos of {login}: {e}");
                            Loaded::Failed
                        }
                    });
                });
            });
        }
    };
    load();
    let load = Rc::new(load);
    view().test_id("videos-list").child(dynamic(move || match found.get() {
        Loaded::Loading => view().animate_pulse().children((0..SKELETON_ROWS).map(|_| skeleton()).collect::<Vec<_>>()),
        Loaded::Failed => {
            let load = load.clone();
            message("videos.failed").child(tl("browse.retry", 14.0, TWITCH).cursor(Cursor::Pointer).hover(Styled::underline).on_press(move || {
                found.set(Loaded::Loading);
                load();
            }))
        }
        Loaded::Videos(list) if list.is_empty() => message("videos.empty"),
        Loaded::Videos(list) => view().children(list.into_iter().enumerate().map(|(i, v)| row(ctx, popout, &login, i, v, picked.clone())).collect::<Vec<_>>()),
    }))
}

fn message(key: &'static str) -> View {
    view().flex_row().justify_center().gap(px(4.0)).p(px(16.0)).child(tl(key, 14.0, MUTED))
}

fn skeleton() -> View {
    view()
        .flex_row()
        .gap(px(12.0))
        .p(px(8.0))
        .child(view().w(px(THUMB_W)).h(px(THUMB_H)).flex_none().rounded(px(4.0)).bg(c(ELEVATED)))
        .child(view().flex_1().gap(px(8.0)).child(bone(14.0).w_full()).child(bone(12.0).w(px(120.0))))
}

fn row(ctx: Ctx, popout: bool, login: &str, at: usize, v: Video, picked: Rc<dyn Fn()>) -> View {
    let key = (popout, login.to_owned());
    let playing = {
        let id = v.id.clone();
        computed(move || ctx.recorded.with(|r| r.get(&key).is_some_and(|r| r.video.id == id)))
    };
    let watched = {
        let (id, length) = (v.id.clone(), v.length);
        computed(move || ctx.history.with(|h| h.progress(&id, length)))
    };
    let (started, seen) = (v.started_at.clone(), v.views);
    let thumbnail = view()
        .w(px(THUMB_W))
        .h(px(THUMB_H))
        .flex_none()
        .rounded(px(4.0))
        .overflow_hidden()
        .bg(c(BASE))
        .child((!v.preview.is_empty()).then(|| image(v.preview.clone()).w_full().h_full()))
        .child(view().absolute().right(px(4.0)).bottom(px(4.0)).px(px(4.0)).py(px(1.0)).rounded(px(3.0)).bg(ca(0, 0.8)).child(label(hms(v.length), 11.0, WHITE)))
        .child(dynamic(move || {
            watched.get().map(|f| {
                view()
                    .test_id(&format!("vod-watched-{at}"))
                    .absolute()
                    .left(px(0.0))
                    .right(px(0.0))
                    .bottom(px(0.0))
                    .h(px(3.0))
                    .bg(ca(WHITE, 0.4))
                    .child(view().h_full().w(px(f * THUMB_W)).bg(c(TWITCH)))
            })
        }));
    let words = view()
        .flex_1()
        .min_w(px(0.0))
        .child(
            text(v.title.clone())
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || c(if playing.get() { TWITCH } else { FG }))
                .number_of_lines(2),
        )
        .child((!v.game.is_empty()).then(|| label(v.game.clone(), 12.0, MUTED).truncate().mt(px(2.0))))
        .child(text(move || format!("{} • {}", day(&started), views(seen))).text_size(px(12.0)).text_color(c(MUTED)).truncate().mt(px(2.0)));
    let login = login.to_owned();
    view()
        .test_id(&format!("vod-{at}"))
        .flex_row()
        .gap(px(12.0))
        .p(px(8.0))
        .rounded(px(6.0))
        .cursor(Cursor::Pointer)
        .hover(|s| s.bg(c(HOVER)))
        .on_press(move || {
            // The list goes with the page it is on: nothing of it after this.
            let (picked, login, v) = (picked.clone(), login.clone(), v.clone());
            batch(|| {
                picked();
                ctx.pick_video(popout, &login, v);
            });
        })
        .child(thumbnail)
        .child(words)
}
