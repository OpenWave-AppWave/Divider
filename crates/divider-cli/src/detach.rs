//! The detach key: `Ctrl+\` detaches; pressed twice in a row it sends one
//! literal `Ctrl+\` to the program.

use std::time::{Duration, Instant};

pub const KEY: u8 = 0x1c;
/// A lone `Ctrl+\` detaches after this long without another key.
pub const TIMEOUT: Duration = Duration::from_millis(400);

#[derive(Debug, Default)]
pub struct DetachFilter {
    armed: Option<Instant>,
}

impl DetachFilter {
    /// Filters keyboard input: returns the bytes for the program and
    /// whether to detach now. After `Ctrl+\`, another `Ctrl+\` becomes one
    /// literal byte; any other key detaches (that key is not sent).
    pub fn feed(&mut self, input: &[u8], now: Instant) -> (Vec<u8>, bool) {
        let mut out = Vec::with_capacity(input.len());
        for &b in input {
            if self.armed.take().is_some() {
                if b == KEY {
                    out.push(KEY);
                    continue;
                }
                return (out, true);
            }
            if b == KEY {
                self.armed = Some(now);
            } else {
                out.push(b);
            }
        }
        (out, false)
    }

    /// A lone `Ctrl+\` has waited long enough: detach.
    pub fn timed_out(&self, now: Instant) -> bool {
        self.armed.is_some_and(|t| now.duration_since(t) >= TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_input_passes_unchanged() {
        let mut f = DetachFilter::default();
        let now = Instant::now();
        assert_eq!(
            f.feed(b"ls -la\r\x03\x1b[A", now),
            (b"ls -la\r\x03\x1b[A".to_vec(), false)
        );
        assert!(!f.timed_out(now + TIMEOUT));
    }

    #[test]
    fn single_press_detaches_after_timeout() {
        let mut f = DetachFilter::default();
        let now = Instant::now();
        assert_eq!(f.feed(b"ab\x1c", now), (b"ab".to_vec(), false));
        assert!(!f.timed_out(now + TIMEOUT / 2));
        assert!(f.timed_out(now + TIMEOUT));
    }

    #[test]
    fn double_press_sends_one_literal() {
        let mut f = DetachFilter::default();
        let now = Instant::now();
        assert_eq!(f.feed(b"\x1c\x1cx", now), (b"\x1cx".to_vec(), false));
        assert!(!f.timed_out(now + TIMEOUT));
        // Split across reads too.
        assert_eq!(f.feed(b"\x1c", now), (vec![], false));
        assert_eq!(f.feed(b"\x1c", now), (vec![0x1c], false));
        // Four presses: two literals.
        assert_eq!(f.feed(b"\x1c\x1c\x1c\x1c", now), (vec![0x1c, 0x1c], false));
    }

    #[test]
    fn press_then_other_key_detaches() {
        let mut f = DetachFilter::default();
        let now = Instant::now();
        assert_eq!(f.feed(b"a\x1cq", now), (b"a".to_vec(), true));
    }
}
