//! A stream that changes window without a reload: the player that opens in the
//! other window takes the picture, the sound and the feed of the first one.

use std::cell::RefCell;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{Av, Events, out};

/// How long the stream waits for its new window, playing.
pub(super) const WAIT: Duration = Duration::from_secs(3);

/// The channels about to move. The interface sets them from its own thread.
static NEXT: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// A player on screen that can move.
struct Live {
    channel: String,
    player: u64,
    parts: Parts,
}

pub(super) struct Parts {
    pub(super) picture: out::Picture,
    pub(super) av: Arc<Av>,
    pub(super) events: Events,
}

thread_local! {
    /// The native views live on the main thread, and so does this.
    static LIVE: RefCell<Vec<Live>> = const { RefCell::new(Vec::new()) };
}

/// The next player to open on `channel` takes over its stream.
pub fn announce(channel: &str) {
    let mut next = NEXT.lock().unwrap_or_else(PoisonError::into_inner);
    next.retain(|(c, at)| c != channel && at.elapsed() < WAIT);
    next.push((channel.to_owned(), Instant::now()));
}

/// Whether the stream of `player` is about to move.
pub(super) fn leaves(player: u64) -> bool {
    let next = NEXT.lock().unwrap_or_else(PoisonError::into_inner);
    LIVE.with(|l| l.borrow().iter().any(|x| x.player == player && next.iter().any(|(c, at)| *c == x.channel && at.elapsed() < WAIT)))
}

pub(super) fn register(channel: &str, player: u64, parts: Parts) {
    forget(player);
    LIVE.with(|l| l.borrow_mut().push(Live { channel: channel.to_owned(), player, parts }));
}

pub(super) fn forget(player: u64) {
    // Dropped once the list is free again.
    let gone: Vec<Live> = LIVE.with(|l| l.borrow_mut().extract_if(.., |x| x.player == player).collect());
    drop(gone);
}

/// `channel`'s stream, if it was announced. The player that takes it registers
/// again, unless it cannot move (a pop-out's).
pub(super) fn take(channel: &str) -> Option<Parts> {
    let (_, at) = {
        let mut next = NEXT.lock().unwrap_or_else(PoisonError::into_inner);
        let i = next.iter().position(|(c, _)| c == channel)?;
        next.swap_remove(i)
    };
    if at.elapsed() >= WAIT {
        return None;
    }
    LIVE.with(|l| {
        let mut l = l.borrow_mut();
        let i = l.iter().position(|x| x.channel == channel)?;
        Some(l.swap_remove(i).parts)
    })
}

/// Ends a stream whose new window never came.
pub(super) fn stop_if_left(player: u64) {
    let av = LIVE.with(|l| l.borrow().iter().find(|x| x.player == player).map(|x| x.parts.av.clone()));
    if let Some(av) = av {
        forget(player);
        super::stop(&av);
    }
}
