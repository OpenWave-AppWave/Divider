//! Benchmark workloads (contracts/workloads.md): deterministic generators, the manifest, and
//! the reference screen digest.
//!
//! The generators re-implement vtebench's payload ideas (dense cells, scrolling, unicode,
//! synchronized medium cells) as byte files, plus a synthetic agent TUI session, a scrollback
//! fill and the 100 MB dump. Every byte comes from a fixed-seed PRNG, so the VPS and the PC
//! produce identical files.

use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::replay::parse_cast;
use crate::terminal::headless::{Parser, parse, screen_digest};
use crate::terminal::{EngineOptions, Viewport};

/// File format of a workload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Raw,
    Cast,
}

/// One workload of the suite.
pub struct Spec {
    pub name: &'static str,
    pub file: &'static str,
    pub format: Format,
    /// The grid the reference digest is taken at, and the benchmark pane's fixed grid.
    pub grid: (u16, u16),
    /// False for the 100 MB dump, generated on the PC instead of shipped.
    pub shipped: bool,
    generate: fn(&mut dyn Write) -> io::Result<()>,
}

impl Spec {
    /// Writes the workload's bytes.
    pub fn generate(&self, out: &mut dyn Write) -> io::Result<()> {
        (self.generate)(out)
    }
}

/// The suite.
pub const SUITE: &[Spec] = &[
    Spec {
        name: "dense_cells",
        file: "dense_cells.vt",
        format: Format::Raw,
        grid: (200, 50),
        shipped: true,
        generate: dense_cells,
    },
    Spec {
        name: "scrolling",
        file: "scrolling.vt",
        format: Format::Raw,
        grid: (200, 50),
        shipped: true,
        generate: scrolling,
    },
    Spec {
        name: "unicode",
        file: "unicode.vt",
        format: Format::Raw,
        grid: (200, 50),
        shipped: true,
        generate: unicode,
    },
    Spec {
        name: "sync_output",
        file: "sync_output.vt",
        format: Format::Raw,
        grid: (200, 50),
        shipped: true,
        generate: sync_output,
    },
    Spec {
        name: "agent_tui",
        file: "agent_tui.cast",
        format: Format::Cast,
        grid: (120, 40),
        shipped: true,
        generate: agent_tui,
    },
    Spec {
        name: "scrollback_fill",
        file: "scrollback_fill.vt",
        format: Format::Raw,
        grid: (100, 30),
        shipped: true,
        generate: scrollback_fill,
    },
    Spec {
        name: "dump_100mb",
        file: "dump_100mb.vt",
        format: Format::Raw,
        grid: (200, 50),
        shipped: false,
        generate: dump_100mb,
    },
];

/// The workload named `name`.
#[must_use]
pub fn spec(name: &str) -> Option<&'static Spec> {
    SUITE.iter().find(|s| s.name == name)
}

/// Engine options every pane uses, also for the reference digests: at least 10,000 lines of
/// scrollback (FR-002) within a 64 MB byte cap. Ghostty prunes scrollback by whole pages, so
/// the line limit sits above 10,000 to keep at least that many (checked by a test).
#[must_use]
pub fn engine_options() -> EngineOptions {
    EngineOptions::default()
        .with_scrollback_bytes(64 * 1024 * 1024)
        .with_scrollback_lines(Some(11_000))
}

/// `manifest.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub generator: String,
    pub workloads: Vec<Entry>,
}

/// One manifest entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub file: String,
    pub format: Format,
    pub bytes: u64,
    /// FNV-1a 64 of the file, 16 hex digits (integrity, not security).
    pub fnv64: String,
    pub grid: [u16; 2],
    /// FNV-1a 64 screen digest at `grid`, 16 hex digits.
    pub screen_digest: String,
    pub shipped: bool,
}

impl Manifest {
    pub const VERSION: u32 = 1;

    /// Reads and validates `manifest.json`: known version, unique names, names that match
    /// the suite, file names without directories.
    pub fn read(path: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let manifest: Self = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> io::Result<()> {
        let bad = |why: String| io::Error::new(io::ErrorKind::InvalidData, why);
        if self.version != Self::VERSION {
            return Err(bad(format!(
                "unsupported manifest version {}",
                self.version
            )));
        }
        let mut names = std::collections::HashSet::new();
        for entry in &self.workloads {
            if !names.insert(entry.name.as_str()) {
                return Err(bad(format!("duplicate workload {:?}", entry.name)));
            }
            if spec(&entry.name).is_none() {
                return Err(bad(format!("unknown workload {:?}", entry.name)));
            }
            if entry.file.is_empty()
                || entry.file.contains(['/', '\\'])
                || entry.file.contains("..")
            {
                return Err(bad(format!("bad file name {:?}", entry.file)));
            }
        }
        Ok(())
    }

    /// The entry for `name`.
    #[must_use]
    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.workloads.iter().find(|e| e.name == name)
    }
}

/// FNV-1a 64 of a reader's bytes and their count.
pub fn fnv64(mut reader: impl Read) -> io::Result<(u64, u64)> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut total = 0u64;
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok((hash, total));
        }
        total += read as u64;
        for byte in &buffer[..read] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// 16 lowercase hex digits.
#[must_use]
pub fn hex(value: u64) -> String {
    format!("{value:016x}")
}

/// The reference screen digest of a workload file at `grid`.
pub fn digest_file(path: &Path, format: Format, grid: (u16, u16)) -> io::Result<u64> {
    let viewport = Viewport::new(grid.0, grid.1, 8, 16)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad grid"))?;
    let frame = match format {
        Format::Cast => {
            let cast = parse_cast(&std::fs::read_to_string(path)?)?;
            parse(
                cast.events.iter().map(|(_, bytes)| bytes.as_slice()),
                viewport,
                &engine_options(),
            )?
        }
        Format::Raw => {
            // Streamed in 64 KB pieces so the 100 MB dump never sits in memory.
            let mut file = File::open(path)?;
            let mut parser = Parser::new(viewport, &engine_options())?;
            let mut buffer = vec![0; 1 << 16];
            loop {
                let read = file.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                parser.write(&buffer[..read]);
            }
            parser.finish()?
        }
    };
    Ok(screen_digest(&frame))
}

/// Writes `spec`'s file into `dir` and returns its manifest entry (with the digest).
pub fn write_workload(dir: &Path, spec: &Spec) -> io::Result<Entry> {
    let path = dir.join(spec.file);
    {
        let mut out = BufWriter::new(File::create(&path)?);
        spec.generate(&mut out)?;
        out.flush()?;
    }
    entry_for(dir, spec)
}

/// The manifest entry of an existing file.
pub fn entry_for(dir: &Path, spec: &Spec) -> io::Result<Entry> {
    let path = dir.join(spec.file);
    let (hash, bytes) = fnv64(File::open(&path)?)?;
    let digest = digest_file(&path, spec.format, spec.grid)?;
    Ok(Entry {
        name: spec.name.to_owned(),
        file: spec.file.to_owned(),
        format: spec.format,
        bytes,
        fnv64: hex(hash),
        grid: [spec.grid.0, spec.grid.1],
        screen_digest: hex(digest),
        shipped: spec.shipped,
    })
}

// ---------------------------------------------------------------------------------------------
// Generators

/// xorshift64*: small, fast, deterministic.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in `0..n` (n > 0).
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        // `items` is never empty at the call sites.
        #[allow(clippy::cast_possible_truncation)]
        &items[self.below(items.len() as u64) as usize]
    }
}

const PRINTABLE: &[u8] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_=+[]{};:,.<>/?";

/// Full-screen redraws where every cell gets a new character, colours and attributes.
fn dense_cells(out: &mut dyn Write) -> io::Result<()> {
    let mut rng = Rng::new(0xD15E);
    let (cols, rows) = (200, 50);
    let mut frame = Vec::with_capacity(cols * rows * 24);
    for n in 0..80 {
        frame.clear();
        frame.extend_from_slice(b"\x1b[H");
        for _ in 0..rows {
            for _ in 0..cols {
                let attr = [0, 1, 3, 4, 7][usize::try_from(rng.below(5)).unwrap_or(0)];
                if n % 2 == 0 {
                    write!(
                        frame,
                        "\x1b[{attr};38;5;{};48;5;{}m",
                        rng.below(256),
                        rng.below(256)
                    )?;
                } else {
                    write!(
                        frame,
                        "\x1b[{attr};38;2;{};{};{};48;2;{};{};{}m",
                        rng.below(256),
                        rng.below(256),
                        rng.below(256),
                        rng.below(256),
                        rng.below(256),
                        rng.below(256)
                    )?;
                }
                frame.push(*rng.pick(PRINTABLE));
            }
        }
        frame.extend_from_slice(b"\x1b[0m");
        out.write_all(&frame)?;
    }
    Ok(())
}

/// Long coloured log lines scrolling the whole screen.
fn scrolling(out: &mut dyn Write) -> io::Result<()> {
    let mut rng = Rng::new(0x5C011);
    let levels = [
        "\x1b[32mINFO\x1b[0m",
        "\x1b[33mWARN\x1b[0m",
        "\x1b[31mERROR\x1b[0m",
        "\x1b[36mDEBUG\x1b[0m",
    ];
    let mut line = String::new();
    for i in 0..120_000u32 {
        line.clear();
        let level = rng.pick(&levels);
        line.push_str(&format!("\x1b[2m{i:08}\x1b[0m {level} "));
        let len = 20 + rng.below(170);
        for _ in 0..len {
            line.push(char::from(*rng.pick(PRINTABLE)));
        }
        line.push_str("\r\n");
        out.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// Wide, combining, emoji, RTL and Polish text, plus the edge cases from the spec: invalid
/// UTF-8, a 2,000-character line without a newline, and an unsupported sequence (sixel).
fn unicode(out: &mut dyn Write) -> io::Result<()> {
    let mut rng = Rng::new(0x07F8);
    let samples: &[&str] = &[
        "zażółć gęślą jaźń ZAŻÓŁĆ GĘŚLĄ JAŹŃ",
        "日本語のテキスト 中文字符 한국어 텍스트",
        "😀 😎 🚀 👩‍💻 👨‍👩‍👧‍👦 🇵🇱 🏳️‍🌈 ✅",
        "e\u{301} a\u{308} n\u{303} o\u{302}\u{323}",
        "╭──────╮ │ box │ ╰──────╯ ┌┬┐ ├┼┤ └┴┘ ═║╔╗╚╝ █▀▄░▒▓",
        "שלום עולם مرحبا بالعالم",
        "→ ← ↑ ↓ … • ✓ ✗ λ ∑ ∞ ≠ ≤ ≥",
    ];
    let colors = [31, 32, 33, 34, 35, 36, 91, 92, 93, 94, 95, 96];
    for i in 0..30_000u32 {
        let sample = rng.pick(samples);
        let color = rng.pick(&colors);
        write!(
            out,
            "\x1b[{color}m{i:06}\x1b[0m {sample} \x1b[1m{sample}\x1b[0m\r\n"
        )?;
        if i % 5_000 == 4_999 {
            // Invalid UTF-8: stray continuation bytes, a truncated sequence, 0xFF.
            out.write_all(b"bad utf8: \x80\xbf \xe2\x82 \xff\xfe end\r\n")?;
            // A sixel image the terminal does not support; it must be ignored cleanly.
            out.write_all(b"\x1bPq#0;2;0;0;0#1;2;100;100;0#1~~@@vv@@~~$-\x1b\\after sixel\r\n")?;
            // 2,000 characters without a newline, wrapping over ten rows.
            for n in 0..2_000u32 {
                out.write_all(&[b'a' + u8::try_from(n % 26).unwrap_or(0)])?;
            }
            out.write_all(b"\r\n")?;
        }
    }
    Ok(())
}

/// Medium-density screen updates, each wrapped in synchronized output (mode 2026).
fn sync_output(out: &mut dyn Write) -> io::Result<()> {
    let mut rng = Rng::new(0x2026);
    let (cols, rows) = (200u64, 50u64);
    let mut frame = Vec::new();
    for _ in 0..1_200 {
        frame.clear();
        frame.extend_from_slice(b"\x1b[?2026h");
        for _ in 0..(cols * rows / 4) {
            write!(
                frame,
                "\x1b[{};{}H\x1b[38;5;{}m{}",
                1 + rng.below(rows),
                1 + rng.below(cols),
                rng.below(256),
                char::from(*rng.pick(PRINTABLE))
            )?;
        }
        frame.extend_from_slice(b"\x1b[0m\x1b[?2026l");
        out.write_all(&frame)?;
    }
    Ok(())
}

/// A synthetic, timed agent TUI session in the style of Claude Code's inline (Ink) renderer:
/// streamed markdown above a status box that is erased and redrawn in synchronized output,
/// a 10 Hz spinner, and coloured diffs. About 30 seconds at 120×40.
fn agent_tui(out: &mut dyn Write) -> io::Result<()> {
    let mut rng = Rng::new(0xA6E7);
    let width = 120usize;
    writeln!(
        out,
        "{{\"version\": 2, \"width\": {width}, \"height\": 40, \"title\": \"synthetic agent session (divider-workloads)\"}}"
    )?;
    let mut event = |time: f64, data: &str| -> io::Result<()> {
        let json = serde_json::to_string(&(time, "o", data)).map_err(io::Error::other)?;
        writeln!(out, "{json}")
    };
    let words = [
        "the",
        "terminal",
        "renderer",
        "parses",
        "output",
        "on",
        "its",
        "own",
        "thread",
        "and",
        "publishes",
        "frames",
        "through",
        "a",
        "latest-wins",
        "slot",
        "so",
        "the",
        "UI",
        "never",
        "waits",
        "`cargo`",
        "**build**",
        "row",
        "cache",
        "glyphs",
        "shaped",
        "once",
        "per",
        "line",
    ];
    let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    let box_lines = 5usize;
    let draw_box = |frame: usize, tokens: usize| -> String {
        let bar = "─".repeat(width - 2);
        format!(
            "\x1b[38;5;245m╭{bar}╮\x1b[0m\r\n\
             \x1b[38;5;245m│\x1b[0m \x1b[38;5;214m{}\x1b[0m Working… \x1b[2m({}s · ↑ {} tokens · esc to interrupt)\x1b[0m\x1b[{}G\x1b[38;5;245m│\x1b[0m\r\n\
             \x1b[38;5;245m│\x1b[0m \x1b[1m>\x1b[0m \x1b[{}G\x1b[38;5;245m│\x1b[0m\r\n\
             \x1b[38;5;245m╰{bar}╯\x1b[0m\r\n\
             \x1b[2m  ? for shortcuts\x1b[0m",
            spinner[frame % spinner.len()],
            frame / 10,
            tokens,
            width,
            width
        )
    };
    // Erase the dynamic area (the box) and return to its first line.
    let erase = format!("\r\x1b[2K{}", "\x1b[1A\x1b[2K".repeat(box_lines - 1));
    event(
        0.0,
        &format!(
            "\x1b[1m✻ Welcome to the agent session\x1b[0m\r\n\r\n{}",
            draw_box(0, 0)
        ),
    )?;
    let mut time = 0.0;
    let mut tokens = 0usize;
    let mut line = String::new();
    let mut frame = 0usize;
    while time < 30.0 {
        time += 0.05;
        frame += 1;
        let mut text = String::new();
        // Stream a few words into the current line; flush full lines above the box.
        for _ in 0..(1 + rng.below(4)) {
            line.push_str(rng.pick(&words));
            line.push(' ');
            tokens += 1;
        }
        if line.len() > width - 10 {
            text.push_str(&format!("⏺ {}\r\n", line.trim_end()));
            line.clear();
        }
        if frame.is_multiple_of(120) {
            // A coloured diff hunk.
            text.push_str("\x1b[1m⏺ Update(src/terminal/element.rs)\x1b[0m\r\n");
            for n in 0..6 {
                let (sign, color) = if n % 2 == 0 { ('-', 52) } else { ('+', 22) };
                text.push_str(&format!(
                    "  \x1b[48;5;{color}m{:>4} {sign} let painting = prepare(&frame, geometry, look);\x1b[K\x1b[0m\r\n",
                    100 + n
                ));
            }
        }
        let partial = if line.is_empty() {
            String::new()
        } else {
            format!("\x1b[2m{}\x1b[0m\r\n", line.trim_end())
        };
        // Ink redraws the whole dynamic area; the partial line is part of it.
        event(
            time,
            &format!(
                "\x1b[?2026h{erase}{text}{partial}{}\x1b[?2026l",
                draw_box(frame, tokens)
            ),
        )?;
        if !partial.is_empty() {
            // The partial line becomes static output once the next frame erases the box only.
            line.clear();
        }
    }
    event(time + 0.1, "\r\n\x1b[1m✓ Done.\x1b[0m\r\n")?;
    Ok(())
}

/// 12,000 numbered 100-column lines.
fn scrollback_fill(out: &mut dyn Write) -> io::Result<()> {
    let filler: String = (0..93).map(|n| char::from(b'a' + (n % 26) as u8)).collect();
    for i in 0..12_000u32 {
        write!(out, "{i:06} {filler}\r\n")?;
    }
    Ok(())
}

/// 104,857,600 bytes of plain text: 1,048,576 lines of 100 bytes (98 characters + CRLF).
fn dump_100mb(out: &mut dyn Write) -> io::Result<()> {
    let mut rng = Rng::new(0xD00D);
    let mut line = Vec::with_capacity(100);
    for i in 0..1_048_576u32 {
        line.clear();
        write!(line, "{i:08} ")?;
        while line.len() < 98 {
            line.push(*rng.pick(PRINTABLE));
        }
        line.extend_from_slice(b"\r\n");
        out.write_all(&line)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{Recording, ReplaySource};
    use crate::terminal::{Engine, FrameSink, FrameSource, StartOptions, TerminalStatus};

    fn generated(spec: &Spec) -> Vec<u8> {
        let mut bytes = Vec::new();
        spec.generate(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn generators_are_deterministic() {
        for spec in SUITE.iter().filter(|s| s.shipped) {
            assert_eq!(generated(spec), generated(spec), "{}", spec.name);
        }
    }

    #[test]
    fn the_dump_is_exactly_100_mib() {
        struct Count(u64);
        impl Write for Count {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0 += buf.len() as u64;
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut count = Count(0);
        spec("dump_100mb").unwrap().generate(&mut count).unwrap();
        assert_eq!(count.0, 100 * 1024 * 1024);
    }

    #[test]
    fn the_agent_session_is_a_valid_cast() {
        let cast =
            parse_cast(&String::from_utf8(generated(spec("agent_tui").unwrap())).unwrap()).unwrap();
        assert_eq!((cast.width, cast.height), (120, 40));
        assert!(cast.events.len() > 500);
        let last = cast.events.last().unwrap().0.as_secs_f64();
        assert!((29.0..32.0).contains(&last), "{last}");
    }

    #[test]
    fn scrollback_holds_at_least_10000_lines() {
        // FR-002: 12,000 lines through 100- and 200-column panes with the pane's options.
        let bytes = generated(spec("scrollback_fill").unwrap());
        for columns in [100, 200] {
            let frame = parse(
                [bytes.as_slice()],
                Viewport::new(columns, 30, 8, 16).unwrap(),
                &engine_options(),
            )
            .unwrap();
            let scrollback = frame.scroll.total_rows - frame.scroll.viewport_rows;
            assert!(
                (10_000..12_000).contains(&scrollback),
                "{columns} columns: {scrollback} rows of scrollback"
            );
        }
    }

    #[test]
    fn manifest_round_trip_and_validation() {
        let dir =
            std::env::temp_dir().join(format!("divider-workloads-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let entry = write_workload(&dir, spec("scrollback_fill").unwrap()).unwrap();
        assert_eq!(entry.bytes, 12_000 * 102);
        let manifest = Manifest {
            version: Manifest::VERSION,
            generator: "test".into(),
            workloads: vec![entry.clone()],
        };
        let path = dir.join("manifest.json");
        std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
        assert_eq!(Manifest::read(&path).unwrap(), manifest);
        // Same file, same entry: the digest is stable.
        assert_eq!(
            entry_for(&dir, spec("scrollback_fill").unwrap()).unwrap(),
            entry
        );

        let mut bad = manifest.clone();
        bad.workloads.push(entry.clone());
        std::fs::write(&path, serde_json::to_string(&bad).unwrap()).unwrap();
        assert!(
            Manifest::read(&path)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
        let mut bad = manifest.clone();
        bad.workloads[0].file = "../escape.vt".into();
        std::fs::write(&path, serde_json::to_string(&bad).unwrap()).unwrap();
        assert!(
            Manifest::read(&path)
                .unwrap_err()
                .to_string()
                .contains("bad file name")
        );
        let mut bad = manifest;
        bad.version = 9;
        std::fs::write(&path, serde_json::to_string(&bad).unwrap()).unwrap();
        assert!(
            Manifest::read(&path)
                .unwrap_err()
                .to_string()
                .contains("version")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// US2-2 through the real engine thread: replaying a workload twice ends in the same
    /// screen both times, and it equals the headless reference digest.
    #[test]
    fn engine_replay_is_deterministic_and_matches_the_reference() {
        let dir = std::env::temp_dir().join(format!("divider-replay-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["unicode", "sync_output", "agent_tui"] {
            let spec = spec(name).unwrap();
            let entry = write_workload(&dir, spec).unwrap();
            let path = dir.join(spec.file);
            let run = || {
                let recording = match spec.format {
                    Format::Raw => Recording::open(&path).unwrap(),
                    // Timing does not change the final screen; play the events at once.
                    Format::Cast => {
                        let cast = parse_cast(&std::fs::read_to_string(&path).unwrap()).unwrap();
                        Recording::Timed(
                            cast.events
                                .into_iter()
                                .map(|(_, bytes)| (std::time::Duration::ZERO, bytes))
                                .collect::<Vec<_>>()
                                .into(),
                        )
                    }
                };
                let engine = Engine::new(ReplaySource::new(recording), engine_options());
                let (sink, wake) = FrameSink::new();
                let handle = Box::new(engine)
                    .start(
                        sink.clone(),
                        StartOptions {
                            viewport: Viewport::new(spec.grid.0, spec.grid.1, 8, 16).unwrap(),
                            visible: true,
                            ..StartOptions::default()
                        },
                    )
                    .unwrap();
                loop {
                    wake.recv_blocking().expect("engine alive");
                    if let Some(snapshot) = sink.take() {
                        if matches!(snapshot.status, TerminalStatus::Exited(_)) {
                            handle.close();
                            return screen_digest(&snapshot.frame);
                        }
                        // Grant the next frame, as the UI does after painting.
                        handle.request_frame();
                    }
                }
            };
            let first = run();
            let second = run();
            assert_eq!(first, second, "{name}: two replays differ");
            assert_eq!(
                hex(first),
                entry.screen_digest,
                "{name}: engine vs reference"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
