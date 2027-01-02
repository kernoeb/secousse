//! Tells the user that a followed channel went live, if they turned it on
//! (`Prefs::notify_live`). Only while the app runs: nothing of it stays behind.

use std::collections::HashMap;

use nsh_core::element::{next_notification_press, request_notification_permission, show_notification};
use nsh_core::notifications::{Notification, NotificationPermission};
use secousse_core::model::Channel;

use crate::i18n::tf;
use crate::state::{Ctx, GRID_MAX_TILES};
use crate::time::parse_iso_ms;

/// A live older than this is no news: the computer slept, the app just opened
/// or the channel was just followed. Twitch lists a live some minutes late.
const NEWS_MS: f64 = 10.0 * 60_000.0;
/// What a notification's id starts with, the channel's login after it.
const ID: &str = "live:";

/// The lives already seen in one user's followed list.
#[derive(Default)]
pub struct Seen {
    user: String,
    /// By channel id: its last live, and when the list last had it.
    lives: HashMap<String, (String, f64)>,
}

impl Seen {
    /// The channels of `list` that just went live. The first list of a user
    /// gives none: they see it as they open the app.
    pub fn news(&mut self, user: &str, list: &[Channel], now: f64) -> Vec<Channel> {
        let first = self.user != user;
        if first {
            user.clone_into(&mut self.user);
            self.lives.clear();
        }
        let mut news = Vec::new();
        for ch in list {
            let Some(s) = ch.stream.as_ref().filter(|s| !s.id.is_empty()) else { continue };
            let before = self.lives.insert(ch.id.clone(), (s.id.clone(), now));
            // A live that drops and starts again at once is another for Twitch.
            let known = before.is_some_and(|(id, at)| id == s.id || now - at < NEWS_MS);
            let recent = parse_iso_ms(&s.started_at).is_some_and(|at| now - at < NEWS_MS);
            if !first && !known && recent {
                news.push(ch.clone());
            }
        }
        news
    }
}

/// Shows that `ch` is live.
pub fn live(ctx: Ctx, ch: &Channel) {
    let (title, game) = ch.stream.as_ref().map_or_default(|s| (s.title.trim(), s.game.as_str()));
    let body = [title, game].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    let shown = Notification::new(format!("{ID}{}", ch.login), tf("notify.live", &[("name", &ch.display_name)]), body).icon(ch.avatar.clone());
    let login = ch.login.clone();
    ctx.spawn(async move {
        let taken = show_notification(shown).await;
        // Blocked in the system's settings since: the menu says it.
        ctx.notify_refused.set(!taken);
        log::info!("notification: {login} is live{}", if taken { "" } else { ", refused by the system" });
    });
}

/// Turns the notifications on, once the system allows them, or off.
pub fn toggle(ctx: Ctx) {
    ctx.notify_refused.set(false);
    if ctx.prefs.with_untracked(|p| p.notify_live) {
        ctx.prefs.update(|p| p.notify_live = false);
        return;
    }
    ctx.spawn(async move {
        let allowed = request_notification_permission().await;
        if allowed == NotificationPermission::Granted {
            ctx.prefs.update(|p| p.notify_live = true);
        } else {
            log::warn!("notifications: {}", allowed.as_str());
            ctx.notify_refused.set(true);
        }
    });
}

/// Plays the channel of each notification pressed, the one that started the
/// app included.
pub fn listen(ctx: Ctx) {
    ctx.spawn(async move {
        loop {
            let press = next_notification_press().await;
            let Some(login) = press.id.strip_prefix(ID) else { continue };
            let tiles = ctx.channels_now();
            let tiled = tiles.iter().any(|t| t == login);
            // In its pop-out already, or in a new one when the grid is full:
            // the main window must not come over it.
            if !tiled && (tiles.len() >= GRID_MAX_TILES || ctx.popouts.with_untracked(|p| p.iter().any(|c| c == login))) {
                crate::popout::open(ctx, login);
                continue;
            }
            // A stream can outlive the main window in one of its own.
            ctx.main_open.set(true);
            // Several other streams stay: it joins them.
            if tiled || tiles.len() > 1 {
                ctx.add_to_grid(login);
            } else {
                ctx.select(Some(login));
            }
            if let Some(w) = ctx.main_window.get() {
                w.restore();
                w.focus();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use secousse_core::model::{Channel, Stream};

    use super::Seen;

    /// 2026-12-20T19:06:00Z, when the lives of these tests start.
    const START: f64 = 1_797_793_560_000.0;
    const MINUTE: f64 = 60_000.0;

    fn live(channel: &str, stream: &str) -> Channel {
        let s = Stream { id: stream.to_owned(), started_at: "2026-12-20T19:06:00Z".to_owned(), ..Default::default() };
        Channel { id: channel.to_owned(), login: channel.to_owned(), stream: Some(s), ..Default::default() }
    }

    fn logins(news: &[Channel]) -> Vec<&str> {
        news.iter().map(|c| c.login.as_str()).collect()
    }

    #[test]
    fn only_a_new_live_is_news_and_once() {
        let mut seen = Seen::default();
        let (a, b) = (live("a", "1"), live("b", "2"));
        assert!(seen.news("me", std::slice::from_ref(&a), START + MINUTE).is_empty(), "the first list");
        assert_eq!(logins(&seen.news("me", &[a.clone(), b.clone()], START + 2.0 * MINUTE)), ["b"]);
        assert!(seen.news("me", &[a.clone(), b.clone()], START + 3.0 * MINUTE).is_empty());
        // Twitch leaves one out for a while.
        assert!(seen.news("me", &[a.clone()], START + 4.0 * MINUTE).is_empty());
        assert!(seen.news("me", &[a, b], START + 5.0 * MINUTE).is_empty());
    }

    #[test]
    fn an_old_live_is_no_news() {
        let mut seen = Seen::default();
        assert!(seen.news("me", &[], START).is_empty());
        assert!(seen.news("me", &[live("a", "1")], START + 30.0 * MINUTE).is_empty());
    }

    #[test]
    fn a_live_that_starts_again_is_no_news() {
        let mut seen = Seen::default();
        assert!(seen.news("me", &[live("a", "1")], START - MINUTE).is_empty());
        assert!(seen.news("me", &[live("a", "2")], START + MINUTE).is_empty());
        // Hours after the last one, it is.
        let mut seen = Seen::default();
        assert!(seen.news("me", &[live("a", "1")], START - 600.0 * MINUTE).is_empty());
        assert_eq!(logins(&seen.news("me", &[live("a", "2")], START + MINUTE)), ["a"]);
    }

    #[test]
    fn another_user_starts_over() {
        let mut seen = Seen::default();
        assert!(seen.news("me", &[], START).is_empty());
        assert!(seen.news("you", &[live("a", "1")], START + MINUTE).is_empty());
    }
}
