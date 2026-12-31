//! A stream that changes window without a reload: the player that opens in the
//! other window takes the picture, the sound and the feed of the first one.

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError, Weak};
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
    picture: out::Picture,
    /// Weak: the player keeps its stream, and stops it.
    av: Weak<Av>,
    events: Events,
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

pub(super) fn register(channel: &str, player: u64, picture: out::Picture, av: &Arc<Av>, events: Events) {
    let live = Live { channel: channel.to_owned(), player, picture, av: Arc::downgrade(av), events };
    // Dropped once the list is free again.
    let gone: Vec<Live> = LIVE.with(|l| {
        let mut l = l.borrow_mut();
        let gone = l.extract_if(.., |x| x.player == player || x.av.strong_count() == 0).collect();
        l.push(live);
        gone
    });
    drop(gone);
}

/// Lets go of `player`'s picture. On the main thread only.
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
        let i = l.iter().position(|x| x.channel == channel && x.av.upgrade().is_some_and(|av| av.alive.load(Ordering::SeqCst)))?;
        let Live { picture, av, events, .. } = l.swap_remove(i);
        Some(Parts { picture, av: av.upgrade()?, events })
    })
}
