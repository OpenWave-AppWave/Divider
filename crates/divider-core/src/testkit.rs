//! Test support shared by the unit and end-to-end tests: deterministic
//! recorded-style workloads and a comparable view of terminal state.
//! Compiled only with the `testkit` feature or in this crate's tests.

pub mod fake_lsp;
pub mod tls;
pub mod tracker;

use ghostty_vt::Terminal;
use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::screen::Screen;
use ghostty_vt::snapshot;
use ghostty_vt::terminal::Mode;

/// xorshift64*: deterministic, dependency-free randomness for tests.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in `0..n` (n > 0).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

/// Workload shapes modelled on what agents and builds print.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workload {
    /// Coloured log lines, wide characters, long wrapping lines; overflows
    /// the 10,000-line history.
    Log,
    /// A full-screen program on the alternate screen redrawing frames,
    /// exiting to the shell and coming back, with output in between.
    FullScreen,
    /// Short bursts of both, with titles, modes and hyperlinks.
    Mixed,
}

impl Workload {
    pub const ALL: [Workload; 3] = [Workload::Log, Workload::FullScreen, Workload::Mixed];
}

const WORDS: [&str; 12] = [
    "cargo",
    "build",
    "warning:",
    "ok",
    "test",
    "→",
    "naïve",
    "日本語",
    "🙂",
    "done",
    "error[E0308]:",
    "Compiling",
];

fn log_line(rng: &mut Rng, out: &mut Vec<u8>, n: u64) {
    let colour = 30 + rng.below(8);
    out.extend_from_slice(format!("\x1b[{colour}m{n:06}\x1b[0m ").as_bytes());
    let max = if rng.below(10) == 0 { 60 } else { 10 };
    let words = 1 + rng.below(max);
    for _ in 0..words {
        let w = WORDS[rng.below(WORDS.len() as u64) as usize];
        if rng.below(5) == 0 {
            out.extend_from_slice(
                format!("\x1b[1;{}m{w}\x1b[22;39m ", 31 + rng.below(6)).as_bytes(),
            );
        } else {
            out.extend_from_slice(w.as_bytes());
            out.push(b' ');
        }
    }
    out.extend_from_slice(b"\r\n");
}

fn frame(rng: &mut Rng, out: &mut Vec<u8>, cols: u16, rows: u16, n: u64) {
    out.extend_from_slice(b"\x1b[?2026h\x1b[H\x1b[44;97m");
    out.extend_from_slice(format!(" agent frame {n:<5}").as_bytes());
    out.extend_from_slice(b"\x1b[K\x1b[0m");
    for row in 2..rows {
        out.extend_from_slice(format!("\x1b[{row};1H").as_bytes());
        if rng.below(3) == 0 {
            out.extend_from_slice(b"\x1b[2K");
        }
        let col = 1 + rng.below(u64::from(cols / 2));
        out.extend_from_slice(format!("\x1b[{row};{col}H\x1b[3{}m", rng.below(8)).as_bytes());
        out.extend_from_slice(WORDS[rng.below(WORDS.len() as u64) as usize].as_bytes());
    }
    // A scroll region for a log pane inside the full-screen view.
    out.extend_from_slice(format!("\x1b[3;{}r\x1b[{};1H\n\x1b[r", rows - 1, rows - 1).as_bytes());
    out.extend_from_slice(format!("\x1b[{rows};1H\x1b[7m status \x1b[27m\x1b[?2026l").as_bytes());
}

/// A deterministic workload of roughly `lines` lines for a `cols`x`rows` terminal.
pub fn workload(kind: Workload, seed: u64, lines: u64, cols: u16, rows: u16) -> Vec<u8> {
    let mut rng = Rng::new(seed);
    let mut out = Vec::new();
    let mut n = 0;
    while n < lines {
        match kind {
            Workload::Log => {
                log_line(&mut rng, &mut out, n);
                n += 1;
            }
            Workload::FullScreen => {
                for _ in 0..20 {
                    log_line(&mut rng, &mut out, n);
                    n += 1;
                }
                // Agents report status around their full-screen sessions.
                out.extend_from_slice(b"\x1b]7501;state=working:app=wl\x07");
                out.extend_from_slice(b"\x1b[?1049h\x1b[?1h\x1b=\x1b[?1000;1006h\x1b[?25l");
                for _ in 0..(5 + rng.below(20)) {
                    frame(&mut rng, &mut out, cols, rows, n);
                    n += 1;
                }
                out.extend_from_slice(b"\x1b[?25h\x1b[?1000;1006l\x1b[?1l\x1b>\x1b[?1049l");
                out.extend_from_slice(b"\x1b]7501;state=done:app=wl\x1b\\\x1b]133;A\x07");
            }
            Workload::Mixed => {
                out.extend_from_slice(format!("\x1b]0;job {n}\x07").as_bytes());
                out.extend_from_slice(
                    format!("\x1b]7501;state=working:id=job:progress={}\x07", n % 101).as_bytes(),
                );
                for _ in 0..(1 + rng.below(30)) {
                    log_line(&mut rng, &mut out, n);
                    n += 1;
                }
                out.extend_from_slice(b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\ ");
                if rng.below(2) == 0 {
                    out.extend_from_slice(b"\x1b[?2004h\x1b[4 q");
                } else {
                    out.extend_from_slice(b"\x1b[?2004l\x1b[0 q");
                }
                if rng.below(4) == 0 {
                    out.extend_from_slice(b"\x1b[?1049h");
                    frame(&mut rng, &mut out, cols, rows, n);
                    n += 1;
                    if rng.below(2) == 0 {
                        out.extend_from_slice(b"\x1b[?1049l");
                    }
                }
                // Not from `rng`: the rest of the workload stays as before.
                if n % 3 == 0 {
                    out.extend_from_slice(b"\x1b]7501;state=blocked:kind=question:id=job\x1b\\");
                }
                // Partial line, so wrapping and the cursor column vary.
                out.extend_from_slice(WORDS[rng.below(WORDS.len() as u64) as usize].as_bytes());
            }
        }
    }
    if kind == Workload::Mixed {
        out.extend_from_slice(b"\x1b[?1049l\r\nend\r\n");
    }
    out
}

/// `data` with OSC 7501 capability probes (each followed by a DA1 query, as
/// Claude Code sends them) after some line ends.
pub fn with_probes(data: &[u8], seed: u64) -> Vec<u8> {
    let mut rng = Rng::new(seed ^ 0x7501);
    let mut out = Vec::with_capacity(data.len() + data.len() / 100);
    for line in data.split_inclusive(|&b| b == b'\n') {
        out.extend_from_slice(line);
        if line.ends_with(b"\r\n") && rng.below(40) == 0 {
            out.extend_from_slice(b"\x1b]7501;?\x07\x1b[c");
        }
    }
    out
}

/// What clients receive for program output `data`: probes removed.
pub fn visible(data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    crate::status::scan::Scanner::default().feed(&mut out, false, &mut Vec::new());
    out
}

/// Everything a user can see or a program can observe, in comparable form.
#[derive(Debug, PartialEq, Eq)]
pub struct State {
    pub screen: Screen,
    pub cursor: (u16, u16),
    /// Where DECRC would put the cursor.
    pub saved_cursor: (u16, u16),
    pub pending_wrap: bool,
    pub cursor_visible: bool,
    pub title: String,
    pub modes: Vec<(u16, bool)>,
    /// VT-formatted active screen with history, then the primary screen
    /// when the alternate one is active.
    pub content: Vec<String>,
}

const MODES: [Mode; 16] = [
    Mode::INSERT,
    Mode::DECCKM,
    Mode::ORIGIN,
    Mode::WRAPAROUND,
    Mode::CURSOR_VISIBLE,
    Mode::KEYPAD_KEYS,
    Mode::NORMAL_MOUSE,
    Mode::BUTTON_MOUSE,
    Mode::ANY_MOUSE,
    Mode::SGR_MOUSE,
    Mode::ALT_SCREEN_LEGACY,
    Mode::ALT_SCREEN,
    Mode::ALT_SCREEN_SAVE,
    Mode::BRACKETED_PASTE,
    Mode::SYNC_OUTPUT,
    Mode::FOCUS_EVENT,
];

fn format(term: &Terminal) -> String {
    let all = crate::vt::whole_screen(term).expect("selection");
    let opts = FormatterOptions::new()
        .with_selection(&all)
        .with_format(Format::Vt)
        .with_palette(true)
        .with_modes(true)
        .with_scrolling_region(true)
        .with_cursor(true)
        .with_style(true)
        .with_hyperlink(true);
    let mut out = Vec::new();
    Formatter::new(term, opts)
        .and_then(|mut f| f.format_to(&mut out))
        .expect("format");
    String::from_utf8_lossy(&out).into_owned()
}

/// Captures the comparable state of `term`.
pub fn state(term: &Terminal) -> State {
    let screen = term.active_screen().expect("screen");
    let mut content = vec![format(term)];
    if screen == Screen::Alternate {
        let bytes = snapshot::encode(term).expect("encode");
        let mut copy = snapshot::Decoder::from_slice(&bytes)
            .decode()
            .expect("decode");
        copy.vt_write(b"\x18\x1b[?1049l");
        content.push(format(&copy));
    }
    let bytes = snapshot::encode(term).expect("encode");
    let mut probe = snapshot::Decoder::from_slice(&bytes)
        .decode()
        .expect("decode");
    probe.vt_write(b"\x18\x1b8");
    State {
        saved_cursor: (probe.cursor_x().expect("x"), probe.cursor_y().expect("y")),
        screen,
        cursor: (term.cursor_x().expect("x"), term.cursor_y().expect("y")),
        pending_wrap: term.is_cursor_pending_wrap().expect("wrap"),
        cursor_visible: term.is_cursor_visible().expect("visible"),
        title: term.title().expect("title").to_owned(),
        modes: MODES
            .iter()
            .map(|m| (m.value(), term.mode(*m).expect("mode")))
            .collect(),
        content,
    }
}

/// Rows of history on the active screen.
pub fn scrollback_rows(term: &Terminal) -> usize {
    term.scrollback_rows().expect("scrollback rows")
}

/// Asserts equal states, showing where the content first differs.
#[track_caller]
pub fn assert_same(got: &State, want: &State, context: &str) {
    if got == want {
        return;
    }
    for (i, (g, w)) in got.content.iter().zip(&want.content).enumerate() {
        if g != w {
            let at = g.bytes().zip(w.bytes()).take_while(|(a, b)| a == b).count();
            let window = |s: &str| {
                let start = s.floor_char_boundary(at.saturating_sub(120));
                let end = s.ceil_char_boundary((at + 120).min(s.len()));
                s[start..end].escape_debug().to_string()
            };
            panic!(
                "{context}: content[{i}] differs at byte {at}\n got: {}\nwant: {}",
                window(g),
                window(w)
            );
        }
    }
    let strip = |s: &State| State {
        content: vec![],
        title: s.title.clone(),
        modes: s.modes.clone(),
        ..*s
    };
    assert_eq!(
        strip(got),
        strip(want),
        "{context}: state differs (content count {} vs {})",
        got.content.len(),
        want.content.len()
    );
}
