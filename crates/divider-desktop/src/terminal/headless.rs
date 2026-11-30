//! Parsing without an engine thread or a UI (Divider addition): the reference screen of a
//! workload on the build host, and the same digest the benchmark computes on Windows.

use std::io;
use std::sync::Arc;

use crate::terminal::core::{Core, Effects};
use crate::terminal::frame::{TerminalColors, TerminalFrame, Viewport};
use crate::terminal::options::EngineOptions;

/// Parses `chunks` in order at `viewport` and returns the final frame, built as the engine
/// builds its last frame when a source ends (forced). Replies the terminal would send to the
/// program are dropped, as the replay source drops input.
pub fn parse<'a>(
    chunks: impl IntoIterator<Item = &'a [u8]>,
    viewport: Viewport,
    options: &EngineOptions,
) -> io::Result<Arc<TerminalFrame>> {
    let mut parser = Parser::new(viewport, options)?;
    for chunk in chunks {
        parser.write(chunk);
    }
    parser.finish()
}

/// Incremental form of [`parse`], for inputs too large to hold in memory.
pub struct Parser {
    core: Core,
}

impl Parser {
    pub fn new(viewport: Viewport, options: &EngineOptions) -> io::Result<Self> {
        Ok(Self {
            core: Core::new(viewport, options, TerminalColors::default())?,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let mut effects = Effects::default();
        self.core.write(bytes, &mut effects);
    }

    /// The final frame.
    pub fn finish(mut self) -> io::Result<Arc<TerminalFrame>> {
        self.core.frame(true)?.ok_or_else(|| {
            io::Error::other("synchronized output (mode 2026) was still held at the end")
        })
    }
}

/// FNV-1a 64 over what a viewer sees: each row's text and style runs, the cursor, and the
/// number of rows in scrollback. Row ids, revisions, palette colours and blink state are
/// left out (contracts/workloads.md).
#[must_use]
pub fn screen_digest(frame: &TerminalFrame) -> u64 {
    let mut hash = Fnv::new();
    for row in frame.rows.iter() {
        hash.write(row.text.as_bytes());
        hash.write(&[0xff]);
        for run in row.runs.iter() {
            hash.write(&run.columns.start.to_le_bytes());
            hash.write(&run.columns.end.to_le_bytes());
            hash.write(format!("{:?}", run.style).as_bytes());
        }
        hash.write(&[0xfe, u8::from(row.soft_wrapped)]);
    }
    let cursor = frame.cursor;
    hash.write(&cursor.column.to_le_bytes());
    hash.write(&cursor.row.to_le_bytes());
    hash.write(&[u8::from(cursor.visible)]);
    hash.write(&(frame.scroll.total_rows as u64).to_le_bytes());
    hash.finish()
}

/// 64-bit FNV-1a.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport() -> Viewport {
        Viewport::new(20, 4, 8, 16).unwrap()
    }

    #[test]
    fn the_same_bytes_give_the_same_digest() {
        let bytes: &[u8] = b"\x1b[31mred\x1b[0m plain\r\nnext line\r\n";
        let a = parse([bytes], viewport(), &EngineOptions::default()).unwrap();
        let b = parse(bytes.chunks(3), viewport(), &EngineOptions::default()).unwrap();
        assert_eq!(
            screen_digest(&a),
            screen_digest(&b),
            "chunking must not matter"
        );
    }

    #[test]
    fn text_style_and_cursor_change_the_digest() {
        let digest = |bytes: &[u8]| {
            screen_digest(&parse([bytes], viewport(), &EngineOptions::default()).unwrap())
        };
        let base = digest(b"abc");
        assert_ne!(base, digest(b"abd"), "text");
        assert_ne!(base, digest(b"\x1b[1mabc"), "style");
        assert_ne!(base, digest(b"abc\x1b[1;1H"), "cursor");
    }

    #[test]
    fn a_held_synchronized_update_is_an_error() {
        let result = parse(
            [&b"\x1b[?2026hhidden"[..]],
            viewport(),
            &EngineOptions::default(),
        );
        assert!(result.is_err());
    }
}
