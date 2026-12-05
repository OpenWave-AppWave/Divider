//! Server-side terminal state: the screen snapshot sent on attach.

use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::screen::Screen;
use ghostty_vt::selection::Selection;
use ghostty_vt::terminal::{Mode, Point, PointCoordinate};
use ghostty_vt::{Terminal, TerminalOptions, snapshot};

/// Scrollback kept per session (spec FR-007: screen + 10,000 lines).
pub const SCROLLBACK_LINES: usize = 10_000;
/// libghostty prunes whole pages, so the configured limit leaves headroom
/// for at least [`SCROLLBACK_LINES`] after a prune.
const SCROLLBACK_LIMIT: usize = SCROLLBACK_LINES + 1_000;
/// Byte cap for the emulator's scrollback, so a session stays within 32 MiB
/// together with the 4 MiB resume ring even with very wide lines.
pub const SCROLLBACK_BYTES: usize = 24 * 1024 * 1024;

/// Creates the emulator a session feeds: 10,000 lines of history and
/// continuation tracking, so a snapshot taken mid-sequence stays exact.
pub fn new_terminal(cols: u16, rows: u16) -> Result<Terminal, ghostty_vt::Error> {
    let mut term = Terminal::new(TerminalOptions {
        cols,
        rows,
        max_scrollback: SCROLLBACK_BYTES,
    })?;
    term.set_scrollback_max_lines(Some(SCROLLBACK_LIMIT))?;
    // Long enough for any CSI/OSC a program leaves open between two reads.
    term.set_continuation_max_bytes(64 * 1024)?;
    // Programs ask for colours (OSC 10/11) while no client is attached.
    term.set_default_fg_color(Some(ghostty_vt::style::RgbColor {
        r: 0xd8,
        g: 0xd8,
        b: 0xd8,
    }))?;
    term.set_default_bg_color(Some(ghostty_vt::style::RgbColor {
        r: 0x10,
        g: 0x10,
        b: 0x14,
    }))?;
    Ok(term)
}

/// VT bytes that turn a terminal of the same size into a copy of `term`:
/// screen, history, cursor, modes, colours, and unfinished parser input.
///
/// The formatter only sees the active screen, so with the alternate screen
/// active the primary screen (and its history) is formatted from a decoded
/// copy that leaves the alternate screen first.
pub fn vt_snapshot(term: &Terminal) -> Result<Vec<u8>, ghostty_vt::Error> {
    let mut out = Vec::with_capacity(256 * 1024);
    // RIS + erase scrollback: the receiver starts from a blank terminal.
    out.extend_from_slice(b"\x1bc\x1b[3J");
    if term.active_screen()? == Screen::Alternate {
        let (enter, leave) = alt_screen_switch(term)?;
        let mut primary = copy(term)?;
        primary.vt_write(leave);
        save_cursor(&primary, &mut out)?;
        format_screen(&primary, &mut out)?;
        // The scrolling region is shared by both screens and the formatter
        // emits it last: reset it so the alternate screen's rows are written
        // unconfined (its own region follows them), and put the cursor back
        // (DECSTBM homes it) for the enter sequence to save.
        let (x, y) = (primary.cursor_x()?, primary.cursor_y()?);
        out.extend_from_slice(format!("\x1b[r\x1b[{};{}H", y + 1, x + 1).as_bytes());
        out.extend_from_slice(enter);
    }
    save_cursor(term, &mut out)?;
    format_screen(term, &mut out)?;
    // The formatter does not carry the window title.
    let title = term.title()?;
    if !title.is_empty() {
        out.extend_from_slice(b"\x1b]2;");
        out.extend(title.bytes().filter(|b| !b.is_ascii_control()));
        out.extend_from_slice(b"\x1b\\");
    }
    out.extend_from_slice(&term.continuation()?);
    Ok(out)
}

/// An independent copy of `term` with any unfinished sequence dropped
/// (CAN), so bytes written to it are parsed on their own.
fn copy(term: &Terminal) -> Result<Terminal, ghostty_vt::Error> {
    let mut copy = snapshot::Decoder::from_slice(&snapshot::encode(term)?).decode()?;
    copy.vt_write(b"\x18");
    Ok(copy)
}

/// Stores the screen's saved cursor (DECSC), which the formatter does not
/// carry, so a later DECRC or `CSI ?1049l` lands where it would have.
fn save_cursor(term: &Terminal, out: &mut Vec<u8>) -> Result<(), ghostty_vt::Error> {
    let mut probe = copy(term)?;
    probe.vt_write(b"\x1b8");
    let (x, y) = (probe.cursor_x()?, probe.cursor_y()?);
    out.extend_from_slice(format!("\x1b[{};{}H\x1b7", y + 1, x + 1).as_bytes());
    Ok(())
}

/// The enter/leave sequences of the alternate-screen mode in use.
fn alt_screen_switch(term: &Terminal) -> Result<(&'static [u8], &'static [u8]), ghostty_vt::Error> {
    Ok(if term.mode(Mode::ALT_SCREEN_SAVE)? {
        (b"\x1b[?1049h", b"\x1b[?1049l")
    } else if term.mode(Mode::ALT_SCREEN)? {
        (b"\x1b[?1047h", b"\x1b[?1047l")
    } else {
        (b"\x1b[?47h", b"\x1b[?47l")
    })
}

/// A selection of the whole active screen including its history; without
/// one the formatter covers only the visible rows.
pub(crate) fn whole_screen(term: &Terminal) -> Result<Selection<'_>, ghostty_vt::Error> {
    let last_row = u32::try_from(term.total_rows()?.saturating_sub(1)).unwrap_or(u32::MAX);
    let start = term.grid_ref(Point::Screen(PointCoordinate { x: 0, y: 0 }))?;
    let end = term.grid_ref(Point::Screen(PointCoordinate {
        x: term.cols()?.saturating_sub(1),
        y: last_row,
    }))?;
    Ok(Selection::new(start, end, false))
}

fn format_screen(term: &Terminal, out: &mut Vec<u8>) -> Result<(), ghostty_vt::Error> {
    let all = whole_screen(term)?;
    let opts = FormatterOptions::new()
        .with_selection(&all)
        .with_format(Format::Vt)
        .with_unwrap(true)
        .with_palette(true)
        .with_modes(true)
        .with_scrolling_region(true)
        .with_tabstops(true)
        .with_pwd(true)
        .with_keyboard(true)
        .with_cursor(true)
        .with_style(true)
        .with_hyperlink(true)
        .with_protection(true)
        .with_kitty_keyboard(true)
        .with_charsets(true);
    Formatter::new(term, opts)?.format_to(out)
}

/// The active area (the visible screen, not scrolled history).
fn active_area(term: &Terminal) -> Result<Selection<'_>, ghostty_vt::Error> {
    let start = term.grid_ref(Point::Active(PointCoordinate { x: 0, y: 0 }))?;
    let end = term.grid_ref(Point::Active(PointCoordinate {
        x: term.cols()?.saturating_sub(1),
        y: u32::from(term.rows()?.saturating_sub(1)),
    }))?;
    Ok(Selection::new(start, end, false))
}

/// The live screen (active area, not scrolled history) as plain text, one
/// line per row: what screen rules read.
pub fn screen_text(term: &Terminal) -> Result<String, ghostty_vt::Error> {
    let area = active_area(term)?;
    let opts = FormatterOptions::new()
        .with_selection(&area)
        .with_format(Format::Plain);
    let mut out = Vec::new();
    Formatter::new(term, opts)?.format_to(&mut out)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Plain text for `session.read` (spec 004 research R6): the visible screen,
/// or with `lines` the last that many lines of history and screen, wrapped
/// rows joined and trailing blank lines dropped. Also whether history was
/// asked for but could not be included (alternate screen, or more lines than
/// the pruned history still holds).
pub fn plain_text(
    term: &Terminal,
    lines: Option<u32>,
) -> Result<(String, bool), ghostty_vt::Error> {
    let alternate = term.active_screen()? == Screen::Alternate;
    let area = match lines {
        Some(_) if !alternate => whole_screen(term)?,
        _ => active_area(term)?,
    };
    let opts = FormatterOptions::new()
        .with_selection(&area)
        .with_format(Format::Plain)
        .with_unwrap(true);
    let mut out = Vec::new();
    Formatter::new(term, opts)?.format_to(&mut out)?;
    let text = String::from_utf8_lossy(&out);
    let mut rows: Vec<&str> = text.lines().map(str::trim_end).collect();
    while rows.last() == Some(&"") {
        rows.pop();
    }
    let incomplete = match lines {
        Some(_) if alternate => true,
        Some(n) => n as usize > rows.len() && term.scrollback_rows()? >= SCROLLBACK_LINES,
        None => false,
    };
    if let Some(n) = lines {
        rows.drain(..rows.len().saturating_sub(n as usize));
    }
    Ok((rows.join("\n"), incomplete))
}

/// Whether screen row `y` (history and screen, 0 = oldest) is soft-wrapped
/// into the next row (spec 019 journal and locate).
pub fn row_wrapped(term: &Terminal, y: u32) -> Result<bool, ghostty_vt::Error> {
    term.grid_ref(Point::Screen(PointCoordinate { x: 0, y }))?
        .row()?
        .is_wrapped()
}

/// The logical lines of screen rows `from..=to` as plain text (wrapped rows
/// joined), one entry per logical line, blank lines included. `to` must not
/// continue onto the next row unless it is the last row.
pub fn logical_lines(
    term: &Terminal,
    from: u32,
    to: u32,
) -> Result<Vec<String>, ghostty_vt::Error> {
    let start = term.grid_ref(Point::Screen(PointCoordinate { x: 0, y: from }))?;
    let end = term.grid_ref(Point::Screen(PointCoordinate {
        x: term.cols()?.saturating_sub(1),
        y: to,
    }))?;
    let sel = Selection::new(start, end, false);
    let opts = FormatterOptions::new()
        .with_selection(&sel)
        .with_format(Format::Plain)
        .with_unwrap(true);
    let mut out = Vec::new();
    Formatter::new(term, opts)?.format_to(&mut out)?;
    let text = String::from_utf8_lossy(&out);
    let mut lines: Vec<String> = text.split('\n').map(|l| l.trim_end().to_owned()).collect();
    // The formatter drops trailing blank rows: count logical lines by the
    // rows' wrap flags and pad.
    let mut expected = 0usize;
    for y in from..=to {
        if y == to || !row_wrapped(term, y)? {
            expected += 1;
        }
    }
    lines.truncate(expected);
    while lines.len() < expected {
        lines.push(String::new());
    }
    Ok(lines)
}

#[cfg(test)]
mod tests;
