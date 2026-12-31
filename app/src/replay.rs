//! What a rewound stream's chat still has to load and to show: the VOD's
//! messages, each kept until the video reaches it.

use std::collections::VecDeque;

use secousse_core::vod_chat::{VodChatPage, VodMessage};

use crate::chat::Seen;

/// Messages from just before the seek, so the list does not start empty.
const CONTEXT: f64 = 10.0;
/// How far past the video messages are loaded, seconds.
const AHEAD: f64 = 30.0;
/// The wait after an error, or once the VOD has no later message yet.
const PAUSE_MS: f64 = 5000.0;

/// A rewind in progress, as its player tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Playing {
    /// The player's id: only it takes its own entry away.
    pub player: u64,
    pub vod: String,
    /// Changes with each seek.
    pub seq: u64,
    /// Seconds from the VOD's start.
    pub at: f64,
}

#[derive(Default)]
pub struct Feed {
    /// The VOD time the next page is asked from.
    next: i64,
    waiting: VecDeque<VodMessage>,
    seen: Seen,
    loading: bool,
    /// No request before this time (Unix ms).
    not_before: f64,
}

impl Feed {
    pub fn new(at: f64) -> Feed {
        #[allow(clippy::cast_possible_truncation, reason = "seconds in a video")]
        let next = (at - CONTEXT).max(0.0) as i64;
        Feed { next, ..Feed::default() }
    }

    /// The page to ask for now, if any. Its answer goes to [`Feed::loaded`] or
    /// [`Feed::failed`]: none other is asked for until then.
    #[allow(clippy::cast_precision_loss, reason = "seconds in a video")]
    pub fn ask(&mut self, at: f64, now_ms: f64) -> Option<i64> {
        if self.loading || now_ms < self.not_before || self.next as f64 > at + AHEAD {
            return None;
        }
        self.loading = true;
        Some(self.next)
    }

    pub fn loaded(&mut self, page: VodChatPage, now_ms: f64) {
        self.loading = false;
        let last = page.messages.last().map(|m| m.offset);
        for m in page.messages {
            if self.seen.first_time(&m.message.id) {
                self.waiting.push_back(m);
            }
        }
        if page.more {
            // One second can hold more than a page, which always starts at
            // the same message: go past it.
            self.next = last.unwrap_or(0).max(self.next + 1);
        } else {
            self.next = last.unwrap_or(0).max(self.next);
            self.not_before = now_ms + PAUSE_MS;
        }
    }

    pub fn failed(&mut self, now_ms: f64) {
        self.loading = false;
        self.not_before = now_ms + PAUSE_MS;
    }

    /// The messages the video has reached, oldest first.
    #[allow(clippy::cast_precision_loss, reason = "seconds in a video")]
    pub fn due(&mut self, at: f64) -> Vec<VodMessage> {
        let n = self.waiting.iter().take_while(|m| m.offset as f64 <= at).count();
        self.waiting.drain(..n).collect()
    }
}

#[cfg(test)]
mod tests {
    use secousse_core::ChatMessage;
    use secousse_core::vod_chat::{VodChatPage, VodMessage};

    use super::Feed;

    fn page(offsets: &[i64], more: bool) -> VodChatPage {
        let message = |o: i64| VodMessage {
            offset: o,
            sent_at: String::new(),
            message: ChatMessage {
                id: format!("m{o}"),
                user: String::new(),
                login: String::new(),
                user_id: String::new(),
                message: String::new(),
                action: false,
                color: None,
                badges: Vec::new(),
                emotes: Vec::new(),
                reply: None,
                channel: String::new(),
            },
        };
        VodChatPage { messages: offsets.iter().map(|o| message(*o)).collect(), more }
    }

    fn offsets(v: &[VodMessage]) -> Vec<i64> {
        v.iter().map(|m| m.offset).collect()
    }

    #[test]
    fn shows_each_message_once_when_the_video_reaches_it() {
        let mut f = Feed::new(100.0);
        assert_eq!(f.ask(100.0, 0.0), Some(90));
        assert_eq!(f.ask(100.0, 0.0), None, "one request at a time");
        f.loaded(page(&[80, 95, 101, 110], true), 0.0);
        assert_eq!(offsets(&f.due(100.0)), [80, 95]);
        assert_eq!(f.ask(100.0, 0.0), Some(110));
        f.loaded(page(&[101, 110, 131], true), 0.0);
        assert_eq!(f.ask(100.0, 0.0), None, "enough ahead");
        assert_eq!(offsets(&f.due(110.5)), [101, 110]);
        assert_eq!(offsets(&f.due(131.0)), [131]);
    }

    #[test]
    fn goes_past_a_second_fuller_than_a_page() {
        let mut f = Feed::new(60.0);
        assert_eq!(f.ask(60.0, 0.0), Some(50));
        f.loaded(page(&[49, 50], true), 0.0);
        assert_eq!(f.ask(60.0, 0.0), Some(51));
    }

    #[test]
    fn waits_at_the_end_and_after_an_error() {
        let mut f = Feed::new(60.0);
        f.ask(60.0, 0.0);
        f.loaded(page(&[55], false), 0.0);
        assert_eq!(f.ask(60.0, 4000.0), None);
        assert_eq!(f.ask(60.0, 5000.0), Some(55), "a message can still come in that second");
        f.failed(5000.0);
        assert_eq!(f.ask(60.0, 9000.0), None);
        assert_eq!(f.ask(60.0, 10_000.0), Some(55));
    }
}
