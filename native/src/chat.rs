//! The chat of the focused channel, on the right.
//!
//! One loop takes every chat event from `core` and files it by channel, so a
//! pop-out and the main window can show the same channel from one connection.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use nsh_core::element::input;
use nsh_core::prelude::*;
use nsh_icon_lucide::Lucide;
use secousse_core::{ChatEvent, ChatMessage};

use crate::state::Ctx;
use crate::i18n::t;
use crate::style::{BORDER, FG, HOVER, MUTED, SURFACE, SURFACE_ALT, TWITCH, TWITCH_DARK, WHITE, c, tl};
use crate::widgets::{lucide, tip};

/// As the Tauri app: older lines are dropped.
const MAX_LINES: usize = 300;
pub const EMOTE_HEIGHT: f32 = 28.0;
const WIDTH: f32 = 340.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Emote { name: String, url: String },
}

#[derive(Debug, PartialEq)]
pub struct Line {
    /// Unique in the list: Twitch's id, or a counter for lines without one.
    pub key: u64,
    pub id: String,
    pub name: String,
    pub login: String,
    pub color: u32,
    pub parts: Vec<Part>,
    pub system: bool,
    pub deleted: bool,
}

/// Emote names to URLs: the global sets, and each channel's, by channel id.
#[derive(Clone, Copy)]
pub struct Emotes {
    global: Signal<Rc<HashMap<String, String>>>,
    channels: Signal<HashMap<String, Rc<HashMap<String, String>>>>,
}

#[derive(Clone, Copy)]
pub struct Hub {
    pub lines: Signal<HashMap<String, VecDeque<Rc<Line>>>>,
    pub connected: Signal<HashMap<String, bool>>,
    pub emotes: Emotes,
}

/// Where `core` sends every channel's chat events: one loop of the UI reads them.
static EVENTS: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<ChatEvent>> = std::sync::OnceLock::new();

static KEYS: AtomicU64 = AtomicU64::new(1);

fn next_key() -> u64 {
    KEYS.fetch_add(1, Ordering::Relaxed)
}

impl Hub {
    pub fn new(ctx: Ctx) -> Hub {
        let hub = Hub {
            lines: signal(HashMap::new()),
            connected: signal(HashMap::new()),
            emotes: Emotes { global: signal(Rc::default()), channels: signal(HashMap::new()) },
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = EVENTS.set(tx);
        spawn(async move {
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(e) = rx.try_recv() {
                    batch.push(e);
                }
                hub.take(ctx, batch);
            }
        });
        spawn(async move {
            if let Ok(list) = secousse_core::spawn(secousse_core::emotes::fetch_global_emotes()).await {
                hub.emotes.global.set(Rc::new(list.into_iter().map(|e| (e.name, e.url)).collect()));
            }
        });
        hub
    }

    fn take(self, ctx: Ctx, batch: Vec<ChatEvent>) {
        batch_updates(|| {
            for e in batch {
                match e {
                    ChatEvent::Message(m) => {
                        let line = Rc::new(self.line(ctx, &m));
                        self.lines.update(|all| {
                            let v = all.entry(m.channel.clone()).or_default();
                            v.push_front(line);
                            v.truncate(MAX_LINES);
                        });
                    }
                    ChatEvent::Notice(n) => {
                        let line = Rc::new(Line {
                            key: next_key(),
                            id: String::new(),
                            name: String::new(),
                            login: String::new(),
                            color: MUTED,
                            parts: vec![Part::Text(n.message)],
                            system: true,
                            deleted: false,
                        });
                        self.lines.update(|all| all.entry(n.channel).or_default().push_front(line));
                    }
                    ChatEvent::Clear(cl) => {
                        self.lines.update(|all| {
                            let Some(v) = all.get_mut(&cl.channel) else { return };
                            for l in v.iter_mut() {
                                let hit = match (&cl.target_msg_id, &cl.target_login) {
                                    (Some(id), _) => &l.id == id,
                                    (None, Some(login)) => &l.login == login,
                                    (None, None) => !l.system,
                                };
                                if hit && !l.deleted {
                                    let mut d = Line { key: l.key, id: l.id.clone(), name: l.name.clone(), login: l.login.clone(), color: l.color, parts: l.parts.clone(), system: l.system, deleted: true };
                                    d.key = l.key;
                                    *l = Rc::new(d);
                                }
                            }
                        });
                    }
                    ChatEvent::Disconnected(ch) => {
                        self.connected.update(|m| {
                            m.insert(ch.clone(), false);
                        });
                        // As the Tauri app: try again after 2 seconds.
                        set_timeout(std::time::Duration::from_secs(2), move || self.join(&ch, "main"));
                    }
                }
            }
        });
    }

    fn line(self, ctx: Ctx, m: &ChatMessage) -> Line {
        let channel_id = ctx.info.with_untracked(|i| i.get(&m.channel).map(|c| c.id.clone())).unwrap_or_default();
        let global = self.emotes.global.get_untracked();
        let local = self.emotes.channels.with_untracked(|c| c.get(&channel_id).cloned()).unwrap_or_default();
        Line {
            key: next_key(),
            id: m.id.clone(),
            name: m.user.clone(),
            login: m.login.clone(),
            color: m.color.as_deref().and_then(parse_hex).unwrap_or_else(|| name_color(&m.login)),
            parts: parts(&m.message, &m.emotes, &global, &local),
            system: false,
            deleted: false,
        }
    }

    pub fn join(self, channel: &str, subscriber: &str) {
        let Some(tx) = EVENTS.get().cloned() else { return };
        let (ch, sub) = (channel.to_owned(), subscriber.to_owned());
        let connected = self.connected;
        spawn(async move {
            let c = ch.clone();
            let res = secousse_core::spawn(async move { secousse_core::join_chat(&c, &sub, tx).await }).await;
            let ok = matches!(res, Ok(Ok(())));
            if !ok {
                log::warn!("chat: cannot join #{ch}");
            }
            connected.update(|m| {
                m.insert(ch, ok);
            });
        });
    }

    pub fn leave(self, channel: &str, subscriber: &str) {
        let (ch, sub) = (channel.to_owned(), subscriber.to_owned());
        secousse_core::spawn(async move { secousse_core::leave_chat(&ch, &sub).await });
    }

    /// Loads a channel's 7TV, BTTV and FFZ emotes once.
    pub fn load_emotes(self, channel_id: &str) {
        if channel_id.is_empty() || self.emotes.channels.with_untracked(|c| c.contains_key(channel_id)) {
            return;
        }
        let id = channel_id.to_owned();
        self.emotes.channels.update(|c| {
            c.insert(id.clone(), Rc::default());
        });
        let channels = self.emotes.channels;
        spawn(async move {
            let i = id.clone();
            let res = secousse_core::spawn(async move {
                let (a, b, f) = tokio::join!(
                    secousse_core::emotes::fetch_7tv_emotes(&i),
                    secousse_core::emotes::fetch_bttv_emotes(&i),
                    secousse_core::emotes::fetch_ffz_emotes(&i),
                );
                a.into_iter().chain(b).chain(f).map(|e| (e.name, e.url)).collect::<HashMap<_, _>>()
            })
            .await;
            if let Ok(map) = res {
                channels.update(|c| {
                    c.insert(id, Rc::new(map));
                });
            }
        });
    }
}

fn batch_updates(f: impl FnOnce()) {
    batch(f);
}

/// Splits a message into text and emotes. Twitch's own come as code point
/// ranges; the others are words matched by name.
pub fn parts(
    message: &str,
    ranges: &[secousse_core::EmoteRange],
    global: &HashMap<String, String>,
    local: &HashMap<String, String>,
) -> Vec<Part> {
    let chars: Vec<char> = message.chars().collect();
    let mut twitch: Vec<(usize, usize, &str)> = ranges.iter().map(|r| (r.start, r.end, r.id.as_str())).collect();
    twitch.sort_unstable();
    let mut out: Vec<Part> = Vec::new();
    let mut words = String::new();
    let flush_words = |words: &mut String, out: &mut Vec<Part>| {
        if words.is_empty() {
            return;
        }
        for (i, w) in words.split(' ').enumerate() {
            if i > 0 {
                push_text(out, " ");
            }
            match local.get(w).or_else(|| global.get(w)) {
                Some(url) => out.push(Part::Emote { name: w.to_owned(), url: url.clone() }),
                None => push_text(out, w),
            }
        }
        words.clear();
    };
    let mut at = 0;
    for (start, end, id) in twitch {
        if start < at || end >= chars.len() || start > end {
            continue;
        }
        words.extend(chars.get(at..start).unwrap_or_default());
        flush_words(&mut words, &mut out);
        let name: String = chars.get(start..=end).unwrap_or_default().iter().collect();
        out.push(Part::Emote { name, url: format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/2.0") });
        at = end + 1;
    }
    words.extend(chars.get(at..).unwrap_or_default());
    flush_words(&mut words, &mut out);
    out
}

fn push_text(out: &mut Vec<Part>, s: &str) {
    if let Some(Part::Text(t)) = out.last_mut() {
        t.push_str(s);
    } else {
        out.push(Part::Text(s.to_owned()));
    }
}

fn parse_hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s.strip_prefix('#')?, 16).ok()
}

/// Twitch's colours for users who never picked one, chosen by name.
fn name_color(login: &str) -> u32 {
    const DEFAULTS: [u32; 15] = [
        0xff_00_00, 0x00_00_ff, 0x00_80_00, 0xb2_22_22, 0xff_7f_50, 0x9a_cd_32, 0xff_45_00, 0x2e_8b_57,
        0xda_a5_20, 0xd2_69_1e, 0x5f_9e_a0, 0x1e_90_ff, 0xff_69_b4, 0x8a_2b_e2, 0x00_ff_7f,
    ];
    let sum: usize = login.bytes().map(usize::from).sum();
    DEFAULTS.get(sum % DEFAULTS.len()).copied().unwrap_or(TWITCH)
}

/// The chat column, or the thin bar that opens it.
pub fn panel(ctx: Ctx, hub: Hub) -> AnyElement {
    let open = move || ctx.prefs.with(|p| p.chat_open);
    // The focused channel's chat: join the new one, leave the old one.
    let joined: Rc<std::cell::RefCell<Option<String>>> = Rc::default();
    effect(move || {
        let now = ctx.focused();
        let mut joined = joined.borrow_mut();
        if now == *joined {
            return;
        }
        if let Some(old) = joined.take() {
            hub.leave(&old, "main");
        }
        if let Some(ch) = &now {
            hub.join(ch, "main");
        }
        *joined = now;
    });
    // Its emotes, once its id is known.
    effect(move || {
        let id = ctx.focused().and_then(|ch| ctx.info.with(|i| i.get(&ch).map(|c| c.id.clone())));
        if let Some(id) = id {
            untracked(|| hub.load_emotes(&id));
        }
    });
    dynamic(move || {
        if !open() {
            return closed(ctx).into_element();
        }
        view()
            .w(px(WIDTH))
            .flex_none()
            .bg(c(SURFACE))
            .border_l_1()
            .border_color(c(BORDER))
            .child(header(ctx))
            .child(messages(ctx, hub))
            .child(composer(ctx, hub))
            .into_element()
    })
    .into_element()
}

fn closed(ctx: Ctx) -> View {
    view()
        .w(px(40.0))
        .flex_none()
        .items_center()
        .pt(px(12.0))
        .bg(c(SURFACE))
        .border_l_1()
        .border_color(c(BORDER))
        .child(
            view()
                .p(px(4.0))
                .rounded(px(6.0))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER)))
                .tooltip(tip(t("chat.open")))
                .on_press(move || ctx.prefs.update(|p| p.chat_open = true))
                .child(lucide(Lucide::PanelRight, 16.0, FG)),
        )
}

fn header(ctx: Ctx) -> View {
    view()
        .h(px(50.0))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(12.0))
        .border_b_1()
        .border_color(c(BORDER))
        .child(
            view()
                .p(px(4.0))
                .rounded(px(6.0))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER)))
                .tooltip(tip(t("chat.close")))
                .on_press(move || ctx.prefs.update(|p| p.chat_open = false))
                .child(lucide(Lucide::PanelRight, 16.0, FG)),
        )
        .child(text(move || t("chat.title").to_uppercase()).text_size(px(12.0)).text_color(c(MUTED)).font_weight(FontWeight::BOLD))
        .child(view().w(px(24.0)))
}

fn messages(ctx: Ctx, hub: Hub) -> AnyElement {
    let rows = move || ctx.focused().map(|ch| hub.lines.with(|m| m.get(&ch).map(VecDeque::len).unwrap_or(0))).unwrap_or(0);
    let get = move |i: usize| ctx.focused().and_then(|ch| hub.lines.with(|m| m.get(&ch).and_then(|v| v.get(i).cloned())));
    list(rows, move |at| {
        view().px(px(12.0)).py(px(3.0)).child(dynamic(move || match get(at.index()) {
            Some(l) => line_view(&l),
            None => text(""),
        }))
    })
    .inverted()
    .keys(move || {
        ctx.focused()
            .map(|ch| hub.lines.with(|m| m.get(&ch).map(|v| v.iter().map(|l| l.key).collect::<Vec<_>>()).unwrap_or_default()))
            .unwrap_or_default()
    })
    .estimated_item_size(px(28.0))
    .flex_1()
    .into_element()
}

fn line_view(l: &Line) -> Text {
    let base = text("").text_size(px(13.0)).line_height(px(22.0)).text_color(c(if l.deleted || l.system { MUTED } else { FG }));
    if l.system {
        return base.italic().child(parts_text(&l.parts));
    }
    let mut t = base
        .child(text(l.name.clone()).text_color(c(l.color)).font_weight(FontWeight::BOLD))
        .child(": ");
    if l.deleted {
        return t.child(text(crate::i18n::t("chat.deletedMessage")).italic());
    }
    for p in &l.parts {
        t = match p {
            Part::Text(s) => t.child(s.clone()),
            Part::Emote { url, .. } => t.child(image(url.clone()).h(px(EMOTE_HEIGHT)).align_middle()),
        };
    }
    t
}

fn parts_text(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|p| match p {
            Part::Text(s) => s.as_str(),
            Part::Emote { name, .. } => name.as_str(),
        })
        .collect()
}

fn composer(ctx: Ctx, _hub: Hub) -> View {
    let draft = signal(String::new());
    let logged_in = move || ctx.me.with(Option::is_some);
    let send = move || {
        let text = draft.get_untracked();
        let Some(ch) = ctx.focused() else { return };
        if text.trim().is_empty() || !logged_in() {
            return;
        }
        draft.set(String::new());
        secousse_core::spawn(async move {
            if let Err(e) = secousse_core::send_chat(&ch, &text, None).await {
                log::warn!("chat: cannot send: {e:#}");
            }
        });
    };
    view()
        .flex_none()
        .p(px(12.0))
        .gap(px(8.0))
        .border_t_1()
        .border_color(c(BORDER))
        .child(
            input()
                .h(px(40.0))
                .px(px(10.0))
                .text_size(px(14.0))
                .text_color(c(FG))
                .bg(c(SURFACE_ALT))
                .border_1()
                .border_color(c(BORDER))
                .rounded(px(6.0))
                .placeholder(move || t(if logged_in() { "chat.placeholder" } else { "chat.loginToChat" }))
                .value(move || draft.get())
                .on_change(move |t: &str| draft.set(t.to_owned()))
                .on_submit(move |_: &str| send()),
        )
        .child(
            view().flex_row().justify_end().child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(c(TWITCH))
                    .hover(|s| s.bg(c(TWITCH_DARK)))
                    .opacity(move || if logged_in() { 1.0_f32 } else { 0.5 })
                    .cursor(Cursor::Pointer)
                    .on_press(move || send())
                    .child(lucide(Lucide::Send, 16.0, WHITE))
                    .child(tl("chat.send", 14.0, WHITE).font_weight(FontWeight::SEMIBOLD)),
            ),
        )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Part, parts};
    use secousse_core::EmoteRange;

    #[test]
    fn splits_twitch_and_named_emotes() {
        let global: HashMap<String, String> = [("LUL".to_owned(), "g".to_owned())].into();
        let local: HashMap<String, String> = [("catJAM".to_owned(), "l".to_owned())].into();
        let ranges = [EmoteRange { id: "25".into(), start: 3, end: 7 }];
        let p = parts("hé Kappa LUL catJAM !", &ranges, &global, &local);
        assert_eq!(
            p,
            vec![
                Part::Text("hé ".into()),
                Part::Emote { name: "Kappa".into(), url: "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/2.0".into() },
                Part::Text(" ".into()),
                Part::Emote { name: "LUL".into(), url: "g".into() },
                Part::Text(" ".into()),
                Part::Emote { name: "catJAM".into(), url: "l".into() },
                Part::Text(" !".into()),
            ]
        );
    }
}
