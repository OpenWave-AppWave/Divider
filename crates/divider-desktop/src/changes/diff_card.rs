//! The diff card's rules (spec 017 contracts/desktop.md "Diff card", "Revert flow"), without
//! GPUI: what the body shows for a header, where the hunk revert markers go, which Modified
//! line "Open file" lands on, hunk navigation, and the revert dialog's words and calls.

use divider_client::changes::{
    DiffHeader, Hunk, RestoreParams, RestoreResult, Scope, reason_words,
};

use crate::changes::model::short;
use crate::files::explorer::{name_of, parent_of};
use crate::files::human_size;

/// One file of one change set, as a card shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffTarget {
    pub host: String,
    /// The working tree's root.
    pub root: String,
    pub scope: Scope,
    /// Repository-relative path (newer side).
    pub path: String,
    pub old_path: Option<String>,
    /// The file on the host.
    pub abs: String,
    /// Deleted in this version ("Open file" is disabled).
    pub deleted: bool,
    /// The session of a turn scope ("claude-1").
    pub session: Option<String>,
    /// A running turn (re-fetched on changes).
    pub running: bool,
}

impl DiffTarget {
    #[must_use]
    pub fn name(&self) -> &str {
        name_of(&self.path)
    }

    /// The folder, `src` (empty at the root).
    #[must_use]
    pub fn folder(&self) -> &str {
        parent_of(&self.path).unwrap_or("")
    }

    /// The header's scope phrase: "since last commit", "turn 12 · claude-1 · running".
    #[must_use]
    pub fn phrase(&self) -> String {
        match &self.scope {
            Scope::Turn { turn, .. } => {
                let mut s = format!("turn {turn}");
                if let Some(name) = &self.session {
                    s.push_str(&format!(" · {name}"));
                }
                if self.running {
                    s.push_str(" · running");
                }
                s
            }
            _ => "since last commit".into(),
        }
    }

    /// Whether `changes.changed {list}` re-fetches this card (ended turns never change).
    #[must_use]
    pub fn live(&self) -> bool {
        matches!(self.scope, Scope::Head) || self.running
    }

    /// "in the last commit", "before turn 12".
    #[must_use]
    pub fn before(&self) -> String {
        match &self.scope {
            Scope::Turn { turn, .. } => format!("before turn {turn}"),
            _ => "in the last commit".into(),
        }
    }
}

/// What the card's body shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Loading,
    Diff,
    Binary { sizes: String },
    TooLarge,
    NotCaptured,
    NoLongerChanged,
    Submodule { commits: String },
    Error(String),
}

/// The body for a header (the patch is shown only for [`View::Diff`]).
#[must_use]
pub fn view_for(h: &DiffHeader) -> View {
    if h.skipped {
        View::NotCaptured
    } else if h.submodule {
        let side = |s: &Option<divider_client::changes::Side>| {
            s.as_ref()
                .map_or_else(|| "none".to_owned(), |s| short(&s.blob).to_owned())
        };
        View::Submodule {
            commits: format!("Commit {} → {}", side(&h.old), side(&h.new)),
        }
    } else if h.too_large {
        View::TooLarge
    } else if h.binary {
        let sizes = match (h.old_size, h.new_size) {
            (Some(a), Some(b)) => format!("{} → {}", human_size(a), human_size(b)),
            (None, Some(b)) => format!("Added, {}", human_size(b)),
            (Some(a), None) => format!("Deleted, {}", human_size(a)),
            (None, None) => String::new(),
        };
        View::Binary { sizes }
    } else if h.unchanged() {
        View::NoLongerChanged
    } else {
        View::Diff
    }
}

/// A side of the diff (gpui-kit `DiffSide`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSide {
    Original,
    Modified,
}

/// A hunk's changed lines: the added lines (Modified side) when it adds any, else the removed
/// lines (Original side).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HunkSpan {
    pub side: LineSide,
    pub first: u32,
    pub last: u32,
}

impl HunkSpan {
    /// "lines 40–52", "line 40".
    #[must_use]
    pub fn lines(&self) -> String {
        if self.first == self.last {
            format!("line {}", self.first)
        } else {
            format!("lines {}–{}", self.first, self.last)
        }
    }
}

/// `@@ -a[,b] +c[,d] @@` → (a, b, c, d).
fn hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |r: &str| -> Option<(u32, u32)> {
        match r.split_once(',') {
            Some((s, n)) => Some((s.parse().ok()?, n.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let (a, b) = range(old)?;
    let (c, d) = range(new)?;
    Some((a, b, c, d))
}

/// The changed lines of every hunk of a one-file patch, in order.
#[must_use]
pub fn hunk_spans(patch: &str) -> Vec<HunkSpan> {
    let mut out = Vec::new();
    let mut lines = patch.lines();
    while let Some(line) = lines.next() {
        let Some((a, b, c, d)) = hunk_header(line) else {
            continue;
        };
        let (mut old, mut new, mut left_old, mut left_new) = (a, c, b, d);
        let mut adds: Option<(u32, u32)> = None;
        let mut dels: Option<(u32, u32)> = None;
        let widen = |r: &mut Option<(u32, u32)>, at: u32| {
            *r = Some(r.map_or((at, at), |(f, _)| (f, at)));
        };
        while left_old > 0 || left_new > 0 {
            let Some(l) = lines.next() else { break };
            match l.as_bytes().first() {
                Some(b'+') => {
                    widen(&mut adds, new);
                    new += 1;
                    left_new = left_new.saturating_sub(1);
                }
                Some(b'-') => {
                    widen(&mut dels, old);
                    old += 1;
                    left_old = left_old.saturating_sub(1);
                }
                Some(b'\\') => {}
                _ => {
                    old += 1;
                    new += 1;
                    left_old = left_old.saturating_sub(1);
                    left_new = left_new.saturating_sub(1);
                }
            }
        }
        let span = match (adds, dels) {
            (Some((first, last)), _) => HunkSpan {
                side: LineSide::Modified,
                first,
                last,
            },
            (None, Some((first, last))) => HunkSpan {
                side: LineSide::Original,
                first,
                last,
            },
            (None, None) => HunkSpan {
                side: LineSide::Modified,
                first: c.max(1),
                last: c.max(1),
            },
        };
        out.push(span);
    }
    out
}

/// The hunk revert markers: one per hunk at its first changed line, only when the daemon says
/// hunks can be reverted.
#[must_use]
pub fn markers(h: &DiffHeader, spans: &[HunkSpan]) -> Vec<(usize, HunkSpan)> {
    if !h.restore.hunks {
        return Vec::new();
    }
    spans
        .iter()
        .copied()
        .enumerate()
        .take(h.hunks.len())
        .collect()
}

/// The marker's accessible label and tooltip: "Revert this change, lines 40–52".
#[must_use]
pub fn marker_label(span: &HunkSpan) -> String {
    format!("Revert this change, {}", span.lines())
}

/// The Modified line "Open file" lands on for a line of `side`: Modified lines as they are;
/// an Original line inside a hunk maps to the nearest Modified line of that hunk, outside
/// hunks it shifts by the lines the hunks before it added or removed.
#[must_use]
pub fn open_line(hunks: &[Hunk], side: LineSide, line: u32) -> u32 {
    if side == LineSide::Modified {
        return line.max(1);
    }
    let mut shift: i64 = 0;
    for h in hunks {
        let end = h.old_start + h.old_lines;
        if line < h.old_start {
            break;
        }
        if line < end || (h.old_lines == 0 && line == h.old_start) {
            let into = line - h.old_start;
            let at = if h.new_lines == 0 {
                h.new_start
            } else {
                h.new_start + into.min(h.new_lines - 1)
            };
            return at.max(1);
        }
        shift += i64::from(h.new_lines) - i64::from(h.old_lines);
    }
    u32::try_from((i64::from(line) + shift).max(1)).unwrap_or(1)
}

/// The hunk a line belongs to (a click picks the change Alt+R reverts).
#[must_use]
pub fn hunk_at(hunks: &[Hunk], side: LineSide, line: u32) -> Option<usize> {
    hunks.iter().position(|h| {
        let (start, n) = match side {
            LineSide::Original => (h.old_start, h.old_lines),
            LineSide::Modified => (h.new_start, h.new_lines),
        };
        line >= start && line < start + n.max(1)
    })
}

/// F7 / Shift+F7 over `n` hunks, wrapping.
#[must_use]
pub fn step(current: Option<usize>, n: usize, forward: bool) -> Option<usize> {
    if n == 0 {
        return None;
    }
    Some(match (current, forward) {
        (None, true) => 0,
        (None, false) => n - 1,
        (Some(i), true) => (i + 1) % n,
        (Some(i), false) => (i + n - 1) % n,
    })
}

/// What a revert covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Revert {
    File,
    Hunk(usize),
}

/// The confirmation dialog's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wording {
    pub title: String,
    pub body: String,
    /// Always: the backup and undo sentence.
    pub note: &'static str,
}

/// The dialog for reverting `revert` of `t` on `host` (its label).
#[must_use]
pub fn wording(
    t: &DiffTarget,
    h: &DiffHeader,
    revert: Revert,
    spans: &[HunkSpan],
    host: &str,
) -> Wording {
    let name = t.name();
    let before = t.before();
    let (title, body) = match revert {
        Revert::Hunk(i) => {
            // "line 40" / "lines 40–52" at the start of the sentence.
            let lines = spans
                .get(i)
                .map_or_else(|| "These lines".into(), |s| format!("L{}", &s.lines()[1..]));
            let verb = if spans.get(i).is_some_and(|s| s.first == s.last) {
                "goes back to how it was"
            } else {
                "go back to how they were"
            };
            (
                format!("Revert this change in {name}?"),
                format!("{lines} {verb} {before}."),
            )
        }
        Revert::File => {
            let mut body = match (&h.old, &h.new) {
                (None, _) => {
                    format!("This deletes {name} on {host}; it did not exist {before}.")
                }
                (_, None) => format!("This recreates {name} on {host} as it was {before}."),
                _ => format!("{name} on {host} goes back to how it was {before}."),
            };
            if h.current != h.new
                && let Scope::Turn { turn, .. } = &t.scope
            {
                body.push_str(&format!(
                    " It also discards the changes made to it after turn {turn}."
                ));
            }
            (format!("Revert {name}?"), body)
        }
    };
    Wording {
        title,
        body,
        note: "The current version is kept for 7 days; you can undo right after.",
    }
}

/// The `changes.restore` call for a confirmed revert (the working file's blob the diff was
/// made against as the precondition).
#[must_use]
pub fn restore_params(t: &DiffTarget, h: &DiffHeader, revert: Revert) -> RestoreParams {
    let (hunk, hunk_header) = match revert {
        Revert::Hunk(i) => (
            u32::try_from(i).ok(),
            h.hunks.get(i).map(|x| x.header.clone()),
        ),
        Revert::File => (None, None),
    };
    RestoreParams {
        root: t.root.clone(),
        scope: t.scope.clone(),
        path: t.path.clone(),
        expect: h.current.as_ref().map(|s| s.blob.clone()),
        hunk,
        hunk_header,
    }
}

/// "Undo": restore the backup over what the revert wrote.
#[must_use]
pub fn undo_params(t: &DiffTarget, r: &RestoreResult) -> RestoreParams {
    RestoreParams {
        root: t.root.clone(),
        scope: Scope::Backup {
            backup: r.backup.clone(),
        },
        path: r.path.clone(),
        expect: r.current.clone(),
        hunk: None,
        hunk_header: None,
    }
}

/// "Reverted main.rs", "Reverted a change in main.rs".
#[must_use]
pub fn reverted(name: &str, revert: Revert) -> String {
    match revert {
        Revert::File => format!("Reverted {name}"),
        Revert::Hunk(_) => format!("Reverted a change in {name}"),
    }
}

/// `CHANGES_CHANGED_SINCE`.
#[must_use]
pub fn changed_since(name: &str) -> String {
    format!(
        "{name} changed since the diff was shown. The diff was refreshed; check it and try again."
    )
}

/// The "Revert file…" tooltip: why hunks (or the file) cannot be reverted.
#[must_use]
pub fn revert_tooltip(h: &DiffHeader) -> String {
    let why = |r: &Option<String>| r.as_deref().map_or("it cannot be restored", reason_words);
    if !h.restore.file {
        format!("Cannot revert: {}", why(&h.restore.reason))
    } else if !h.restore.hunks {
        format!(
            "Revert the whole file; single changes cannot be reverted because {}",
            why(&h.restore.reason)
        )
    } else {
        "Revert file…".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_client::changes::{Restorable, Side};

    fn target(scope: Scope) -> DiffTarget {
        DiffTarget {
            host: "vps".into(),
            root: "/r".into(),
            scope,
            path: "src/main.rs".into(),
            old_path: None,
            abs: "/r/src/main.rs".into(),
            deleted: false,
            session: Some("claude-1".into()),
            running: false,
        }
    }

    fn side(blob: &str) -> Option<Side> {
        Some(Side {
            blob: blob.into(),
            mode: "100644".into(),
        })
    }

    fn hunk(a: u32, b: u32, c: u32, d: u32) -> Hunk {
        Hunk {
            old_start: a,
            old_lines: b,
            new_start: c,
            new_lines: d,
            header: format!("@@ -{a},{b} +{c},{d} @@"),
        }
    }

    fn header() -> DiffHeader {
        DiffHeader {
            path: "src/main.rs".into(),
            old_path: None,
            old: side("aaaa"),
            new: side("bbbb"),
            current: side("bbbb"),
            old_size: None,
            new_size: None,
            binary: false,
            too_large: false,
            skipped: false,
            submodule: false,
            hunks: vec![hunk(1, 4, 1, 5), hunk(20, 4, 21, 3)],
            restore: Restorable {
                file: true,
                hunks: true,
                reason: None,
            },
            patch_len: 100,
        }
    }

    const PATCH: &str = "diff --git a/src/main.rs b/src/main.rs\n\
        --- a/src/main.rs\n\
        +++ b/src/main.rs\n\
        @@ -1,4 +1,5 @@\n\
        \x20a\n\
        +new\n\
        \x20b\n\
        \x20c\n\
        \x20d\n\
        @@ -20,4 +21,3 @@ fn x\n\
        \x20p\n\
        -gone\n\
        \x20q\n\
        \x20r\n\
        \\ No newline at end of file\n";

    #[test]
    fn view_choice() {
        let mut h = header();
        assert_eq!(view_for(&h), View::Diff);
        h.binary = true;
        h.old_size = Some(12 * 1024);
        h.new_size = Some(14 * 1024);
        assert_eq!(
            view_for(&h),
            View::Binary {
                sizes: "12 KB → 14 KB".into()
            }
        );
        h.too_large = true;
        assert_eq!(view_for(&h), View::TooLarge);
        h.submodule = true;
        h.old = side("1a2b3c4d");
        h.new = side("5d6e7f80");
        assert_eq!(
            view_for(&h),
            View::Submodule {
                commits: "Commit 1a2b3c4 → 5d6e7f8".into()
            }
        );
        h.skipped = true;
        assert_eq!(view_for(&h), View::NotCaptured);
        let mut same = header();
        same.new = same.old.clone();
        same.patch_len = 0;
        same.hunks.clear();
        assert_eq!(view_for(&same), View::NoLongerChanged);
    }

    #[test]
    fn markers_only_for_restorable_hunks_at_the_first_changed_line() {
        let spans = hunk_spans(PATCH);
        assert_eq!(
            spans,
            [
                HunkSpan {
                    side: LineSide::Modified,
                    first: 2,
                    last: 2
                },
                HunkSpan {
                    side: LineSide::Original,
                    first: 21,
                    last: 21
                },
            ]
        );
        let mut h = header();
        assert_eq!(markers(&h, &spans).len(), 2);
        assert_eq!(marker_label(&spans[1]), "Revert this change, line 21");
        h.restore.hunks = false;
        h.restore.reason = Some("converted".into());
        assert!(markers(&h, &spans).is_empty());
        assert!(revert_tooltip(&h).contains("line endings"));
    }

    #[test]
    fn original_lines_map_to_modified_lines() {
        let hunks = [hunk(1, 4, 1, 5), hunk(20, 4, 21, 3), hunk(40, 2, 40, 0)];
        assert_eq!(open_line(&hunks, LineSide::Modified, 7), 7);
        // Inside the second hunk.
        assert_eq!(open_line(&hunks, LineSide::Original, 21), 22);
        // Between hunks: shifted by the first hunk's added line.
        assert_eq!(open_line(&hunks, LineSide::Original, 10), 11);
        // A deleted-only hunk lands on the line before it.
        assert_eq!(open_line(&hunks, LineSide::Original, 41), 40);
        // After every hunk: +1 −1 −2.
        assert_eq!(open_line(&hunks, LineSide::Original, 50), 48);
        assert_eq!(hunk_at(&hunks, LineSide::Modified, 22), Some(1));
        assert_eq!(hunk_at(&hunks, LineSide::Modified, 10), None);
    }

    #[test]
    fn navigation_wraps() {
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(Some(0), 3, false), Some(2));
        assert_eq!(step(None, 0, true), None);
    }

    #[test]
    fn revert_wording() {
        let head = target(Scope::Head);
        let turn = target(Scope::Turn {
            ns: "0123456789abcdef-4".into(),
            turn: 12,
        });
        let h = header();
        let w = wording(&head, &h, Revert::File, &[], "vps");
        assert_eq!(w.title, "Revert main.rs?");
        assert_eq!(
            w.body,
            "main.rs on vps goes back to how it was in the last commit."
        );
        let mut added = header();
        added.old = None;
        assert_eq!(
            wording(&turn, &added, Revert::File, &[], "vps").body,
            "This deletes main.rs on vps; it did not exist before turn 12."
        );
        let mut deleted = header();
        deleted.new = None;
        deleted.current = None;
        assert_eq!(
            wording(&turn, &deleted, Revert::File, &[], "vps").body,
            "This recreates main.rs on vps as it was before turn 12."
        );
        let mut later = header();
        later.current = side("cccc");
        assert!(
            wording(&turn, &later, Revert::File, &[], "vps")
                .body
                .ends_with("It also discards the changes made to it after turn 12.")
        );
        let spans = [HunkSpan {
            side: LineSide::Modified,
            first: 40,
            last: 52,
        }];
        let w = wording(&turn, &h, Revert::Hunk(0), &spans, "vps");
        assert_eq!(w.title, "Revert this change in main.rs?");
        assert_eq!(
            w.body,
            "Lines 40–52 go back to how they were before turn 12."
        );
        assert!(w.note.contains("7 days"));
        assert_eq!(turn.phrase(), "turn 12 · claude-1");
        assert_eq!(head.phrase(), "since last commit");
    }

    #[test]
    fn restore_and_undo_calls() {
        let t = target(Scope::Head);
        let h = header();
        let p = restore_params(&t, &h, Revert::Hunk(1));
        assert_eq!(p.expect.as_deref(), Some("bbbb"));
        assert_eq!(
            (p.hunk, p.hunk_header.as_deref()),
            (Some(1), Some("@@ -20,4 +21,3 @@"))
        );
        let f = restore_params(&t, &h, Revert::File);
        assert_eq!((f.hunk, f.hunk_header), (None, None));
        let r = RestoreResult {
            path: "src/main.rs".into(),
            abs: "/r/src/main.rs".into(),
            deleted: false,
            current: Some("aaaa".into()),
            backup: "f".repeat(40),
        };
        let u = undo_params(&t, &r);
        assert_eq!(
            u.scope,
            Scope::Backup {
                backup: "f".repeat(40)
            }
        );
        assert_eq!(u.expect.as_deref(), Some("aaaa"));
        assert_eq!(u.hunk, None);
    }
}
