//! Prototype: one Twitch channel played by libmpv inside an NSH window,
//! with its latency measured from the playlist's PROGRAM-DATE-TIME.

#[cfg(target_os = "macos")]
mod avplayer;
mod chat;
mod demux;
mod mp4;
mod mpv;
#[cfg(target_os = "macos")]
mod player;
mod proxy;
#[cfg(target_os = "macos")]
mod sbuf;
mod twitch;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use nsh_core::element::input;
use nsh_core::prelude::*;
use serde_json::json;

const BG: u32 = 0x0e0e10;
const BAR: u32 = 0x18181b;
const FG: u32 = 0xefeff1;
const DIM: u32 = 0xadadb8;

fn c(hex: u32) -> AdaptiveColor {
    rgb(hex).into()
}

#[native_module("secousse-nsh/native")]
fn ui_set(registry: &mut Registry) {
    registry.register::<App>();
}

#[cfg(target_os = "macos")]
pub fn components(components: &nsh_platform_macos::Components) {
    if std::env::var("SECOUSSE_VO").is_ok_and(|v| v == "avplayer") {
        avplayer::register(components);
    } else if std::env::var("SECOUSSE_VO").is_ok_and(|v| v == "sbuf") {
        sbuf::register(components);
    } else {
        player::register(components);
    }
}

#[component]
pub fn App() -> impl IntoElement {
    let first = std::env::var("SECOUSSE_CHANNELS")
        .ok()
        .and_then(|c| c.split(',').next().map(str::to_owned))
        .or_else(|| std::env::var("SECOUSSE_CHANNEL").ok())
        .unwrap_or_else(|| "squeezie".into());
    let typed = signal(first.clone());
    let channel = signal(first);
    let status = signal(String::new());
    let stats = signal(String::from("waiting for the first frame…"));
    let prefetch = signal(true);
    let player = element_ref();
    let shown = signal(true);

    // Newest first, capped like Secousse's buffer.
    let messages = signal(Vec::<Rc<chat::ChatMessage>>::new());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    spawn(async move {
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            while let Ok(m) = rx.try_recv() {
                batch.push(m);
            }
            log::debug!("chat batch of {}", batch.len());
            messages.update(|v| {
                for m in batch {
                    v.insert(0, Rc::new(m));
                }
                v.truncate(300);
            });
        }
    });
    let generation = Arc::new(AtomicU64::new(0));
    let connect = move |ch: String| {
        let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
        messages.set(Vec::new());
        chat::start(ch, generation.clone(), mine, tx.clone());
    };
    let connect = Rc::new(connect);
    if std::env::var_os("SECOUSSE_QUIET").is_none() {
        connect(channel.get_untracked());
    }
    nsh_core::element::desktop::window()
        .id("main")
        .open(shown)
        .on_open_change(move |change| shown.set(change.open))
        .content(move || {
    let bar = view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(8.0))
        .bg(c(BAR))
        .child(
            input()
                .w(px(180.0))
                .text_size(px(13.0))
                .text_color(c(FG))
                .value(move || typed.get())
                .placeholder("channel")
                .on_change(move |t: &str| typed.set(t.trim().to_lowercase()))
                .on_submit({
                    let connect = connect.clone();
                    move |_: &str| {
                        channel.set(typed.get());
                        connect(typed.get());
                    }
                }),
        )
        .child(
            view()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .bg(c(0x2f2f35))
                .on_press(move || {
                    let on = !prefetch.get();
                    prefetch.set(on);
                    player.command("prefetch", json!(on));
                })
                .child(
                    text(move || format!("prefetch: {}", if prefetch.get() { "on" } else { "off" }))
                        .text_size(px(12.0))
                        .text_color(c(FG)),
                ),
        )
        .child(text(move || status.get()).text_size(px(12.0)).text_color(c(DIM)));

    let video = native("secousse.player")
        .element_ref(&player)
        .prop("channel", move || json!(channel.get()))
        .on_native_event(move |e: &NativeEvent| match &*e.name {
            "status" => status.set(e.data["text"].as_str().unwrap_or_default().to_owned()),
            "stats" if std::env::var_os("SECOUSSE_QUIET").is_none() => stats.set(describe(&e.data)),
            _ => {}
        })
        .flex_1();
    // SECOUSSE_CHANNELS=a,b,c,d: the first tile above, three more beside it.
    let others: Vec<String> = std::env::var("SECOUSSE_CHANNELS")
        .map(|c| c.split(',').skip(1).map(str::to_owned).collect())
        .unwrap_or_default();
    let video = if others.is_empty() {
        view().flex_1().child(video)
    } else {
        // Sound from the first tile only, as Secousse plays the focused one.
        let tile = |ch: String| native("secousse.player").prop("channel", json!(ch)).prop("muted", json!(true)).flex_1();
        let mut tiles = others.into_iter();
        let row1 = view().flex_1().flex_row().gap(px(2.0)).child(video).child(tile(tiles.next().unwrap_or_default()));
        let mut row2 = view().flex_1().flex_row().gap(px(2.0));
        for ch in tiles {
            row2 = row2.child(tile(ch));
        }
        view().flex_1().flex_col().gap(px(2.0)).child(row1).child(row2)
    };

    let footer = view()
        .px(px(12.0))
        .py(px(6.0))
        .bg(c(BAR))
        .child(text(move || stats.get()).text_size(px(12.0)).text_color(c(DIM)));

    let chat = list(
        move || messages.with(Vec::len),
        move |at| {
            view().px(px(10.0)).py(px(3.0)).child(dynamic(move || {
                let Some(m) = messages.with(|v| v.get(at.index()).cloned()) else {
                    return text("");
                };
                let mut line = text("")
                    .text_size(px(13.0))
                    .line_height(px(22.0))
                    .text_color(c(FG))
                    .child(text(m.name.clone()).text_color(c(m.color)).font_weight(FontWeight::BOLD))
                    .child(": ");
                for part in &m.parts {
                    line = match part {
                        chat::Part::Text(s) => line.child(s.clone()),
                        chat::Part::Emote { .. } if std::env::var_os("SECOUSSE_NO_EMOTES").is_some() => line.child("▢"),
                        chat::Part::Emote { url, width } => line.child(
                            image(url.clone())
                                .w(px(*width))
                                .h(px(chat::EMOTE_HEIGHT))
                                .align_middle(),
                        ),
                    };
                }
                line
            }))
        },
    )
    .inverted()
    .keys(move || messages.with(|v| v.iter().map(|m| m.id).collect::<Vec<_>>()))
    .estimated_item_size(px(28.0))
    .w(px(340.0))
    .bg(c(BAR));

    let left = view().flex_1().flex_col().child(bar).child(video).child(footer);
    view().flex_1().flex_row().bg(c(BG)).child(left).child(chat)
        })
}

fn describe(s: &serde_json::Value) -> String {
    let num = |k: &str| s[k].as_f64();
    let str_ = |k: &str| s[k].as_str().unwrap_or("-").to_owned();
    format!(
        "latency {} · buffer {} · {}x{} @ {} fps · hwdec {} · dropped {}/{} · {} kbit/s",
        num("latency").map_or("-".into(), |l| format!("{l:.2} s")),
        num("cache").map_or("-".into(), |c| format!("{c:.2} s")),
        str_("width"),
        str_("height"),
        s["fps"].as_str().and_then(|f| f.parse::<f64>().ok()).map_or("-".into(), |f| format!("{f:.0}")),
        str_("hwdec"),
        str_("dropped"),
        str_("decoderDropped"),
        s["bitrate"].as_str().and_then(|b| b.parse::<f64>().ok()).map_or("-".into(), |b| format!("{:.0}", b / 1000.0)),
    )
}
