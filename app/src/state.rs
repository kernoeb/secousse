//! What every view reads: the grid, the lists, the login. Each field is a
//! signal, so `Ctx` is `Copy` and goes by value into closures.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use nsh_core::prelude::*;
use secousse_core::model::{self, Channel, Me, Video};
use serde::{Deserialize, Serialize};

use crate::history::History;

pub const GRID_MAX_TILES: usize = 4;
/// How often the lists and the stream info refresh, as in the Tauri app.
pub const REFRESH_EVERY: Duration = Duration::from_secs(60);
/// Tries of a first load, 30 s in all: a computer that wakes up opens the app
/// before its network is back.
const FIRST_LOAD_TRIES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    Following,
    #[default]
    Browse,
}

/// What survives a restart: the Tauri app's localStorage keys.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    pub grid_channels: Vec<String>,
    pub focused_index: usize,
    pub active_tab: Tab,
    pub sidebar_open: bool,
    pub chat_open: bool,
    pub volume: f64,
    pub muted: bool,
    /// The height of the quality last picked, -1 for Auto.
    pub preferred_quality_height: i64,
    /// "system", or a language code.
    pub language: String,
    /// Tell when a followed channel goes live. Off until the user asks.
    pub notify_live: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            grid_channels: Vec::new(),
            focused_index: 0,
            active_tab: Tab::Browse,
            sidebar_open: true,
            chat_open: true,
            volume: 1.0,
            muted: false,
            preferred_quality_height: -1,
            language: "system".to_owned(),
            notify_live: false,
        }
    }
}

fn prefs_file() -> std::path::PathBuf {
    secousse_core::data_dir().join("prefs.json")
}

fn load_prefs() -> Prefs {
    let mut p: Prefs = std::fs::read(prefs_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    p.grid_channels.truncate(GRID_MAX_TILES);
    if p.focused_index >= p.grid_channels.len() {
        p.focused_index = 0;
    }
    p
}

fn save_prefs(p: &Prefs) {
    let file = prefs_file();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_vec_pretty(p) {
        Ok(b) => {
            if let Err(e) = std::fs::write(&file, b) {
                log::warn!("cannot save the preferences: {e}");
            }
        }
        Err(e) => log::warn!("cannot save the preferences: {e}"),
    }
}

/// A past broadcast that plays in place of its channel's live.
#[derive(Clone, Debug, PartialEq)]
pub struct Recorded {
    pub video: Video,
    /// Seconds from its start.
    pub from: f64,
}

#[derive(Clone, Copy)]
pub struct Ctx {
    pub prefs: Signal<Prefs>,
    /// The logged-in user. None when logged out or not known yet.
    pub me: Signal<Option<Me>>,
    /// The stored login has been checked: until then `me` is not to be trusted.
    pub auth_resolved: Signal<bool>,
    /// A login is waiting for the browser.
    pub logging_in: Signal<bool>,
    pub followed: Signal<Vec<Channel>>,
    pub followed_loading: Signal<bool>,
    /// The followed lives already seen: the others are worth a notification.
    #[cfg(not(target_os = "android"))]
    seen_lives: Stored<crate::notify::Seen>,
    /// The system refused the notifications the user just asked for.
    #[cfg(not(target_os = "android"))]
    pub notify_refused: Signal<bool>,
    /// The desktop shows the apps' tray icons. Linux's is asked first.
    #[cfg(not(target_os = "android"))]
    pub tray_shows: Signal<bool>,
    /// Started with the session, without the main window, and not settled yet.
    #[cfg(not(target_os = "android"))]
    pub starts_hidden: Signal<bool>,
    pub top: Signal<Vec<Channel>>,
    pub top_loading: Signal<bool>,
    /// The last load of the top streams failed.
    pub top_failed: Signal<bool>,
    /// The list on screen was pulled down, and loads again.
    pub pulled: Signal<bool>,
    /// When the thumbnails were last asked for again, in Unix seconds.
    thumbs_at: Signal<u64>,
    /// The sharp thumbnails already loaded: a list drawn again shows them at once.
    pub thumbs_sharp: Stored<HashSet<String>>,
    /// `get_user_info` of each channel on screen, by login.
    pub info: Signal<HashMap<String, Channel>>,
    /// The rewinds in progress, for the chats: by whether a pop-out plays it,
    /// and channel.
    pub replays: Signal<HashMap<(bool, String), crate::replay::Playing>>,
    /// The past broadcasts that play, by the same key. Not kept after a
    /// restart: the channel is then back to its live.
    pub recorded: Signal<HashMap<(bool, String), Recorded>>,
    /// How far the past broadcasts were watched.
    pub history: Signal<History>,
    /// Stream Together guests by channel id, for the lists.
    pub collabs: Signal<HashMap<String, Vec<model::Guest>>>,
    pub fullscreen: Signal<bool>,
    /// On a phone, the stream is in the corner, over the lists.
    pub mini: Signal<bool>,
    /// The channels open in pop-out windows.
    pub popouts: Signal<Vec<String>>,
    /// The streams sent to the small window over the other apps.
    #[cfg(not(target_os = "android"))]
    pub pip: Signal<crate::pip::Pip>,
    /// The main window is open: a stream can outlive it in a window of its own.
    pub main_open: Signal<bool>,
    pub main_window: Stored<Option<nsh_core::element::desktop::WindowRef>>,
    /// Channels whose info failed and is being read again soon.
    info_retrying: Stored<HashSet<String>>,
    /// The app's: the owner of these signals and of the loads that write them.
    owner: Owner,
    /// The sidebar's width, which slides between open and closed.
    pub sidebar: crate::slide::Slide,
}

/// Twitch's page to sign in, in the browser.
fn open_login() {
    let url = secousse_core::auth::authorize_url();
    #[cfg(target_os = "android")]
    crate::android::browse(url);
    #[cfg(not(target_os = "android"))]
    drop(open_url(url));
}

impl Ctx {
    pub fn new() -> Ctx {
        let prefs = signal(load_prefs());
        let open = prefs.with_untracked(|p| p.sidebar_open);
        // Saved on every change: the user's actions are the only writers.
        effect(move || prefs.with(save_prefs));
        #[cfg(not(target_os = "android"))]
        let hidden = prefs.with_untracked(|p| p.notify_live) && crate::login::maybe_by_session();
        #[cfg(target_os = "android")]
        let hidden = false;
        Ctx {
            prefs,
            me: signal(None),
            auth_resolved: signal(false),
            logging_in: signal(false),
            followed: signal(Vec::new()),
            followed_loading: signal(false),
            #[cfg(not(target_os = "android"))]
            seen_lives: stored(crate::notify::Seen::default()),
            #[cfg(not(target_os = "android"))]
            notify_refused: signal(false),
            #[cfg(not(target_os = "android"))]
            tray_shows: signal(!cfg!(target_os = "linux")),
            #[cfg(not(target_os = "android"))]
            starts_hidden: signal(hidden),
            top: signal(Vec::new()),
            top_loading: signal(false),
            top_failed: signal(false),
            pulled: signal(false),
            thumbs_at: signal(0),
            thumbs_sharp: stored(HashSet::new()),
            info: signal(HashMap::new()),
            replays: signal(HashMap::new()),
            recorded: signal(HashMap::new()),
            history: signal(History::load()),
            collabs: signal(HashMap::new()),
            fullscreen: signal(false),
            mini: signal(false),
            sidebar: crate::slide::Slide::new(crate::sidebar::width(open)),
            popouts: signal(Vec::new()),
            #[cfg(not(target_os = "android"))]
            pip: signal(crate::pip::Pip::default()),
            main_open: signal(!hidden),
            main_window: stored(None),
            info_retrying: stored(HashSet::new()),
            owner: Owner::current(),
        }
    }

    /// Starts `future` under the app's owner. Under a view's, a rebuild of
    /// that view (a dynamic, an effect) would cancel it and leave its loading
    /// flag set.
    pub fn spawn(self, future: impl Future<Output = ()> + 'static) {
        self.owner.run(|| {
            spawn(future);
        });
    }

    pub fn channels(self) -> Vec<String> {
        self.prefs.with(|p| p.grid_channels.clone())
    }

    pub fn channels_now(self) -> Vec<String> {
        self.prefs.with_untracked(|p| p.grid_channels.clone())
    }

    pub fn focused(self) -> Option<String> {
        self.prefs.with(|p| p.grid_channels.get(p.focused_index).cloned())
    }

    pub fn can_add(self) -> bool {
        self.prefs.with(|p| p.grid_channels.len() < GRID_MAX_TILES)
    }

    /// Plays one channel alone, or nothing for the browse page.
    pub fn select(self, login: Option<&str>) {
        self.mini.set(false);
        self.forget_recorded(None);
        self.prefs.update(|p| {
            p.grid_channels = login.map_or_default(|l| vec![l.to_owned()]);
            p.focused_index = 0;
        });
    }

    /// Adds a tile, or focuses it if it is already there. A full grid opens
    /// a pop-out instead.
    pub fn add_to_grid(self, login: &str) {
        let at = self.prefs.with_untracked(|p| p.grid_channels.iter().position(|c| c == login));
        if let Some(i) = at {
            self.prefs.update(|p| p.focused_index = i);
        } else if self.can_add() {
            self.forget_recorded(Some(login));
            self.prefs.update(|p| {
                p.grid_channels.push(login.to_owned());
                p.focused_index = p.grid_channels.len() - 1;
            });
        } else {
            crate::popout::open(self, login);
        }
    }

    /// A past broadcast of `login` was picked in the list: it goes on from
    /// where it was left. The one on screen plays on, unless it is over.
    pub fn pick_video(self, popout: bool, login: &str, video: Video) {
        let same = self.recorded.with_untracked(|r| r.get(&(popout, login.to_owned())).is_some_and(|r| r.video.id == video.id));
        if same {
            crate::seekbar::play_again(login, &video.id);
        } else {
            let from = self.history.with_untracked(|h| h.resume(&video.id, video.length));
            self.play_video(popout, login, video, from);
        }
        // Closed in the small window, its tile waits for a click: this is one.
        #[cfg(not(target_os = "android"))]
        if !popout && self.pip.with_untracked(|p| p.waits(login)) {
            self.pip.update(|p| p.forget(login));
        }
    }

    /// Plays a past broadcast of `login` in its tile, or in its pop-out.
    pub fn play_video(self, popout: bool, login: &str, video: Video, from: f64) {
        let key = (popout, login.to_owned());
        crate::seekbar::forget_place(&key);
        self.recorded.update(|r| {
            r.insert(key, Recorded { video, from });
        });
    }

    /// Back to the channel's live, or to its offline page.
    pub fn leave_video(self, popout: bool, login: &str) {
        let key = (popout, login.to_owned());
        crate::seekbar::forget_place(&key);
        if self.recorded.with_untracked(|r| r.contains_key(&key)) {
            self.recorded.update(|r| {
                r.remove(&key);
            });
        }
    }

    /// The main window leaves the past broadcast of `login`, or all of them.
    /// Not one that plays in the small window.
    fn forget_recorded(self, login: Option<&str>) {
        let gone: Vec<String> = self.recorded.with_untracked(|r| {
            r.keys().filter(|(popout, l)| !popout && login.is_none_or(|x| x == l) && !self.sent_away(l)).map(|(_, l)| l.clone()).collect()
        });
        for l in gone {
            self.leave_video(false, &l);
        }
    }

    /// `login` left its tile for the small window.
    #[allow(unused_variables, reason = "a phone has no such window of ours")]
    fn sent_away(self, login: &str) -> bool {
        #[cfg(not(target_os = "android"))]
        return untracked(|| crate::pip::away(self, login));
        #[cfg(target_os = "android")]
        false
    }

    pub fn remove_tile(self, at: usize) {
        if let Some(login) = self.prefs.with_untracked(|p| p.grid_channels.get(at).cloned()) {
            self.forget_recorded(Some(&login));
        }
        self.prefs.update(|p| {
            if at >= p.grid_channels.len() {
                return;
            }
            p.grid_channels.remove(at);
            let n = p.grid_channels.len();
            if n == 0 || at < p.focused_index {
                p.focused_index = p.focused_index.saturating_sub(1);
            }
            p.focused_index = p.focused_index.min(n.saturating_sub(1));
        });
    }

    pub fn focus(self, at: usize) {
        if self.prefs.with_untracked(|p| p.focused_index != at) {
            self.prefs.update(|p| p.focused_index = at);
        }
    }

    pub fn set_sidebar(self, open: bool) {
        if self.prefs.with_untracked(|p| p.sidebar_open) == open {
            return;
        }
        self.prefs.update(|p| p.sidebar_open = open);
        self.sidebar.to(crate::sidebar::width(open));
    }

    pub fn set_tab(self, tab: Tab) {
        self.pulled.set(false);
        self.prefs.update(|p| p.active_tab = tab);
        if tab == Tab::Browse && self.top.with_untracked(Vec::is_empty) {
            self.load_top(false);
        }
    }

    /// A list pulled down on a phone. Without a user, the login is checked
    /// again: the check at launch may have failed for lack of network.
    #[cfg(target_os = "android")]
    pub fn pull(self) {
        self.pulled.set(true);
        self.renew_thumbs(60);
        match self.prefs.with_untracked(|p| p.active_tab) {
            Tab::Browse => self.load_top(true),
            Tab::Following if self.me.with_untracked(Option::is_some) => self.load_followed(true),
            Tab::Following => self.resolve_login(),
        }
    }

    /// Asks for the thumbnails again once they are `age` seconds old.
    fn renew_thumbs(self, age: u64) {
        let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
        if now.saturating_sub(self.thumbs_at.get_untracked()) >= age {
            self.thumbs_at.set(now);
            self.thumbs_sharp.with(HashSet::clear);
        }
    }

    /// A thumbnail's address. Android keeps a picture in memory for as long as
    /// its address stays the same, and Twitch's never changes.
    pub fn thumb(self, url: &str) -> String {
        if cfg!(target_os = "android") { format!("{url}?t={}", self.thumbs_at.get()) } else { url.to_owned() }
    }

    pub fn load_top(self, refresh: bool) {
        if self.top_loading.get_untracked() {
            return;
        }
        self.renew_thumbs(300);
        if !refresh {
            self.top_loading.set(true);
        }
        self.fetch_top(0);
    }

    fn fetch_top(self, failures: u32) {
        let (top, loading, collabs) = (self.top, self.top_loading, self.collabs);
        self.spawn(async move {
            let res = secousse_core::spawn(async { secousse_core::client().get_top_streams(30).await }).await;
            self.top_failed.set(!matches!(res, Ok(Ok(_))));
            match res {
                Ok(Ok(data)) => {
                    let list = model::top_streams(&data);
                    load_collabs(collabs, &list);
                    top.set(list);
                }
                Ok(Err(e)) => {
                    log::warn!("top streams: {e:#}");
                    // Still loading meanwhile: an empty list would say that nobody is live.
                    if loading.get_untracked() && self.retry_first_load(failures, move |n| self.fetch_top(n)) {
                        return;
                    }
                }
                Err(e) => log::warn!("top streams: {e}"),
            }
            loading.set(false);
            self.pulled.set(false);
        });
    }

    /// Runs `again` a little later, unless the load failed too many times.
    fn retry_first_load(self, failures: u32, again: impl FnOnce(u32) + 'static) -> bool {
        let retry = failures + 1 < FIRST_LOAD_TRIES;
        if retry {
            self.owner.run(|| {
                set_timeout(info_backoff(failures), move || again(failures + 1));
            });
        }
        retry
    }

    /// The followed list is not known yet: the login is being checked, or the
    /// list loads.
    pub fn followed_pending(self) -> bool {
        !self.auth_resolved.get() || self.followed_loading.get()
    }

    pub fn load_followed(self, refresh: bool) {
        let Some(me) = self.me.get_untracked() else {
            self.followed.set(Vec::new());
            self.pulled.set(false);
            return;
        };
        self.renew_thumbs(300);
        if !refresh {
            self.followed_loading.set(true);
        }
        let (followed, loading, collabs) = (self.followed, self.followed_loading, self.collabs);
        self.spawn(async move {
            let user = me.id.clone();
            let res = secousse_core::spawn(async move { secousse_core::client().get_followed_channels(&user).await }).await;
            match res {
                Ok(Ok(data)) => {
                    let list = model::followed(&data);
                    load_collabs(collabs, &list);
                    #[cfg(not(target_os = "android"))]
                    self.tell_new_lives(&me.id, &list);
                    followed.set(list);
                }
                // As `useAuth`: a failed load empties the list. A failed refresh keeps it.
                Ok(Err(e)) => {
                    log::warn!("followed channels: {e:#}");
                    if !refresh {
                        followed.set(Vec::new());
                    }
                }
                Err(e) => {
                    log::warn!("followed channels: {e}");
                    if !refresh {
                        followed.set(Vec::new());
                    }
                }
            }
            loading.set(false);
            self.pulled.set(false);
        });
    }

    /// Notifies of the channels that went live since the last list, but for
    /// those already on screen.
    #[cfg(not(target_os = "android"))]
    fn tell_new_lives(self, user: &str, list: &[Channel]) {
        // Logged out while the list was loading.
        if !self.me.with_untracked(|me| me.as_ref().is_some_and(|m| m.id == user)) {
            return;
        }
        let news = self.seen_lives.with(|s| s.news(user, list, crate::time::now_ms()));
        if !self.prefs.with_untracked(|p| p.notify_live) {
            return;
        }
        // The grid is kept without the main window, but shows nothing then.
        let main = self.main_open.get_untracked();
        let shown = |login: &str| {
            (main && self.on_screen(login)) || self.popouts.with_untracked(|p| p.iter().any(|c| c == login)) || self.pip.with_untracked(|p| p.watched(None) == Some(login))
        };
        for ch in news.iter().filter(|c| !shown(&c.login)) {
            crate::notify::live(self, ch);
        }
    }

    /// Reads who the stored login belongs to, then their followed channels.
    pub fn resolve_login(self) {
        self.check_login(0);
    }

    fn check_login(self, failures: u32) {
        let (me, resolved) = (self.me, self.auth_resolved);
        self.spawn(async move {
            // Not on the window's thread: a locked keyring waits for its password.
            let found = if secousse_core::spawn(async { secousse_core::is_logged_in() }).await.unwrap_or(false) {
                match secousse_core::spawn(async { secousse_core::client().get_self_info().await }).await {
                    Ok(Ok(data)) => model::me(&data),
                    Ok(Err(e)) => {
                        // Only a refused token is forgotten: a network error at
                        // launch must not log the user out for good.
                        if format!("{e:#}").starts_with("Helix API error 401") {
                            log::info!("stored login is invalid, clearing it: {e:#}");
                            secousse_core::set_token(None);
                        } else {
                            log::warn!("cannot check the stored login: {e:#}");
                            if self.retry_first_load(failures, move |n| self.check_login(n)) {
                                return;
                            }
                        }
                        None
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            // Together: between them, a list would show as empty for an instant.
            batch(|| {
                me.set(found);
                resolved.set(true);
                self.load_followed(false);
            });
        });
    }

    pub fn login(self) {
        // The server still waits: a closed tab must not leave the button dead.
        if self.logging_in.get_untracked() {
            open_login();
            return;
        }
        self.logging_in.set(true);
        let logging_in = self.logging_in;
        self.spawn(async move {
            let waiting = secousse_core::spawn(secousse_core::auth::catch_token());
            // The server listens before the browser comes back to it.
            open_login();
            match waiting.await {
                Ok(Ok(token)) => {
                    if let Err(e) = secousse_core::spawn(async move { secousse_core::set_token(Some(token)) }).await {
                        log::warn!("login: {e}");
                    }
                    logging_in.set(false);
                    self.auth_resolved.set(false);
                    #[cfg(target_os = "android")]
                    crate::android::come_back().await;
                    self.resolve_login();
                }
                Ok(Err(e)) => log::warn!("login: {e:#}"),
                Err(e) => log::warn!("login: {e}"),
            }
            logging_in.set(false);
        });
    }

    pub fn logout(self) {
        secousse_core::set_token(None);
        self.me.set(None);
        self.followed.set(Vec::new());
    }

    /// Reads one channel's info now. The minute tick reads it again while it
    /// is on screen.
    pub fn load_info(self, login: &str) {
        self.fetch_info(login.to_owned(), None);
    }

    /// `failures` counts the failed reads of a retry chain, `None` outside one.
    /// Until a read succeeds the player cannot tell live from offline, so a
    /// failure is retried after 2, 4, 8... seconds, up to a minute, as `useUserInfo`.
    fn fetch_info(self, login: String, failures: Option<u32>) {
        let info = self.info;
        self.spawn(async move {
            let l = login.clone();
            let res = secousse_core::spawn(async move { secousse_core::client().get_user_info(&l).await }).await;
            let error = match res {
                Ok(Ok(data)) => {
                    if let Some(c) = data.get("user").and_then(model::channel) {
                        info.update(|m| {
                            m.insert(login.clone(), c);
                        });
                    }
                    None
                }
                Ok(Err(e)) => Some(format!("{e:#}")),
                Err(e) => Some(e.to_string()),
            };
            let Some(e) = error else {
                self.info_retrying.with(|r| r.remove(&login));
                return;
            };
            log::warn!("info of {login}: {e}");
            // A failure outside the chain leaves the retries to it.
            if failures.is_none() && self.info_retrying.with(|r| r.contains(&login)) {
                return;
            }
            if !self.on_screen(&login) {
                self.info_retrying.with(|r| r.remove(&login));
                return;
            }
            self.info_retrying.with(|r| r.insert(login.clone()));
            let n = failures.unwrap_or(0);
            self.owner.run(|| {
                set_timeout(info_backoff(n), move || self.fetch_info(login, Some(n + 1)));
            });
        });
    }

    fn on_screen(self, login: &str) -> bool {
        if self.sent_away(login) {
            return true;
        }
        self.prefs.with_untracked(|p| p.grid_channels.iter().any(|c| c == login)) || self.popouts.with_untracked(|p| p.iter().any(|c| c == login))
    }

    fn refresh_main(self, tab: Tab) {
        if tab == Tab::Browse {
            self.load_top(true);
        }
        for ch in self.channels_now() {
            self.load_info(&ch);
        }
    }

    /// Starts the work that runs on its own: the first loads, the refreshes.
    pub fn start(self) {
        if let Some(demo) = crate::demo::get() {
            let list = demo.channels();
            self.me.set(demo.me());
            self.auth_resolved.set(true);
            self.info.set(list.iter().map(|c| (c.login.clone(), c.clone())).collect());
            self.top.set(list.clone());
            self.followed.set(list);
            return;
        }
        self.resolve_login();
        self.load_top(false);
        for ch in self.channels() {
            self.load_info(&ch);
        }
        set_interval(REFRESH_EVERY, move || {
            let (tab, notify) = self.prefs.with_untracked(|p| (p.active_tab, p.notify_live));
            if (tab == Tab::Following || notify) && self.me.with_untracked(Option::is_some) {
                self.load_followed(true);
            }
            // The rest shows in the main window only.
            if self.main_open.get_untracked() {
                self.refresh_main(tab);
            }
        });
        // Opened again, it shows what is live now.
        let was_open = stored(true);
        effect(move || {
            let open = self.main_open.get();
            if open && !was_open.replace(open) {
                untracked(|| self.refresh_main(self.prefs.with_untracked(|p| p.active_tab)));
            }
            was_open.replace(open);
        });
        set_interval(REFRESH_EVERY, move || self.report_watch());
        // A channel new to the grid gets its info at once.
        let seen = std::rc::Rc::new(std::cell::RefCell::new(self.channels()));
        effect(move || {
            let now = self.channels();
            let mut seen = seen.borrow_mut();
            for ch in now.iter().filter(|c| !seen.contains(c)) {
                untracked(|| self.load_info(ch));
            }
            *seen = now;
        });
    }
}

impl Ctx {
    /// Tells Twitch a minute of the focused channel was watched, as the
    /// Tauri app's spade loop does every 60 s.
    fn report_watch(self) {
        // No tile plays without the main window.
        let focused = self.prefs.with_untracked(|p| p.grid_channels.get(p.focused_index).cloned()).filter(|_| self.main_open.get_untracked());
        #[cfg(not(target_os = "android"))]
        let focused = self.pip.with_untracked(|p| p.watched(focused.as_deref()).map(str::to_owned));
        // A past broadcast is not the live.
        let focused = focused.filter(|l| !self.recorded.with_untracked(|r| r.contains_key(&(false, l.clone()))));
        let target = self.me.with_untracked(|me| self.info.with_untracked(|i| watch_target(me.as_ref(), focused.as_deref(), i)));
        let Some(w) = target else { return };
        secousse_core::spawn(async move {
            let client = secousse_core::client();
            if !client.is_authenticated() {
                return;
            }
            if let Err(e) = client.send_spade_event(&w.channel_login, &w.channel_id, &w.stream_id, &w.user_id).await {
                log::warn!("watch report for {}: {e:#}", w.channel_login);
            }
        });
    }
}

/// The wait after `failures` failed reads: 2 s, doubled each time, up to a minute.
pub fn info_backoff(failures: u32) -> Duration {
    let secs = 2_u64.saturating_mul(2_u64.saturating_pow(failures));
    Duration::from_secs(secs).min(REFRESH_EVERY)
}

/// What the Tauri app's `update_watch_state` carries.
#[derive(Debug, PartialEq)]
pub struct Watch {
    pub channel_login: String,
    pub channel_id: String,
    pub stream_id: String,
    pub user_id: String,
}

/// The focused channel, while logged in and while it is live.
pub fn watch_target(me: Option<&Me>, focused: Option<&str>, info: &HashMap<String, Channel>) -> Option<Watch> {
    let me = me.filter(|m| !m.id.is_empty())?;
    let ch = info.get(focused?)?;
    let stream = ch.stream.as_ref().filter(|s| !s.id.is_empty())?;
    (!ch.id.is_empty()).then(|| Watch {
        channel_login: ch.login.clone(),
        channel_id: ch.id.clone(),
        stream_id: stream.id.clone(),
        user_id: me.id.clone(),
    })
}

/// Stream Together sessions of the channels in a list, read anonymously.
fn load_collabs(collabs: Signal<HashMap<String, Vec<model::Guest>>>, list: &[Channel]) {
    let ids: Vec<String> = list.iter().map(|c| c.id.clone()).filter(|id| !id.is_empty()).collect();
    // One request takes 100 channels at most.
    for ids in ids.chunks(100).map(<[String]>::to_vec) {
        spawn(async move {
            let asked = ids.clone();
            let res = secousse_core::spawn(async move { secousse_core::client().get_collaborations(ids).await }).await;
            if let Ok(Ok(data)) = res {
                let found = model::collaborations(&data);
                // A session that ended is missing from the answer: drop it.
                collabs.update(|m| {
                    m.retain(|id, _| !asked.contains(id));
                    m.extend(found);
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(live: bool) -> Channel {
        Channel {
            id: "42".to_owned(),
            login: "zerator".to_owned(),
            stream: live.then(|| model::Stream { id: "777".to_owned(), ..Default::default() }),
            ..Default::default()
        }
    }

    fn me() -> Me {
        Me { id: "9".to_owned(), ..Default::default() }
    }

    #[test]
    fn info_retries_back_off_to_a_minute() {
        let secs: Vec<u64> = (0..7).map(|n| info_backoff(n).as_secs()).collect();
        assert_eq!(secs, [2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(info_backoff(200), REFRESH_EVERY);
    }

    #[test]
    fn watch_needs_a_login_and_a_live_focused_channel() {
        let focused = Some("zerator");
        let live = HashMap::from([("zerator".to_owned(), channel(true))]);
        let offline = HashMap::from([("zerator".to_owned(), channel(false))]);
        let want = Watch {
            channel_login: "zerator".to_owned(),
            channel_id: "42".to_owned(),
            stream_id: "777".to_owned(),
            user_id: "9".to_owned(),
        };
        assert_eq!(watch_target(Some(&me()), focused, &live), Some(want));
        assert_eq!(watch_target(None, focused, &live), None);
        assert_eq!(watch_target(Some(&me()), focused, &offline), None);
        assert_eq!(watch_target(Some(&me()), None, &live), None);
        assert_eq!(watch_target(Some(&me()), Some("other"), &live), None);
    }
}
