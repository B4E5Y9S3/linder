// SPDX-License-Identifier: GPL-3.0-or-later
//! [`TypeAhead`]: the "type a few letters to jump to a file" buffer.
//!
//! Pure bookkeeping with an injected clock so it is testable. Pair it with
//! [`Listing::find_prefix`](crate::listing::Listing::find_prefix).

use std::time::{Duration, Instant};

/// How long a pause ends a typing session.
pub const TIMEOUT: Duration = Duration::from_millis(1000);

/// Accumulates typed characters into a prefix that resets after a pause.
#[derive(Debug, Default)]
pub struct TypeAhead {
    buffer: String,
    last: Option<Instant>,
}

impl TypeAhead {
    /// An empty buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a typed character. Returns whether this started a new session (the buffer was empty
    /// or timed out) and the prefix typed so far.
    pub fn push(&mut self, c: char, now: Instant) -> (bool, &str) {
        let expired = self
            .last
            .is_none_or(|last| now.saturating_duration_since(last) > TIMEOUT);
        if expired {
            self.buffer.clear();
        }
        self.buffer.push(c);
        self.last = Some(now);
        (expired, &self.buffer)
    }

    /// Forgets what was typed.
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_typed_quickly_build_a_prefix() {
        let t0 = Instant::now();
        let mut ta = TypeAhead::new();
        assert_eq!(ta.push('d', t0), (true, "d"));
        assert_eq!(ta.push('o', t0 + Duration::from_millis(300)), (false, "do"));
        assert_eq!(
            ta.push('c', t0 + Duration::from_millis(900)),
            (false, "doc")
        );
    }

    #[test]
    fn a_pause_starts_a_new_session() {
        let t0 = Instant::now();
        let mut ta = TypeAhead::new();
        ta.push('d', t0);
        let (new_session, prefix) = ta.push('p', t0 + Duration::from_millis(1500));
        assert!(new_session);
        assert_eq!(prefix, "p");
    }

    #[test]
    fn reset_forgets_everything() {
        let t0 = Instant::now();
        let mut ta = TypeAhead::new();
        ta.push('a', t0);
        ta.reset();
        assert_eq!(ta.push('b', t0), (true, "b"));
    }
}
