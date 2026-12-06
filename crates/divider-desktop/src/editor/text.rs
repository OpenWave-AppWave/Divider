//! Text rules of the editor (spec 016 research R12, R17): bytes from the
//! host become an LF buffer (BOM, line endings and indentation remembered)
//! and go back byte-exact; which files the editor takes.

/// Line endings of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Eol {
    #[default]
    Lf,
    Crlf,
}

/// Indentation of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indent {
    Tabs,
    Spaces(u8),
}

impl Default for Indent {
    fn default() -> Self {
        Indent::Spaces(4)
    }
}

impl Indent {
    /// `Spaces: 4` / `Tabs`.
    pub fn label(self) -> String {
        match self {
            Indent::Tabs => "Tabs".into(),
            Indent::Spaces(n) => format!("Spaces: {n}"),
        }
    }
}

/// How a file is written back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextFormat {
    pub eol: Eol,
    /// Both endings were found (the dominant one is used on save).
    pub mixed: bool,
    pub bom: bool,
    pub indent: Indent,
}

impl TextFormat {
    /// The path bar's note: `CRLF`, `UTF-8 BOM`, `Mixed line endings`.
    pub fn notes(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.mixed {
            v.push("Mixed line endings");
        } else if self.eol == Eol::Crlf {
            v.push("CRLF");
        }
        if self.bom {
            v.push("UTF-8 BOM");
        }
        v
    }
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Editable limits (research R17).
pub const EDIT_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const EDIT_MAX_LINES: usize = 50_000;
pub const EDIT_MAX_LINE_CHARS: usize = 20_000;

/// Why a text is not editable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooLarge {
    Bytes,
    Lines,
    LongLine,
}

impl TooLarge {
    pub fn reason(self) -> &'static str {
        match self {
            TooLarge::Bytes => "over 4 MB",
            TooLarge::Lines => "over 50,000 lines",
            TooLarge::LongLine => "a line over 20,000 characters",
        }
    }
}

/// Bytes → LF text, its format, and whether it was not valid UTF-8 (then
/// decoded lossily; such documents are read-only).
pub fn decode(bytes: &[u8]) -> (String, TextFormat, bool) {
    let (bom, body) = match bytes.strip_prefix(BOM) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    let (text, lossy) = match std::str::from_utf8(body) {
        Ok(s) => (s.to_owned(), false),
        Err(_) => (String::from_utf8_lossy(body).into_owned(), true),
    };
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let eol = if crlf > lf { Eol::Crlf } else { Eol::Lf };
    let text = if crlf > 0 {
        text.replace("\r\n", "\n")
    } else {
        text
    };
    let indent = detect_indent(&text);
    let format = TextFormat {
        eol,
        mixed: crlf > 0 && lf > 0,
        bom,
        indent,
    };
    (text, format, lossy)
}

/// LF text → bytes in `format` (line ending and BOM restored).
pub fn encode(text: &str, format: TextFormat) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if format.bom {
        out.extend_from_slice(BOM);
    }
    match format.eol {
        Eol::Lf => out.extend_from_slice(text.as_bytes()),
        Eol::Crlf => {
            for (i, part) in text.split('\n').enumerate() {
                if i > 0 {
                    out.extend_from_slice(b"\r\n");
                }
                out.extend_from_slice(part.as_bytes());
            }
        }
    }
    out
}

/// Tabs or the most common space step (2, 4, 8) in the first 1,000 lines;
/// default 4 spaces.
pub fn detect_indent(text: &str) -> Indent {
    let (mut tabs, mut steps) = (0usize, [0usize; 9]);
    let mut previous = 0usize;
    for line in text.lines().take(1000) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        let delta = spaces.abs_diff(previous);
        if (1..=8).contains(&delta) {
            steps[delta] += 1;
        }
        previous = spaces;
    }
    let spaced: usize = steps.iter().sum();
    if tabs > spaced && tabs > 0 {
        return Indent::Tabs;
    }
    [2usize, 4, 8]
        .into_iter()
        .filter(|s| steps[*s] > 0)
        .max_by_key(|s| (steps[*s], *s == 4))
        .map_or(Indent::Spaces(4), |s| Indent::Spaces(s as u8))
}

/// Whether the editor may hold `text` (else the large-file view).
pub fn exceeds_limits(text: &str) -> Option<TooLarge> {
    if text.len() > EDIT_MAX_BYTES {
        return Some(TooLarge::Bytes);
    }
    let mut lines = 0;
    for line in text.split('\n') {
        lines += 1;
        if lines > EDIT_MAX_LINES {
            return Some(TooLarge::Lines);
        }
        if line.len() > EDIT_MAX_LINE_CHARS && line.chars().count() > EDIT_MAX_LINE_CHARS {
            return Some(TooLarge::LongLine);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_are_byte_exact() {
        for bytes in [
            &b"a\nb\n"[..],
            b"a\r\nb\r\n",
            b"a\r\nb",
            b"no newline",
            b"",
            b"\xEF\xBB\xBFbom\r\nx\r\n",
            "żółw\n\tx\n".as_bytes(),
        ] {
            let (text, f, lossy) = decode(bytes);
            assert!(!lossy);
            assert!(!text.contains('\r'));
            assert_eq!(
                encode(&text, f),
                bytes,
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
        let (text, f, _) = decode(b"\xEF\xBB\xBFa\r\nb\r\n");
        assert_eq!(
            (text.as_str(), f.eol, f.bom, f.mixed),
            ("a\nb\n", Eol::Crlf, true, false)
        );
        assert_eq!(f.notes(), ["CRLF", "UTF-8 BOM"]);
    }

    #[test]
    fn mixed_and_lossy() {
        let (text, f, lossy) = decode(b"a\r\nb\r\nc\nd");
        assert_eq!(text, "a\nb\nc\nd");
        assert!(f.mixed && f.eol == Eol::Crlf && !lossy);
        assert_eq!(encode(&text, f), b"a\r\nb\r\nc\r\nd", "the dominant ending");
        assert_eq!(f.notes(), ["Mixed line endings"]);
        let (text, _, lossy) = decode(b"a\xffb");
        assert!(lossy);
        assert_eq!(text, "a\u{fffd}b");
    }

    #[test]
    fn indentation() {
        assert_eq!(
            detect_indent("fn a() {\n    x;\n    if y {\n        z;\n    }\n}\n"),
            Indent::Spaces(4)
        );
        assert_eq!(
            detect_indent("a:\n  b:\n    c: 1\n  d: 2\n"),
            Indent::Spaces(2)
        );
        assert_eq!(
            detect_indent("func a() {\n\tx()\n\tif y {\n\t\tz()\n\t}\n}\n"),
            Indent::Tabs
        );
        assert_eq!(detect_indent("plain\ntext\n"), Indent::Spaces(4));
        assert_eq!(Indent::Spaces(2).label(), "Spaces: 2");
    }

    #[test]
    fn limits() {
        assert_eq!(exceeds_limits("x\n"), None);
        assert_eq!(
            exceeds_limits(&"x".repeat(EDIT_MAX_BYTES + 1)),
            Some(TooLarge::Bytes)
        );
        assert_eq!(
            exceeds_limits(&"\n".repeat(EDIT_MAX_LINES)),
            Some(TooLarge::Lines)
        );
        assert_eq!(exceeds_limits(&"\n".repeat(EDIT_MAX_LINES - 1)), None);
        assert_eq!(
            exceeds_limits(&"y".repeat(EDIT_MAX_LINE_CHARS + 1)),
            Some(TooLarge::LongLine)
        );
        // 20,000 characters of 2 bytes each are within the line limit.
        assert_eq!(exceeds_limits(&"é".repeat(EDIT_MAX_LINE_CHARS)), None);
    }
}
