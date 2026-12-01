//! One visible pane: a client-side emulator (the daemon's engine) fed by the
//! attachment, drawn into the ratatui buffer (research R2), the encoders that
//! turn keys, mouse and paste into what the program asked for (R3), and its
//! scrollback and selection (R11).

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use divider_client::AttachEvent;
use ghostty_vt::render::{CellIterator, RenderState, RowIterator};
use ghostty_vt::screen::{CellContentTag, CellWide, Screen};
use ghostty_vt::selection::{FormatOptions, Selection};
use ghostty_vt::style::{RgbColor, StyleColor, Underline};
use ghostty_vt::terminal::{Event, Mode, Point, PointCoordinate, ScrollViewport};
use ghostty_vt::{Terminal, TerminalOptions, key, mouse};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use tokio::sync::mpsc::UnboundedSender;
use unicode_width::UnicodeWidthStr;

use super::theme::{Rgb, Theme};

/// History kept per pane, like the daemon (the attach snapshot carries it).
const HISTORY_LINES: usize = 10_000;
const HISTORY_BYTES: usize = 16 * 1024 * 1024;
/// Nominal cell size for the program's pixel-size queries.
const CELL_PX: (u32, u32) = (8, 16);

/// What a pane tells its attachment task.
#[derive(Debug)]
pub enum PaneCmd {
    Input(Vec<u8>),
    Resize(u16, u16),
    Focus(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneState {
    Attaching,
    Live,
    Exited(Option<u32>),
    /// The session is gone (killed elsewhere).
    Ended,
    /// Detached by another client; reattached on a click or key.
    Detached,
    /// The serving daemon lost its link to the session's host (spec 011);
    /// reattached at `Pane::resume` on a click or Enter.
    Unreachable,
    Failed(String),
}

/// A cell of the whole screen, history included (row-major order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct At {
    pub row: u32,
    pub col: u16,
}

/// What feeding output produced besides the screen.
#[derive(Debug, Default)]
pub struct Effects {
    /// The emulator's answers to the program's queries.
    pub replies: Vec<u8>,
    /// Text the program put on the clipboard (OSC 52).
    pub clipboard: Vec<Vec<u8>>,
}

pub struct Pane {
    pub session: u64,
    pub generation: u64,
    pub state: PaneState,
    pub cmd: Option<UnboundedSender<PaneCmd>>,
    /// Last value sent with `set_focused`.
    pub focused_sent: Option<bool>,
    pub selection: Option<(At, At)>,
    pub copy_cursor: Option<At>,
    /// Output position to reattach at after `Unreachable` (exact resume).
    pub resume: Option<u64>,
    term: Terminal,
    render: RenderState,
    rows: RowIterator,
    cells: CellIterator,
    keys: key::Encoder,
    mouse: mouse::Encoder,
    buttons: u8,
    dirty: bool,
    cache: Vec<Cell>,
    cache_size: (u16, u16),
    cursor: Option<(u16, u16)>,
    scratch: String,
}

type VtResult<T> = Result<T, ghostty_vt::Error>;

impl Pane {
    pub fn new(
        session: u64,
        generation: u64,
        cols: u16,
        rows: u16,
        theme: &Theme,
    ) -> VtResult<Pane> {
        let mut term = Terminal::new(TerminalOptions {
            cols: cols.max(1),
            rows: rows.max(1),
            max_scrollback: HISTORY_BYTES,
        })?;
        term.set_scrollback_max_lines(Some(HISTORY_LINES))?;
        let rgb = |c: Rgb| RgbColor {
            r: c.0,
            g: c.1,
            b: c.2,
        };
        // Colour queries get Divider's terminal colours.
        term.set_default_fg_color(Some(rgb(theme.tokens.terminal_fg)))?;
        term.set_default_bg_color(Some(rgb(theme.tokens.content)))?;
        term.resize(cols.max(1), rows.max(1), CELL_PX.0, CELL_PX.1)?;
        Ok(Pane {
            session,
            generation,
            state: PaneState::Attaching,
            cmd: None,
            focused_sent: None,
            selection: None,
            copy_cursor: None,
            resume: None,
            term,
            render: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            keys: key::Encoder::new()?,
            mouse: mouse::Encoder::new()?,
            buttons: 0,
            dirty: true,
            cache: Vec::new(),
            cache_size: (0, 0),
            cursor: None,
            scratch: String::new(),
        })
    }

    pub fn send(&self, cmd: PaneCmd) {
        if let Some(tx) = &self.cmd {
            let _ = tx.send(cmd);
        }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.term.cols().unwrap_or(1), self.term.rows().unwrap_or(1))
    }

    /// Resizes the emulator (the attachment is told separately).
    pub fn resize(&mut self, cols: u16, rows: u16) {
        if self.size() != (cols, rows) && cols > 0 && rows > 0 {
            let _ = self.term.resize(cols, rows, CELL_PX.0, CELL_PX.1);
            self.dirty = true;
        }
    }

    /// Applies an attachment event in stream order.
    pub fn feed(&mut self, event: &AttachEvent, fx: &mut Effects) {
        match event {
            AttachEvent::Snapshot { bytes, .. } => {
                self.term.vt_write(bytes);
                // A replayed screen's queries were answered long ago.
                self.term.events().for_each(drop);
                self.state = PaneState::Live;
            }
            AttachEvent::Output { bytes, .. } => {
                self.term.vt_write(bytes);
                for ev in self.term.events() {
                    match ev {
                        Event::PtyWrite(reply) => fx.replies.extend_from_slice(&reply),
                        Event::ClipboardWrite(w) => {
                            if let Some(c) = w
                                .contents
                                .into_iter()
                                .find(|c| c.mime.starts_with("text/plain"))
                            {
                                fx.clipboard.push(c.data);
                            }
                        }
                        _ => {}
                    }
                }
                if self.state == PaneState::Attaching {
                    self.state = PaneState::Live;
                }
            }
            AttachEvent::Resized { cols, rows } => self.resize(*cols, *rows),
            AttachEvent::Exited { exit_code } => self.state = PaneState::Exited(*exit_code),
            AttachEvent::Detached | AttachEvent::Unreachable => {}
        }
        self.dirty = true;
    }

    fn mode(&self, mode: Mode) -> bool {
        self.term.mode(mode).unwrap_or(false)
    }

    pub fn tracks_mouse(&self) -> bool {
        self.term.is_mouse_tracking().unwrap_or(false)
    }

    /// Wheel in the alternate screen becomes arrow keys (mode 1007).
    pub fn alt_scroll(&self) -> bool {
        self.term.active_screen().ok() == Some(Screen::Alternate) && self.mode(Mode::ALT_SCROLL)
    }

    /// Rows between the viewport's bottom and the live screen's.
    pub fn scrolled(&self) -> u64 {
        self.term
            .scrollbar()
            .map(|s| s.total.saturating_sub(s.offset + s.len))
            .unwrap_or(0)
    }

    /// Scrolls history; negative is up.
    pub fn scroll(&mut self, delta: isize) {
        self.term.scroll_viewport(ScrollViewport::Delta(delta));
        self.dirty = true;
    }

    pub fn scroll_to(&mut self, top: bool) {
        self.term.scroll_viewport(if top {
            ScrollViewport::Top
        } else {
            ScrollViewport::Bottom
        });
        self.dirty = true;
    }

    /// The whole-screen row of viewport row `y`.
    pub fn screen_row(&self, y: u16) -> u32 {
        let offset = self.term.scrollbar().map_or(0, |s| s.offset);
        u32::try_from(offset)
            .unwrap_or(u32::MAX)
            .saturating_add(u32::from(y))
    }

    /// Whole-screen rows (history and screen).
    pub fn total_rows(&self) -> u32 {
        self.term
            .scrollbar()
            .map_or(0, |s| u32::try_from(s.total).unwrap_or(u32::MAX))
    }

    /// Keeps whole-screen row `row` inside the viewport.
    pub fn reveal(&mut self, row: u32) {
        let top = self.screen_row(0);
        let (_, rows) = self.size();
        if row < top {
            self.scroll(-(isize::try_from(top - row).unwrap_or(isize::MAX)));
        } else if row >= top + u32::from(rows) {
            self.scroll(isize::try_from(row + 1 - top - u32::from(rows)).unwrap_or(0));
        }
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// The text between two whole-screen cells, wrapped lines joined.
    pub fn text(&self, a: At, b: At) -> String {
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        let point = |at: At| {
            self.term.grid_ref(Point::Screen(PointCoordinate {
                x: at.col,
                y: at.row,
            }))
        };
        let (Ok(s), Ok(e)) = (point(s), point(e)) else {
            return String::new();
        };
        let sel = Selection::new(s, e, false);
        self.term
            .format_selection_alloc(
                FormatOptions::new()
                    .with_selection(&sel)
                    .with_emit_format(ghostty_vt::fmt::Format::Plain)
                    .with_unwrap(true)
                    .with_trim(true),
            )
            .ok()
            .flatten()
            .map_or_else(String::new, |b| String::from_utf8_lossy(&b).into_owned())
    }

    /// The viewport as text, one line per row, trailing blanks dropped.
    #[cfg(all(test, unix))]
    pub fn screen_text(&self) -> String {
        let (cols, rows) = self.size();
        let top = self.screen_row(0);
        let mut lines: Vec<String> = (0..u32::from(rows))
            .map(|r| {
                self.text(
                    At {
                        row: top + r,
                        col: 0,
                    },
                    At {
                        row: top + r,
                        col: cols - 1,
                    },
                )
                .trim_end()
                .to_owned()
            })
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Where the cursor is drawn inside the pane, when visible.
    pub fn cursor(&self) -> Option<(u16, u16)> {
        self.cursor
    }

    /// Draws the screen into `area` (its inner rectangle).
    pub fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let size = (area.width, area.height);
        let held = self.mode(Mode::SYNC_OUTPUT) && self.cache_size == size;
        if (self.dirty || self.cache_size != size) && !held {
            self.cache_size = size;
            self.cache.clear();
            self.cache.resize(
                usize::from(area.width) * usize::from(area.height),
                Cell::default(),
            );
            self.cursor = self.rebuild(size, theme).unwrap_or(None);
            self.dirty = false;
        }
        for y in 0..area.height {
            for x in 0..area.width {
                let i = usize::from(y) * usize::from(area.width) + usize::from(x);
                if let (Some(src), Some(dst)) =
                    (self.cache.get(i), buf.cell_mut((area.x + x, area.y + y)))
                {
                    *dst = src.clone();
                }
            }
        }
    }

    fn rebuild(&mut self, (w, h): (u16, u16), theme: &Theme) -> VtResult<Option<(u16, u16)>> {
        let top = self.screen_row(0);
        let selection = self
            .selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
        let copy = self.copy_cursor;
        let snapshot = self.render.update(&self.term)?;
        let raw_cursor = snapshot.cursor()?;
        let mut rows = self.rows.update(&snapshot)?;
        let mut y = 0u16;
        while let Some(row) = rows.next() {
            if y >= h {
                break;
            }
            let mut cells = self.cells.update(row)?;
            let mut x = 0u16;
            while let Some(cell) = cells.next() {
                if x >= w {
                    break;
                }
                let raw = cell.raw_cell()?;
                let wide = raw.wide()?;
                let out = &mut self.cache[usize::from(y) * usize::from(w) + usize::from(x)];
                if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                    x += 1;
                    continue;
                }
                self.scratch.clear();
                cell.graphemes_utf8(&mut self.scratch)?;
                let expected = if wide == CellWide::Wide { 2 } else { 1 };
                let symbol = match self.scratch.width() {
                    _ if self.scratch.is_empty() => " ",
                    n if n == expected || (expected == 2 && n == 1) => self.scratch.as_str(),
                    // The host terminal would draw it at another width
                    // and shift the borders: draw a stand-in instead.
                    0 => " ",
                    _ => "?",
                };
                let mut style = if cell.has_styling()? {
                    let s = cell.style()?;
                    let mut style = cell_style(&s, theme);
                    if s.bg_color == StyleColor::None {
                        style.bg = match raw.content_tag()? {
                            CellContentTag::BgColorPalette => {
                                Some(Color::Indexed(raw.bg_color_palette()?.0))
                            }
                            CellContentTag::BgColorRgb => {
                                let c = raw.bg_color_rgb()?;
                                Some(theme.color(Rgb(c.r, c.g, c.b)))
                            }
                            _ => None,
                        };
                    }
                    style
                } else {
                    Style::new()
                };
                let at = At {
                    row: top + u32::from(y),
                    col: x,
                };
                if selection.is_some_and(|(a, b)| a <= at && at <= b) || copy == Some(at) {
                    style = style.add_modifier(Modifier::REVERSED);
                }
                out.set_symbol(symbol).set_style(style);
                x += 1;
            }
            y += 1;
        }
        let cursor = raw_cursor
            .viewport
            .filter(|_| raw_cursor.visible && copy.is_none())
            .map(|p| (p.x, p.y))
            .filter(|(x, y)| *x < w && *y < h);
        snapshot.clean()?;
        Ok(cursor)
    }

    /// Bytes for a key press (empty when the program does not want it).
    pub fn encode_key(&mut self, ev: &KeyEvent) -> Vec<u8> {
        let kitty = self
            .term
            .kitty_keyboard_flags()
            .is_ok_and(|f| !f.is_empty());
        let plain_mods = ev.modifiers - KeyModifiers::SHIFT;
        // Shift+Enter is a newline for agents, as in the desktop.
        if ev.code == KeyCode::Enter
            && ev.modifiers == KeyModifiers::SHIFT
            && !kitty
            && plain_mods.is_empty()
        {
            return if ev.kind == KeyEventKind::Release {
                Vec::new()
            } else {
                b"\n".to_vec()
            };
        }
        let Some((code, text, unshifted)) = key_of(ev.code) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let Ok(mut event) = key::Event::new() else {
            return out;
        };
        event.set_action(match ev.kind {
            KeyEventKind::Press => key::Action::Press,
            KeyEventKind::Repeat => key::Action::Repeat,
            KeyEventKind::Release => key::Action::Release,
        });
        let mut mods = key::Mods::empty();
        mods.set(
            key::Mods::SHIFT,
            ev.modifiers.contains(KeyModifiers::SHIFT) || ev.code == KeyCode::BackTab,
        );
        mods.set(
            key::Mods::CTRL,
            ev.modifiers.contains(KeyModifiers::CONTROL),
        );
        mods.set(key::Mods::ALT, ev.modifiers.contains(KeyModifiers::ALT));
        mods.set(key::Mods::SUPER, ev.modifiers.contains(KeyModifiers::SUPER));
        event.set_key(code).set_mods(mods).set_utf8(text);
        if let Some(c) = unshifted {
            event.set_unshifted_codepoint(c);
        }
        self.keys.set_options_from_terminal(&self.term);
        let _ = self.keys.encode_to_vec(&event, &mut out);
        out
    }

    /// Bytes for pasted text: bracketed when the program enabled 2004.
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        let mut data = text.as_bytes().to_vec();
        let mut buf = vec![0u8; data.len() + 16];
        match ghostty_vt::paste::encode(&mut data, self.mode(Mode::BRACKETED_PASTE), &mut buf) {
            Ok(n) => {
                buf.truncate(n);
                buf
            }
            Err(_) => Vec::new(),
        }
    }

    /// Bytes for a mouse event at pane cell (`col`, `row`), for a program
    /// that tracks the mouse (empty when its mode ignores this event).
    pub fn encode_mouse(
        &mut self,
        kind: MouseEventKind,
        modifiers: KeyModifiers,
        col: u16,
        row: u16,
    ) -> Vec<u8> {
        let button = |b: MouseButton| match b {
            MouseButton::Left => mouse::Button::Left,
            MouseButton::Right => mouse::Button::Right,
            MouseButton::Middle => mouse::Button::Middle,
        };
        let (action, btn) = match kind {
            MouseEventKind::Down(b) => {
                self.buttons = self.buttons.saturating_add(1);
                (mouse::Action::Press, Some(button(b)))
            }
            MouseEventKind::Up(b) => {
                self.buttons = self.buttons.saturating_sub(1);
                (mouse::Action::Release, Some(button(b)))
            }
            MouseEventKind::Drag(b) => (mouse::Action::Motion, Some(button(b))),
            MouseEventKind::Moved => (mouse::Action::Motion, None),
            MouseEventKind::ScrollUp => (mouse::Action::Press, Some(mouse::Button::Four)),
            MouseEventKind::ScrollDown => (mouse::Action::Press, Some(mouse::Button::Five)),
            MouseEventKind::ScrollLeft => (mouse::Action::Press, Some(mouse::Button::Six)),
            MouseEventKind::ScrollRight => (mouse::Action::Press, Some(mouse::Button::Seven)),
        };
        let (cols, rows) = self.size();
        self.mouse
            .set_options_from_terminal(&self.term)
            .set_any_button_pressed(self.buttons > 0)
            .set_size(mouse::EncoderSize {
                screen_width: u32::from(cols),
                screen_height: u32::from(rows),
                cell_width: 1,
                cell_height: 1,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            });
        let mut out = Vec::new();
        let Ok(mut event) = mouse::Event::new() else {
            return out;
        };
        let mut mods = key::Mods::empty();
        mods.set(key::Mods::SHIFT, modifiers.contains(KeyModifiers::SHIFT));
        mods.set(key::Mods::CTRL, modifiers.contains(KeyModifiers::CONTROL));
        mods.set(key::Mods::ALT, modifiers.contains(KeyModifiers::ALT));
        event
            .set_action(action)
            .set_button(btn)
            .set_mods(mods)
            .set_position(mouse::Position {
                x: f32::from(col),
                y: f32::from(row),
            });
        let _ = self.mouse.encode_to_vec(&event, &mut out);
        out
    }

    /// Focus in/out report, when the program asked for them (mode 1004).
    pub fn encode_focus(&self, focused: bool) -> Vec<u8> {
        if !self.mode(Mode::FOCUS_EVENT) {
            return Vec::new();
        }
        let event = if focused {
            ghostty_vt::focus::Event::Gained
        } else {
            ghostty_vt::focus::Event::Lost
        };
        let mut buf = [0u8; 8];
        event
            .encode(&mut buf)
            .map(|n| buf[..n].to_vec())
            .unwrap_or_default()
    }
}

fn color(c: StyleColor, theme: &Theme) -> Option<Color> {
    match c {
        StyleColor::None => None,
        StyleColor::Palette(i) => Some(Color::Indexed(i.0)),
        StyleColor::Rgb(c) => Some(theme.color(Rgb(c.r, c.g, c.b))),
    }
}

/// A program's cell style; unset colours stay unset (the terminal's own).
fn cell_style(s: &ghostty_vt::style::Style, theme: &Theme) -> Style {
    let mut style = Style::new();
    style.fg = color(s.fg_color, theme);
    style.bg = color(s.bg_color, theme);
    let mut m = Modifier::empty();
    m.set(Modifier::BOLD, s.bold);
    m.set(Modifier::ITALIC, s.italic);
    m.set(Modifier::DIM, s.faint);
    m.set(Modifier::SLOW_BLINK, s.blink);
    m.set(Modifier::REVERSED, s.inverse);
    m.set(Modifier::HIDDEN, s.invisible);
    m.set(Modifier::CROSSED_OUT, s.strikethrough);
    m.set(Modifier::UNDERLINED, s.underline != Underline::None);
    style.add_modifier(m)
}

/// Ghostty's key, text and unshifted codepoint for a crossterm key code.
fn key_of(code: KeyCode) -> Option<(key::Key, Option<String>, Option<char>)> {
    use key::Key;
    let named = |k: Key| Some((k, None, None));
    match code {
        KeyCode::Char(c) => {
            let lower = c.to_ascii_lowercase();
            let k = if lower.is_ascii_lowercase() {
                Key::try_from(Key::A as i32 + i32::from(lower as u8 - b'a'))
                    .unwrap_or(Key::Unidentified)
            } else if c.is_ascii_digit() {
                Key::try_from(Key::Digit0 as i32 + i32::from(c as u8 - b'0'))
                    .unwrap_or(Key::Unidentified)
            } else {
                match c {
                    ' ' => Key::Space,
                    '-' => Key::Minus,
                    '=' => Key::Equal,
                    '[' => Key::BracketLeft,
                    ']' => Key::BracketRight,
                    '\\' => Key::Backslash,
                    ';' => Key::Semicolon,
                    '\'' => Key::Quote,
                    ',' => Key::Comma,
                    '.' => Key::Period,
                    '/' => Key::Slash,
                    '`' => Key::Backquote,
                    _ => Key::Unidentified,
                }
            };
            let unshifted =
                (k != Key::Unidentified).then_some(if c.is_ascii_alphabetic() { lower } else { c });
            Some((k, Some(c.to_string()), unshifted))
        }
        KeyCode::Enter => named(Key::Enter),
        KeyCode::Esc => named(Key::Escape),
        KeyCode::Backspace => named(Key::Backspace),
        KeyCode::Tab | KeyCode::BackTab => named(Key::Tab),
        KeyCode::Up => named(Key::ArrowUp),
        KeyCode::Down => named(Key::ArrowDown),
        KeyCode::Left => named(Key::ArrowLeft),
        KeyCode::Right => named(Key::ArrowRight),
        KeyCode::Home => named(Key::Home),
        KeyCode::End => named(Key::End),
        KeyCode::PageUp => named(Key::PageUp),
        KeyCode::PageDown => named(Key::PageDown),
        KeyCode::Delete => named(Key::Delete),
        KeyCode::Insert => named(Key::Insert),
        KeyCode::F(n @ 1..=25) => Key::try_from(Key::F1 as i32 + i32::from(n) - 1)
            .ok()
            .map(|k| (k, None, None)),
        _ => None,
    }
}

/// OSC 52: puts `text` on the clipboard of the terminal the TUI runs in —
/// the local clipboard even over SSH.
pub fn osc52(text: &[u8]) -> Vec<u8> {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = b"\x1b]52;c;".to_vec();
    for chunk in text.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ABC[(n >> (18 - 6 * i) & 63) as usize]
            } else {
                b'='
            });
        }
    }
    out.push(0x07);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme::{Depth, NIGHT};

    const THEME: Theme = Theme {
        tokens: NIGHT,
        depth: Depth::TrueColor,
    };

    fn pane(cols: u16, rows: u16) -> Pane {
        Pane::new(1, 1, cols, rows, &THEME).unwrap()
    }

    fn out(p: &mut Pane, bytes: &[u8]) -> Effects {
        let mut fx = Effects::default();
        p.feed(
            &AttachEvent::Output {
                seq: 0,
                bytes: bytes.to_vec(),
            },
            &mut fx,
        );
        fx
    }

    fn draw(p: &mut Pane, w: u16, h: u16) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        p.render(Rect::new(0, 0, w, h), &mut buf, &THEME);
        buf
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_owned())
            .collect::<String>()
    }

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn renders_text_colours_and_wide_cells() {
        let mut p = pane(10, 3);
        out(
            &mut p,
            "a\x1b[31mb\x1b[38;2;1;2;3mc\x1b[0m\x1b[44md\x1b[0m\r\n漢x".as_bytes(),
        );
        let buf = draw(&mut p, 10, 3);
        assert_eq!(row(&buf, 0), "abcd      ");
        assert_eq!(buf[(0, 0)].fg, Color::Reset, "default colours stay unset");
        assert_eq!(buf[(0, 0)].bg, Color::Reset);
        assert_eq!(
            buf[(1, 0)].fg,
            Color::Indexed(1),
            "palette stays the host's"
        );
        assert_eq!(buf[(2, 0)].fg, Color::Rgb(1, 2, 3));
        assert_eq!(buf[(3, 0)].bg, Color::Indexed(4));
        assert_eq!(buf[(0, 1)].symbol(), "漢");
        assert_eq!(buf[(2, 1)].symbol(), "x");
        assert_eq!(p.cursor(), Some((3, 1)));
        let t256 = Theme {
            depth: Depth::Ansi256,
            ..THEME
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        p.mark_dirty();
        p.render(Rect::new(0, 0, 10, 3), &mut buf, &t256);
        assert!(matches!(buf[(2, 0)].fg, Color::Indexed(_)));
    }

    #[test]
    fn replies_go_back_but_not_from_a_snapshot() {
        let mut p = pane(10, 3);
        let mut fx = Effects::default();
        p.feed(
            &AttachEvent::Snapshot {
                seq: 0,
                bytes: b"\x1b[6n".to_vec(),
            },
            &mut fx,
        );
        assert!(fx.replies.is_empty());
        assert_eq!(p.state, PaneState::Live);
        let fx = out(&mut p, b"\x1b[6n");
        assert_eq!(fx.replies, b"\x1b[1;1R");
        let fx = out(&mut p, b"\x1b]52;c;aGk=\x07");
        assert_eq!(fx.clipboard, vec![b"hi".to_vec()]);
    }

    #[test]
    fn keys_follow_the_programs_modes() {
        let mut p = pane(10, 3);
        let none = KeyModifiers::NONE;
        assert_eq!(p.encode_key(&key(KeyCode::Char('a'), none)), b"a");
        assert_eq!(
            p.encode_key(&key(KeyCode::Char('A'), KeyModifiers::SHIFT)),
            b"A"
        );
        assert_eq!(
            p.encode_key(&key(KeyCode::Char('b'), KeyModifiers::CONTROL)),
            b"\x02"
        );
        assert_eq!(
            p.encode_key(&key(KeyCode::Char('x'), KeyModifiers::ALT)),
            b"\x1bx"
        );
        assert_eq!(p.encode_key(&key(KeyCode::Char('ą'), none)), "ą".as_bytes());
        assert_eq!(p.encode_key(&key(KeyCode::Enter, none)), b"\r");
        assert_eq!(
            p.encode_key(&key(KeyCode::Enter, KeyModifiers::SHIFT)),
            b"\n"
        );
        assert_eq!(p.encode_key(&key(KeyCode::Backspace, none)), b"\x7f");
        assert_eq!(p.encode_key(&key(KeyCode::Up, none)), b"\x1b[A");
        assert_eq!(p.encode_key(&key(KeyCode::F(1), none)), b"\x1bOP");
        let mut release = key(KeyCode::Char('a'), none);
        release.kind = KeyEventKind::Release;
        assert!(p.encode_key(&release).is_empty());
        // Application cursor keys.
        out(&mut p, b"\x1b[?1h");
        assert_eq!(p.encode_key(&key(KeyCode::Up, none)), b"\x1bOA");
        // Kitty keyboard protocol (disambiguate).
        out(&mut p, b"\x1b[>1u");
        assert_eq!(p.encode_key(&key(KeyCode::Esc, none)), b"\x1b[27u");
        assert_eq!(
            p.encode_key(&key(KeyCode::Enter, KeyModifiers::SHIFT)),
            b"\x1b[13;2u"
        );
    }

    #[test]
    fn paste_and_mouse_follow_the_programs_modes() {
        let mut p = pane(10, 5);
        assert_eq!(p.encode_paste("a\nb"), b"a\rb");
        out(&mut p, b"\x1b[?2004h");
        assert_eq!(p.encode_paste("a\x1b[201~b"), b"\x1b[200~a [201~b\x1b[201~");
        assert!(!p.tracks_mouse());
        out(&mut p, b"\x1b[?1000h\x1b[?1006h");
        assert!(p.tracks_mouse());
        let left = MouseButton::Left;
        assert_eq!(
            p.encode_mouse(MouseEventKind::Down(left), KeyModifiers::NONE, 2, 3),
            b"\x1b[<0;3;4M"
        );
        assert_eq!(
            p.encode_mouse(MouseEventKind::Up(left), KeyModifiers::NONE, 2, 3),
            b"\x1b[<0;3;4m"
        );
        assert_eq!(
            p.encode_mouse(MouseEventKind::ScrollUp, KeyModifiers::NONE, 0, 0),
            b"\x1b[<64;1;1M"
        );
        // Motion is not reported in mode 1000.
        assert!(
            p.encode_mouse(MouseEventKind::Moved, KeyModifiers::NONE, 1, 1)
                .is_empty()
        );
        assert!(p.encode_focus(true).is_empty());
        out(&mut p, b"\x1b[?1004h");
        assert_eq!(p.encode_focus(true), b"\x1b[I");
        assert_eq!(p.encode_focus(false), b"\x1b[O");
    }

    #[test]
    fn history_scrolls_and_selection_copies() {
        let mut p = pane(20, 4);
        for i in 1..=30 {
            out(&mut p, format!("line {i}\r\n").as_bytes());
        }
        assert_eq!(p.scrolled(), 0);
        p.scroll(-10);
        assert_eq!(p.scrolled(), 10);
        let buf = draw(&mut p, 20, 4);
        // 30 lines and the cursor's empty row: the screen shows 28–30.
        assert!(row(&buf, 0).starts_with("line 18"), "{}", row(&buf, 0));
        let top = p.screen_row(0);
        p.selection = Some((
            At {
                row: top + 1,
                col: 5,
            },
            At { row: top, col: 0 },
        ));
        assert_eq!(
            p.text(
                At { row: top, col: 0 },
                At {
                    row: top + 1,
                    col: 6
                }
            ),
            "line 18\nline 19"
        );
        p.mark_dirty();
        let buf = draw(&mut p, 20, 4);
        assert!(buf[(0, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(7, 1)].modifier.contains(Modifier::REVERSED));
        p.scroll_to(false);
        assert_eq!(p.scrolled(), 0);
        p.reveal(top);
        assert_eq!(p.screen_row(0), top);
    }

    #[test]
    fn mismatched_widths_never_shift_the_row() {
        let mut p = pane(6, 1);
        // U+00AD (soft hyphen) is width 0 for unicode-width; a lone
        // combining mark has no base.
        out(&mut p, "a\u{301}b".as_bytes());
        let buf = draw(&mut p, 6, 1);
        let total: usize = (0..6).map(|x| buf[(x, 0)].symbol().width().max(1)).sum();
        assert_eq!(total, 6);
    }

    #[test]
    fn osc52_is_base64() {
        assert_eq!(osc52(b"hi"), b"\x1b]52;c;aGk=\x07");
        assert_eq!(osc52(b"abc"), b"\x1b]52;c;YWJj\x07");
        assert_eq!(osc52(b"a"), b"\x1b]52;c;YQ==\x07");
        assert_eq!(
            osc52("zażółć".as_bytes()),
            b"\x1b]52;c;emHFvMOzxYLEhw==\x07"
        );
    }
}
