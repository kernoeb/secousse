//! How far each past broadcast was watched, kept on disk by its id: picked
//! again, it goes on from there.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The last ones watched. Twitch deletes broadcasts after a while, and does
/// not say when: a number, not an age, so that none is forgotten too early.
const KEPT: usize = 500;
/// Stopped this close to its start, a broadcast was not really watched.
const START: f64 = 10.0;
/// With less than this left, it is over: streams end on goodbyes.
const END: f64 = 120.0;
/// The same for short ones, as a share of their length.
const END_SHARE: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Watched {
    /// Seconds from the broadcast's start.
    at: f64,
    /// When, in Unix seconds.
    seen: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct History(HashMap<String, Watched>);

fn file() -> PathBuf {
    secousse_core::data_dir().join("watched.json")
}

impl History {
    pub fn load() -> History {
        History::read(&file())
    }

    fn read(file: &Path) -> History {
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Err(e) = self.write(&file()) {
            log::warn!("cannot save the watched broadcasts: {e}");
        }
    }

    /// Through another file: written every few seconds, it must not be left
    /// half done by an app that stops.
    fn write(&self, file: &Path) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let new = file.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(self)?)?;
        std::fs::rename(&new, file)
    }

    /// `id` was watched up to `at`, now.
    pub fn watched(&mut self, id: &str, at: f64) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a date after 1970")]
        let now = (crate::time::now_ms() / 1000.0) as u64;
        self.insert(id, at, now);
    }

    fn insert(&mut self, id: &str, at: f64, seen: u64) {
        if at < START {
            self.0.remove(id);
            return;
        }
        self.0.insert(id.to_owned(), Watched { at, seen });
        while self.0.len() > KEPT {
            let Some(oldest) = self.0.iter().min_by_key(|(_, w)| w.seen).map(|(id, _)| id.clone()) else { return };
            self.0.remove(&oldest);
        }
    }

    /// Where to play `id` from: its start if it was watched to the end.
    pub fn resume(&self, id: &str, length: f64) -> f64 {
        self.0.get(id).map_or(0.0, |w| if over(w.at, length) { 0.0 } else { w.at })
    }

    /// The share of `id` that was watched, 0 to 1. None if it was not.
    pub fn progress(&self, id: &str, length: f64) -> Option<f32> {
        let w = self.0.get(id).filter(|_| length > 0.0)?;
        #[allow(clippy::cast_possible_truncation, reason = "a fraction")]
        let f = (w.at / length).clamp(0.0, 1.0) as f32;
        Some(if over(w.at, length) { 1.0 } else { f })
    }
}

/// The length is the list's, not the one watched: a broadcast still being
/// recorded grows, and is then not over any more.
fn over(at: f64, length: f64) -> bool {
    length > 0.0 && length - at < END.min(length * END_SHARE)
}

#[cfg(test)]
mod tests {
    use super::{History, KEPT};

    #[test]
    fn resumes_unless_over() {
        let mut h = History::default();
        assert!(h.resume("a", 3600.0).abs() < f64::EPSILON);
        assert_eq!(h.progress("a", 3600.0), None);
        h.insert("a", 900.0, 1);
        assert!((h.resume("a", 3600.0) - 900.0).abs() < f64::EPSILON);
        assert_eq!(h.progress("a", 3600.0), Some(0.25));
        // Two minutes left of an hour, or 5% of a short one.
        h.insert("a", 3481.0, 2);
        assert!(h.resume("a", 3600.0).abs() < f64::EPSILON);
        assert_eq!(h.progress("a", 3600.0), Some(1.0));
        h.insert("a", 500.0, 3);
        assert!((h.resume("a", 600.0) - 500.0).abs() < f64::EPSILON);
        h.insert("a", 575.0, 4);
        assert!(h.resume("a", 600.0).abs() < f64::EPSILON);
        // It went on after that.
        assert!((h.resume("a", 7200.0) - 575.0).abs() < f64::EPSILON);
        // Back at its start: as if never watched.
        h.insert("a", 2.0, 5);
        assert_eq!(h, History::default());
    }

    #[test]
    fn forgets_the_oldest() {
        let mut h = History::default();
        for n in 0..KEPT as u64 {
            h.insert(&n.to_string(), 60.0, 100 + n);
        }
        // Watched again, the first one is the newest.
        h.insert("0", 90.0, 10_000);
        h.insert("new", 60.0, 10_001);
        assert_eq!(h.0.len(), KEPT);
        assert!(h.0.contains_key("0") && h.0.contains_key("new") && !h.0.contains_key("1"));
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("secousse-history-{}", std::process::id()));
        let file = dir.join("watched.json");
        assert_eq!(History::read(&file), History::default());
        let mut h = History::default();
        h.insert("a", 900.5, 1);
        h.write(&file).unwrap();
        h.insert("b", 60.0, 2);
        h.write(&file).unwrap();
        assert_eq!(History::read(&file), h);
        std::fs::write(&file, "{").unwrap();
        assert_eq!(History::read(&file), History::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
