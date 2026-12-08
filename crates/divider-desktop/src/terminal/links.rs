//! Openable URLs under the pointer in one row.
//!
//! Derived from Herdr (Apache-2.0).

use std::ops::Range;

use crate::terminal::frame::TerminalRow;

/// Longest URL offered to the opener, so a pathological row cannot produce
/// an unbounded string.
const MAX_URL: usize = 2048;

const SCHEMES: [&str; 4] = ["https://", "http://", "file://", "mailto:"];

/// Only schemes worth handing to the platform opener. A program can put
/// any string in an OSC 8 target, so an unvalidated target would let output
/// choose an arbitrary URI scheme to launch.
#[must_use]
pub fn is_openable(url: &str) -> bool {
    let url = url.trim();
    url.len() <= MAX_URL
        && !url.contains(char::is_whitespace)
        && !url.contains(char::is_control)
        && SCHEMES
            .iter()
            .any(|scheme| url.len() > scheme.len() && url.starts_with(scheme))
}

/// A URL (or a path, spec 024) in one row, with the columns it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// The URL, or the path text as printed.
    pub url: String,
    /// The columns the link covers.
    pub columns: Range<u16>,
    /// A path in the output (never handed to the system opener).
    pub path: Option<PathRef>,
}

/// A file path with an optional 1-based line and column (spec 024 FR-008).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRef {
    pub path: String,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

impl PathRef {
    #[must_use]
    pub fn new(path: impl Into<String>) -> PathRef {
        PathRef {
            path: path.into(),
            line: None,
            col: None,
        }
    }

    /// Whether the path is absolute on its host (`/…`, `C:\…`, `C:/…`, `\\server\…`).
    #[must_use]
    pub fn is_absolute(&self) -> bool {
        is_absolute(&self.path)
    }

    /// The path on its host: as is when absolute, else joined to `cwd` (the session's starting
    /// folder) with that folder's separator; `None` for a relative path without a folder.
    #[must_use]
    pub fn resolve(&self, cwd: &str) -> Option<String> {
        if self.is_absolute() {
            return Some(self.path.clone());
        }
        if cwd.is_empty() {
            return None;
        }
        let sep = if cwd.contains('\\') && !cwd.contains('/') {
            '\\'
        } else {
            '/'
        };
        let rel = self
            .path
            .strip_prefix("./")
            .or_else(|| self.path.strip_prefix(".\\"))
            .unwrap_or(&self.path);
        Some(format!("{}{sep}{rel}", cwd.trim_end_matches(['/', '\\'])))
    }
}

fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    b.first() == Some(&b'/')
        || path.starts_with("\\\\")
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

/// The link covering `column`, if any. An OSC 8 hyperlink wins; only a cell
/// without one has the row text scanned for a bare URL, then for a path.
#[must_use]
pub fn at(row: &TerminalRow, column: u16) -> Option<Link> {
    explicit(row, column)
        .or_else(|| detected(row, column))
        .or_else(|| detected_path(row, column))
}

/// A path token under `column`: absolute, relative with a folder separator, or a bare
/// `name.ext` with a line; each with an optional `:line[:col]` or `(line[,col])`.
fn detected_path(row: &TerminalRow, column: u16) -> Option<Link> {
    let text = row.text.as_ref();
    let mut start = 0;
    for token in text.split(|c: char| !is_url_byte(u8::try_from(c).ok().or(Some(b'a')))) {
        let begin = start;
        start += token.len() + 1;
        if token.is_empty() || token.len() > MAX_URL {
            continue;
        }
        let lead = token.len() - token.trim_start_matches(['(', '[', '{']).len();
        let Some((found, len)) = parse_path(&token[lead..]) else {
            continue;
        };
        let range = begin + lead..begin + lead + len;
        if let Some(columns) = columns_for(row, range.clone())
            && columns.contains(&column)
        {
            return Some(Link {
                url: text[range].to_owned(),
                columns,
                path: Some(found),
            });
        }
    }
    None
}

/// `token` (no whitespace or quotes) as a path reference and the length it covers, after
/// trailing punctuation; `None` for URLs, options, versions and prose like `and/or`.
#[must_use]
pub fn parse_path(token: &str) -> Option<(PathRef, usize)> {
    let balanced = token.contains('(');
    let token = token.trim_end_matches(|c: char| {
        matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ']' | '}') || (c == ')' && !balanced)
    });
    if token.contains("://") || token.starts_with(['-', '~']) {
        return None;
    }
    let (path, line, col) = split_position(token);
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    if path.is_empty() || !name.chars().any(char::is_alphabetic) || path.contains(['(', ')']) {
        return None;
    }
    let has_ext = name
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && ext.chars().any(char::is_alphabetic));
    let separated = path.contains(['/', '\\']);
    let ok = if is_absolute(path) {
        path.len() > 2
    } else if separated {
        has_ext || line.is_some()
    } else {
        has_ext && line.is_some()
    };
    ok.then(|| {
        (
            PathRef {
                path: path.to_owned(),
                line,
                col,
            },
            token.len(),
        )
    })
}

/// `path:12:3`, `path:12`, `path(12,3)`, `path(12)` → the path and the position.
fn split_position(token: &str) -> (&str, Option<u32>, Option<u32>) {
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    if let Some(inner) = token.strip_suffix(')')
        && let Some((path, pos)) = inner.rsplit_once('(')
    {
        let (l, c) = pos.split_once(',').unwrap_or((pos, ""));
        if let Some(line) = number(l) {
            return (path, Some(line), number(c));
        }
    }
    if let Some((rest, last)) = token.rsplit_once(':')
        && let Some(n) = number(last)
    {
        if let Some((path, line)) = rest.rsplit_once(':')
            && let Some(line) = number(line)
        {
            return (path, Some(line), Some(n));
        }
        return (rest, Some(n), None);
    }
    (token, None, None)
}

fn explicit(row: &TerminalRow, column: u16) -> Option<Link> {
    let cell = row
        .cells
        .iter()
        .find(|cell| cell.column == column && cell.hyperlink.is_some())?;
    let uri = cell.hyperlink.as_ref()?;
    if !is_openable(uri) {
        return None;
    }
    let mut columns = cell.column..cell.column.saturating_add(u16::from(cell.width.max(1)));
    for other in row.cells.iter() {
        if other.hyperlink.as_deref() != Some(uri.as_ref()) {
            continue;
        }
        let end = other.column.saturating_add(u16::from(other.width.max(1)));
        columns.start = columns.start.min(other.column);
        columns.end = columns.end.max(end);
    }
    Some(Link {
        path: None,
        url: uri.to_string(),
        columns,
    })
}

fn detected(row: &TerminalRow, column: u16) -> Option<Link> {
    let text = row.text.as_ref();
    for scheme in SCHEMES {
        let mut search = 0;
        while let Some(found) = text[search..].find(scheme) {
            let start = search + found;
            if is_url_byte(text.as_bytes().get(start.wrapping_sub(1)).copied()) {
                search = start + scheme.len();
                continue;
            }
            let end = end_of_url(text, start);
            if end - start <= MAX_URL
                && let Some(columns) = columns_for(row, start..end)
            {
                let url = trim_trailing(&text[start..end]);
                if columns.contains(&column) && is_openable(url) {
                    return Some(Link {
                        path: None,
                        url: url.to_string(),
                        columns,
                    });
                }
            }
            search = end.max(start + scheme.len());
        }
    }
    None
}

fn end_of_url(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut end = start;
    while end < bytes.len() && is_url_byte(Some(bytes[end])) {
        end += 1;
    }
    start + trim_trailing(&text[start..end]).len()
}

fn is_url_byte(byte: Option<u8>) -> bool {
    match byte {
        None => false,
        Some(byte) => {
            !byte.is_ascii_whitespace()
                && !byte.is_ascii_control()
                && byte != b'"'
                && byte != b'\''
                && byte != b'<'
                && byte != b'>'
                && byte != b'`'
        }
    }
}

fn trim_trailing(url: &str) -> &str {
    url.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}'])
}

fn columns_for(row: &TerminalRow, text: Range<usize>) -> Option<Range<u16>> {
    let mut columns: Option<Range<u16>> = None;
    for cell in row.cells.iter() {
        if cell.text.start >= text.end || cell.text.end <= text.start {
            continue;
        }
        let end = cell.column.saturating_add(u16::from(cell.width.max(1)));
        columns = Some(match columns {
            None => cell.column..end,
            Some(range) => range.start.min(cell.column)..range.end.max(end),
        });
    }
    columns.filter(|range| range.start < range.end)
}

/// Where a `file://` link points (spec 022 research R13).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileLink {
    /// A path on the session's host, with the line of a `:12[:3]` or `#L12[C3]` suffix
    /// (spec 024).
    Host(PathRef),
    /// A link naming another machine.
    OtherMachine(String),
    NotFile,
}

/// A `file://` URL as a path on the session's host when its authority is
/// empty, `localhost` or one of `host_names` (case-insensitive). A Windows
/// host's `/C:/…` loses the slash before the drive.
#[must_use]
pub fn file_link(url: &str, host_names: &[&str], windows_host: bool) -> FileLink {
    let Some(rest) = url.trim().strip_prefix("file://") else {
        return FileLink::NotFile;
    };
    let Some(slash) = rest.find('/') else {
        return FileLink::NotFile;
    };
    let authority = &rest[..slash];
    let mine = authority.is_empty()
        || authority.eq_ignore_ascii_case("localhost")
        || host_names.iter().any(|n| n.eq_ignore_ascii_case(authority));
    if !mine {
        return FileLink::OtherMachine(authority.to_owned());
    }
    let fragment = rest.split_once('#').map(|(_, f)| f);
    let raw = rest[slash..].split(['?', '#']).next().unwrap_or("");
    let Some(path) = crate::preview::links::percent_decode(raw)
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|p| !p.contains('\0'))
    else {
        return FileLink::NotFile;
    };
    let (path, mut line, mut col) = split_position(&path);
    if let Some((l, c)) = fragment.and_then(github_line) {
        (line, col) = (Some(l), c);
    }
    let path = if windows_host && path.as_bytes().get(2) == Some(&b':') {
        &path[1..]
    } else {
        path
    };
    FileLink::Host(PathRef {
        path: path.to_owned(),
        line,
        col,
    })
}

/// A `L12` or `L12C3` fragment.
fn github_line(fragment: &str) -> Option<(u32, Option<u32>)> {
    let rest = fragment.strip_prefix('L')?;
    let (l, c) = rest.split_once('C').unwrap_or((rest, ""));
    let line = l.parse::<u32>().ok().filter(|n| *n > 0)?;
    Some((line, c.parse::<u32>().ok().filter(|n| *n > 0)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::terminal::frame::CellSpan;

    #[test]
    fn file_links_on_the_session_host() {
        let names = ["vps-1", "vps.example.com"];
        assert_eq!(
            file_link("file:///home/u/shot.png", &names, false),
            FileLink::Host(PathRef::new("/home/u/shot.png"))
        );
        assert_eq!(
            file_link("file://localhost/home/u/a%20b.pdf", &names, false),
            FileLink::Host(PathRef::new("/home/u/a b.pdf"))
        );
        assert_eq!(
            file_link("file://VPS-1/tmp/x", &names, false),
            FileLink::Host(PathRef::new("/tmp/x"))
        );
        assert_eq!(
            file_link("file:///C:/Users/u/r.html", &names, true),
            FileLink::Host(PathRef::new("C:/Users/u/r.html"))
        );
        assert_eq!(
            file_link("file://laptop/home/x", &names, false),
            FileLink::OtherMachine("laptop".into())
        );
        assert_eq!(file_link("https://x.dev", &names, false), FileLink::NotFile);
        assert_eq!(file_link("file://host", &names, false), FileLink::NotFile);
        assert_eq!(file_link("file:///a%00b", &names, false), FileLink::NotFile);
        // Lines (spec 024): `:l[:c]` and GitHub-style fragments.
        let at = |path: &str, line, col| {
            FileLink::Host(PathRef {
                path: path.into(),
                line,
                col,
            })
        };
        assert_eq!(
            file_link("file:///r/src/a.rs:12:3", &names, false),
            at("/r/src/a.rs", Some(12), Some(3))
        );
        assert_eq!(
            file_link("file:///r/a.rs#L7", &names, false),
            at("/r/a.rs", Some(7), None)
        );
        assert_eq!(
            file_link("file:///C:/r/a.rs:9", &names, true),
            at("C:/r/a.rs", Some(9), None)
        );
    }

    #[test]
    fn paths_with_lines_are_parsed() {
        let p = |t: &str| parse_path(t).map(|(r, _)| (r.path, r.line, r.col));
        let some = |path: &str, line, col| Some((path.to_owned(), line, col));
        assert_eq!(p("src/main.rs:3:5"), some("src/main.rs", Some(3), Some(5)));
        assert_eq!(
            p("/abs/Cargo.toml:2"),
            some("/abs/Cargo.toml", Some(2), None)
        );
        assert_eq!(p("/etc/hosts"), some("/etc/hosts", None, None));
        assert_eq!(p("src/a.ts(12,5):"), some("src/a.ts", Some(12), Some(5)));
        assert_eq!(p("lib.rs:42:"), some("lib.rs", Some(42), None));
        assert_eq!(p(r"C:\p\x.rs:12:3"), some(r"C:\p\x.rs", Some(12), Some(3)));
        assert_eq!(
            p("crates/core/src/lib.rs."),
            some("crates/core/src/lib.rs", None, None)
        );
        // Not paths: prose, versions, options, URLs, bare names without a line, home paths.
        for t in [
            "and/or",
            "1.2.3",
            "12/05/2026",
            "--out=a/b.rs",
            "https://x.dev/a.rs",
            "lib.rs",
            "~/x.rs",
            "e.g.",
        ] {
            assert_eq!(p(t), None, "{t}");
        }
    }

    #[test]
    fn path_links_in_rows_cover_their_columns() {
        let r = row("error --> crates/x/src/lib.rs:42:7 here");
        let link = at(&r, 15).expect("path link");
        assert_eq!(link.url, "crates/x/src/lib.rs:42:7");
        assert_eq!(link.columns, 10..34);
        let path = link.path.expect("a path");
        assert_eq!((path.line, path.col), (Some(42), Some(7)));
        assert!(at(&r, 2).is_none(), "plain words are not links");
        // A URL is never taken for a path.
        let url = at(&row("see https://x.dev/a.rs:3 now"), 8).expect("url");
        assert!(url.path.is_none());
        // Quotes delimit paths (Python tracebacks).
        let q = at(&row(r#"  File "/srv/app/main.py", line 3"#), 10).expect("quoted");
        assert_eq!(q.path.map(|p| p.path), Some("/srv/app/main.py".to_owned()));
    }

    #[test]
    fn relative_paths_resolve_against_the_session_folder() {
        assert_eq!(
            PathRef::new("./src/a.rs").resolve("/home/u/repo/"),
            Some("/home/u/repo/src/a.rs".to_owned())
        );
        assert_eq!(
            PathRef::new(r"src\a.rs").resolve(r"C:\work\repo"),
            Some(r"C:\work\repo\src\a.rs".to_owned())
        );
        assert_eq!(
            PathRef::new("/abs/a.rs").resolve(""),
            Some("/abs/a.rs".to_owned())
        );
        assert_eq!(PathRef::new("src/a.rs").resolve(""), None);
    }

    fn row(text: &str) -> TerminalRow {
        let cells: Vec<CellSpan> = text
            .char_indices()
            .enumerate()
            .map(|(index, (offset, ch))| CellSpan {
                text: offset..offset + ch.len_utf8(),
                column: u16::try_from(index).unwrap(),
                width: 1,
                ..CellSpan::default()
            })
            .collect();
        TerminalRow {
            text: Arc::from(text),
            cells: Arc::from(cells),
            ..TerminalRow::default()
        }
    }

    fn linked(text: &str, uri: &str, columns: Range<u16>) -> TerminalRow {
        let mut row = row(text);
        let cells: Vec<CellSpan> = row
            .cells
            .iter()
            .map(|cell| {
                let mut cell = cell.clone();
                if columns.contains(&cell.column) {
                    cell.hyperlink = Some(Arc::from(uri));
                }
                cell
            })
            .collect();
        row.cells = Arc::from(cells);
        row
    }

    #[test]
    fn a_url_is_found_only_under_the_columns_it_covers() {
        let found = row("see https://example.com/x now");
        assert!(at(&found, 0).is_none());
        let link = at(&found, 6).expect("link");
        assert_eq!(link.url, "https://example.com/x");
        assert_eq!(link.columns, 4..25);
        assert!(at(&found, 26).is_none());
        assert!(at(&row("xhttps://example.com"), 3).is_none());
    }

    #[test]
    fn trailing_punctuation_and_other_schemes_are_handled() {
        let punctuated = row("read https://example.com/page).");
        assert_eq!(
            at(&punctuated, 10).expect("link").url,
            "https://example.com/page"
        );
        for text in [
            "file:///tmp/log.txt",
            "mailto:someone@example.com",
            "http://localhost:8080/health",
        ] {
            assert_eq!(at(&row(text), 2).expect("link").url, text);
        }
        assert!(at(&row("example.com is not a url"), 2).is_none());
    }

    #[test]
    fn an_osc8_target_wins_and_unsupported_schemes_are_refused() {
        let row = linked("click here", "https://example.com/real", 0..5);
        let link = at(&row, 2).expect("link");
        assert_eq!(link.url, "https://example.com/real");
        assert_eq!(link.columns, 0..5);
        assert!(at(&row, 7).is_none());
        let bad = linked("click here", "javascript:alert(1)", 0..5);
        assert!(at(&bad, 2).is_none());
        assert!(!is_openable("file:///etc/passwd extra"));
        assert!(!is_openable("https://"));
        assert!(is_openable("https://example.com"));
    }
}
