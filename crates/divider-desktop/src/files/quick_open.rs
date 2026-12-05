//! Quick open's model (spec 015 contracts/desktop.md "Quick open"): `name:42` parsing, request
//! sequencing (late answers dropped), repeating while the index builds, and the recent files
//! shown for an empty query.

use std::time::{Duration, Instant};

use divider_client::FindResult;

/// Items asked for.
pub const LIMIT: u16 = 50;
/// While indexing, the query runs again this often.
pub const REPEAT: Duration = Duration::from_millis(250);
/// Recent files kept per root.
const RECENT: usize = 20;

/// The query without a trailing `:N`, and the line.
pub fn split_line(query: &str) -> (&str, Option<u32>) {
    if let Some((q, n)) = query.rsplit_once(':')
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
        && let Ok(line) = n.parse::<u32>()
        && line > 0
    {
        return (q, Some(line));
    }
    (query, None)
}

/// The overlay's state.
#[derive(Debug, Default)]
pub struct QuickOpen {
    pub root: String,
    pub query: String,
    pub result: FindResult,
    sent: u64,
    shown: u64,
    pub repeat_at: Option<Instant>,
}

impl QuickOpen {
    pub fn new(root: impl Into<String>) -> QuickOpen {
        QuickOpen {
            root: root.into(),
            ..Default::default()
        }
    }

    /// A request for the current query: its sequence number and the text to find.
    pub fn request(&mut self) -> (u64, String) {
        self.sent += 1;
        self.repeat_at = None;
        (self.sent, split_line(&self.query).0.trim().to_owned())
    }

    /// An answer arrived; `false` when it was older than the shown one (dropped).
    pub fn answer(&mut self, seq: u64, result: FindResult, now: Instant) -> bool {
        if seq < self.shown {
            return false;
        }
        self.shown = seq;
        self.repeat_at = (!result.complete && seq == self.sent).then(|| now + REPEAT);
        self.result = result;
        true
    }

    /// The query is due again (index still building).
    pub fn due(&self, now: Instant) -> bool {
        self.repeat_at.is_some_and(|t| now >= t)
    }

    /// The footer while indexing / when capped.
    pub fn note(&self) -> Option<String> {
        if !self.result.complete && self.shown > 0 {
            return Some(format!("Indexing… {} files", self.result.indexed));
        }
        self.result
            .capped
            .then(|| "Showing files from the first 300,000".to_owned())
    }
}

/// Files opened in this window per root, most recent first.
#[derive(Debug, Default)]
pub struct Recent(Vec<(String, String)>);

impl Recent {
    pub fn opened(&mut self, root: &str, path: &str) {
        self.0.retain(|(r, p)| !(r == root && p == path));
        self.0.insert(0, (root.to_owned(), path.to_owned()));
        let mut n = 0;
        self.0.retain(|(r, _)| {
            n += usize::from(r == root);
            r != root || n <= RECENT
        });
    }

    pub fn under(&self, root: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(r, _)| r == root)
            .map(|(_, p)| p.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_suffix() {
        assert_eq!(split_line("main.rs:42"), ("main.rs", Some(42)));
        assert_eq!(split_line("main.rs:"), ("main.rs:", None));
        assert_eq!(split_line("a:b"), ("a:b", None));
        assert_eq!(split_line("x:0"), ("x:0", None));
        assert_eq!(split_line("C:\\x:7"), ("C:\\x", Some(7)));
        assert_eq!(split_line("plain"), ("plain", None));
    }

    #[test]
    fn late_answers_are_dropped_and_indexing_repeats() {
        let mut q = QuickOpen::new("/p");
        q.query = "ma:3".into();
        let (a, text) = q.request();
        assert_eq!(text, "ma");
        q.query = "mai".into();
        let (b, _) = q.request();
        let t = Instant::now();
        let r = |complete| FindResult {
            complete,
            indexed: 5,
            ..Default::default()
        };
        assert!(q.answer(b, r(false), t));
        assert!(!q.answer(a, r(true), t), "older answer dropped");
        assert!(!q.due(t) && q.due(t + REPEAT));
        assert_eq!(q.note().as_deref(), Some("Indexing… 5 files"));
        let (c, _) = q.request();
        assert!(q.answer(c, r(true), t));
        assert!(q.repeat_at.is_none() && q.note().is_none());
    }

    #[test]
    fn recent_files_per_root() {
        let mut r = Recent::default();
        for i in 0..25 {
            r.opened("/p", &format!("/p/f{i}"));
        }
        r.opened("/q", "/q/x");
        r.opened("/p", "/p/f3");
        let p = r.under("/p");
        assert_eq!((p.len(), p[0]), (20, "/p/f3"));
        assert_eq!(r.under("/q"), ["/q/x"]);
    }
}
