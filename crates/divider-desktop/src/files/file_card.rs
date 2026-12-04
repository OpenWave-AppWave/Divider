//! The read-only file card's model (spec 015 contracts/desktop.md "File card"): which view a
//! file gets, the header phrase, the line kept across reloads, and which card an open reuses.

use std::time::Duration;

use divider_client::ReadFile;

/// Text up to this size is shown.
pub const TEXT_MAX: u64 = 4 * 1024 * 1024;
/// …and up to this many lines.
pub const LINES_MAX: usize = 50_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Text { content: String, lossy: bool },
    Binary { size: u64 },
    TooLarge { size: u64 },
    Error(String),
}

/// The view for a `read_file(path, TEXT_MAX)` answer.
pub fn view_of(read: ReadFile) -> (View, Option<String>) {
    match read {
        ReadFile::Skipped {
            size,
            binary: true,
            etag,
        } => (View::Binary { size }, Some(etag)),
        ReadFile::Skipped { size, etag, .. } => (View::TooLarge { size }, Some(etag)),
        ReadFile::Content(c) => {
            let (content, lossy) = match String::from_utf8(c.bytes) {
                Ok(s) => (s, false),
                Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), true),
            };
            if content.lines().count() > LINES_MAX {
                return (View::TooLarge { size: c.size }, Some(c.etag));
            }
            (View::Text { content, lossy }, Some(c.etag))
        }
    }
}

/// What the header says on the right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Live,
    Reloaded,
    Deleted,
    Disconnected,
}

/// The phrase and whether it is an error (error colour).
pub fn phrase(phase: &Phase, lossy: bool, since_reload: Option<Duration>) -> (String, bool) {
    match phase {
        Phase::Deleted => ("Deleted on disk".into(), true),
        Phase::Disconnected => ("Not connected".into(), true),
        Phase::Reloaded => {
            let s = since_reload.map_or(0, |d| d.as_secs());
            (format!("Reloaded · {s}s"), false)
        }
        Phase::Live if lossy => (
            "Not UTF-8 — shown with replacement characters".into(),
            false,
        ),
        Phase::Live => ("Read-only".into(), false),
    }
}

/// The line to keep in view after a reload: the same line, clamped to the new length.
pub fn keep_line(line: u32, new_content: &str) -> u32 {
    let lines = new_content.lines().count().max(1) as u32;
    line.min(lines - 1)
}

/// Which open card a plain "Open" reuses: the most recently focused one (by focus order,
/// newest last).
pub fn reuse<T: Copy + PartialEq>(focus_order: &[T], open: &[T]) -> Option<T> {
    focus_order.iter().rev().find(|c| open.contains(c)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_client::FileContent;

    fn content(bytes: Vec<u8>) -> ReadFile {
        let size = bytes.len() as u64;
        ReadFile::Content(FileContent {
            bytes,
            etag: "t".into(),
            size,
        })
    }

    #[test]
    fn view_choice() {
        assert_eq!(
            view_of(content(b"hi\n".to_vec())).0,
            View::Text {
                content: "hi\n".into(),
                lossy: false
            }
        );
        let (v, _) = view_of(content(b"a\xffb".to_vec()));
        assert_eq!(
            v,
            View::Text {
                content: "a\u{fffd}b".into(),
                lossy: true
            }
        );
        let many = "x\n".repeat(LINES_MAX + 1).into_bytes();
        assert!(matches!(view_of(content(many)).0, View::TooLarge { .. }));
        let bin = ReadFile::Skipped {
            size: 9,
            binary: true,
            etag: "e".into(),
        };
        assert_eq!(view_of(bin), (View::Binary { size: 9 }, Some("e".into())));
        let big = ReadFile::Skipped {
            size: TEXT_MAX + 1,
            binary: false,
            etag: "e".into(),
        };
        assert_eq!(view_of(big).0, View::TooLarge { size: TEXT_MAX + 1 });
    }

    #[test]
    fn phrases_lines_and_reuse() {
        assert_eq!(
            phrase(&Phase::Live, false, None),
            ("Read-only".into(), false)
        );
        assert!(phrase(&Phase::Deleted, false, None).1);
        assert_eq!(
            phrase(&Phase::Reloaded, false, Some(Duration::from_secs(3))).0,
            "Reloaded · 3s"
        );
        assert_eq!(keep_line(10, "a\nb\nc\n"), 2);
        assert_eq!(keep_line(1, "a\nb\nc\n"), 1);
        assert_eq!(reuse(&[1, 2, 3], &[1, 2]), Some(2));
        assert_eq!(reuse::<u32>(&[1], &[]), None);
    }
}
