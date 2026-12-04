//! The raw-output resume buffer: the last bytes a session produced, indexed
//! by absolute stream position (`seq`).

use std::collections::VecDeque;

/// Resume buffer size per session (spec FR-009: 4 MiB).
pub const RING_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub struct Ring {
    buf: VecDeque<u8>,
    cap: usize,
    /// Position after the newest byte: total bytes ever pushed.
    end: u64,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(cap),
            cap,
            end: 0,
        }
    }

    /// Position of the oldest retained byte.
    pub fn start(&self) -> u64 {
        self.end - self.buf.len() as u64
    }

    pub fn end(&self) -> u64 {
        self.end
    }

    pub fn push(&mut self, data: &[u8]) {
        self.end += data.len() as u64;
        let data = &data[data.len().saturating_sub(self.cap)..];
        let overflow = (self.buf.len() + data.len()).saturating_sub(self.cap);
        self.buf.drain(..overflow);
        self.buf.extend(data);
    }

    /// Up to `max` bytes starting at `from`, or `None` if `from` is no longer
    /// retained (or lies in the future).
    pub fn read(&self, from: u64, max: usize) -> Option<Vec<u8>> {
        if from < self.start() || from > self.end {
            return None;
        }
        let at = (from - self.start()) as usize;
        let len = max.min(self.buf.len() - at);
        let (a, b) = self.buf.as_slices();
        let mut out = Vec::with_capacity(len);
        if at < a.len() {
            out.extend_from_slice(&a[at..a.len().min(at + len)]);
        }
        let rest = len - out.len();
        let b_at = at.saturating_sub(a.len());
        out.extend_from_slice(&b[b_at..b_at + rest]);
        Some(out)
    }

    /// The retained bytes (they start at [`Ring::start`]), for a handover.
    pub fn bytes(&self) -> Vec<u8> {
        let (a, b) = self.buf.as_slices();
        [a, b].concat()
    }

    /// A ring holding `bytes` that start at position `start` (the newest
    /// `cap` of them).
    pub fn from_parts(cap: usize, start: u64, bytes: &[u8]) -> Self {
        let mut ring = Ring::new(cap);
        ring.end = start;
        ring.push(bytes);
        ring
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_bytes_by_position() {
        let mut r = Ring::new(8);
        assert_eq!((r.start(), r.end()), (0, 0));
        assert_eq!(r.read(0, 10), Some(vec![]));
        r.push(b"abcde");
        assert_eq!(r.read(1, 3), Some(b"bcd".to_vec()));
        r.push(b"fghij");
        assert_eq!((r.start(), r.end()), (2, 10));
        assert_eq!(r.read(1, 1), None, "evicted");
        assert_eq!(r.read(11, 1), None, "future");
        assert_eq!(r.read(10, 5), Some(vec![]));
        assert_eq!(r.read(2, 100), Some(b"cdefghij".to_vec()));
        assert_eq!(r.read(7, 2), Some(b"hi".to_vec()));
    }

    #[test]
    fn push_larger_than_capacity() {
        let mut r = Ring::new(4);
        r.push(b"0123456789");
        assert_eq!((r.start(), r.end()), (6, 10));
        assert_eq!(r.read(6, 10), Some(b"6789".to_vec()));
    }

    #[test]
    fn reads_across_the_wrap_point() {
        let mut r = Ring::new(6);
        for chunk in [&b"abcd"[..], b"efg", b"hi", b"j"] {
            r.push(chunk);
        }
        // Positions 4..10 hold "efghij" regardless of the internal layout.
        for from in 4..=10 {
            for max in 0..8 {
                let want: Vec<u8> = b"abcdefghij"[from as usize..]
                    .iter()
                    .take(max)
                    .copied()
                    .collect();
                assert_eq!(r.read(from, max), Some(want), "from {from} max {max}");
            }
        }
    }
}
