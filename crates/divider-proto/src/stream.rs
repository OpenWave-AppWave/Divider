//! Byte streams (protocol 2, capability `streams`): limits, close codes and
//! the credit accounting both ends share. See
//! `specs/009-protocol-v2-handover/contracts/streams.md`.

/// Smallest receive window a side may announce.
pub const MIN_WINDOW: u32 = 256 * 1024;
/// Largest receive window (and outstanding credit) a side may announce.
pub const MAX_WINDOW: u32 = 1024 * 1024;
/// The window Divider's own ends announce.
pub const DEFAULT_WINDOW: u32 = MAX_WINDOW;
/// Largest `StreamData` payload.
pub const MAX_DATA: usize = 64 * 1024;
/// Largest `StreamClose` message.
pub const MAX_CLOSE_MESSAGE: usize = 4096;
/// Stream ids the daemon opens start here; clients use ids below it.
pub const DAEMON_IDS: u32 = 1 << 31;
/// Credit is granted back in steps of at least this much (or when the
/// receiver has consumed everything it was sent).
pub const GRANT_STEP: u32 = 64 * 1024;

/// `StreamClose` codes.
pub mod close {
    /// This direction is done; the stream ends when both are.
    pub const END: u8 = 0;
    /// The sender aborts the whole stream.
    pub const CANCEL: u8 = 1;
    /// The sender aborts the whole stream because of an error.
    pub const ERROR: u8 = 2;
    /// The acceptor refused the open.
    pub const REFUSED: u8 = 3;
}

/// Whether `window` is a window a side may announce.
pub fn valid_window(window: u32) -> bool {
    (MIN_WINDOW..=MAX_WINDOW).contains(&window)
}

/// The header of a `StreamOpen` frame.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OpenHeader {
    pub kind: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

/// What the sender may still send: credit the peer granted, minus what was
/// sent.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SendCredit {
    available: u64,
}

impl SendCredit {
    pub fn available(&self) -> u64 {
        self.available
    }

    /// The peer granted `n` more bytes.
    pub fn grant(&mut self, n: u32) {
        self.available += u64::from(n);
    }

    /// Takes up to `want` bytes of credit (at most one data frame).
    pub fn take(&mut self, want: usize) -> usize {
        let n = (want.min(MAX_DATA) as u64).min(self.available) as usize;
        self.available -= n as u64;
        n
    }
}

/// A stream data violation: the stream is aborted with `close::ERROR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation(pub &'static str);

/// The receiving side of one direction: checks the peer stays within the
/// credit granted, and says when to grant more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecvWindow {
    window: u32,
    /// Granted and not yet received.
    outstanding: u64,
    /// Received and not yet consumed.
    unconsumed: u64,
    /// Consumed since the last grant.
    consumed: u64,
}

impl RecvWindow {
    /// A window of `window` bytes, all of it granted at once (in Open or
    /// the acceptor's first Credit).
    pub fn new(window: u32) -> RecvWindow {
        RecvWindow {
            window,
            outstanding: u64::from(window),
            unconsumed: 0,
            consumed: 0,
        }
    }

    pub fn window(&self) -> u32 {
        self.window
    }

    /// `n` bytes arrived.
    pub fn received(&mut self, n: usize) -> Result<(), Violation> {
        if n == 0 || n > MAX_DATA {
            return Err(Violation("stream data must be 1-65536 bytes"));
        }
        if n as u64 > self.outstanding {
            return Err(Violation("credit exceeded"));
        }
        self.outstanding -= n as u64;
        self.unconsumed += n as u64;
        Ok(())
    }

    /// The consumer took `n` received bytes; returns a grant to send, if
    /// one is due (at least [`GRANT_STEP`], or everything when drained).
    pub fn consumed(&mut self, n: usize) -> Option<u32> {
        let n = (n as u64).min(self.unconsumed);
        self.unconsumed -= n;
        self.consumed += n;
        let due =
            self.consumed >= u64::from(GRANT_STEP) || (self.unconsumed == 0 && self.consumed > 0);
        // Never more outstanding than the window.
        let room = u64::from(self.window) - self.outstanding - self.unconsumed;
        let grant = self.consumed.min(room);
        if !due || grant == 0 {
            return None;
        }
        self.consumed -= grant;
        self.outstanding += grant;
        Some(grant as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_bounded() {
        assert!(valid_window(MIN_WINDOW) && valid_window(MAX_WINDOW));
        assert!(!valid_window(MIN_WINDOW - 1) && !valid_window(MAX_WINDOW + 1));
        assert!(valid_window(DEFAULT_WINDOW));
    }

    #[test]
    fn sender_never_exceeds_credit() {
        let mut c = SendCredit::default();
        assert_eq!(c.take(10), 0);
        c.grant(100_000);
        assert_eq!(c.take(1_000_000), MAX_DATA);
        assert_eq!(c.take(1_000_000), 100_000 - MAX_DATA);
        assert_eq!(c.take(1), 0);
        c.grant(5);
        assert_eq!(c.take(3), 3);
        assert_eq!(c.available(), 2);
    }

    #[test]
    fn receiver_rejects_data_beyond_credit_and_bad_sizes() {
        let mut w = RecvWindow::new(MIN_WINDOW);
        for _ in 0..4 {
            w.received(MAX_DATA).unwrap();
        }
        assert_eq!(w.received(1), Err(Violation("credit exceeded")));
        assert!(w.received(0).is_err());
        assert!(RecvWindow::new(MIN_WINDOW).received(MAX_DATA + 1).is_err());
    }

    #[test]
    fn grants_follow_consumption_and_never_exceed_the_window() {
        let mut w = RecvWindow::new(MIN_WINDOW);
        w.received(MAX_DATA).unwrap();
        w.received(MAX_DATA).unwrap();
        // Small consumption with data left: no grant yet.
        assert_eq!(w.consumed(1000), None);
        // A step's worth: granted.
        assert_eq!(w.consumed(GRANT_STEP as usize - 1000), Some(GRANT_STEP));
        // Drained: the rest is granted at once.
        assert_eq!(w.consumed(MAX_DATA), Some(MAX_DATA as u32));
        // Everything is outstanding again: the sender may send a window.
        for _ in 0..4 {
            w.received(MAX_DATA).unwrap();
        }
        assert!(w.received(1).is_err());
        // Consuming more than was received grants only what was received.
        assert_eq!(w.consumed(usize::MAX), Some(MIN_WINDOW));
        assert_eq!(w.consumed(10), None);
    }
}
