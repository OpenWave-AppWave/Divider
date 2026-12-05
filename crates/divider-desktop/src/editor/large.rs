//! The large-file view's rules (spec 016 contracts/desktop.md "Large-file
//! view", research R17): a line-start index, literal find with a count cap,
//! and whole-line selection.

use std::ops::Range;

/// Lines are cut here for display (with "…").
pub const SHOWN_CHARS: usize = 10_000;
/// Matches are counted up to this many.
pub const MATCHES_MAX: usize = 100_000;

/// Byte offsets of line starts in a text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineIndex {
    starts: Vec<u32>,
    len: u32,
}

impl LineIndex {
    /// Texts are at most 64 MiB, so offsets fit in `u32`.
    pub fn new(text: &str) -> LineIndex {
        let mut starts = Vec::with_capacity(text.len() / 40 + 1);
        starts.push(0);
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, b)| *b == b'\n')
                .map(|(i, _)| i as u32 + 1),
        );
        // A final newline does not start another line.
        if starts.len() > 1 && starts.last() == Some(&(text.len() as u32)) {
            starts.pop();
        }
        LineIndex {
            starts,
            len: text.len() as u32,
        }
    }

    pub fn lines(&self) -> usize {
        self.starts.len()
    }

    /// Line `n` without its line break (`\r\n` or `\n`).
    pub fn line<'a>(&self, text: &'a str, n: usize) -> &'a str {
        let Some(&s) = self.starts.get(n) else {
            return "";
        };
        let e = self.starts.get(n + 1).map_or(self.len, |e| e - 1);
        let l = &text[s as usize..(e as usize).max(s as usize)];
        let l = l.strip_suffix('\n').unwrap_or(l);
        l.strip_suffix('\r').unwrap_or(l)
    }

    /// The line holding byte `offset`.
    pub fn line_of(&self, offset: usize) -> usize {
        self.starts
            .partition_point(|s| *s as usize <= offset)
            .saturating_sub(1)
    }

    pub fn start(&self, n: usize) -> usize {
        self.starts
            .get(n)
            .map_or(self.len as usize, |s| *s as usize)
    }
}

/// A line cut for display: up to [`SHOWN_CHARS`] characters, then "…".
pub fn shown(line: &str) -> std::borrow::Cow<'_, str> {
    match line.char_indices().nth(SHOWN_CHARS) {
        Some((i, _)) => format!("{}…", &line[..i]).into(),
        None => line.into(),
    }
}

/// Byte ranges of `needle` in `text` (literal, not overlapping), at most
/// [`MATCHES_MAX`]; ASCII case folding when `case` is false.
pub fn find_all(text: &str, needle: &str, case: bool) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if case || !needle.is_ascii() {
        for (i, m) in text.match_indices(needle) {
            out.push(i..i + m.len());
            if out.len() == MATCHES_MAX {
                break;
            }
        }
        return out;
    }
    let (hay, n) = (text.as_bytes(), needle.as_bytes());
    let mut i = 0;
    while i + n.len() <= hay.len() {
        if hay[i..i + n.len()].eq_ignore_ascii_case(n) {
            out.push(i..i + n.len());
            if out.len() == MATCHES_MAX {
                break;
            }
            i += n.len();
        } else {
            i += 1;
        }
    }
    out
}

/// "N matches" (with "+" at the cap).
pub fn count_words(n: usize) -> String {
    match n {
        0 => "No matches".into(),
        1 => "1 match".into(),
        MATCHES_MAX => format!("{MATCHES_MAX}+ matches"),
        n => format!("{n} matches"),
    }
}

/// Whole-line selection: an anchor line and the line the selection reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSelection {
    pub anchor: usize,
    pub head: usize,
}

impl LineSelection {
    pub fn at(line: usize) -> LineSelection {
        LineSelection {
            anchor: line,
            head: line,
        }
    }

    /// Shift+click or Shift+arrow: the anchor stays.
    pub fn extend(self, line: usize) -> LineSelection {
        LineSelection { head: line, ..self }
    }

    pub fn lines(self) -> std::ops::RangeInclusive<usize> {
        self.anchor.min(self.head)..=self.anchor.max(self.head)
    }

    pub fn contains(self, line: usize) -> bool {
        self.lines().contains(&line)
    }

    /// The selected lines joined with `\n` (Ctrl+C).
    pub fn text(self, index: &LineIndex, text: &str) -> String {
        let last = index.lines().saturating_sub(1);
        let r = self.lines();
        let (a, b) = (*r.start().min(&last), *r.end().min(&last));
        (a..=b)
            .map(|n| index.line(text, n))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
// Expected matches are lists of byte ranges, some with one element.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn line_index() {
        let t = "a\r\nbb\n\nccc";
        let ix = LineIndex::new(t);
        assert_eq!(ix.lines(), 4);
        assert_eq!(
            (0..4).map(|n| ix.line(t, n)).collect::<Vec<_>>(),
            ["a", "bb", "", "ccc"]
        );
        assert_eq!(ix.line(t, 9), "");
        assert_eq!(ix.line_of(0), 0);
        assert_eq!(ix.line_of(3), 1);
        assert_eq!(ix.line_of(6), 2);
        assert_eq!(ix.line_of(7), 3);
        assert_eq!(ix.line_of(100), 3);
        let t2 = "x\ny\n";
        assert_eq!(LineIndex::new(t2).lines(), 2, "final newline");
        assert_eq!(LineIndex::new("").lines(), 1);
    }

    #[test]
    fn cut_lines() {
        let long = "é".repeat(SHOWN_CHARS + 5);
        let s = shown(&long);
        assert_eq!(s.chars().count(), SHOWN_CHARS + 1);
        assert!(s.ends_with('…'));
        assert_eq!(shown("short"), "short");
    }

    #[test]
    fn find_and_count() {
        let t = "Foo foo FOO fo";
        assert_eq!(find_all(t, "foo", true), [4..7]);
        assert_eq!(find_all(t, "foo", false), [0..3, 4..7, 8..11]);
        assert_eq!(find_all("aaaa", "aa", false), [0..2, 2..4], "no overlap");
        assert!(find_all(t, "", false).is_empty());
        assert_eq!(
            find_all("żółw ŻÓŁW", "żółw", false),
            [0..7],
            "non-ASCII is exact"
        );
        let many = "x".repeat(MATCHES_MAX + 10);
        assert_eq!(find_all(&many, "x", true).len(), MATCHES_MAX);
        assert_eq!(count_words(MATCHES_MAX), "100000+ matches");
        assert_eq!(count_words(1), "1 match");
        assert_eq!(count_words(0), "No matches");
    }

    #[test]
    fn line_selection() {
        let t = "one\ntwo\nthree\n";
        let ix = LineIndex::new(t);
        let s = LineSelection::at(2).extend(0);
        assert_eq!(s.lines(), 0..=2);
        assert!(s.contains(1) && !s.contains(3));
        assert_eq!(s.text(&ix, t), "one\ntwo\nthree");
        assert_eq!(LineSelection::at(1).text(&ix, t), "two");
        assert_eq!(LineSelection::at(7).text(&ix, t), "three", "clamped");
    }
}
