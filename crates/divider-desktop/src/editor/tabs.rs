//! Smart file tabs (spec 024), the platform-independent part: the recency
//! switcher, the search over open tabs, name disambiguation and the tab
//! limit. The tab list itself is `editor::model::Tabs`; the GPUI views are in
//! `ui::editor`.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// The Ctrl+Tab switcher (spec 024 FR-002): the recency order captured when
/// it opened and the highlighted entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switcher {
    pub order: Vec<u64>,
    pub selected: usize,
}

impl Switcher {
    /// Opens on the previous file (forward) or the least recent (backward); none with fewer
    /// than two tabs.
    #[must_use]
    pub fn new(order: Vec<u64>, forward: bool) -> Option<Switcher> {
        if order.len() < 2 {
            return None;
        }
        let selected = if forward { 1 } else { order.len() - 1 };
        Some(Switcher { order, selected })
    }

    /// Another Tab (Shift+Tab, ↑/↓) while Ctrl is held: wraps.
    pub fn step(&mut self, forward: bool) {
        let n = self.order.len();
        self.selected = if forward {
            (self.selected + 1) % n
        } else {
            (self.selected + n - 1) % n
        };
    }

    #[must_use]
    pub fn target(&self) -> u64 {
        self.order[self.selected]
    }
}

/// One tab found by `search`: its index in the input and the matched characters of its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub positions: Vec<u32>,
}

/// Ctrl+E (spec 024 FR-004): fuzzy search over `(name, path)` of the open tabs, quick open's
/// matcher (smart case, path-aware). A match in the file name counts twice. Best first, ties
/// in input (recency) order; an empty query lists every tab as given.
#[must_use]
pub fn search(query: &str, entries: &[(&str, &str)]) -> Vec<Hit> {
    let query = query.trim();
    if query.is_empty() {
        return (0..entries.len())
            .map(|index| Hit {
                index,
                positions: Vec::new(),
            })
            .collect();
    }
    let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut buf = Vec::new();
    let mut found: Vec<(u32, Hit)> = Vec::new();
    for (index, (name, path)) in entries.iter().enumerate() {
        let mut positions = Vec::new();
        let Some(score) =
            pattern.indices(Utf32Str::new(path, &mut buf), &mut matcher, &mut positions)
        else {
            continue;
        };
        let named = pattern
            .score(Utf32Str::new(name, &mut buf), &mut matcher)
            .unwrap_or(0);
        positions.sort_unstable();
        positions.dedup();
        found.push((score + named, Hit { index, positions }));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.index.cmp(&b.1.index)));
    found.into_iter().map(|(_, h)| h).collect()
}

/// The folders and file name of a host path (`/` or `\`).
fn segments(path: &str) -> Vec<&str> {
    path.split(['/', '\\']).filter(|s| !s.is_empty()).collect()
}

/// FR-005: for each `(host label, path)`, the shortest trailing folder path that tells it apart
/// from the other tabs with the same file name (case-insensitive), the whole folder when no
/// shorter one does, or the host label for the same path on another host; `None` for a unique
/// name.
#[must_use]
pub fn suffixes(entries: &[(&str, &str)]) -> Vec<Option<String>> {
    let parts: Vec<Vec<&str>> = entries.iter().map(|(_, p)| segments(p)).collect();
    let names: Vec<String> = parts
        .iter()
        .map(|p| p.last().map(|n| n.to_lowercase()).unwrap_or_default())
        .collect();
    let dirs = |i: usize| &parts[i][..parts[i].len().saturating_sub(1)];
    (0..entries.len())
        .map(|i| {
            let others: Vec<usize> = (0..entries.len())
                .filter(|j| *j != i && names[*j] == names[i])
                .collect();
            if others.is_empty() {
                return None;
            }
            let (host, path) = entries[i];
            if others.iter().any(|j| entries[*j].1 == path) {
                return Some(host.to_owned());
            }
            let sep = if path.contains('/') { "/" } else { "\\" };
            let mine = dirs(i);
            if mine.is_empty() {
                return Some(sep.to_owned());
            }
            let k = (1..=mine.len())
                .find(|k| {
                    let tail = &mine[mine.len() - k..];
                    others.iter().all(|j| {
                        let d = dirs(*j);
                        d.len() < *k || d[d.len() - k..] != *tail
                    })
                })
                .unwrap_or(mine.len());
            Some(mine[mine.len() - k..].join(sep))
        })
        .collect()
}

/// FR-006: the tabs to close so at most `limit` of `count` document tabs stay open (0 = off):
/// least recently used first (`recent` is most recent first), only those `closable` (a document
/// that is not pinned, unsaved or active). Fewer when not enough are closable.
#[must_use]
pub fn evict(
    recent: &[u64],
    count: usize,
    limit: usize,
    closable: impl Fn(u64) -> bool,
) -> Vec<u64> {
    if limit == 0 || count <= limit {
        return Vec::new();
    }
    recent
        .iter()
        .rev()
        .copied()
        .filter(|id| closable(*id))
        .take(count - limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switcher_starts_on_the_previous_file_and_wraps() {
        assert_eq!(Switcher::new(vec![7], true), None, "one tab: nothing");
        let mut s = Switcher::new(vec![3, 2, 1], true).unwrap();
        assert_eq!(s.target(), 2, "a quick Ctrl+Tab is the previous file");
        s.step(true);
        assert_eq!(s.target(), 1);
        s.step(true);
        assert_eq!(s.target(), 3, "wraps forward");
        s.step(false);
        assert_eq!(s.target(), 1, "wraps backward");
        let back = Switcher::new(vec![3, 2, 1], false).unwrap();
        assert_eq!(
            back.target(),
            1,
            "Ctrl+Shift+Tab starts at the least recent"
        );
    }

    #[test]
    fn search_ranks_name_matches_and_marks_positions() {
        let entries = [
            ("mod.rs", "/r/crates/ui/workspace/mod.rs"),
            ("workspace.rs", "/r/crates/ui/workspace.rs"),
            ("lib.rs", "/r/crates/core/lib.rs"),
        ];
        let all = search("  ", &entries);
        assert_eq!(all.iter().map(|h| h.index).collect::<Vec<_>>(), [0, 1, 2]);
        let hits = search("works", &entries);
        assert_eq!(hits[0].index, 1, "the name match wins");
        assert!(hits.iter().all(|h| h.index != 2));
        let path = entries[hits[0].index].1;
        let chars: Vec<char> = path.chars().collect();
        assert!(
            hits[0]
                .positions
                .iter()
                .all(|p| (*p as usize) < chars.len())
        );
        assert_eq!(hits[0].positions.len(), 5);
        assert!(search("zzz", &entries).is_empty());
        // Smart case: an upper-case letter must match exactly.
        assert!(search("Lib", &entries).is_empty());
    }

    #[test]
    fn colliding_names_get_the_shortest_distinguishing_folders() {
        let s = suffixes(&[
            ("vps", "/r/a/x/mod.rs"),
            ("vps", "/r/b/x/mod.rs"),
            ("vps", "/r/c/MOD.rs"),
            ("vps", "/r/lib.rs"),
        ]);
        assert_eq!(
            s,
            [
                Some("a/x".to_owned()),
                Some("b/x".to_owned()),
                Some("c".to_owned()),
                None
            ]
        );
        // A folder that is the tail of another's: the whole folder.
        let s = suffixes(&[("vps", "/x/mod.rs"), ("vps", "/r/a/x/mod.rs")]);
        assert_eq!(s, [Some("x".to_owned()), Some("a/x".to_owned())]);
        // The same path on two hosts: the hosts.
        let s = suffixes(&[("vps", "/r/mod.rs"), ("This computer", "/r/mod.rs")]);
        assert_eq!(
            s,
            [Some("vps".to_owned()), Some("This computer".to_owned())]
        );
        // Windows paths keep their separator.
        let s = suffixes(&[("local", r"C:\p\a\m.rs"), ("local", r"C:\p\b\m.rs")]);
        assert_eq!(s, [Some("a".to_owned()), Some("b".to_owned())]);
        // Every label is unique after disambiguation.
        let entries = [
            ("h", "/a/b/c/f.rs"),
            ("h", "/a/x/c/f.rs"),
            ("h", "/z/b/c/f.rs"),
            ("h", "/f.rs"),
        ];
        let s = suffixes(&entries);
        let labels: Vec<_> = s.iter().map(|x| x.clone().unwrap_or_default()).collect();
        for (i, a) in labels.iter().enumerate() {
            assert!(!labels[i + 1..].contains(a), "{labels:?}");
        }
    }

    #[test]
    fn eviction_closes_the_least_recent_closable_tabs() {
        // Recent first: 5 (active), 4, 3 (unsaved), 2, 1 (pinned).
        let recent = [5, 4, 3, 2, 1];
        let closable = |id: u64| !matches!(id, 5 | 3 | 1);
        assert!(evict(&recent, 5, 0, closable).is_empty(), "0 = off");
        assert!(evict(&recent, 5, 5, closable).is_empty());
        assert_eq!(evict(&recent, 5, 4, closable), [2]);
        assert_eq!(evict(&recent, 5, 3, closable), [2, 4]);
        assert_eq!(
            evict(&recent, 5, 1, closable),
            [2, 4],
            "pinned, unsaved and active stay above the limit"
        );
    }
}
