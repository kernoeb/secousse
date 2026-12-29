//! The conversations of a channel's chat: a reply, what it answers, and the
//! rest of its thread. Kept apart from the chat's lines, which a busy channel
//! drops within minutes.

use std::collections::VecDeque;
use std::rc::Rc;

use secousse_core::{ChatClear, ReplyParent};

use crate::chat::{Deletion, Line, next_key};

/// As many as the chat has lines: each line shown keeps its thread.
const MAX_THREADS: usize = 300;
const MAX_LINES: usize = 100;

#[derive(Clone)]
pub struct Thread {
    /// The id of the message that began it.
    pub root: String,
    /// Oldest first.
    pub lines: Vec<Rc<Line>>,
}

impl Thread {
    fn new(root: &str) -> Thread {
        Thread { root: root.to_owned(), lines: Vec::new() }
    }

    /// The thread of `line` alone: the message it answers, then itself.
    pub fn of(line: &Rc<Line>) -> Option<Thread> {
        let mut t = Thread::new(line.thread_root()?);
        t.add(line, &VecDeque::new());
        Some(t)
    }

    fn holds(&self, id: &str) -> bool {
        self.lines.iter().any(|l| l.id == id)
    }

    /// Whether the message that began it is known: not when it was sent
    /// before the chat was opened, unless a reply quotes it.
    pub fn has_start(&self) -> bool {
        self.lines.first().is_some_and(|l| l.id == self.root)
    }

    fn add(&mut self, line: &Rc<Line>, recent: &VecDeque<Rc<Line>>) {
        let Some(parent) = &line.reply else { return };
        let seen = |id: &str| recent.iter().find(|l| l.id == id).cloned();
        if !self.has_start()
            && let Some(first) = seen(&self.root)
        {
            self.lines.insert(0, first);
        }
        if !self.holds(&parent.msg_id) {
            // Older than all that was seen here: Twitch quotes it in full.
            let at = usize::from(self.has_start() && parent.msg_id != self.root);
            let quoted = seen(&parent.msg_id).unwrap_or_else(|| Rc::new(quoted(parent)));
            self.lines.insert(at, quoted);
        }
        self.lines.push(line.clone());
        if self.lines.len() > MAX_LINES {
            // The first one stays: it says what the thread is about.
            self.lines.remove(1);
        }
    }
}

/// A message known only from a reply to it: no time, colour nor badges.
fn quoted(r: &ReplyParent) -> Line {
    Line {
        key: next_key(),
        id: r.msg_id.clone(),
        name: r.display_name.clone(),
        login: r.user_login.clone(),
        user_id: String::new(),
        color: None,
        badges: Vec::new(),
        message: r.body.clone(),
        action: false,
        emotes: Vec::new(),
        reply: None,
        time: String::new(),
        system: false,
        deleted: None,
    }
}

/// A thread compared by identity: it is replaced when it changes, so what
/// shows it is drawn again only then.
#[derive(Clone)]
pub struct Same(pub Rc<Thread>);

impl PartialEq for Same {
    fn eq(&self, other: &Same) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// A channel's threads, the last one answered at the end.
#[derive(Clone, Default, PartialEq)]
pub struct Threads(VecDeque<Same>);

impl Threads {
    pub fn get(&self, root: &str) -> Option<&Rc<Thread>> {
        self.0.iter().map(|Same(t)| t).find(|t| t.root == root)
    }

    /// Files `line` if it is a reply. `recent` are the chat's lines before it.
    pub fn record(&mut self, line: &Rc<Line>, recent: &VecDeque<Rc<Line>>) {
        let Some(root) = line.thread_root() else { return };
        let at = self.0.iter().position(|Same(t)| t.root == root);
        let mut thread = at.and_then(|i| self.0.remove(i)).map_or_else(|| Rc::new(Thread::new(root)), |Same(t)| t);
        // A new value for whoever holds the old one.
        Rc::make_mut(&mut thread).add(line, recent);
        self.0.push_back(Same(thread));
        if self.0.len() > MAX_THREADS {
            self.0.pop_front();
        }
    }

    /// Whether `clear` removes a message of a thread.
    pub fn hit_by(&self, clear: &ChatClear, kind: Deletion) -> bool {
        self.0.iter().flat_map(|Same(t)| &t.lines).any(|l| l.hit_by(clear, kind))
    }

    pub fn clear(&mut self, clear: &ChatClear, kind: Deletion) {
        for Same(t) in self.0.iter_mut().filter(|Same(t)| t.lines.iter().any(|l| l.hit_by(clear, kind))) {
            for l in Rc::make_mut(t).lines.iter_mut().filter(|l| l.hit_by(clear, kind)) {
                let mut gone = Line::clone(l);
                gone.deleted = Some(kind);
                *l = Rc::new(gone);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::rc::Rc;

    use secousse_core::{ChatClear, ReplyParent};

    use super::{Line, MAX_LINES, MAX_THREADS, Thread, Threads, quoted};
    use crate::chat::Deletion;

    fn parent(id: &str, root: Option<&str>) -> ReplyParent {
        ReplyParent {
            msg_id: id.into(),
            user_login: format!("user-{id}"),
            display_name: format!("User-{id}"),
            body: format!("all of {id}"),
            thread_id: root.map(Into::into),
        }
    }

    fn line(id: &str, reply: Option<ReplyParent>) -> Rc<Line> {
        Rc::new(Line { reply, ..quoted(&parent(id, None)) })
    }

    fn ids(t: &Thread) -> Vec<&str> {
        t.lines.iter().map(|l| l.id.as_str()).collect()
    }

    #[test]
    fn a_thread_keeps_what_the_chat_dropped() {
        let mut threads = Threads::default();
        let recent = VecDeque::from([line("a", None)]);
        threads.record(&line("b", Some(parent("a", Some("a")))), &recent);
        // "a" and "b" have left the chat; "c" answers "b".
        threads.record(&line("c", Some(parent("b", Some("a")))), &VecDeque::new());
        let t = threads.get("a").unwrap();
        assert_eq!(ids(t), ["a", "b", "c"]);
        assert!(t.has_start());
    }

    #[test]
    fn plain_messages_make_no_thread() {
        let mut threads = Threads::default();
        threads.record(&line("a", None), &VecDeque::new());
        assert!(threads.get("a").is_none());
        assert!(Thread::of(&line("a", None)).is_none());
    }

    #[test]
    fn an_unseen_parent_is_shown_from_its_quote() {
        let mut threads = Threads::default();
        threads.record(&line("c", Some(parent("b", Some("a")))), &VecDeque::new());
        let t = threads.get("a").unwrap();
        assert_eq!(ids(t), ["b", "c"]);
        assert_eq!(t.lines[0].message, "all of b");
        assert!(!t.has_start());
        // A later reply quotes the first message: it goes on top.
        threads.record(&line("d", Some(parent("a", Some("a")))), &VecDeque::new());
        let t = threads.get("a").unwrap();
        assert_eq!(ids(t), ["a", "b", "c", "d"]);
        assert!(t.has_start());
    }

    #[test]
    fn a_reply_without_a_thread_tag_starts_at_its_parent() {
        assert_eq!(ids(&Thread::of(&line("b", Some(parent("a", None)))).unwrap()), ["a", "b"]);
    }

    #[test]
    fn deletions_reach_threads() {
        let mut threads = Threads::default();
        threads.record(&line("b", Some(parent("a", None))), &VecDeque::new());
        let clear = ChatClear { target_msg_id: Some("a".into()), ..Default::default() };
        assert!(threads.hit_by(&clear, Deletion::Message));
        threads.clear(&clear, Deletion::Message);
        let t = threads.get("a").unwrap();
        assert_eq!(t.lines[0].deleted, Some(Deletion::Message));
        assert_eq!(t.lines[1].deleted, None);
        assert!(!threads.hit_by(&clear, Deletion::Message));
    }

    #[test]
    fn threads_and_their_lines_are_bounded() {
        let mut threads = Threads::default();
        for i in 0..MAX_LINES + 10 {
            threads.record(&line(&format!("r{i}"), Some(parent("a", None))), &VecDeque::new());
        }
        let t = threads.get("a").unwrap();
        assert_eq!(t.lines.len(), MAX_LINES);
        assert!(t.has_start());
        for i in 0..MAX_THREADS {
            threads.record(&line(&format!("x{i}"), Some(parent(&format!("t{i}"), None))), &VecDeque::new());
        }
        assert!(threads.get("a").is_none());
        assert!(threads.get("t0").is_some());
    }
}
