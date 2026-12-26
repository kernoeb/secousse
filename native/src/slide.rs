//! A width that slides to a new value over 300 ms, ease-in-out, as the
//! Tauri app's `transition-all duration-300` does for its sidebar and chat.

use std::time::{Duration, Instant};

use nsh_core::prelude::*;

const LENGTH: Duration = Duration::from_millis(300);

#[derive(Clone, Copy)]
pub struct Slide {
    /// The width as drawn now.
    pub width: Signal<f32>,
    /// A slide is under way: views that lay out by width can wait for it.
    pub moving: Signal<bool>,
    /// Bumped by each slide, so a new one takes over from where it is.
    runs: Stored<u64>,
    /// The owner the frames run under: the view that asks may be rebuilt.
    owner: Owner,
}

impl Slide {
    pub fn new(width: f32) -> Slide {
        Slide { width: signal(width), moving: signal(false), runs: stored(0), owner: Owner::current() }
    }

    pub fn to(self, target: f32) {
        let n = self.runs.get() + 1;
        self.runs.replace(n);
        let from = self.width.get_untracked();
        self.moving.set(true);
        self.owner.run(|| {
            spawn(async move {
                let start = Instant::now();
                loop {
                    next_frame().await;
                    if self.runs.get() != n {
                        return;
                    }
                    let t = (start.elapsed().as_secs_f32() / LENGTH.as_secs_f32()).min(1.0);
                    self.width.set(from + (target - from) * ease(t));
                    if t >= 1.0 {
                        self.moving.set(false);
                        return;
                    }
                }
            });
        });
    }
}

/// CSS's `ease-in-out`, close enough at this length.
fn ease(t: f32) -> f32 {
    if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn eases_in_and_out() {
        assert!(super::ease(0.0).abs() < f32::EPSILON);
        assert!((super::ease(0.5) - 0.5).abs() < f32::EPSILON);
        assert!((super::ease(1.0) - 1.0).abs() < f32::EPSILON);
        assert!(super::ease(0.1) < 0.1 && super::ease(0.9) > 0.9);
    }
}
