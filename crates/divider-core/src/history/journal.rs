//! One session's journal (research R2, R3; data-model.md Journal), owned by
//! the session's owner thread: the emulator's plain text as lines leave the
//! screen, before erases, and the final screen, with monotonic line numbers
//! and time/gap/cut marks, redacted before it is written.

use std::borrow::Cow;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use divider_proto::history::{EndReason, Hit, Mark, MarkKind, SourceId, find, fold};
use ghostty_vt::Terminal;
use ghostty_vt::screen::{Screen, TrackedGridRef};
use ghostty_vt::terminal::{Point, PointCoordinate, PointSpace};
use serde::{Deserialize, Serialize};

use super::Store;
use super::files::{self, SEGMENT_BYTES, SessionMeta};
use crate::{log, now_ms, vt};

/// Flush after this many newlines or scrollback rows (research R2).
pub const FLUSH_LINES: u32 = 256;
/// Longest recorded line.
pub const MAX_LINE: usize = 64 * 1024;
const CUT: &str = " «cut»";
/// Buffered bytes reach the OS at least this often.
const OS_FLUSH: Duration = Duration::from_secs(1);
/// After an I/O error, recording retries this much later.
const RETRY: Duration = Duration::from_secs(10);
/// Live-screen hits per session per search.
pub const SCAN_HITS: usize = 50;
/// An unfinished line this long (rows) is recorded in part, cut.
const PARTIAL_ROWS: u32 = 2048;

/// Erasing sequences the journal flushes before (research R2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Erase {
    /// `ESC [ 3 J`: scrollback.
    Scrollback,
    /// `ESC [ 2 J`: the screen.
    Screen,
    /// `ESC c`: everything.
    Reset,
}

const SEQS: [(&[u8], Erase); 3] = [
    (b"\x1b[3J", Erase::Scrollback),
    (b"\x1b[2J", Erase::Screen),
    (b"\x1bc", Erase::Reset),
];

/// A piece of output to feed: plain bytes, or exactly one erase sequence.
#[derive(Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Bytes(&'a [u8]),
    Erase(&'a [u8], Erase),
}

/// Splits `data` into pieces of at most 256 newlines and `256 × cols`
/// bytes, with each erase sequence a piece of its own.
pub fn split(data: &[u8], cols: u16) -> Vec<Piece<'_>> {
    let max_bytes = (FLUSH_LINES as usize) * (cols.max(1) as usize);
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut newlines = 0u32;
    while i < data.len() {
        if data[i] == 0x1b
            && let Some((seq, kind)) = SEQS.iter().find(|(s, _)| data[i..].starts_with(s))
        {
            if i > start {
                out.push(Piece::Bytes(&data[start..i]));
            }
            out.push(Piece::Erase(&data[i..i + seq.len()], *kind));
            i += seq.len();
            start = i;
            newlines = 0;
            continue;
        }
        if data[i] == b'\n' {
            newlines += 1;
        }
        i += 1;
        if newlines >= FLUSH_LINES || i - start >= max_bytes {
            out.push(Piece::Bytes(&data[start..i]));
            start = i;
            newlines = 0;
        }
    }
    if start < data.len() {
        out.push(Piece::Bytes(&data[start..]));
    }
    out
}

/// The erase sequence `tail + head` completes, if `tail` is a prefix of one.
fn completes(tail: &[u8], head: &[u8]) -> Option<(usize, Erase)> {
    SEQS.iter().find_map(|(seq, kind)| {
        let need = &seq[tail.len().min(seq.len())..];
        (seq.starts_with(tail) && !need.is_empty() && head.starts_with(need))
            .then_some((need.len(), *kind))
    })
}

/// Whether `data` ends with a proper prefix of an erase sequence.
fn prefix_tail(data: &[u8]) -> Vec<u8> {
    for n in (1..=3).rev() {
        if data.len() >= n {
            let tail = &data[data.len() - n..];
            if SEQS.iter().any(|(s, _)| s.len() > n && s.starts_with(tail)) {
                return tail.to_vec();
            }
        }
    }
    Vec::new()
}

/// What crosses a handover (data-model.md SessionState.history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handed {
    pub record: bool,
    pub next_line: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_pending: Option<String>,
    /// Rows above the active top still unjournaled (a wrapped line
    /// straddling the boundary at freeze).
    #[serde(default)]
    pub back: u32,
    #[serde(default)]
    pub walk_base: u64,
}

struct Writer {
    seg_first: u64,
    seg_size: u64,
    out: BufWriter<File>,
    marks: File,
    flushed_at: Instant,
}

pub struct Journal {
    store: Arc<Store>,
    pub source: SourceId,
    dir: PathBuf,
    meta: SessionMeta,
    meta_written: bool,
    meta_dirty: bool,
    meta_at: Option<Instant>,
    pub record: bool,
    cursor: Option<TrackedGridRef>,
    /// Put the cursor at the terminal cursor's row once the primary screen
    /// is active (toggled on, or created while the alternate screen shows).
    pending_reset: bool,
    pub next_line: u64,
    /// Lines from this number on sit contiguously above the cursor (locate).
    walk_base: u64,
    newlines: u32,
    bytes: usize,
    rows_at_flush: usize,
    writer: Option<Writer>,
    last_time_s: u64,
    gap_pending: Option<&'static str>,
    paused_disk: bool,
    retry_at: Option<Instant>,
    in_key: bool,
    /// The end of the last chunk if it was a prefix of an erase sequence.
    tail: Vec<u8>,
    ended: bool,
    /// Inside a line recorded in part (its rest is dropped).
    continuing: bool,
}

impl Journal {
    /// A journal for a new session (`record` already resolved). Files are
    /// created at the first recorded line.
    pub fn new(store: Arc<Store>, term: &Terminal, meta: SessionMeta) -> Journal {
        let dir = store.journal_dir(&meta.source);
        let mut j = Journal {
            source: meta.source.clone(),
            dir,
            record: meta.record,
            meta,
            meta_written: false,
            meta_dirty: false,
            meta_at: None,
            store,
            cursor: None,
            pending_reset: false,
            next_line: 1,
            walk_base: 1,
            newlines: 0,
            bytes: 0,
            rows_at_flush: term.scrollback_rows().unwrap_or(0),
            writer: None,
            last_time_s: 0,
            gap_pending: None,
            paused_disk: false,
            retry_at: None,
            in_key: false,
            tail: Vec::new(),
            ended: false,
            continuing: false,
        };
        j.reset_cursor(term, false);
        j
    }

    /// Continues a journal after a handover: the segment is reopened for
    /// append, the cursor recreated `back` rows above the active top.
    pub fn restore(
        store: Arc<Store>,
        term: &Terminal,
        mut meta: SessionMeta,
        h: Handed,
    ) -> Journal {
        meta.record = h.record;
        // A crash-recovery pass of another daemon may have marked it ended
        // while the handover ran.
        meta.ended_ms = None;
        meta.end_reason = None;
        let mut j = Journal::new(store, term, meta);
        j.next_line = h.next_line;
        j.walk_base = h.walk_base.max(1);
        j.gap_pending = gap_static(h.gap_pending.as_deref());
        j.meta_written = h.segment.is_some() || h.next_line > 1;
        j.meta_dirty = true;
        if h.back > 0
            && let Ok(hist) = term.scrollback_rows()
            && let Some(c) = &mut j.cursor
        {
            let y = (hist as u32).saturating_sub(h.back);
            // `set` needs the terminal mutably; the cursor is recreated.
            let _ = c;
            j.cursor = term
                .track_grid_ref(Point::Screen(PointCoordinate { x: 0, y }))
                .ok();
        }
        j
    }

    pub fn handed(&mut self, term: &mut Terminal) -> Handed {
        self.flush_history(term);
        self.os_flush();
        let back = match (&self.cursor, term.scrollback_rows()) {
            (Some(c), Ok(hist)) => c
                .point(PointSpace::Screen)
                .ok()
                .flatten()
                .map_or(0, |p| (hist as u32).saturating_sub(p.y)),
            _ => 0,
        };
        Handed {
            record: self.record,
            next_line: self.next_line,
            segment: self.writer.as_ref().map(|w| w.seg_first),
            gap_pending: self.gap_pending.map(str::to_owned),
            back,
            walk_base: self.walk_base,
        }
    }

    fn reset_cursor(&mut self, term: &Terminal, at_cursor: bool) {
        if term.active_screen().ok() != Some(Screen::Primary) {
            self.pending_reset = true;
            return;
        }
        self.pending_reset = false;
        let y = if at_cursor {
            u32::from(term.cursor_y().unwrap_or(0))
        } else {
            0
        };
        self.cursor = term
            .track_grid_ref(Point::Active(PointCoordinate { x: 0, y }))
            .ok();
        self.rows_at_flush = term.scrollback_rows().unwrap_or(0);
    }

    fn recording(&self) -> bool {
        self.record && !self.ended && self.store.usable()
    }

    /// Feeds one chunk of output through `write` (the emulator) in pieces,
    /// flushing between them (research R2).
    pub fn feed(
        &mut self,
        term: &mut Terminal,
        data: &[u8],
        mut write: impl FnMut(&mut Terminal, &[u8]),
    ) {
        let mut data = data;
        // A sequence split across two reads.
        if !self.tail.is_empty() {
            let tail = std::mem::take(&mut self.tail);
            if let Some((n, kind)) = completes(&tail, data) {
                self.before_erase(term, kind, true);
                write(term, &data[..n]);
                self.after_erase(term);
                data = &data[n..];
            }
        }
        let cols = term.cols().unwrap_or(80);
        for piece in split(data, cols) {
            match piece {
                Piece::Bytes(b) => {
                    write(term, b);
                    self.newlines += memchr::memchr_iter(b'\n', b).count() as u32;
                    self.bytes += b.len();
                    let rows = term.scrollback_rows().unwrap_or(0);
                    if self.newlines >= FLUSH_LINES
                        || self.bytes >= FLUSH_LINES as usize * cols as usize
                        || rows >= self.rows_at_flush + FLUSH_LINES as usize
                    {
                        self.flush_history(term);
                    }
                }
                Piece::Erase(seq, kind) => {
                    self.before_erase(term, kind, false);
                    write(term, seq);
                    self.after_erase(term);
                }
            }
        }
        self.tail = prefix_tail(data);
        if !self.tail.is_empty() {
            self.flush_history(term);
        }
        if self.pending_reset && term.active_screen().ok() == Some(Screen::Primary) {
            self.reset_cursor(term, true);
        }
    }

    fn before_erase(&mut self, term: &mut Terminal, kind: Erase, history_done: bool) {
        if term.active_screen().ok() != Some(Screen::Primary) {
            return;
        }
        if !history_done {
            self.flush_history(term);
        }
        // Everything on the screen is erased (a shell's `clear` homes the
        // cursor first), so the screen up to its last non-blank line.
        if kind != Erase::Scrollback {
            self.flush_screen(term, false);
        }
    }

    fn after_erase(&mut self, term: &Terminal) {
        if term.active_screen().ok() == Some(Screen::Primary) {
            self.reset_cursor(term, false);
            self.walk_base = self.next_line;
        }
    }

    /// Journals the history rows from the cursor to the row above the
    /// active top (a logical line still continuing onto the screen waits).
    pub fn flush_history(&mut self, term: &mut Terminal) {
        self.newlines = 0;
        self.bytes = 0;
        self.rows_at_flush = term.scrollback_rows().unwrap_or(0);
        if term.active_screen().ok() != Some(Screen::Primary) || self.pending_reset {
            return;
        }
        let Ok(hist) = term.scrollback_rows().map(|h| h as u32) else {
            return;
        };
        let from = match self.cursor.as_ref().map(|c| c.point(PointSpace::Screen)) {
            Some(Ok(Some(p))) => p.y,
            _ => {
                // Lost (pruned): start at the oldest row, record the gap.
                if self.recording() {
                    self.gap_pending = Some("lost");
                }
                self.walk_base = self.next_line;
                0
            }
        };
        if from >= hist {
            return;
        }
        let mut from = from;
        // The rest of a line already recorded in part is dropped.
        if self.continuing {
            let mut r = from;
            while r < hist && vt::row_wrapped(term, r).unwrap_or(false) {
                r += 1;
            }
            if r >= hist {
                self.move_cursor(term, hist);
                return;
            }
            self.continuing = false;
            from = r + 1;
            if from >= hist {
                self.move_cursor(term, from);
                return;
            }
        }
        let mut end = hist - 1;
        while end > from && vt::row_wrapped(term, end).unwrap_or(false) {
            end -= 1;
        }
        if end == from && vt::row_wrapped(term, end).unwrap_or(false) {
            // One unfinished line: once it is long enough to risk pruning,
            // its first part is recorded, cut, and the rest dropped.
            if hist - from >= PARTIAL_ROWS {
                if self.recording() {
                    match vt::logical_lines(term, from, hist - 1) {
                        Ok(mut lines) => {
                            let mut l = lines.pop().unwrap_or_default();
                            if l.len() + CUT.len() <= MAX_LINE {
                                l.push_str(CUT);
                            }
                            self.record_lines(vec![l]);
                        }
                        Err(e) => log!("history {}: format: {e}", self.source),
                    }
                }
                self.continuing = true;
                self.move_cursor(term, hist);
            }
            return;
        }
        if self.recording() {
            match vt::logical_lines(term, from, end) {
                Ok(lines) => self.record_lines(lines),
                Err(e) => log!("history {}: format: {e}", self.source),
            }
        }
        self.move_cursor(term, end + 1);
    }

    fn move_cursor(&mut self, term: &mut Terminal, y: u32) {
        let point = Point::Screen(PointCoordinate { x: 0, y });
        let moved = match &mut self.cursor {
            Some(c) => c.set(term, point).is_ok(),
            None => false,
        };
        if !moved {
            self.cursor = term.track_grid_ref(point).ok();
        }
    }

    /// Journals the screen's logical lines from the active top to the
    /// terminal cursor's row (`to_cursor`) or to the last non-blank line.
    fn flush_screen(&mut self, term: &Terminal, to_cursor: bool) {
        if !self.recording() || self.pending_reset {
            return;
        }
        let Ok(hist) = term.scrollback_rows().map(|h| h as u32) else {
            return;
        };
        let from = match self.cursor.as_ref().map(|c| c.point(PointSpace::Screen)) {
            Some(Ok(Some(p))) => p.y.max(hist.min(p.y)),
            _ => hist,
        };
        let rows = u32::from(term.rows().unwrap_or(1));
        let mut from = from;
        if self.continuing {
            let end = hist + rows;
            while from < end && vt::row_wrapped(term, from).unwrap_or(false) {
                from += 1;
            }
            from += 1;
            self.continuing = false;
        }
        let last = if to_cursor {
            hist + u32::from(term.cursor_y().unwrap_or(0))
        } else {
            hist + rows - 1
        };
        if last < from {
            return;
        }
        if let Ok(mut lines) = vt::logical_lines(term, from, last) {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            self.record_lines(lines);
        }
    }

    /// Unflushed rows → lines, for a toggle off / final flush.
    fn flush_all(&mut self, term: &mut Terminal) {
        self.flush_history(term);
        self.flush_screen(term, false);
    }

    fn record_lines(&mut self, lines: Vec<String>) {
        if lines.is_empty() || !self.recording() {
            return;
        }
        if self.store.disk.paused() {
            if !self.paused_disk {
                self.paused_disk = true;
                log!("history: disk almost full, {} pauses", self.source);
            }
            self.gap_pending = Some("disk");
            return;
        }
        self.paused_disk = false;
        if self.retry_at.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let redact = self.store.redaction();
        let mut text = String::new();
        let mut marks = Vec::new();
        if let Some(g) = self.gap_pending.take() {
            marks.push(Mark {
                line: self.next_line,
                kind: MarkKind::Gap,
                value: g.into(),
            });
        }
        let now = now_ms();
        if now / 1000 != self.last_time_s {
            self.last_time_s = now / 1000;
            marks.push(Mark {
                line: self.next_line,
                kind: MarkKind::Time,
                value: now.to_string(),
            });
        }
        let count = lines.len() as u64;
        for l in &lines {
            redact.push_line(&clean_line(l), &mut self.in_key, &mut text);
            text.push('\n');
        }
        match self.write(&text, &marks) {
            Ok(()) => {
                self.next_line += count;
                self.retry_at = None;
                self.store.journal_grew(&self.source);
            }
            Err(e) => {
                log!(
                    "history {}: cannot write: {e}; recording pauses",
                    self.source
                );
                self.gap_pending = Some("lost");
                self.retry_at = Some(Instant::now() + RETRY);
                self.writer = None;
            }
        }
    }

    fn write(&mut self, text: &str, marks: &[Mark]) -> std::io::Result<()> {
        if !self.meta_written {
            std::fs::create_dir_all(&self.dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
            }
            files::write_meta(&self.dir, &self.meta)?;
            self.meta_written = true;
            self.meta_at = Some(Instant::now());
        }
        let rotate = self
            .writer
            .as_ref()
            .is_some_and(|w| w.seg_size > 0 && w.seg_size + text.len() as u64 > SEGMENT_BYTES);
        if rotate {
            self.os_flush();
            self.writer = None;
        }
        if self.writer.is_none() {
            // Append to the newest segment unless it is full.
            let segs = files::segments(&self.dir);
            let (first, size) = match segs.last() {
                Some((f, _, s)) if !rotate && *s + text.len() as u64 <= SEGMENT_BYTES => (*f, *s),
                _ => (self.next_line, 0),
            };
            let out = files::append_file(&self.dir.join(files::segment_name(first)))?;
            let marks = files::append_file(&self.dir.join(files::MARKS))?;
            self.writer = Some(Writer {
                seg_first: first,
                seg_size: size,
                out: BufWriter::with_capacity(64 * 1024, out),
                marks,
                flushed_at: Instant::now(),
            });
            if rotate {
                self.cap_session();
            }
        }
        let w = self.writer.as_mut().expect("opened");
        for m in marks {
            w.marks.write_all(files::mark_line(m).as_bytes())?;
        }
        w.out.write_all(text.as_bytes())?;
        w.seg_size += text.len() as u64;
        if w.flushed_at.elapsed() >= OS_FLUSH {
            w.out.flush()?;
            w.flushed_at = Instant::now();
        }
        Ok(())
    }

    /// The per-session cap (¼ of the limit), checked at rotation: oldest
    /// segments go, a `cut size` mark records the first remaining line.
    fn cap_session(&mut self) {
        let cap = self.store.settings().session_cap();
        let mut segs = files::segments(&self.dir);
        let mut total: u64 = segs.iter().map(|s| s.2).sum();
        let mut cut = None;
        while total > cap && segs.len() > 1 {
            let (_, path, size) = segs.remove(0);
            if std::fs::remove_file(&path).is_ok() {
                total -= size;
                cut = segs.first().map(|s| s.0);
            }
        }
        if let (Some(first), Some(w)) = (cut, self.writer.as_mut()) {
            let m = Mark {
                line: first,
                kind: MarkKind::Cut,
                value: "size".into(),
            };
            let _ = w.marks.write_all(files::mark_line(&m).as_bytes());
        }
    }

    /// Buffered bytes to the OS.
    pub fn os_flush(&mut self) {
        if let Some(w) = &mut self.writer {
            if let Err(e) = w.out.flush() {
                log!("history {}: cannot write: {e}", self.source);
            }
            w.flushed_at = Instant::now();
        }
    }

    /// When the owner should call [`Journal::tick`].
    pub fn due(&self) -> Option<Instant> {
        let os = self
            .writer
            .as_ref()
            .filter(|w| !w.out.buffer().is_empty())
            .map(|w| w.flushed_at + OS_FLUSH);
        let meta = self
            .meta_dirty
            .then(|| self.meta_at.map_or_else(Instant::now, |t| t + OS_FLUSH));
        [os, meta].into_iter().flatten().min()
    }

    pub fn tick(&mut self) {
        if self
            .writer
            .as_ref()
            .is_some_and(|w| w.flushed_at.elapsed() >= OS_FLUSH)
        {
            self.os_flush();
        }
        if self.meta_dirty && self.meta_at.is_none_or(|t| t.elapsed() >= OS_FLUSH) {
            self.write_meta();
        }
    }

    fn write_meta(&mut self) {
        self.meta_dirty = false;
        self.meta_at = Some(Instant::now());
        if !self.meta_written {
            return;
        }
        if let Err(e) = files::write_meta(&self.dir, &self.meta) {
            log!("history {}: meta: {e}", self.source);
        }
    }

    /// Name / agent / transcript changes (meta rewritten ≤ 1/s).
    pub fn note(&mut self, name: &str, agent: Option<&str>, transcript: Option<SourceId>) {
        let mut changed = false;
        if self.meta.name != name {
            self.meta.name = name.to_owned();
            changed = true;
        }
        if agent.is_some() && self.meta.agent.as_deref() != agent {
            self.meta.agent = agent.map(str::to_owned);
            changed = true;
        }
        if transcript.is_some() && self.meta.transcript != transcript {
            self.meta.transcript = transcript;
            changed = true;
        }
        self.meta_dirty |= changed;
    }

    /// The journal's meta as it is now.
    pub fn meta(&self) -> SessionMeta {
        self.meta.clone()
    }

    /// `session.record`: off flushes then stops; on restarts at the
    /// terminal cursor's row with a `not_recording` gap.
    pub fn set_record(&mut self, term: &mut Terminal, on: bool) {
        if on == self.record {
            return;
        }
        if on {
            self.record = true;
            self.reset_cursor(term, true);
            self.walk_base = self.next_line;
            if self.next_line > 1 {
                self.gap_pending = Some("not_recording");
            }
        } else {
            self.flush_history(term);
            self.os_flush();
            self.record = false;
        }
        self.meta.record = on;
        self.meta_dirty = true;
        self.write_meta();
    }

    /// `history.forget` of this live session: files go; recording continues
    /// into a new journal from the terminal cursor's row, numbering on.
    pub fn forget(&mut self, term: &mut Terminal) -> u64 {
        self.flush_history(term);
        self.writer = None;
        let bytes = files::dir_bytes(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
        self.store.forgotten(&self.source);
        self.meta_written = false;
        self.reset_cursor(term, true);
        self.walk_base = self.next_line;
        self.gap_pending = Some("not_recording");
        bytes
    }

    /// End of the program or removal: history, then the screen, then meta.
    pub fn end(&mut self, term: &mut Terminal, reason: EndReason, code: Option<u32>) {
        if self.ended {
            return;
        }
        self.flush_all(term);
        self.os_flush();
        self.ended = true;
        self.walk_base = self.next_line;
        self.meta.ended_ms = Some(now_ms());
        self.meta.end_reason = Some(reason);
        self.meta.exit_code = code;
        self.write_meta();
        self.store.journal_grew(&self.source);
    }

    /// Live-screen hits: unjournaled text from the cursor to the screen's
    /// end, redacted, numbered provisionally from `next_line`.
    pub fn scan(&self, term: &Terminal, query: &str) -> Vec<Hit> {
        if !self.recording()
            || self.pending_reset
            || term.active_screen().ok() != Some(Screen::Primary)
        {
            return Vec::new();
        }
        let Ok(total) = term.total_rows().map(|t| t as u32) else {
            return Vec::new();
        };
        let from = match self.cursor.as_ref().map(|c| c.point(PointSpace::Screen)) {
            Some(Ok(Some(p))) => p.y,
            _ => return Vec::new(),
        };
        if total == 0 || from >= total {
            return Vec::new();
        }
        let Ok(lines) = vt::logical_lines(term, from, total - 1) else {
            return Vec::new();
        };
        let q = fold(query);
        let redact = self.store.redaction();
        let mut in_key = self.in_key;
        let mut out = Vec::new();
        for (i, l) in lines.iter().enumerate() {
            let text = redact.line(&clean_line(l), &mut in_key);
            if !fold(&text).contains(&q) {
                continue;
            }
            let (text, ranges) = divider_proto::history::hit_window(&text, query);
            out.push(Hit {
                source: self.source.clone(),
                pos: self.next_line + i as u64,
                part: 0,
                ts_ms: now_ms(),
                role: None,
                text,
                ranges,
                on_screen: true,
                source_more: false,
            });
            if out.len() >= SCAN_HITS {
                break;
            }
        }
        let _ = find;
        out
    }

    /// Rows from the end (last row of history + screen) to the first row of
    /// recorded line `line`, or `None` when it is no longer there.
    pub fn locate(&self, term: &Terminal, line: u64) -> Option<u32> {
        if line < self.walk_base || line >= self.next_line {
            return None;
        }
        let from = self.cursor.as_ref()?.point(PointSpace::Screen).ok()??.y;
        let total = term.total_rows().ok()? as u32;
        let mut k = self.next_line - line;
        let mut y = from;
        // Walk up logical lines: a line starts at row r when row r-1 is
        // not soft-wrapped.
        while k > 0 {
            if y == 0 {
                return None;
            }
            y -= 1;
            while y > 0 && vt::row_wrapped(term, y - 1).unwrap_or(false) {
                y -= 1;
            }
            k -= 1;
        }
        Some(total.saturating_sub(1).saturating_sub(y))
    }
}

fn gap_static(s: Option<&str>) -> Option<&'static str> {
    match s? {
        "not_recording" => Some("not_recording"),
        "disk" => Some("disk"),
        _ => Some("lost"),
    }
}

/// Control characters except TAB removed; capped at 64 KiB with ` «cut»`.
pub fn clean_line(l: &str) -> Cow<'_, str> {
    let l = l.trim_end();
    // C0 controls and DEL are single bytes; C1 controls (U+0080–U+009F)
    // start with 0xC2, which sends a line the slow way.
    let plain = l
        .bytes()
        .all(|b| b == b'\t' || (b >= 0x20 && b != 0x7f && b != 0xc2));
    if plain && l.len() <= MAX_LINE {
        return Cow::Borrowed(l);
    }
    let mut s: String = if plain {
        l.to_owned()
    } else {
        l.chars()
            .filter(|c| *c == '\t' || !c.is_control())
            .collect()
    };
    if s.len() > MAX_LINE {
        let mut end = MAX_LINE;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str(CUT);
    }
    Cow::Owned(s)
}
