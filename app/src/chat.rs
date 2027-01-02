//! A channel's chat, on the right, as the Tauri app's `Chat.tsx` and
//! `useChat.ts`: the main window's focused channel, or a pop-out's own.
//!
//! One loop takes every chat event from `core` and files it by channel, so a
//! pop-out and the main window can show the same channel from one connection.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nsh_core::element::input;
use nsh_core::platform::HourCycle;
use nsh_core::prelude::*;
use nsh_core::{TouchEvent, TouchPhase};
use nsh_icon_lucide::Lucide;
use secousse_core::model::Pin;
use secousse_core::vod_chat::VodMessage;
use secousse_core::{ChatClear, ChatEvent, ChatMessage, EmoteRange, ReplyParent};

use crate::i18n::{t, tf};
use crate::replay::{Feed, Playing};
use crate::state::Ctx;
use crate::style::{BASE, BORDER, ELEVATED, FG, HOVER, MUTED, SURFACE, SURFACE_ALT, TWITCH, TWITCH_DARK, WHITE, c, ca, tl};
use crate::threads::{self, Thread, Threads};
use crate::widgets::{lucide, tip_fn};

/// As the Tauri app: older lines are dropped.
const MAX_LINES: usize = 300;
/// How many message ids are kept to drop duplicates, as `useChat`.
const SEEN_MAX: usize = 500;
/// A dropped socket is usually back within seconds: try once quickly, then
/// every 10 seconds while the channel stays open.
const FIRST_RECONNECT: Duration = Duration::from_secs(2);
const RETRY_DELAY: Duration = Duration::from_secs(10);
/// Back within this many points of the bottom, the chat follows again.
const SCROLL_NOISE: f32 = 16.0;
/// Further than any chat is tall: the list stops at its very end, past the
/// padding under the last line.
const PAST_END: Points = Points(1_000_000.0);
/// Tailwind's `h-6`.
pub const EMOTE_HEIGHT: f32 = 24.0;
const WIDTH: f32 = 340.0;
/// The Tauri app's colour for users who never picked one.
const NO_COLOR: u32 = 0xff_82_80;
/// Links: close to the text's colour, and Twitch's own under the pointer.
const LINK: u32 = 0xc9_bc_e2;
const LINK_HOVER: u32 = 0xbf_94_ff;
/// `leading-tight` of 13-point text.
const LINE_HEIGHT: f32 = 16.25;
/// The most a pinned message takes, 8 lines: the rest scrolls.
const PIN_HEIGHT: f32 = 130.0;
/// The lines a folded pinned message shows.
const PIN_LINES: u32 = 2;
/// The subscriber id of the main window.
pub const MAIN: &str = "main";

/// Why a message shows greyed out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deletion {
    Message,
    Timeout,
    Ban,
    Clear,
}

impl Deletion {
    pub fn of(clear: &ChatClear) -> Deletion {
        if clear.target_msg_id.is_some() {
            Deletion::Message
        } else if clear.target_user_id.is_none() && clear.target_login.is_none() {
            Deletion::Clear
        } else if clear.ban_duration.is_some() {
            Deletion::Timeout
        } else {
            Deletion::Ban
        }
    }

    fn key(self) -> &'static str {
        match self {
            Deletion::Message => "chat.deletedMessage",
            Deletion::Timeout => "chat.deletedTimeout",
            Deletion::Ban => "chat.deletedBan",
            Deletion::Clear => "chat.deletedClear",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Unique in the list: the row's identity.
    pub key: u64,
    pub id: String,
    pub name: String,
    pub login: String,
    pub user_id: String,
    pub color: Option<u32>,
    pub badges: Vec<(String, String)>,
    pub message: String,
    /// Sent with `/me`: in italics, without the colon, as on Twitch.
    pub action: bool,
    pub emotes: Vec<EmoteRange>,
    pub reply: Option<ReplyParent>,
    /// When it came, as the Tauri app shows it.
    pub time: String,
    pub system: bool,
    pub deleted: Option<Deletion>,
}

impl Line {
    /// Notices, local echoes (`self-N`) and messages without an IRC id have
    /// nothing Twitch could attach a reply to.
    pub fn can_reply(&self) -> bool {
        !self.system && self.deleted.is_none() && !self.id.is_empty() && !self.id.starts_with("self-")
    }

    /// Whether `clear` removes this line. Our own echoes carry no user id, so
    /// a timeout of ourselves matches on the login.
    pub fn hit_by(&self, clear: &ChatClear, kind: Deletion) -> bool {
        if self.system || self.deleted.is_some() {
            return false;
        }
        match kind {
            Deletion::Clear => true,
            Deletion::Message => clear.target_msg_id.as_deref() == Some(self.id.as_str()),
            Deletion::Timeout | Deletion::Ban => {
                clear.target_user_id.as_deref().is_some_and(|id| !id.is_empty() && id == self.user_id)
                    || clear.target_login.as_deref().is_some_and(|l| !l.is_empty() && l.eq_ignore_ascii_case(&self.login))
            }
        }
    }

    /// The message that began the thread this line is a reply in.
    pub fn thread_root(&self) -> Option<&str> {
        self.reply.as_ref().map(|r| r.thread_id.as_deref().unwrap_or(&r.msg_id))
    }

    fn reply_parent(&self) -> ReplyParent {
        ReplyParent {
            msg_id: self.id.clone(),
            user_login: if self.login.is_empty() { self.name.to_lowercase() } else { self.login.clone() },
            display_name: self.name.clone(),
            body: self.message.clone(),
            thread_id: self.thread_root().map(str::to_owned),
        }
    }
}

/// The last message ids seen in a channel, oldest first.
#[derive(Default)]
pub struct Seen {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl Seen {
    /// Whether `id` is new; remembers it.
    pub fn first_time(&mut self, id: &str) -> bool {
        if id.is_empty() {
            return true;
        }
        if !self.ids.insert(id.to_owned()) {
            return false;
        }
        self.order.push_back(id.to_owned());
        if self.order.len() > SEEN_MAX
            && let Some(old) = self.order.pop_front()
        {
            self.ids.remove(&old);
        }
        true
    }
}

/// A channel's own emotes and badges.
#[derive(Default, PartialEq)]
pub struct ChannelSets {
    /// 7TV, BTTV and FFZ, by name.
    third: HashMap<String, String>,
    /// Twitch's (subscriber emotes), by name. Needs a login.
    twitch: HashMap<String, String>,
    /// `setID/version` to image.
    badges: HashMap<String, String>,
    /// Badges and Twitch emotes failed and are worth another try.
    retry_badges: bool,
    retry_twitch: bool,
}

/// As the Tauri app's `useEmotes`: a failed source is tried 3 times more, 10 s apart.
const LOAD_RETRY: Duration = Duration::from_secs(10);
const MAX_RETRIES: u32 = 3;

fn error_of<T, E: std::fmt::Display>(r: Option<&Result<T, E>>) -> Option<String> {
    r.and_then(|r| r.as_ref().err()).map(|e| format!("{e:#}"))
}

/// A 401 means not logged in, which no retry fixes. Not any "401": a network
/// error quotes the URL, and a channel id can hold those digits.
fn worth_retry(attempt: u32, error: &str) -> bool {
    attempt < MAX_RETRIES && !error.contains("API error 401")
}

/// What one subscriber shows.
#[derive(Clone, PartialEq)]
struct Joined {
    channel: String,
    /// Joined logged in: an anonymous connection cannot send.
    logged_in: bool,
    /// The panel that joined it, as a panel may be built anew.
    panel: u64,
}

#[derive(Clone, Copy)]
pub struct Hub {
    /// Newest first: row 0 of the inverted list is at the bottom.
    pub lines: Signal<HashMap<String, VecDeque<Rc<Line>>>>,
    pub connected: Signal<HashMap<String, bool>>,
    /// Each channel's conversations, as far as its chat was open.
    threads: Signal<HashMap<String, Threads>>,
    seen: Stored<HashMap<String, Seen>>,
    /// The channels a view shows, with the subscribers that show them: only
    /// they reconnect.
    wanted: Stored<HashMap<String, HashSet<String>>>,
    /// By subscriber: its channel, and whether it was joined logged in.
    joined: Stored<HashMap<String, Joined>>,
    /// 7TV and BTTV globals, by name.
    global_third: Signal<Rc<HashMap<String, String>>>,
    /// Twitch's globals (Kappa, LUL), by name. Needs a login.
    global_twitch: Signal<Rc<HashMap<String, String>>>,
    global_badges: Signal<Rc<HashMap<String, String>>>,
    /// By channel id.
    channels: Signal<HashMap<String, Rc<ChannelSets>>>,
    /// The pinned messages the user closed, by id, in every view.
    closed_pins: Signal<HashSet<String>>,
    /// How wide each emote seen is, by URL: known once its image loaded.
    emote_widths: Stored<HashMap<String, f32>>,
    /// Where `core` sends every channel's events: one loop here reads them. The
    /// hub's own, as Android may show the app twice in one process.
    events: Stored<tokio::sync::mpsc::UnboundedSender<ChatEvent>>,
    /// The app's, which owns these signals: joins and loads run under it.
    owner: Owner,
}

static KEYS: AtomicU64 = AtomicU64::new(1);

pub fn next_key() -> u64 {
    KEYS.fetch_add(1, Ordering::Relaxed)
}

impl Hub {
    pub fn new(ctx: Ctx) -> Hub {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let hub = Hub {
            lines: signal(HashMap::new()),
            connected: signal(HashMap::new()),
            threads: signal(HashMap::new()),
            seen: stored(HashMap::new()),
            wanted: stored(HashMap::new()),
            joined: stored(HashMap::new()),
            global_third: signal(Rc::default()),
            global_twitch: signal(Rc::default()),
            global_badges: signal(Rc::default()),
            channels: signal(HashMap::new()),
            closed_pins: signal(HashSet::new()),
            emote_widths: stored(HashMap::new()),
            events: stored(tx),
            owner: Owner::current(),
        };
        spawn(async move {
            while let Some(first) = rx.recv().await {
                let mut events = vec![first];
                while let Ok(e) = rx.try_recv() {
                    events.push(e);
                }
                hub.take(events);
            }
        });
        hub.load_global_third(0);
        hub.load_global_badges(0);
        // Twitch's own emotes need a login: read them once there is one.
        let had = stored(false);
        effect(move || {
            let logged_in = ctx.me.with(Option::is_some);
            if logged_in && !had.replace(true) {
                untracked(|| hub.load_twitch_globals(0));
            }
        });
        if let Some(rate) = std::env::var("SECOUSSE_SPAM").ok().and_then(|r| r.parse::<u32>().ok()) {
            spam(ctx, hub, rate);
        }
        hub
    }

    /// Runs `again` with the next attempt in 10 s, if `error` is worth it.
    fn retry_later(self, attempt: u32, error: &str, again: impl FnOnce(u32) + 'static) {
        if worth_retry(attempt, error) {
            self.owner.run(|| {
                set_timeout(LOAD_RETRY, move || again(attempt + 1));
            });
        }
    }

    fn load_global_third(self, attempt: u32) {
        self.spawn(async move {
            let list = secousse_core::spawn(secousse_core::emotes::fetch_global_emotes()).await.unwrap_or_default();
            // The fetchers turn a failure into an empty list.
            if list.is_empty() {
                log::warn!("global emotes: none returned (attempt {})", attempt + 1);
                self.retry_later(attempt, "", move |n| self.load_global_third(n));
                return;
            }
            self.global_third.set(Rc::new(list.into_iter().map(|e| (e.name, e.url)).collect()));
        });
    }

    fn load_global_badges(self, attempt: u32) {
        self.spawn(async move {
            match secousse_core::spawn(async { secousse_core::client().get_global_badges().await }).await {
                Ok(Ok(data)) => self.global_badges.set(Rc::new(badge_map(data.get("badges")))),
                Ok(Err(e)) => {
                    let e = format!("{e:#}");
                    log::warn!("global badges: {e}");
                    self.retry_later(attempt, &e, move |n| self.load_global_badges(n));
                }
                Err(e) => log::warn!("global badges: {e}"),
            }
        });
    }

    /// Starts `future` under the app's owner: under the panel's effect, its
    /// next run would cancel a join or a load half way.
    fn spawn(self, future: impl Future<Output = ()> + 'static) {
        self.owner.run(|| {
            spawn(future);
        });
    }

    fn load_twitch_globals(self, attempt: u32) {
        self.spawn(async move {
            match secousse_core::spawn(async { secousse_core::client().get_twitch_global_emotes().await }).await {
                Ok(Ok(data)) => self.global_twitch.set(Rc::new(twitch_emote_map(&data))),
                Ok(Err(e)) => {
                    let e = format!("{e:#}");
                    log::warn!("Twitch global emotes: {e}");
                    self.retry_later(attempt, &e, move |n| self.load_twitch_globals(n));
                }
                Err(e) => log::warn!("Twitch global emotes: {e}"),
            }
        });
    }

    fn take(self, events: Vec<ChatEvent>) {
        batch(|| {
            for e in events {
                match e {
                    ChatEvent::Message(m) => {
                        let new = self.seen.with(|s| s.entry(m.channel.clone()).or_default().first_time(&m.id));
                        if new {
                            self.push(&m.channel.clone(), line_of(m));
                        }
                    }
                    ChatEvent::Notice(n) => {
                        let line = Line {
                            key: next_key(),
                            id: String::new(),
                            name: String::new(),
                            login: String::new(),
                            user_id: String::new(),
                            color: None,
                            badges: Vec::new(),
                            message: n.message,
                            action: false,
                            emotes: Vec::new(),
                            reply: None,
                            time: clock_now(),
                            system: true,
                            deleted: None,
                        };
                        self.push(&n.channel, line);
                    }
                    ChatEvent::Clear(cl) => self.clear(&cl),
                    ChatEvent::Disconnected(ch) => {
                        self.connected.update(|m| {
                            m.insert(ch.clone(), false);
                        });
                        self.threads.update(|t| {
                            if let Some(t) = t.get_mut(&ch) {
                                t.disconnected();
                            }
                        });
                        let hub = self;
                        set_timeout(FIRST_RECONNECT, move || hub.connect(ch));
                    }
                }
            }
        });
    }

    fn push(self, channel: &str, line: Line) {
        let line = Rc::new(line);
        if line.reply.is_some() {
            self.lines.with_untracked(|all| {
                let none = VecDeque::new();
                let recent = all.get(channel).unwrap_or(&none);
                self.threads.update(|t| t.entry(channel.to_owned()).or_default().record(&line, recent));
            });
        }
        self.lines.update(|all| {
            let v = all.entry(channel.to_owned()).or_default();
            v.push_front(line);
            v.truncate(MAX_LINES);
        });
    }

    /// Drops a replay's lines.
    fn forget(self, list: &str) {
        if self.lines.with_untracked(|all| all.contains_key(list)) {
            self.lines.update(|all| {
                all.remove(list);
            });
        }
    }

    /// Deleted messages stay, greyed out. Only the matching rows get a new
    /// value.
    fn clear(self, cl: &ChatClear) {
        let kind = Deletion::of(cl);
        if self.threads.with_untracked(|t| t.get(&cl.channel).is_some_and(|t| t.hit_by(cl, kind))) {
            self.threads.update(|t| {
                if let Some(t) = t.get_mut(&cl.channel) {
                    t.clear(cl, kind);
                }
            });
        }
        let hit = self.lines.with_untracked(|all| all.get(&cl.channel).is_some_and(|v| v.iter().any(|l| l.hit_by(cl, kind))));
        if !hit {
            return;
        }
        self.lines.update(|all| {
            let Some(v) = all.get_mut(&cl.channel) else { return };
            for l in v.iter_mut() {
                if l.hit_by(cl, kind) {
                    let mut d = Line::clone(l);
                    d.deleted = Some(kind);
                    *l = Rc::new(d);
                }
            }
        });
    }

    /// Starts showing `channel` for `subscriber`. A channel no other view
    /// shows starts with an empty list, then its live messages.
    pub fn open(self, channel: &str, subscriber: &str) {
        let fresh = self.wanted.with(|w| {
            let subs = w.entry(channel.to_owned()).or_default();
            let fresh = subs.is_empty();
            subs.insert(subscriber.to_owned());
            fresh
        });
        if fresh {
            self.lines.update(|all| {
                all.remove(channel);
            });
            self.threads.update(|t| {
                t.remove(channel);
            });
            self.seen.with(|s| s.remove(channel));
            // Its last connection ended with its last view.
            self.connected.update(|m| {
                m.insert(channel.to_owned(), false);
            });
        }
        self.connect(channel.to_owned());
    }

    pub fn close(self, channel: &str, subscriber: &str) {
        self.wanted.with(|w| {
            if let Some(subs) = w.get_mut(channel) {
                subs.remove(subscriber);
                if subs.is_empty() {
                    w.remove(channel);
                }
            }
        });
        let (ch, sub) = (channel.to_owned(), subscriber.to_owned());
        secousse_core::spawn(async move { secousse_core::leave_chat(&ch, &sub).await });
    }

    /// Stops every chat `subscriber` shows: its view, or its window, is gone.
    /// `panel` is the view that leaves, if any: a newer view that took the
    /// subscriber over keeps its chat.
    pub fn release(self, subscriber: &str, panel: Option<u64>) {
        let gone = self.joined.with(|j| match j.get(subscriber) {
            Some(held) if panel.is_none_or(|p| p == held.panel) => j.remove(subscriber),
            _ => None,
        });
        if let Some(held) = gone {
            self.close(&held.channel, subscriber);
        }
    }

    /// Joins for every view that wants the channel, and tries again every 10
    /// seconds while one does. Joining a live connection only adds us to it;
    /// a dead one, or one made with another login, is rebuilt.
    fn connect(self, ch: String) {
        let subs: Vec<String> = self.wanted.with(|w| w.get(&ch).map_or_default(|s| s.iter().cloned().collect()));
        if subs.is_empty() {
            return;
        }
        let tx = self.events.with(|t| t.clone());
        if let Some(demo) = crate::demo::get() {
            for m in demo.chat.iter().filter(|m| m.channel == ch) {
                let _ = tx.send(ChatEvent::Message(m.clone()));
            }
            self.connected.update(|m| {
                m.insert(ch, true);
            });
            return;
        }
        let asked = subs.clone();
        // Another view's live connection takes one more subscriber: no
        // "connecting" flash there.
        if !self.connected.with_untracked(|m| m.get(&ch).copied().unwrap_or(false)) {
            self.connected.update(|m| {
                m.insert(ch.clone(), false);
            });
        }
        self.spawn(async move {
            let c = ch.clone();
            let res = secousse_core::spawn(async move {
                // One failed join loses the others' ids in `core`: all of them
                // join again on the retry.
                for sub in subs {
                    secousse_core::join_chat(&c, &sub, tx.clone()).await.map_err(|e| format!("{e:#}"))?;
                }
                Ok::<(), String>(())
            })
            .await;
            let err = match res {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e),
                Err(e) => Some(e.to_string()),
            };
            if let Some(e) = err {
                log::warn!("chat: cannot join #{ch}: {e}");
                // `core` dropped the old connection: a message sent now would be lost.
                self.connected.update(|m| {
                    m.insert(ch.clone(), false);
                });
                set_timeout(RETRY_DELAY, move || self.connect(ch));
            } else {
                // A view that left while the join ran must not stay subscribed.
                let wanted = self.wanted.with(|w| w.get(&ch).cloned().unwrap_or_default());
                for sub in asked.into_iter().filter(|s| !wanted.contains(s)) {
                    let c = ch.clone();
                    secousse_core::spawn(async move { secousse_core::leave_chat(&c, &sub).await });
                }
                if !wanted.is_empty() {
                    self.connected.update(|m| {
                        m.insert(ch, true);
                    });
                }
            }
        });
    }

    /// Loads a channel's emotes and badges once. A source that fails is
    /// tried again, keeping the ones that loaded.
    pub fn load_channel(self, channel_id: &str, logged_in: bool) {
        if channel_id.is_empty() || self.channels.with_untracked(|c| c.contains_key(channel_id)) {
            return;
        }
        let id = channel_id.to_owned();
        self.channels.update(|c| {
            c.insert(id.clone(), Rc::default());
        });
        self.fetch_channel(id, logged_in, 0, None);
    }

    fn fetch_channel(self, id: String, logged_in: bool, attempt: u32, previous: Option<Rc<ChannelSets>>) {
        let (want_badges, want_twitch) = previous.as_ref().map_or((true, logged_in), |p| (p.retry_badges, p.retry_twitch));
        // 7TV, BTTV and FFZ give an empty list on failure, as in the Tauri app: never retried.
        let first = previous.is_none();
        self.spawn(async move {
            let i = id.clone();
            let res = secousse_core::spawn(async move {
                let client = secousse_core::client();
                let third = async {
                    if first {
                        let (a, b, f) = tokio::join!(
                            secousse_core::emotes::fetch_7tv_emotes(&i),
                            secousse_core::emotes::fetch_bttv_emotes(&i),
                            secousse_core::emotes::fetch_ffz_emotes(&i),
                        );
                        Some(a.into_iter().chain(b).chain(f).map(|e| (e.name, e.url)).collect::<HashMap<_, _>>())
                    } else {
                        None
                    }
                };
                let badges = async { if want_badges { Some(client.get_channel_badges(&i).await) } else { None } };
                let twitch = async { if want_twitch { Some(client.get_twitch_channel_emotes(&i).await) } else { None } };
                let (third, badges, twitch) = tokio::join!(third, badges, twitch);
                (third, error_of(badges.as_ref()), error_of(twitch.as_ref()), badges.and_then(Result::ok), twitch.and_then(Result::ok))
            })
            .await;
            let Ok((third, badges_err, twitch_err, badges, twitch)) = res else { return };
            let previous = previous.unwrap_or_default();
            for (what, e) in [("badges", &badges_err), ("Twitch emotes", &twitch_err)] {
                if let Some(e) = e {
                    log::warn!("channel {what} of {id}: {e}");
                }
            }
            let retry = |e: &Option<String>| e.as_deref().is_some_and(|e| worth_retry(attempt, e));
            let sets = Rc::new(ChannelSets {
                third: third.unwrap_or_else(|| previous.third.clone()),
                twitch: twitch.map_or_else(|| previous.twitch.clone(), |d| twitch_emote_map(&d)),
                badges: badges.map_or_else(|| previous.badges.clone(), |d| badge_map(d.pointer("/user/broadcastBadges"))),
                retry_badges: retry(&badges_err),
                retry_twitch: retry(&twitch_err),
            });
            let again = sets.retry_badges || sets.retry_twitch;
            self.channels.update(|c| {
                c.insert(id.clone(), sets.clone());
            });
            if again {
                log::info!("partial load of channel {id}, retrying in {} s", LOAD_RETRY.as_secs());
                self.owner.run(|| {
                    set_timeout(LOAD_RETRY, move || self.fetch_channel(id, logged_in, attempt + 1, Some(sets)));
                });
            }
        });
    }

    /// The URL of the emote called `word`: the channel's sets first, then the
    /// globals, as the Tauri app merges them.
    fn emote(self, channel_id: &str, word: &str) -> Option<String> {
        let local = self.channels.with(|c| c.get(channel_id).and_then(|s| s.third.get(word).or_else(|| s.twitch.get(word)).cloned()));
        local
            .or_else(|| self.global_third.with(|g| g.get(word).cloned()))
            .or_else(|| self.global_twitch.with(|g| g.get(word).cloned()))
    }

    fn badge(self, channel_id: &str, set: &str, version: &str) -> Option<String> {
        let key = format!("{set}/{version}");
        self.channels
            .with(|c| c.get(channel_id).and_then(|s| s.badges.get(&key).cloned()))
            .or_else(|| self.global_badges.with(|g| g.get(&key).cloned()))
    }
}

/// Without its id: Twitch takes no reply from here, as the live chat is far on.
fn replayed(m: VodMessage) -> Line {
    let time = m.sent_at.parse::<jiff::Timestamp>().map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()));
    let time = time.map_or_default(|t| clock(t.hour(), t.minute(), locale_settings().hour_cycle));
    Line { id: String::new(), time, ..line_of(m.message) }
}

fn line_of(m: ChatMessage) -> Line {
    Line {
        key: next_key(),
        id: m.id,
        name: m.user,
        login: m.login,
        user_id: m.user_id,
        color: m.color.as_deref().and_then(parse_hex),
        badges: m.badges,
        message: m.message,
        action: m.action,
        emotes: m.emotes,
        reply: m.reply,
        time: clock_now(),
        system: false,
        deleted: None,
    }
}

/// `setID/version` to image URL, from GQL's badge list.
fn badge_map(list: Option<&serde_json::Value>) -> HashMap<String, String> {
    list.and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let set = b.get("setID")?.as_str()?;
            let version = b.get("version")?.as_str()?;
            let url = b.get("imageURL")?.as_str()?;
            Some((format!("{set}/{version}"), url.to_owned()))
        })
        .collect()
}

/// Name to image URL, from Helix's emote list.
fn twitch_emote_map(data: &serde_json::Value) -> HashMap<String, String> {
    data.get("data")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let name = e.get("name")?.as_str().filter(|s| !s.is_empty())?;
            let url = e.pointer("/images/url_2x").or_else(|| e.pointer("/images/url_1x"))?.as_str()?;
            Some((name.to_owned(), url.to_owned()))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Emote { name: String, url: String },
    Link { text: String, url: String },
}

/// Splits a message into text, links and emotes. Twitch's own come as code point
/// ranges; the others are words matched by name.
pub fn parts(message: &str, ranges: &[EmoteRange], emote: impl Fn(&str) -> Option<String>) -> Vec<Part> {
    let chars: Vec<char> = message.chars().collect();
    let mut twitch: Vec<(usize, usize, &str)> = ranges.iter().map(|r| (r.start, r.end, r.id.as_str())).collect();
    twitch.sort_unstable();
    let mut out: Vec<Part> = Vec::new();
    let words = |s: &str, out: &mut Vec<Part>| {
        let mut word = String::new();
        let flush = |word: &mut String, out: &mut Vec<Part>| {
            if word.is_empty() {
                return;
            }
            match emote(word) {
                Some(url) => out.push(Part::Emote { name: std::mem::take(word), url }),
                None => push_word(out, &std::mem::take(word)),
            }
        };
        for ch in s.chars() {
            if ch.is_whitespace() {
                flush(&mut word, out);
                push_text(out, ch.encode_utf8(&mut [0; 4]));
            } else {
                word.push(ch);
            }
        }
        flush(&mut word, out);
    };
    let mut at = 0;
    for (start, end, id) in twitch {
        if start < at || end >= chars.len() || start > end {
            continue;
        }
        let before: String = chars.get(at..start).unwrap_or_default().iter().collect();
        words(&before, &mut out);
        let name: String = chars.get(start..=end).unwrap_or_default().iter().collect();
        out.push(Part::Emote { name, url: format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/2.0") });
        at = end + 1;
    }
    let rest: String = chars.get(at..).unwrap_or_default().iter().collect();
    words(&rest, &mut out);
    out
}

/// The endings that make a link of an address without `https://`, as people
/// write them in a chat. Not all that exist: "ok.so" is a sentence.
const ENDINGS: [&str; 22] = [
    "com", "net", "org", "tv", "gg", "io", "co", "me", "be", "ly", "app", "dev", "link", "live", "shop", "store", "xyz", "fr", "es", "de", "uk", "eu",
];

/// The address `word` opens, if it is a link.
fn link_url(word: &str) -> Option<String> {
    let scheme = ["https://", "http://"].iter().find(|s| word.get(..s.len()).is_some_and(|w| w.eq_ignore_ascii_case(s)));
    let rest = scheme.map_or(word, |s| &word[s.len()..]);
    // All of it is checked: in "twitch.tv:x@evil.com", the site is evil.com.
    let site = rest.split(['/', '?', '#']).next()?;
    let (host, port) = site.split_once(':').unwrap_or((site, "0"));
    let (_, ending) = host.rsplit_once('.')?;
    let valid = host.split('.').all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-')) && port.parse::<u16>().is_ok();
    if !valid || (scheme.is_none() && !ENDINGS.iter().any(|e| ending.eq_ignore_ascii_case(e))) {
        return None;
    }
    Some(if scheme.is_some() { word.to_owned() } else { format!("https://{word}") })
}

/// Without the punctuation after a link. A bracket opened in the link is part
/// of it, as in "wiki/Rust_(language)".
fn trim_link_end(mut s: &str) -> &str {
    while let Some(last) = s.chars().next_back() {
        let extra = |open: char| s.matches(last).count() > s.matches(open).count();
        let cut = match last {
            ')' => extra('('),
            ']' => extra('['),
            _ => ['>', '"', '.', ',', '!', '?', ';', ':'].contains(&last),
        };
        if !cut {
            break;
        }
        s = &s[..s.len() - last.len_utf8()];
    }
    s
}

/// A word that is no emote: a link, without the punctuation around it, or text.
fn push_word(out: &mut Vec<Part>, word: &str) {
    let core = word.trim_start_matches(['(', '[', '<', '"']);
    let before = &word[..word.len() - core.len()];
    let core = trim_link_end(core);
    let Some(url) = link_url(core) else { return push_text(out, word) };
    let after = &word[before.len() + core.len()..];
    if !before.is_empty() {
        push_text(out, before);
    }
    out.push(Part::Link { text: core.to_owned(), url });
    if !after.is_empty() {
        push_text(out, after);
    }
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

/// Whether `message` names `login`, alone or as `@login`, as the Tauri
/// app's `(?:^|[^\w])@?login(?!\w)`, case ignored.
pub fn mentions(message: &str, login: &str) -> bool {
    if login.is_empty() {
        return false;
    }
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let hay = message.as_bytes();
    let needle = login.as_bytes();
    let n = needle.len();
    (0..hay.len().saturating_sub(n - 1)).any(|i| {
        hay.get(i..i + n).is_some_and(|w| w.eq_ignore_ascii_case(needle))
            && (i == 0 || hay.get(i - 1).is_some_and(|&b| !word(b)))
            && hay.get(i + n).is_none_or(|&b| !word(b))
    })
}

/// What goes to Twitch: the text trimmed, and a reply starts with the
/// parent's mention, as Twitch's own client sends it. None: nothing to send.
pub fn outgoing_text(draft: &str, reply: Option<&ReplyParent>) -> Option<String> {
    let text = draft.trim();
    if text.is_empty() {
        return None;
    }
    let Some(r) = reply else { return Some(text.to_owned()) };
    let mention = format!("@{} ", r.user_login);
    let has = text.get(..mention.len()).is_some_and(|h| h.eq_ignore_ascii_case(&mention));
    Some(if text.starts_with('/') || has { text.to_owned() } else { format!("{mention}{text}") })
}

/// `toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })`.
pub fn clock(hour: i8, minute: i8, cycle: HourCycle) -> String {
    match cycle {
        HourCycle::H23 => format!("{hour:02}:{minute:02}"),
        HourCycle::H24 => format!("{:02}:{minute:02}", if hour == 0 { 24 } else { hour }),
        HourCycle::H11 | HourCycle::H12 => {
            let half = if hour < 12 { "AM" } else { "PM" };
            let h = hour % 12;
            let h = if h == 0 && cycle == HourCycle::H12 { 12 } else { h };
            format!("{h:02}:{minute:02} {half}")
        }
    }
}

fn clock_now() -> String {
    let now = jiff::ZonedDateTime::now();
    clock(now.hour(), now.minute(), locale_settings().hour_cycle)
}

/// Whether a chat shows: the main window's is saved, a pop-out's is not.
#[derive(Clone, Copy)]
pub enum Shown {
    Saved(Ctx),
    Local(Signal<bool>),
}

impl Shown {
    pub fn get(self) -> bool {
        match self {
            Shown::Saved(ctx) => ctx.prefs.with(|p| p.chat_open),
            Shown::Local(s) => s.get(),
        }
    }

    pub fn set(self, open: bool) {
        match self {
            Shown::Saved(ctx) => ctx.prefs.update(|p| p.chat_open = open),
            Shown::Local(s) => s.set(open),
        }
    }
}

/// A line compared by identity: lines are never changed in place, a new
/// `Rc` replaces one, so this is both exact and cheap.
#[derive(Clone)]
struct Same(Rc<Line>);

impl PartialEq for Same {
    fn eq(&self, other: &Same) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Which chat a panel shows, and as whom.
#[derive(Clone)]
pub struct Source {
    pub channel: Memo<Option<String>>,
    /// In a pop-out, whose player rewinds on its own.
    pub popout: bool,
    /// Its id for `core`: `main`, or the pop-out window's.
    pub subscriber: String,
    pub shown: Shown,
    /// When the floating open button shows; None: no button (pop-outs).
    pub open_button: Option<Memo<bool>>,
}

/// What one chat panel shows and holds: its scroll and its composer.
#[derive(Clone, Copy)]
struct Panel {
    ctx: Ctx,
    hub: Hub,
    channel: Memo<Option<String>>,
    /// The stream is rewound: the chat shows what was said then.
    replaying: Memo<bool>,
    /// Which of the hub's lists it shows: the channel's, or its own replay.
    feed: Memo<Option<String>>,
    /// Pinned to the newest message.
    following: Signal<bool>,
    /// While the user reads older lines, the rows stay as they were: nothing
    /// added, nothing dropped, so what they read does not move.
    snapshot: Signal<Option<Rc<Vec<Rc<Line>>>>>,
    /// A wheel or drag just moved the list: a scroll away from the bottom
    /// is the user's, not a new row's.
    user_scroll: Stored<bool>,
    reply_to: Signal<Option<ReplyParent>>,
    /// The reply whose thread is open.
    thread: Signal<Option<Rc<Line>>>,
    draft: Signal<String>,
    list: ElementRef,
    field: ElementRef,
}

impl Panel {
    fn channel(self) -> Option<String> {
        self.channel.get()
    }

    fn channel_id(self) -> String {
        self.channel().and_then(|ch| self.ctx.info.with(|i| i.get(&ch).map(|c| c.id.clone()))).unwrap_or_default()
    }

    fn logged_in(self) -> bool {
        self.ctx.me.with(Option::is_some)
    }

    fn connected(self) -> bool {
        self.channel().is_some_and(|ch| self.hub.connected.with(|m| m.get(&ch).copied().unwrap_or(false)))
    }

    fn live_len(self) -> usize {
        self.feed.get().map_or(0, |ch| self.hub.lines.with(|m| m.get(&ch).map_or(0, VecDeque::len)))
    }

    fn rows(self) -> usize {
        self.snapshot.with(|s| s.as_ref().map(|v| v.len())).unwrap_or_else(|| self.live_len())
    }

    fn row(self, i: usize) -> Option<Rc<Line>> {
        let ch = self.feed.get()?;
        let frozen = self.snapshot.with(|s| s.as_ref().and_then(|v| v.get(i).cloned()));
        match frozen {
            // A frozen row still shows moderation.
            Some(l) => Some(
                self.hub
                    .lines
                    .with(|m| m.get(&ch).and_then(|v| v.iter().find(|x| x.key == l.key && x.deleted.is_some()).cloned()))
                    .unwrap_or(l),
            ),
            None if self.snapshot.with(Option::is_some) => None,
            None => self.hub.lines.with(|m| m.get(&ch).and_then(|v| v.get(i).cloned())),
        }
    }

    fn keys(self) -> Vec<u64> {
        if let Some(v) = self.snapshot.get() {
            return v.iter().map(|l| l.key).collect();
        }
        self.feed
            .get()
            .map_or_default(|ch| self.hub.lines.with(|m| m.get(&ch).map_or_default(|v| v.iter().map(|l| l.key).collect())))
    }

    fn freeze(self) {
        if !self.following.get_untracked() {
            return;
        }
        batch(|| {
            self.following.set(false);
            self.keep_lines();
        });
    }

    /// New lines wait: the ones shown now stay where they are.
    fn keep_lines(self) {
        let live = self
            .feed
            .get_untracked()
            .and_then(|ch| self.hub.lines.with_untracked(|m| m.get(&ch).map(|v| v.iter().cloned().collect::<Vec<_>>())))
            .unwrap_or_default();
        self.snapshot.set(Some(Rc::new(live)));
    }

    /// Under a finger the lines stand still, so that a long press answers the
    /// one it began on.
    fn on_touch(self, e: &TouchEvent) {
        if !self.following.get_untracked() {
            return;
        }
        match e.phase {
            TouchPhase::Start if self.logged_in() => self.keep_lines(),
            TouchPhase::End | TouchPhase::Cancel => self.snapshot.set(None),
            _ => {}
        }
    }

    fn follow(self) {
        if self.following.get_untracked() {
            return;
        }
        batch(|| {
            self.following.set(true);
            self.snapshot.set(None);
        });
        self.user_scroll.replace(false);
        // At once, not in a timer: the button's own would go with the button.
        // The list places it once the new lines are laid out.
        self.list.scroll_to_index(0, percentage(1.0), PAST_END, false);
    }

    fn on_scroll(self, e: &ScrollEvent) {
        let from_bottom = e.content_size.height.0 - e.offset.y.0 - e.size.height.0;
        if self.following.get_untracked() {
            if from_bottom > SCROLL_NOISE && self.user_scroll.get() {
                self.freeze();
            }
        } else if from_bottom < SCROLL_NOISE {
            self.follow();
        }
    }

    /// Back to the newest line, with nothing open: another list shows.
    fn reset(self) {
        batch(|| {
            self.thread.set(None);
            self.reply_to.set(None);
            self.snapshot.set(None);
        });
        // The list keeps its distance from the end, even with other lines.
        self.follow();
    }

    fn start_reply(self, to: ReplyParent) {
        self.reply_to.set(Some(to));
        self.field.focus();
    }

    fn send(self) {
        let Some(ch) = self.channel() else { return };
        if !self.logged_in() || !self.connected() || self.replaying.get_untracked() {
            return;
        }
        let reply = self.reply_to.get_untracked();
        let Some(text) = outgoing_text(&self.draft.get_untracked(), reply.as_ref()) else { return };
        batch(|| {
            self.draft.set(String::new());
            self.reply_to.set(None);
        });
        secousse_core::spawn(async move {
            if let Err(e) = secousse_core::send_chat(&ch, &text, reply).await {
                log::warn!("chat: cannot send: {e:#}");
            }
        });
    }
}

/// The chat column, or the button that opens it.
/// Joins the source's chat and follows it.
fn follow_source(ctx: Ctx, hub: Hub, channel: Memo<Option<String>>, popout: bool, subscriber: String) -> Panel {
    let playing = computed(move || {
        let key = (popout, channel.get()?);
        ctx.replays.with(|r| r.get(&key).cloned())
    });
    let replaying = computed(move || playing.with(Option::is_some));
    let me = next_key();
    // No channel's name has a space.
    let list = format!("replay {me}");
    let shown = list.clone();
    let feed = computed(move || if replaying.get() { Some(shown.clone()) } else { channel.get() });
    let p = Panel {
        ctx,
        hub,
        channel,
        replaying,
        feed,
        following: signal(true),
        snapshot: signal(None),
        user_scroll: stored(false),
        reply_to: signal(None),
        thread: signal(None),
        draft: signal(String::new()),
        list: element_ref(),
        field: element_ref(),
    };
    // The source's chat: join the new channel, leave the old one. Not before
    // the stored login is checked, or an anonymous socket would be built and
    // rebuilt a moment later; a login change rebuilds it, since an anonymous
    // one cannot send.
    let sub = subscriber.clone();
    effect(move || {
        let ch = channel.get();
        let resolved = ctx.auth_resolved.get();
        let logged_in = ctx.me.with(Option::is_some);
        if !resolved {
            return;
        }
        let now = ch.map(|c| Joined { channel: c, logged_in, panel: me });
        let before = hub.joined.with(|j| match &now {
            Some(n) => j.insert(sub.clone(), n.clone()),
            None => j.remove(&sub),
        });
        let same = |a: &Joined, b: &Joined| a.channel == b.channel && a.logged_in == b.logged_in;
        if let (Some(b), Some(n)) = (&before, &now)
            && same(b, n)
        {
            return;
        }
        untracked(|| match (before, now) {
            (Some(old), Some(new)) if old.channel == new.channel => hub.connect(new.channel),
            (old, new) => {
                if let Some(old) = old {
                    hub.close(&old.channel, &sub);
                }
                // A reply, a thread or a frozen list belongs to the channel it was made in.
                p.reset();
                if let Some(new) = new {
                    hub.open(&new.channel, &sub);
                }
            }
        });
    });
    cleanup(move || hub.release(&subscriber, Some(me)));
    // Its emotes and badges, once its id is known.
    effect(move || {
        let id = p.channel_id();
        let logged_in = p.logged_in();
        untracked(|| hub.load_channel(&id, logged_in));
    });
    replay(p, playing, list);
    p
}

/// Fills `list` with the VOD's chat as the video plays it.
fn replay(p: Panel, playing: Memo<Option<Playing>>, list: String) {
    let hub = p.hub;
    let feed: Stored<Option<(u64, Feed)>> = stored(None);
    // The player and the seek it is at: another one starts anew.
    let current: Stored<Option<(u64, String, u64)>> = stored(None);
    let owner = Owner::current();
    let name = list.clone();
    effect(move || {
        let now = playing.get();
        untracked(|| {
            let key = now.as_ref().map(|n| (n.player, n.vod.clone(), n.seq));
            if current.replace(key.clone()) != key {
                feed.replace(now.as_ref().map(|n| (next_key(), Feed::new(n.at))));
                batch(|| {
                    p.reset();
                    hub.forget(&name);
                });
            }
            if now.is_some() {
                advance(hub, &owner, playing, feed, &name);
            }
        });
    });
    cleanup(move || hub.forget(&list));
}

/// Shows the messages the video has reached, and loads the next ones.
/// `feed`: with a key of its own, as a new rewind counts its seeks from 0 again.
fn advance(hub: Hub, owner: &Owner, playing: Memo<Option<Playing>>, feed: Stored<Option<(u64, Feed)>>, list: &str) {
    let Some(now) = playing.get_untracked() else { return };
    let Some((asked, due, ask)) = feed.with(|f| f.as_mut().map(|(key, f)| (*key, f.due(now.at), f.ask(now.at, crate::time::now_ms())))) else { return };
    if !due.is_empty() {
        batch(|| due.into_iter().for_each(|m| hub.push(list, replayed(m))));
    }
    let Some(offset) = ask else { return };
    let (list, again) = (list.to_owned(), owner.clone());
    let stale = move || feed.with(|f| f.as_ref().is_none_or(|(key, _)| *key != asked));
    owner.run(|| {
        spawn(async move {
            let vod = now.vod.clone();
            let res = secousse_core::spawn(async move { secousse_core::client().get_vod_chat(&vod, offset).await }).await;
            // A seek came in between: this page is the old place's.
            if stale() {
                return;
            }
            let time = crate::time::now_ms();
            let error = match res {
                Ok(Ok(page)) => {
                    log::debug!("chat replay {}: {} messages from {offset} s", now.vod, page.messages.len());
                    feed.with(|f| f.as_mut().map(|(_, f)| f.loaded(page, time)));
                    None
                }
                Ok(Err(e)) => Some(format!("{e:#}")),
                Err(e) => Some(e.to_string()),
            };
            if let Some(e) = error {
                log::warn!("chat replay {} at {offset} s: {e}", now.vod);
                feed.with(|f| f.as_mut().map(|(_, f)| f.failed(time)));
                // A paused video does not move, so nothing else would ask again.
                again.clone().run(|| {
                    set_timeout(RETRY_DELAY, move || {
                        if !stale() {
                            advance(hub, &again, playing, feed, &list);
                        }
                    });
                });
                return;
            }
            advance(hub, &again, playing, feed, &list);
        });
    });
}

/// The chat in all the room it is given, as on a phone.
#[cfg(target_os = "android")]
pub fn fill(ctx: Ctx, hub: Hub, source: Source, hidden: Memo<bool>) -> View {
    let p = follow_source(ctx, hub, source.channel, source.popout, source.subscriber);
    // Back drops the answer first, then closes the thread.
    on_back_press(move || {
        if ctx.mini.get_untracked() || hidden.get_untracked() {
            return false;
        }
        if p.reply_to.with_untracked(Option::is_some) {
            p.reply_to.set(None);
            return true;
        }
        let reading = p.thread.with_untracked(Option::is_some);
        if reading {
            p.thread.set(None);
        }
        reading
    });
    view()
        .flex_1()
        .min_h(px(0.0))
        .relative()
        .child(pinned(p))
        .child(feed(p))
        .child(composer(p))
}

pub fn panel(ctx: Ctx, hub: Hub, source: Source) -> AnyElement {
    let Source { channel, popout, subscriber, shown, open_button } = source;
    let p = follow_source(ctx, hub, channel, popout, subscriber);
    // The column slides between its width and 0, as the Tauri chat's
    // `transition-all duration-300`; its content keeps its width and is
    // clipped, so it never reflows on the way.
    let slide = crate::slide::Slide::new(if untracked(|| shown.get()) { WIDTH } else { 0.0 });
    let was = stored(untracked(|| shown.get()));
    effect(move || {
        let open = shown.get();
        if was.replace(open) != open {
            untracked(|| slide.to(if open { WIDTH } else { 0.0 }));
        }
    });
    // A memo: the content must not be rebuilt on each frame of a slide.
    let mounted = computed(move || shown.get() || slide.width.get() > 0.0);
    view()
        .flex_row()
        .flex_none()
        .child(
            view()
                .w(move || px(slide.width.get()))
                .flex_none()
                .overflow_hidden()
                .bg(c(SURFACE))
                .border_l(move || px(if mounted.get() { 1.0 } else { 0.0 }))
                .border_color(c(BORDER))
                .child(dynamic(move || {
                    mounted.get().then(|| {
                        view()
                            .w(px(WIDTH))
                            .flex_1()
                            .relative()
                            .child(header(p, shown))
                            .child(pinned(p))
                            .child(feed(p))
                            .child(composer(p))
                    })
                })),
        )
        .child(dynamic(move || match open_button {
            Some(visible) if !shown.get() => Some(closed(shown, visible)),
            _ => None,
        }))
        .into_element()
}

/// With the chat closed, a button over the video's top right corner. It
/// shows while the pointer moves.
fn closed(shown: Shown, visible: Memo<bool>) -> View {
    view().w(px(0.0)).relative().child(dynamic(move || visible.get().then(|| open_button(shown))))
}

fn open_button(shown: Shown) -> View {
    view()
        .absolute()
        .right(px(16.0))
        .top(px(16.0))
        .p(px(8.0))
        .rounded(px(6.0))
        .bg(c(TWITCH))
        .hover(|s| s.bg(c(TWITCH_DARK)))
        .cursor(Cursor::Pointer)
        .tooltip(tip_fn(|| t("chat.open")))
        .test_id("chat-open")
        .on_press(move || shown.set(true))
        .child(lucide(Lucide::PanelLeft, 20.0, WHITE))
}

fn header(p: Panel, shown: Shown) -> View {
    view()
        .h(px(48.0))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(16.0))
        .border_b_1()
        .border_color(c(BORDER))
        .child(
            view()
                .p(px(6.0))
                .rounded(px(6.0))
                .opacity(0.8)
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER)).opacity(1.0))
                .tooltip(tip_fn(|| t("chat.close")))
                .test_id("chat-close")
                .on_press(move || shown.set(false))
                .child(lucide(Lucide::PanelRight, 16.0, FG)),
        )
        .child(
            text(move || t(if p.replaying.get() { "chat.replay" } else { "chat.title" }).to_uppercase())
                .text_size(px(11.0))
                .letter_spacing(px(1.1))
                .text_color(c(MUTED))
                .font_weight(FontWeight::BOLD),
        )
        .child(view().p(px(6.0)).opacity(0.8).child(lucide(Lucide::User, 16.0, FG)))
}

/// The channel's pinned message, read with its info every minute.
fn pinned(p: Panel) -> View {
    // A memo: the info changes each minute, a pin seldom.
    let pin = computed(move || {
        let ch = p.channel()?;
        p.ctx.info.with(|i| i.get(&ch).and_then(|c| c.pin.clone())).filter(|pin| p.hub.closed_pins.with(|ids| !ids.contains(&pin.id)))
    });
    let channel_id = computed(move || p.channel_id());
    // Out of the banner, which is made again when the emotes load.
    let opened = signal(String::new());
    let long = signal(false);
    // It gives way before the field does, in a short window.
    view().flex_shrink(1.0).min_h(px(0.0)).child(dynamic(move || pin.get().map(|pin| pin_banner(p, pin, &channel_id.get(), opened, long))))
}

/// Two lines of it: a press on its title shows the rest, if there is more. Its
/// text is left to selections and links. `opened`: the id of the pin shown in full.
/// `long`: whether two lines cut it.
fn pin_banner(p: Panel, pin: Pin, channel_id: &str, opened: Signal<String>, long: Signal<bool>) -> View {
    let id = pin.id;
    let whole = {
        let id = id.clone();
        computed(move || opened.with(|o| *o == id))
    };
    // `grey`: without its links and colours.
    let message = |grey: bool| {
        let words = with_emotes(text("").font_weight(FontWeight::NORMAL), p, channel_id, &pin.text, &[], grey, None);
        text(format!("{}: ", pin.sender)).font_weight(FontWeight::BOLD).child(words).text_size(px(12.0)).line_height(px(LINE_HEIGHT))
    };
    // The cut text cannot tell that it is, so an unseen copy as wide is laid
    // out in full.
    let copy = view().relative().h(px(0.0)).flex_none().overflow_hidden().pointer_events(PointerEvents::None).accessibility_elements_hidden(true).child(
        view().absolute().top(px(0.0)).left(px(0.0)).right(px(0.0)).invisible().child(message(true).on_text_layout(move |g| {
            let more = g.lines().len() > PIN_LINES as usize;
            if long.get_untracked() != more {
                long.set(more);
            }
        })),
    );
    let toggle = {
        let id = id.clone();
        move || {
            if long.get_untracked() {
                opened.set(if whole.get_untracked() { String::new() } else { id.clone() });
            }
        }
    };
    view()
        .flex_row()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .gap(px(6.0))
        .px(px(12.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(c(BORDER))
        .test_id("chat-pin")
        .child(lucide(Lucide::Pin, 14.0, MUTED).flex_none())
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .gap(px(2.0))
                .child(
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .group_named("pin")
                        .cursor(move || if long.get() { Cursor::Pointer } else { Cursor::Default })
                        .test_id("chat-pin-title")
                        .on_press(toggle)
                        .child(
                            text(tf("chat.pinnedBy", &[("name", &pin.by)]))
                                .text_size(px(11.0))
                                .text_color(c(MUTED))
                                .style_when(move || long.get(), |s| s.group_hover_named("pin", |s| s.text_color(c(FG))))
                                .flex_shrink(1.0)
                                .truncate(),
                        )
                        .child(dynamic(move || long.get().then(|| lucide(if whole.get() { Lucide::ChevronUp } else { Lucide::ChevronDown }, 12.0, MUTED)))),
                )
                .child(
                    scroll().flex_shrink(1.0).min_h(px(0.0)).max_h(px(PIN_HEIGHT)).child(
                        view().select_text().child(
                            message(false).text_color(c(FG)).number_of_lines(move || if whole.get() { 0_u32 } else { PIN_LINES }),
                        ),
                    ),
                )
                .child(copy),
        )
        .child(
            view()
                .p(px(2.0))
                .rounded(px(4.0))
                .flex_none()
                .self_start()
                .group_named("close-pin")
                .hover(|s| s.bg(c(HOVER)))
                .cursor(Cursor::Pointer)
                .tooltip(tip_fn(|| t("chat.closePin")))
                .test_id("chat-pin-close")
                .on_press(move || {
                    p.hub.closed_pins.update(|ids| {
                        ids.insert(id.clone());
                    });
                })
                .child(lucide(Lucide::X, 14.0, MUTED).group_hover_named("close-pin", |s| s.text_color(c(WHITE)))),
        )
}

/// The messages, and the button back to the last one: over them, so that it
/// stays just above the field however tall that is.
fn feed(p: Panel) -> View {
    view()
        .flex_1()
        .min_h(px(0.0))
        .relative()
        .child(messages(p))
        .child(dynamic(move || (!p.following.get()).then(|| scroll_button(p))))
        .child(dynamic(move || p.thread.get().map(|l| thread_panel(p, l))))
}

fn messages(p: Panel) -> AnyElement {
    let phone = cfg!(target_os = "android");
    list(move || p.rows(), move |at| {
        // Every new message changes the list; a cell is drawn again only when
        // its own line changes (another line, or a moderator's deletion).
        let line = computed(move || p.row(at.index()).map(Same));
        view().child(dynamic(move || match line.get() {
            Some(Same(l)) => row(p, &l),
            None => view().into_element(),
        }))
    })
    .inverted()
    .keys(move || p.keys())
    .estimated_item_size(px(20.0))
    .content_padding(Points(12.0))
    .scrollbar(move || !p.following.get())
    .element_ref(&p.list)
    .test_id("chat-list")
    .on_wheel(move |_: &WheelEvent| {
        p.user_scroll.replace(true);
    })
    .on_scroll_drag_start(move |_: &Point<Points>| {
        p.user_scroll.replace(true);
    })
    .on_scroll(move |e: &ScrollEvent| {
        p.on_scroll(e);
        if !phone {
            p.user_scroll.replace(false);
        }
    })
    // A finger is heard once for all the scrolls of its drag, then once for
    // those of its glide.
    .when(phone, |v| {
        v.on_scroll_drag_end(move |_: &Point<Points>| {
            p.user_scroll.replace(false);
        })
        .on_momentum_start(move |_: &Point<Points>| {
            p.user_scroll.replace(true);
        })
        .on_momentum_end(move |_: &Point<Points>| {
            p.user_scroll.replace(false);
        })
        .on_touch(move |e: &TouchEvent| p.on_touch(e))
    })
    .flex_1()
    .min_h(px(0.0))
    .into_element()
}

fn row(p: Panel, l: &Rc<Line>) -> AnyElement {
    if l.system {
        return view()
            .py(px(2.0))
            .px(px(8.0))
            .my(px(2.0))
            .border_l(px(2.0))
            .border_color(ca(TWITCH, 0.6))
            .bg(ca(WHITE, 0.03))
            .rounded(px(2.0))
            .select_text()
            .child(text(l.message.clone()).text_size(px(13.0)).line_height(px(LINE_HEIGHT)).text_color(c(MUTED)).italic())
            .into_element();
    }
    let self_login = p.ctx.me.with(|m| m.as_ref().map(|m| m.login.to_lowercase()));
    let mention = self_login.as_deref().is_some_and(|me| {
        l.login != me && (l.reply.as_ref().is_some_and(|r| r.user_login == me) || mentions(&l.message, me))
    });
    let channel_id = p.channel_id();
    let mut v = view().group().relative().py(px(2.0));
    let answers = p.logged_in() && l.can_reply();
    // A finger has no hover for the button: a long press answers, in place of
    // the one that selects the text.
    if cfg!(target_os = "android") && answers {
        let id = l.id.clone();
        v = reply_on_hold(v, p, l.reply_parent())
            .style_when(move || p.reply_to.with(|r| r.as_ref().is_some_and(|r| r.msg_id == id)), |s| s.bg(c(HOVER)));
    } else {
        v = v.select_text();
    }
    if mention {
        v = v
            .mx(px(-8.0))
            .pl(px(6.0))
            .pr(px(8.0))
            .border_l(px(2.0))
            .border_color(c(TWITCH))
            .bg(ca(TWITCH, 0.15))
            .rounded_r(px(2.0));
    }
    if let Some(kind) = l.deleted {
        v = v.opacity(0.5).tooltip(tip_fn(move || t(kind.key())));
    }
    if let Some(r) = &l.reply {
        let of = l.clone();
        let mut line = view();
        // It takes the touch, so the row's own long press never comes here.
        if cfg!(target_os = "android") && answers {
            line = reply_on_hold(line, p, l.reply_parent());
        }
        v = v.child(
            line.group_named("thread")
                // A button in a row whose text can be selected: a hand over it,
                // not the text's cursor.
                .select_none()
                .cursor(Cursor::Pointer)
                .tooltip(tip_fn(|| t("chat.openThread")))
                .test_id("chat-reply-context")
                .on_press(move || p.thread.set(Some(of.clone())))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .mb(px(2.0))
                .min_w(px(0.0))
                .child(lucide(Lucide::Reply, 12.0, MUTED).flex_none().group_hover_named("thread", |s| s.text_color(c(FG))))
                .child(
                    text(format!("{} {}", tf("chat.replyContext", &[("name", &r.display_name)]), r.body))
                        .text_size(px(11.0))
                        .text_color(c(MUTED))
                        .cursor(Cursor::Pointer)
                        .group_hover_named("thread", |s| s.text_color(c(FG)).underline())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                ),
        );
    }
    v = v.child(message_text(p, l, &channel_id));
    if answers && !cfg!(target_os = "android") {
        v = v.child(reply_button(p, l.reply_parent()));
    }
    v.into_element()
}

/// Time, badges, name and message, on one wrapping line.
fn message_text(p: Panel, l: &Line, channel_id: &str) -> Text {
    let mut line = text("")
        .text_size(px(13.0))
        .line_height(px(LINE_HEIGHT))
        .text_color(c(FG));
    // A message known only from a reply to it has no time.
    if !l.time.is_empty() {
        line = line.child(text(l.time.clone()).text_size(px(11.0)).text_color(c(MUTED))).child(space(8.0));
    }
    let badges: Vec<String> = l.badges.iter().filter_map(|(set, version)| p.hub.badge(channel_id, set, version)).collect();
    for (i, url) in badges.into_iter().enumerate() {
        if i > 0 {
            line = line.child(space(2.0));
        }
        line = line.child(image(url).size(px(16.0)).rounded(px(2.0)).align_middle());
    }
    line = line
        .child(space(4.0))
        .child(
            text(if l.action { l.name.clone() } else { format!("{}:", l.name) })
                .font_weight(FontWeight::BOLD)
                .text_color(c(l.color.unwrap_or(NO_COLOR)))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(c(HOVER))),
        )
        .child(space(8.0));
    let deleted = l.deleted.is_some();
    let mut body = text("");
    if deleted {
        body = body.text_color(c(MUTED));
    }
    if l.action {
        body = body.italic();
    }
    let to = (cfg!(target_os = "android") && p.logged_in() && l.can_reply()).then(|| l.reply_parent());
    line.child(with_emotes(body, p, channel_id, &l.message, &l.emotes, deleted, to))
}

/// Adds `message` to `body`, its emotes drawn and its links live. A deleted
/// one is grey, and its links are text. A link takes the touch from its row:
/// a long press on it answers `to` instead.
fn with_emotes(mut body: Text, p: Panel, channel_id: &str, message: &str, ranges: &[EmoteRange], grey: bool, to: Option<ReplyParent>) -> Text {
    let hub = p.hub;
    for part in parts(message, ranges, |w| hub.emote(channel_id, w)) {
        body = match part {
            Part::Text(s) => body.child(s),
            Part::Link { text: s, .. } if grey => body.child(s),
            Part::Link { text: s, url } => {
                let mut link = text(s)
                    .text_color(c(LINK))
                    .hover(|s| s.text_color(c(LINK_HOVER)).underline())
                    .cursor(Cursor::Pointer)
                    .on_press(move || drop(open_url(url.clone())));
                if let Some(to) = to.clone() {
                    link = link.on_long_press(move |_: &PressEvent| {
                        haptic(Haptic::Impact(HapticImpact::Medium));
                        p.reply_to.set(Some(to.clone()));
                        p.field.focus();
                    });
                }
                body.child(link)
            }
            Part::Emote { url, .. } => {
                let img = emote_image(hub, url);
                body.child(if grey { img.grayscale(1.0) } else { img })
            }
        };
    }
    body
}

/// An emote at the height of a line. A remote image has no width until it
/// loads: it starts square, and later ones at the width it turned out to have.
fn emote_image(hub: Hub, url: String) -> EmoteImage {
    let width = signal(hub.emote_widths.with(|w| w.get(&url).copied()).unwrap_or(EMOTE_HEIGHT));
    let key = url.clone();
    let sized = move |w: i32, h: i32| {
        let real = emote_width(w, h);
        hub.emote_widths.with(|w| w.insert(key.clone(), real));
        if (width.get_untracked() - real).abs() > 0.5 {
            width.set(real);
        }
    };
    #[cfg(not(target_os = "android"))]
    let img = image(url).on_load(move |size: &Size<DevicePixels>| sized(size.width.0, size.height.0));
    // NSH redraws the screen at its full speed while one moves there.
    #[cfg(target_os = "android")]
    let img = native(crate::emote_view::NAME).prop("url", serde_json::json!(url)).on_native_event(move |e: &NativeEvent| {
        let side = |k| e.data.get(k).and_then(serde_json::Value::as_i64).and_then(|v| i32::try_from(v).ok()).unwrap_or(0);
        sized(side("w"), side("h"));
    });
    img.test_id("emote").h(px(EMOTE_HEIGHT)).w(move || px(width.get())).mx(px(2.0)).align_middle()
}

#[cfg(not(target_os = "android"))]
type EmoteImage = nsh_core::element::Image;
#[cfg(target_os = "android")]
type EmoteImage = nsh_core::element::NativeView;

/// The width of an image of `w` by `h` pixels shown at an emote's height.
#[allow(clippy::cast_precision_loss, reason = "an image's size")]
fn emote_width(w: i32, h: i32) -> f32 {
    if w <= 0 || h <= 0 {
        return EMOTE_HEIGHT;
    }
    // 7TV's widest are 4 to 1.
    (EMOTE_HEIGHT * w as f32 / h as f32).clamp(1.0, EMOTE_HEIGHT * 4.0)
}

/// A long press on `v` answers `to`.
fn reply_on_hold(v: View, p: Panel, to: ReplyParent) -> View {
    v.on_long_press(move |_: &PressEvent| {
        haptic(Haptic::Impact(HapticImpact::Medium));
        p.start_reply(to.clone());
    })
}

/// Shows while the pointer is over its row.
fn reply_button(p: Panel, target: ReplyParent) -> View {
    view()
        .absolute()
        .right(px(0.0))
        .top(px(0.0))
        .p(px(2.0))
        .rounded(px(4.0))
        .bg(c(ELEVATED))
        .opacity(0.0)
        .group_hover(|s| s.opacity(1.0))
        .group_named("reply")
        .cursor(Cursor::Pointer)
        .tooltip(tip_fn(|| t("chat.reply")))
        .test_id("chat-reply")
        .on_press(move || p.start_reply(target.clone()))
        .child(lucide(Lucide::Reply, 14.0, MUTED).group_hover_named("reply", |s| s.text_color(c(WHITE))))
}

/// The conversation around a reply, over the bottom of the chat: it follows
/// new answers and stays open while one writes. Its button or Escape closes it.
fn thread_panel(p: Panel, opened: Rc<Line>) -> View {
    on_key("escape", move |_: &str| p.thread.set(None));
    let title = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .pl(px(12.0))
        .pr(px(8.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(c(BORDER))
        .child(lucide(Lucide::Reply, 14.0, MUTED).flex_none())
        .child(tl("chat.thread", 12.0, FG).font_weight(FontWeight::BOLD).flex_1().min_w(px(0.0)))
        .child(
            view()
                .p(px(4.0))
                .rounded(px(4.0))
                .group_named("close-thread")
                .hover(|s| s.bg(c(HOVER)))
                .cursor(Cursor::Pointer)
                .tooltip(tip_fn(|| t("chat.closeThread")))
                .test_id("chat-thread-close")
                .on_press(move || p.thread.set(None))
                .child(lucide(Lucide::X, 14.0, MUTED).group_hover_named("close-thread", |s| s.text_color(c(WHITE)))),
        );
    let id = opened.id.clone();
    // Made once: a new one each time would redraw the panel.
    let alone = Thread::of(&opened).map(Rc::new);
    // A memo: other conversations of the channel must not redraw this one. The
    // thread it holds is also what keeps the hub from dropping it.
    let thread = computed(move || {
        let (ch, root) = (p.channel()?, opened.thread_root()?);
        let kept = p.hub.threads.with(|all| all.get(&ch).and_then(|all| all.get(root).cloned()));
        kept.or_else(|| alone.clone()).map(threads::Same)
    });
    // Only the lines are built anew on an answer, so the scroll stays put.
    let lines = dynamic(move || {
        let threads::Same(thread) = thread.get()?;
        let missing = !thread.has_start();
        Some(
            view()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(6.0))
                .child(missing.then(|| tl("chat.threadStart", 11.0, MUTED).italic()))
                .children(thread.lines.iter().map(|l| thread_row(p, &thread.root, l, l.id == id)).collect::<Vec<_>>()),
        )
    });
    view()
        .absolute()
        .left(px(8.0))
        .right(px(8.0))
        .top(px(8.0))
        .bottom(px(8.0))
        .justify_end()
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .test_id("chat-thread")
                .max_h(px(360.0))
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(c(BORDER))
                .bg(c(ELEVATED))
                .shadow_lg()
                .overflow_hidden()
                .child(title)
                .child(scroll().flex_shrink(1.0).min_h(px(0.0)).child(lines)),
        )
}

/// A message of a thread, in full. `opened`: the one the thread was opened from.
fn thread_row(p: Panel, root: &str, l: &Rc<Line>, opened: bool) -> View {
    let mut v = view().group().relative().px(px(6.0)).py(px(2.0)).rounded(px(4.0));
    // A quoted message does not know its own thread.
    let to = (p.logged_in() && l.can_reply()).then(|| ReplyParent { thread_id: Some(root.to_owned()), ..l.reply_parent() });
    // As in the chat: a finger has no hover for the button.
    let phone = cfg!(target_os = "android");
    v = match &to {
        Some(to) if phone => reply_on_hold(v, p, to.clone()),
        _ => v.select_text(),
    };
    if opened {
        v = v.bg(ca(TWITCH, 0.15));
    }
    if let Some(kind) = l.deleted {
        v = v.opacity(0.5).tooltip(tip_fn(move || t(kind.key())));
    }
    // An answer to the first message needs no name: the others say whom.
    if let Some(r) = l.reply.as_ref().filter(|r| r.msg_id != root) {
        v = v.child(text(tf("chat.replyingTo", &[("name", &r.display_name)])).text_size(px(11.0)).text_color(c(MUTED)).truncate());
    }
    v = v.child(message_text(p, l, &p.channel_id()));
    if let Some(to) = to.filter(|_| !phone) {
        v = v.child(reply_button(p, to));
    }
    v
}

/// Room between the parts of a line, as the Tauri app's margins.
fn space(w: f32) -> View {
    view().w(px(w)).h(px(1.0))
}

fn scroll_button(p: Panel) -> View {
    view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(12.0))
        .flex_row()
        .justify_center()
        .pointer_events(PointerEvents::BoxNone)
        .child(
            view()
                .px(px(12.0))
                .py(px(6.0))
                .rounded_full()
                .bg(c(TWITCH))
                .hover(|s| s.bg(c(TWITCH_DARK)))
                .shadow_lg()
                .cursor(Cursor::Pointer)
                .test_id("chat-scroll-bottom")
                .on_press(move || p.follow())
                .child(tl("chat.scrollToBottom", 12.0, WHITE)),
        )
}

fn composer(p: Panel) -> View {
    let phone = cfg!(target_os = "android");
    let usable = move || p.logged_in() && p.connected() && !p.replaying.get();
    let can_send = move || usable() && !p.draft.with(|d| d.trim().is_empty());
    let field = input()
        .element_ref(&p.field)
        .test_id("chat-input")
        .multiline(true)
        .submit_behavior(SubmitBehavior::Submit)
        .min_h(px(44.0))
        .max_h(px(160.0))
        .p(px(8.0))
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(c(FG))
        .bg(c(BASE))
        .border_1()
        .border_color(c(BORDER))
        .rounded(px(6.0))
        .focus(|s| s.border_color(c(TWITCH)))
        .placeholder_color(rgb(MUTED).opacity(0.4).to_hsla())
        .placeholder(move || {
            t(if p.replaying.get() {
                // Offline, a past broadcast plays: there is no live to go back to.
                let live = p.channel().is_some_and(|ch| p.ctx.info.with(|i| i.get(&ch).is_some_and(|c| c.stream.is_some())));
                if live { "chat.replayPlaceholder" } else { "chat.replayOffline" }
            } else if !p.ctx.auth_resolved.get() {
                "chat.connecting"
            } else if !p.logged_in() {
                "chat.loginToChat"
            } else if !p.connected() {
                "chat.connecting"
            } else {
                "chat.placeholder"
            })
        })
        .readonly(move || !usable())
        .opacity(move || if usable() { 1.0_f32 } else { 0.5 })
        .value(move || p.draft.get())
        .on_change(move |s: &str| p.draft.set(s.to_owned()))
        .on_key_press(move |k: &str| {
            if k == "Escape" {
                p.reply_to.set(None);
            }
        })
        .on_submit(move |_: &str| p.send());
    let send = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(if phone { 14.0 } else { 16.0 }))
        .py(px(if phone { 14.0 } else { 6.0 }))
        .rounded(px(6.0))
        .bg(c(TWITCH))
        .hover(|s| s.bg(c(TWITCH_DARK)))
        .shadow_lg()
        .shadow_color(ca(TWITCH, 0.2))
        .opacity(move || if can_send() { 1.0_f32 } else { 0.5 })
        .cursor(move || if can_send() { Cursor::Pointer } else { Cursor::NotAllowed })
        .test_id("chat-send")
        .on_press(move || p.send())
        .child(lucide(Lucide::Send, 16.0, WHITE))
        .child((!phone).then(|| tl("chat.send", 13.0, WHITE).font_weight(FontWeight::BOLD)));
    let body = view()
        .flex_none()
        .p(px(if phone { 8.0 } else { 12.0 }))
        .border_t_1()
        .border_color(c(BORDER))
        .child(dynamic(move || p.reply_to.get().map(|r| reply_bar(p, &r))));
    // A phone has no height to spare: the button sits beside the field.
    if phone {
        return body.child(view().flex_row().items_end().gap(px(8.0)).child(view().flex_1().min_w(px(0.0)).child(field)).child(send));
    }
    body.child(view().mb(px(12.0)).child(field)).child(view().flex_row().items_center().justify_end().child(send))
}

fn reply_bar(p: Panel, r: &ReplyParent) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .mb(px(8.0))
        .pl(px(8.0))
        .pr(px(4.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(c(SURFACE_ALT))
        .child(lucide(Lucide::Reply, 14.0, MUTED).flex_none())
        .child(
            text(tf("chat.replyingTo", &[("name", &r.display_name)]))
                .text_size(px(12.0))
                .text_color(c(MUTED))
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        )
        .child(
            view()
                .p(px(2.0))
                .rounded(px(4.0))
                .group_named("cancel")
                .hover(|s| s.bg(c(HOVER)))
                .cursor(Cursor::Pointer)
                .tooltip(tip_fn(|| t("chat.cancelReply")))
                .test_id("chat-cancel-reply")
                .on_press(move || p.reply_to.set(None))
                .child(lucide(Lucide::X, 14.0, MUTED).group_hover_named("cancel", |s| s.text_color(c(WHITE)))),
        )
}

/// `SECOUSSE_SPAM=<messages a second>`: fake messages into the focused
/// channel's chat, through the same path as real ones, to stress the view
/// (the Tauri app's `VITE_AUTOSPAM`).
fn spam(ctx: Ctx, hub: Hub, rate: u32) {
    const WORDS: [&str; 12] = ["gg", "lol", "trop bien", "ça", "va", "le", "stream", "incroyable", "wtf", "non", "oui", "mdr"];
    let sent = stored(0u64);
    let per_tick = (rate / 10).max(1);
    set_interval(Duration::from_millis(100), move || {
        let Some(channel) = ctx.focused() else { return };
        let tx = hub.events.with(|t| t.clone());
        let emotes: Vec<String> = hub.global_third.with_untracked(|m| m.keys().take(40).cloned().collect());
        for _ in 0..per_tick {
            let n = sent.get() + 1;
            sent.replace(n);
            #[allow(clippy::cast_possible_truncation, reason = "a small index")]
            let pick = |salt: u64, len: usize| ((n.wrapping_mul(2_654_435_761).wrapping_add(salt)) % len.max(1) as u64) as usize;
            let mut words: Vec<String> = (0..=pick(1, 12)).map(|i| WORDS.get(pick(i as u64 + 7, WORDS.len())).copied().unwrap_or("gg").to_owned()).collect();
            for i in 0..pick(3, 4) {
                if let Some(e) = emotes.get(pick(i as u64 + 11, emotes.len())) {
                    words.push(e.clone());
                }
            }
            let _ = tx.send(ChatEvent::Message(ChatMessage {
                id: format!("spam-{n}"),
                user: format!("Spammer{}", n % 97),
                login: format!("spammer{}", n % 97),
                user_id: String::new(),
                message: words.join(" "),
                action: n % 10 == 0,
                color: None,
                badges: Vec::new(),
                emotes: Vec::new(),
                reply: None,
                channel: channel.clone(),
            }));
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use nsh_core::platform::HourCycle;
    use secousse_core::{ChatClear, EmoteRange, ReplyParent};

    use super::{Deletion, Line, Part, Seen, clock, mentions, outgoing_text, parts};

    #[test]
    fn a_failed_source_is_tried_3_times_more_unless_logged_out() {
        assert!(super::worth_retry(0, "timeout"));
        assert!(super::worth_retry(2, "timeout"));
        assert!(!super::worth_retry(3, "timeout"));
        assert!(!super::worth_retry(0, "Helix API error 401 Unauthorized: {}"));
        assert!(super::worth_retry(0, "error sending request for url (https://api.twitch.tv/helix/chat/emotes?broadcaster_id=24014)"));
    }

    #[test]
    fn splits_twitch_and_named_emotes() {
        let named: HashMap<&str, &str> = [("LUL", "g"), ("catJAM", "l")].into();
        let ranges = [EmoteRange { id: "25".into(), start: 3, end: 7 }];
        let p = parts("hé Kappa LUL  catJAM !", &ranges, |w| named.get(w).map(|s| (*s).to_owned()));
        assert_eq!(
            p,
            vec![
                Part::Text("hé ".into()),
                Part::Emote { name: "Kappa".into(), url: "https://static-cdn.jtvnw.net/emoticons/v2/25/default/dark/2.0".into() },
                Part::Text(" ".into()),
                Part::Emote { name: "LUL".into(), url: "g".into() },
                Part::Text("  ".into()),
                Part::Emote { name: "catJAM".into(), url: "l".into() },
                Part::Text(" !".into()),
            ]
        );
    }

    #[test]
    fn links_are_found_without_their_punctuation() {
        let link = |t: &str, u: &str| Part::Link { text: t.into(), url: u.into() };
        let of = |m: &str| parts(m, &[], |_| None);
        assert_eq!(of("Play Here: playlirik.com"), vec![Part::Text("Play Here: ".into()), link("playlirik.com", "https://playlirik.com")]);
        assert_eq!(
            of("(https://a.b/c?d=1.), ok"),
            vec![Part::Text("(".into()), link("https://a.b/c?d=1", "https://a.b/c?d=1"), Part::Text(".), ok".into())]
        );
        let wiki = "https://en.wikipedia.org/wiki/Rust_(language)";
        assert_eq!(of(wiki), vec![link(wiki, wiki)]);
        assert_eq!(of(&format!("({wiki}).")), vec![Part::Text("(".into()), link(wiki, wiki), Part::Text(").".into())]);
        assert_eq!(of("a.com:8080/x"), vec![link("a.com:8080/x", "https://a.com:8080/x")]);
        // A site hidden behind the name of another one.
        for plain in ["twitch.tv:x@evil.com/drops", "https://twitch.tv:x@evil.com", "https://twitch.tv@evil.com", "https://twitch.tv\\@evil.com"] {
            assert_eq!(of(plain), vec![Part::Text(plain.into())], "{plain}");
        }
        for plain in ["ok.so", "wait...what", "1.5", "https://", ".com", "a@b.com", "javascript://x.com"] {
            assert_eq!(of(plain), vec![Part::Text(plain.into())], "{plain}");
        }
    }

    #[test]
    fn mention_is_a_whole_word() {
        assert!(mentions("hi @kernoeb!", "kernoeb"));
        assert!(mentions("KERNOEB ok", "kernoeb"));
        assert!(mentions("yo kernoeb", "kernoeb"));
        assert!(!mentions("kernoeb_bot hi", "kernoeb"));
        assert!(!mentions("xkernoeb", "kernoeb"));
        assert!(!mentions("ker", "kernoeb"));
        assert!(!mentions("anything", ""));
        assert!(mentions("é kernoeb", "kernoeb"));
    }

    fn bob() -> ReplyParent {
        ReplyParent { msg_id: "p".into(), user_login: "bob".into(), display_name: "Bob".into(), body: "hello".into(), thread_id: None }
    }

    #[test]
    fn reply_starts_with_the_mention_once() {
        assert_eq!(outgoing_text("  hi ", None).as_deref(), Some("hi"));
        assert_eq!(outgoing_text("   ", Some(&bob())), None);
        assert_eq!(outgoing_text("thanks", Some(&bob())).as_deref(), Some("@bob thanks"));
        assert_eq!(outgoing_text("@Bob thanks", Some(&bob())).as_deref(), Some("@Bob thanks"));
        assert_eq!(outgoing_text("/me waves", Some(&bob())).as_deref(), Some("/me waves"));
    }

    #[test]
    fn duplicates_are_dropped_and_old_ids_forgotten() {
        let mut s = Seen::default();
        assert!(s.first_time("a"));
        assert!(!s.first_time("a"));
        assert!(s.first_time(""));
        assert!(s.first_time(""));
        for i in 0..super::SEEN_MAX {
            assert!(s.first_time(&i.to_string()));
        }
        assert!(s.first_time("a"));
    }

    fn line(id: &str, login: &str, user_id: &str) -> Line {
        Line {
            key: 1,
            id: id.into(),
            name: login.into(),
            login: login.into(),
            user_id: user_id.into(),
            color: None,
            badges: Vec::new(),
            message: "m".into(),
            action: false,
            emotes: Vec::new(),
            reply: None,
            time: String::new(),
            system: false,
            deleted: None,
        }
    }

    #[test]
    fn clears_hit_the_right_lines() {
        let msg = ChatClear { target_msg_id: Some("m1".into()), target_login: Some("ann".into()), ..Default::default() };
        assert_eq!(Deletion::of(&msg), Deletion::Message);
        assert!(line("m1", "ann", "1").hit_by(&msg, Deletion::Message));
        assert!(!line("m2", "ann", "1").hit_by(&msg, Deletion::Message));

        let timeout = ChatClear { target_user_id: Some("1".into()), target_login: Some("ann".into()), ban_duration: Some(60), ..Default::default() };
        assert_eq!(Deletion::of(&timeout), Deletion::Timeout);
        assert!(line("x", "other", "1").hit_by(&timeout, Deletion::Timeout));
        // Our own echo has no user id: the login matches.
        assert!(line("self-1", "ann", "").hit_by(&timeout, Deletion::Timeout));
        assert!(!line("y", "bob", "2").hit_by(&timeout, Deletion::Timeout));

        let ban = ChatClear { target_user_id: Some("1".into()), ..Default::default() };
        assert_eq!(Deletion::of(&ban), Deletion::Ban);

        let all = ChatClear::default();
        assert_eq!(Deletion::of(&all), Deletion::Clear);
        assert!(line("z", "bob", "2").hit_by(&all, Deletion::Clear));
        let mut notice = line("", "", "");
        notice.system = true;
        assert!(!notice.hit_by(&all, Deletion::Clear));
        let mut gone = line("z", "bob", "2");
        gone.deleted = Some(Deletion::Message);
        assert!(!gone.hit_by(&all, Deletion::Clear));
    }

    #[test]
    fn only_live_ids_can_be_replied_to() {
        assert!(line("abc", "a", "1").can_reply());
        assert!(!line("self-3", "a", "").can_reply());
        assert!(!line("", "a", "1").can_reply());
    }

    #[test]
    fn times_follow_the_hour_cycle() {
        assert_eq!(clock(15, 4, HourCycle::H23), "15:04");
        assert_eq!(clock(0, 30, HourCycle::H23), "00:30");
        assert_eq!(clock(15, 4, HourCycle::H12), "03:04 PM");
        assert_eq!(clock(0, 30, HourCycle::H12), "12:30 AM");
        assert_eq!(clock(12, 0, HourCycle::H11), "00:00 PM");
    }

    #[test]
    fn sizes_an_emote_by_its_image() {
        assert_eq!(super::emote_width(56, 56), 24.0);
        assert_eq!(super::emote_width(192, 64), 72.0);
        assert_eq!(super::emote_width(0, 0), 24.0);
        assert_eq!(super::emote_width(1000, 10), 96.0);
    }
}
