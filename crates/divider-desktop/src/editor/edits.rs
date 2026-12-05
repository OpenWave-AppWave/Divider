//! Small text actions of the editor (spec 016 contracts/desktop.md "Keys"):
//! Ctrl+/ line comments, Ctrl+D's word and next match, go to line input.

/// One replacement on the LF text: byte range and new text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replace {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Ctrl+/: comments lines `first..=last` with `token` (at the smallest
/// indentation, followed by a space) or, when every non-blank line is
/// commented, removes the tokens. Replacements are in descending order.
pub fn toggle_comment(text: &str, first: usize, last: usize, token: &str) -> Vec<Replace> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let line = |n: usize| -> (usize, &str) {
        let s = starts[n];
        let e = starts.get(n + 1).map_or(text.len(), |e| e - 1);
        (s, &text[s..e])
    };
    let last = last.min(starts.len() - 1);
    let lines: Vec<(usize, &str)> = (first..=last)
        .map(line)
        .filter(|(_, l)| !l.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let commented = lines.iter().all(|(_, l)| l.trim_start().starts_with(token));
    let mut out: Vec<Replace> = if commented {
        lines
            .iter()
            .map(|(s, l)| {
                let at = s + (l.len() - l.trim_start().len());
                let after = &text[at + token.len()..];
                let len = token.len() + usize::from(after.starts_with(' '));
                Replace {
                    start: at,
                    end: at + len,
                    text: String::new(),
                }
            })
            .collect()
    } else {
        let indent = lines
            .iter()
            .map(|(_, l)| l.len() - l.trim_start().len())
            .min()
            .unwrap_or(0);
        lines
            .iter()
            .map(|(s, _)| Replace {
                start: s + indent,
                end: s + indent,
                text: format!("{token} "),
            })
            .collect()
    };
    out.reverse();
    out
}

/// The identifier around byte `at` (letters, digits, `_`), if any.
pub fn word_at(text: &str, at: usize) -> Option<std::ops::Range<usize>> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let at = at.min(text.len());
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = text[at..]
        .char_indices()
        .find(|(_, c)| !is_word(*c))
        .map_or(text.len(), |(i, _)| at + i);
    (start < end).then_some(start..end)
}

/// Ctrl+D: the next occurrence of `needle` after byte `from`, wrapping;
/// `taken` ranges are skipped.
pub fn next_match(
    text: &str,
    needle: &str,
    from: usize,
    taken: &[std::ops::Range<usize>],
) -> Option<std::ops::Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let after = text[from.min(text.len())..]
        .match_indices(needle)
        .map(|(i, _)| from + i);
    let before = text[..from.min(text.len())]
        .match_indices(needle)
        .map(|(i, _)| i);
    after
        .chain(before)
        .map(|i| i..i + needle.len())
        .find(|r| !taken.contains(r))
}

/// Repeated Ctrl+D: the next match of the active selection `sel` to add.
/// `taken` holds the matches added so far (oldest first); it starts over
/// from `sel` when it does not hold `sel` or the text changed under it.
pub fn add_next_match(
    text: &str,
    sel: std::ops::Range<usize>,
    taken: &mut Vec<std::ops::Range<usize>>,
) -> Option<std::ops::Range<usize>> {
    let needle = text.get(sel.clone())?;
    if !taken.contains(&sel) || taken.iter().any(|r| text.get(r.clone()) != Some(needle)) {
        *taken = vec![sel];
    }
    let from = taken.last().map_or(0, |r| r.end);
    let next = next_match(text, needle, from, taken)?;
    taken.push(next.clone());
    Some(next)
}

/// "Line[:column]" (1-based) → 0-based line and character.
pub fn parse_line_col(input: &str) -> Option<(u32, u32)> {
    let mut parts = input.trim().splitn(2, [':', ',']);
    let line: u32 = parts.next()?.trim().parse().ok()?;
    let col: u32 = match parts.next() {
        Some(c) => c.trim().parse().ok()?,
        None => 1,
    };
    Some((line.max(1) - 1, col.max(1) - 1))
}

#[cfg(test)]
// Expected selections are lists of byte ranges, some with one element.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn apply(text: &str, r: &[Replace]) -> String {
        let mut t = text.to_owned();
        for x in r {
            t.replace_range(x.start..x.end, &x.text);
        }
        t
    }

    #[test]
    fn comments_toggle() {
        let t = "fn a() {\n    x();\n\n        y();\n}\n";
        let on = apply(t, &toggle_comment(t, 1, 3, "//"));
        assert_eq!(on, "fn a() {\n    // x();\n\n    //     y();\n}\n");
        let off = apply(&on, &toggle_comment(&on, 1, 3, "//"));
        assert_eq!(off, t);
        assert_eq!(apply("#x", &toggle_comment("#x", 0, 0, "#")), "x");
        assert!(toggle_comment("\n\n", 0, 1, "#").is_empty());
        assert_eq!(
            apply("a", &toggle_comment("a", 0, 9, "#")),
            "# a",
            "clamped"
        );
    }

    #[test]
    fn words_matches_and_lines() {
        let t = "let foo = foo_bar + foo;";
        assert_eq!(word_at(t, 5), Some(4..7));
        assert_eq!(word_at(t, 7), Some(4..7));
        assert_eq!(word_at(t, 8), None);
        assert_eq!(word_at("zażółć x", 4), Some(0..10));
        assert_eq!(next_match(t, "foo", 7, &[4..7]), Some(10..13));
        assert_eq!(next_match(t, "foo", 13, &[4..7, 10..13]), Some(20..23));
        assert_eq!(
            next_match(t, "foo", 23, &[4..7, 10..13, 20..23]),
            None,
            "all taken"
        );
        assert_eq!(next_match(t, "foo", 23, &[20..23]), Some(4..7), "wraps");
        assert_eq!(parse_line_col("12"), Some((11, 0)));
        assert_eq!(parse_line_col(" 3:7 "), Some((2, 6)));
        assert_eq!(parse_line_col("0"), Some((0, 0)));
        assert_eq!(parse_line_col("x"), None);
    }

    #[test]
    fn repeated_ctrl_d_selects_every_next_match() {
        let t = "foo foo x foo";
        let mut taken = Vec::new();
        // The editor's active selection stays the first one…
        assert_eq!(add_next_match(t, 0..3, &mut taken), Some(4..7));
        assert_eq!(add_next_match(t, 0..3, &mut taken), Some(10..13));
        assert_eq!(add_next_match(t, 0..3, &mut taken), None, "all taken");
        // …or moves to the newest: the same sequence.
        let mut taken = Vec::new();
        assert_eq!(add_next_match(t, 0..3, &mut taken), Some(4..7));
        assert_eq!(add_next_match(t, 4..7, &mut taken), Some(10..13));
        // Another selection starts over.
        assert_eq!(add_next_match(t, 8..9, &mut taken), None);
        assert_eq!(taken, [8..9]);
        // Text changed under the list: starts over from the selection.
        let mut taken = vec![0..3, 4..7];
        assert_eq!(add_next_match("foo bar foo", 0..3, &mut taken), Some(8..11));
        assert_eq!(taken, [0..3, 8..11]);
    }
}
