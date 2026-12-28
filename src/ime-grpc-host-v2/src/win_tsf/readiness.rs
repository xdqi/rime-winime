//! Post-dispatch waits for one UI-less document. Callbacks only record activity;
//! the owning STA makes all decisions outside edit locks.
use crate::win_model::KeyEvent;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub(super) const FULL_WAIT: Duration = Duration::from_millis(15);
const SHORT_WAIT: Duration = Duration::from_millis(2);
const IDLE: Duration = Duration::from_secs(2);
const TRAINING_LETTERS: u8 = 24;

// Counters signal change, not ownership of a particular edit. The text store
// and the UI registry still provide the actual, separately protected data.
#[derive(Default)]
pub(super) struct Activity {
    writes: AtomicUsize,
    ends: AtomicUsize,
    other: AtomicUsize,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Revision {
    writes: usize,
    ends: usize,
    other: usize,
}

impl Revision {
    pub(super) fn wrote_without_ending_since(self, before: Self) -> bool {
        self.writes != before.writes && self.ends == before.ends
    }
}

impl Activity {
    pub(super) fn wrote(&self) {
        self.writes.fetch_add(1, Relaxed);
    }

    pub(super) fn ended(&self) {
        self.ends.fetch_add(1, Relaxed);
    }

    pub(super) fn changed(&self) {
        self.other.fetch_add(1, Relaxed);
    }

    pub(super) fn revision(&self) -> Revision {
        Revision {
            writes: self.writes.load(Relaxed),
            ends: self.ends.load(Relaxed),
            other: self.other.load(Relaxed),
        }
    }
}

#[derive(Default)]
pub(super) struct Readiness {
    last: Option<(Instant, Revision)>,
    clean_letters: u8,
    held_at_end: Option<usize>,
}

impl Readiness {
    pub(super) fn unresolved(&self) -> bool {
        self.held_at_end.is_some()
    }

    // Only called for accepted downs. Compare with the previous *dispatch*,
    // not its final pump: revisions in either pump invalidate training too.
    pub(super) fn wait_after_down(
        &mut self,
        key: &KeyEvent,
        before: Revision,
        dispatched: Revision,
        changed_composition: bool,
        now: Instant,
    ) -> Duration {
        let cold = match self.last.replace((now, dispatched)) {
            None => true,
            Some((time, previous)) => now.duration_since(time) >= IDLE || previous != before,
        };
        if cold {
            self.clean_letters = 0;
        }
        if key.modifier != 0 || !(u32::from(b'a')..=u32::from(b'z')).contains(&key.keycode) {
            return FULL_WAIT;
        }
        if !changed_composition || before.writes == dispatched.writes {
            // A later write, even inside another key, might be for this key.
            self.held_at_end = Some(dispatched.ends);
            self.clean_letters = 0;
        }
        if self.held_at_end.is_some() {
            return FULL_WAIT;
        }
        let trained = self.clean_letters >= TRAINING_LETTERS;
        self.clean_letters = self.clean_letters.saturating_add(1);
        if cold {
            FULL_WAIT
        } else if trained {
            Duration::ZERO
        } else {
            SHORT_WAIT
        }
    }

    pub(super) fn recover_if_ended(&mut self, revision: Revision, empty: impl FnOnce() -> bool) {
        if self.held_at_end.is_some_and(|mark| mark != revision.ends) && empty() {
            *self = Self::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_requires_a_new_write_in_the_same_composition() {
        let events = Activity::default();
        events.wrote();
        let before = events.revision();
        events.changed();
        assert!(!events.revision().wrote_without_ending_since(before));
        events.wrote();
        assert!(events.revision().wrote_without_ending_since(before));
        events.ended();
        events.wrote();
        assert!(!events.revision().wrote_without_ending_since(before));
    }

    const LETTER: KeyEvent = KeyEvent {
        keycode: b'n' as u32,
        modifier: 0,
    };

    fn letter(state: &mut Readiness, events: &Activity, now: Instant) -> Duration {
        let before = events.revision();
        events.wrote();
        state.wait_after_down(&LETTER, before, events.revision(), true, now)
    }

    #[test]
    fn train_only_on_letters_and_relearn_after_idle_or_late_activity() {
        let mut state = Readiness::default();
        let events = Activity::default();
        let now = Instant::now();
        assert_eq!(letter(&mut state, &events, now), FULL_WAIT);
        for (keycode, modifier) in [
            (32, 0),
            (0xff08, 0),
            (0xff0d, 0),
            (65, 0),
            (110, 1),
            (110, 4),
        ] {
            let key = KeyEvent { keycode, modifier };
            let before = events.revision();
            events.wrote();
            assert_eq!(
                state.wait_after_down(&key, before, events.revision(), true, now),
                FULL_WAIT
            );
        }
        for _ in 1..TRAINING_LETTERS {
            assert_eq!(letter(&mut state, &events, now), SHORT_WAIT);
        }
        assert_eq!(letter(&mut state, &events, now), Duration::ZERO);
        events.changed();
        assert_eq!(letter(&mut state, &events, now), FULL_WAIT);
        assert_eq!(letter(&mut state, &events, now), SHORT_WAIT);
        assert_eq!(letter(&mut state, &events, now + IDLE), FULL_WAIT);
        assert_eq!(letter(&mut state, &events, now + IDLE), SHORT_WAIT);
    }

    #[test]
    fn missing_write_survives_empty_read_idle_and_a_write_in_the_next_key() {
        let mut state = Readiness::default();
        let events = Activity::default();
        let now = Instant::now();
        let before = events.revision();
        events.changed(); // An edit callback without a text write.
        assert_eq!(
            state.wait_after_down(&LETTER, before, events.revision(), true, now),
            FULL_WAIT
        );
        state.recover_if_ended(events.revision(), || true);
        let later = now + IDLE;
        assert_eq!(letter(&mut state, &events, later), FULL_WAIT);
        assert_eq!(letter(&mut state, &events, later), FULL_WAIT);
        events.ended();
        state.recover_if_ended(events.revision(), || false);
        assert_eq!(letter(&mut state, &events, later), FULL_WAIT);
        assert_eq!(letter(&mut state, &events, later), FULL_WAIT);
        state.recover_if_ended(events.revision(), || true);
        assert_eq!(letter(&mut state, &events, later), FULL_WAIT);
        assert_eq!(letter(&mut state, &events, later), SHORT_WAIT);
    }

    #[test]
    fn unchanged_write_cannot_train_or_reuse_an_earlier_end() {
        let mut state = Readiness::default();
        let events = Activity::default();
        let now = Instant::now();
        letter(&mut state, &events, now);
        let before = events.revision();
        events.ended();
        events.wrote();
        assert_eq!(
            state.wait_after_down(&LETTER, before, events.revision(), false, now),
            FULL_WAIT
        );
        state.recover_if_ended(events.revision(), || true);
        assert_eq!(letter(&mut state, &events, now), FULL_WAIT);
        assert_eq!(letter(&mut state, &events, now), FULL_WAIT);
    }
}
