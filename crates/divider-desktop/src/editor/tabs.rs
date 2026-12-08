//! Smart file tabs (spec 024), the platform-independent part: the recency
//! switcher, the search over open tabs, name disambiguation, the tab limit,
//! the automatic groups and the tab sets per worktree. The tab list itself is
//! `editor::model::Tabs`; the GPUI views are in `ui::editor`.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::{Deserialize, Serialize};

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

/// The automatic group of a tab (spec 024 FR-009).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GroupKey {
    /// Files opened from an agent turn (FR-011): "claude-1 · turn 3".
    Agent(String),
    /// A repository root known to the window and the first folder below it (none for files
    /// at the root).
    Repo {
        host: String,
        root: String,
        folder: Option<String>,
    },
    /// Outside every known repository.
    Other { host: String },
}

/// What follows `root` in `path` at a folder boundary (`/` or `\`).
fn under<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches(['/', '\\']);
    let rest = path.strip_prefix(root)?;
    if rest.is_empty() {
        return Some(rest);
    }
    rest.strip_prefix(['/', '\\'])
}

/// The group of `path` on `host`: the longest of `roots` (host, root) holding it and its first
/// folder below that root; `Other` outside them.
#[must_use]
pub fn group_of(host: &str, path: &str, roots: &[(String, String)]) -> GroupKey {
    let best = roots
        .iter()
        .filter(|(h, _)| h == host)
        .filter_map(|(_, r)| Some((r, under(path, r)?)))
        .max_by_key(|(r, _)| r.len());
    match best {
        Some((root, rest)) => {
            let parts: Vec<&str> = rest.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
            GroupKey::Repo {
                host: host.to_owned(),
                root: root.clone(),
                folder: (parts.len() > 1).then(|| parts[0].to_owned()),
            }
        }
        None => GroupKey::Other {
            host: host.to_owned(),
        },
    }
}

/// A group's label and colour index (0–3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupLabel {
    pub text: String,
    pub colour: u8,
}

/// Labels of distinct groups: `repo · folder`, the repository alone for its root-level files;
/// the repository is left out when every repository group shares it. One colour per
/// repository (stable across runs); agent turns and "Other files" get their own.
#[must_use]
pub fn labels(keys: &[GroupKey]) -> Vec<GroupLabel> {
    let mut repos: Vec<(&str, &str)> = Vec::new();
    for k in keys {
        if let GroupKey::Repo { host, root, .. } = k
            && !repos.contains(&(host.as_str(), root.as_str()))
        {
            repos.push((host, root));
        }
    }
    let one_repo = repos.len() == 1;
    keys.iter()
        .map(|k| match k {
            GroupKey::Agent(label) => GroupLabel {
                text: label.clone(),
                colour: colour_of(label),
            },
            GroupKey::Repo { host, root, folder } => {
                let repo = segments(root)
                    .last()
                    .copied()
                    .unwrap_or(root.as_str())
                    .to_owned();
                let text = match (folder, one_repo) {
                    (Some(f), true) => f.clone(),
                    (Some(f), false) => format!("{repo} · {f}"),
                    (None, _) => repo,
                };
                GroupLabel {
                    text,
                    colour: colour_of(&format!("{host}\n{root}")),
                }
            }
            GroupKey::Other { host } => GroupLabel {
                text: "Other files".to_owned(),
                colour: colour_of(host),
            },
        })
        .collect()
}

/// A stable colour index (FNV-1a), so a repository keeps its colour between runs.
fn colour_of(s: &str) -> u8 {
    let h = s.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    (h % 4) as u8
}

/// Consecutive runs of equal keys: the strip's groups after `Tabs::regroup`.
#[must_use]
pub fn runs<K: PartialEq + Clone>(ids: &[u64], key: impl Fn(u64) -> K) -> Vec<(K, Vec<u64>)> {
    let mut out: Vec<(K, Vec<u64>)> = Vec::new();
    for id in ids {
        let k = key(*id);
        match out.last_mut() {
            Some((last, members)) if *last == k => members.push(*id),
            _ => out.push((k, vec![*id])),
        }
    }
    out
}

/// An agent turn that changed files (spec 024 FR-010): the status line's counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTurn {
    pub host: String,
    /// The repository root of the turn list.
    pub root: String,
    /// spec 017 namespace of the session's turns.
    pub ns: String,
    /// The session's name ("claude-1").
    pub session: String,
    pub turn: u64,
    pub files: u32,
}

impl AgentTurn {
    /// The tab group's label: "claude-1 · turn 3".
    #[must_use]
    pub fn label(&self) -> String {
        format!("{} · turn {}", self.session, self.turn)
    }

    /// "Agent changed 1 file" / "Agent changed 4 files".
    #[must_use]
    pub fn counter(&self) -> String {
        match self.files {
            1 => "Agent changed 1 file".to_owned(),
            n => format!("Agent changed {n} files"),
        }
    }

    /// Opened or dismissed turns stay hidden for the run.
    #[must_use]
    pub fn seen_key(&self) -> (String, String, String, u64) {
        (
            self.host.clone(),
            self.root.clone(),
            self.ns.clone(),
            self.turn,
        )
    }
}

/// The newest ended turn of `session` that changed files, among its namespaces in `turns`.
#[must_use]
pub fn newest_turn(
    host: &str,
    turns: &divider_client::changes::TurnsResult,
    session: u64,
) -> Option<AgentTurn> {
    use divider_client::changes::TurnState;
    turns
        .namespaces
        .iter()
        .filter(|n| n.session == Some(session))
        .flat_map(|n| n.turns.iter().map(move |t| (n, t)))
        .filter(|(_, t)| t.state == TurnState::Ended && t.files.unwrap_or(0) > 0)
        .max_by_key(|(_, t)| (t.end_ms.unwrap_or(t.start_ms), t.turn))
        .map(|(n, t)| AgentTurn {
            host: host.to_owned(),
            root: turns.root.clone(),
            ns: n.ns.clone(),
            session: n.name.clone(),
            turn: t.turn,
            files: t.files.unwrap_or(0),
        })
}

/// A tab set (spec 024 FR-012): host, worktree root and branch (none on a detached HEAD).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SetKey {
    pub host: String,
    pub root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl SetKey {
    /// The branch, else the root's last folder.
    #[must_use]
    pub fn label(&self) -> String {
        match &self.branch {
            Some(b) => b.clone(),
            None => segments(&self.root)
                .last()
                .map_or_else(|| self.root.clone(), |s| (*s).to_owned()),
        }
    }
}

/// A set's tabs while another set is shown: files in strip order, pins and recency (most
/// recent first) as indices into `files`, the active tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabStash {
    pub key: SetKey,
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<u32>,
    #[serde(default)]
    pub active: u32,
}

/// Stashed sets per card; the least recently stashed goes first.
pub const MAX_STASHES: usize = 8;

/// A card's tab sets: the one shown and the stashed others (least recently stashed first).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sets {
    pub current: Option<SetKey>,
    pub stashes: Vec<TabStash>,
}

/// What a card does to move to another set: close these tabs (indices into the tabs it
/// gave), then open this stash fresh from the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchPlan {
    pub close: Vec<usize>,
    pub open: Option<TabStash>,
}

impl Sets {
    /// The set "Back" returns to: the one stashed last.
    #[must_use]
    pub fn previous(&self) -> Option<&SetKey> {
        self.stashes.last().map(|s| &s.key)
    }

    /// FR-012: moves to `key`. `tabs` are the card's tabs on the shown set's host (its `key`
    /// is ignored); `keep[i]` marks unsaved ones, which stay open in the new set. `None` when
    /// `key` is shown already; a card without a set adopts its tabs and closes nothing.
    pub fn switch(&mut self, key: SetKey, tabs: TabStash, keep: &[bool]) -> Option<SwitchPlan> {
        if self.current.as_ref() == Some(&key) {
            return None;
        }
        let Some(old) = self.current.replace(key.clone()) else {
            return Some(SwitchPlan {
                close: Vec::new(),
                open: None,
            });
        };
        let open = self
            .stashes
            .iter()
            .position(|s| s.key == key)
            .map(|i| self.stashes.remove(i));
        let close = (0..tabs.files.len())
            .filter(|i| !keep.get(*i).copied().unwrap_or(false))
            .collect();
        self.stashes.retain(|s| s.key != old);
        self.stashes.push(TabStash { key: old, ..tabs });
        let extra = self.stashes.len().saturating_sub(MAX_STASHES);
        self.stashes.drain(..extra);
        Some(SwitchPlan { close, open })
    }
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

    fn roots() -> Vec<(String, String)> {
        [
            ("vps", "/r"),
            ("vps", "/r/vendor/lib"),
            ("vps", "/other"),
            ("pc", "/r"),
        ]
        .iter()
        .map(|(h, r)| ((*h).to_owned(), (*r).to_owned()))
        .collect()
    }

    #[test]
    fn groups_follow_the_longest_root_and_its_first_folder() {
        let repo = |root: &str, folder: Option<&str>| GroupKey::Repo {
            host: "vps".into(),
            root: root.into(),
            folder: folder.map(str::to_owned),
        };
        let r = roots();
        assert_eq!(
            group_of("vps", "/r/crates/a.rs", &r),
            repo("/r", Some("crates"))
        );
        assert_eq!(group_of("vps", "/r/Cargo.toml", &r), repo("/r", None));
        assert_eq!(
            group_of("vps", "/r/vendor/lib/src/x.rs", &r),
            repo("/r/vendor/lib", Some("src")),
            "the longest root wins"
        );
        assert_eq!(
            group_of("vps", "/rx/a.rs", &r),
            GroupKey::Other { host: "vps".into() },
            "a folder boundary, not a prefix"
        );
        assert_eq!(
            group_of("other-host", "/r/a.rs", &r),
            GroupKey::Other {
                host: "other-host".into()
            }
        );
        let win = vec![("pc".to_owned(), r"C:\work\app\".to_owned())];
        assert_eq!(
            group_of("pc", r"C:\work\app\src\main.rs", &win),
            GroupKey::Repo {
                host: "pc".into(),
                root: r"C:\work\app\".into(),
                folder: Some("src".into())
            }
        );
    }

    #[test]
    fn labels_drop_a_shared_repository_and_keep_colours_stable() {
        let r = roots();
        let a = group_of("vps", "/r/crates/a.rs", &r);
        let b = group_of("vps", "/r/docs/b.md", &r);
        let c = group_of("vps", "/other/src/c.ts", &r);
        let one = labels(&[a.clone(), b.clone()]);
        assert_eq!(one[0].text, "crates");
        assert_eq!(one[1].text, "docs");
        assert_eq!(one[0].colour, one[1].colour, "one colour per repository");
        let two = labels(&[a.clone(), c, GroupKey::Agent("claude-1 · turn 3".into())]);
        assert_eq!(two[0].text, "r · crates");
        assert_eq!(two[1].text, "other · src");
        assert_eq!(two[2].text, "claude-1 · turn 3");
        assert!(two.iter().all(|l| l.colour < 4));
        assert_eq!(labels(&[a])[0].colour, one[0].colour, "stable");
        let root_file = group_of("vps", "/r/README.md", &r);
        assert_eq!(labels(&[root_file, b])[0].text, "r");
    }

    #[test]
    fn runs_split_consecutive_groups() {
        let r = runs(&[1, 3, 5, 2, 4], |id| id % 2);
        assert_eq!(r, vec![(1, vec![1, 3, 5]), (0, vec![2, 4])]);
        assert!(runs(&[], |id| id).is_empty());
    }

    #[test]
    fn the_newest_ended_turn_with_files_feeds_the_counter() {
        use divider_client::changes::{Namespace, Turn, TurnState, TurnsResult};
        let turn = |turn: u64, state: TurnState, end: Option<u64>, files: Option<u32>| Turn {
            turn,
            state,
            start_ms: turn * 10,
            end_ms: end,
            files,
            adds: None,
            dels: None,
            late: false,
            overlap: Vec::new(),
            skipped: 0,
            error: None,
        };
        let ns = |ns: &str, session: Option<u64>, turns: Vec<Turn>| Namespace {
            ns: ns.into(),
            session,
            name: "claude-1".into(),
            agent: None,
            ended: false,
            turns,
        };
        let result = TurnsResult {
            root: "/r".into(),
            namespaces: vec![
                ns(
                    "a-7",
                    Some(7),
                    vec![
                        turn(4, TurnState::Running, None, None),
                        turn(3, TurnState::Ended, Some(35), Some(0)),
                        turn(2, TurnState::Ended, Some(25), Some(4)),
                        turn(1, TurnState::Ended, Some(15), Some(1)),
                    ],
                ),
                ns(
                    "a-8",
                    Some(8),
                    vec![turn(9, TurnState::Ended, Some(99), Some(2))],
                ),
            ],
        };
        let t = newest_turn("vps", &result, 7).expect("a turn");
        assert_eq!((t.ns.as_str(), t.turn, t.files), ("a-7", 2, 4));
        assert_eq!(t.counter(), "Agent changed 4 files");
        assert_eq!(t.label(), "claude-1 · turn 2");
        assert!(newest_turn("vps", &result, 9).is_none(), "another session");
        let one = AgentTurn { files: 1, ..t };
        assert_eq!(one.counter(), "Agent changed 1 file");
    }

    fn key(branch: &str) -> SetKey {
        SetKey {
            host: "vps".into(),
            root: format!("/r/{branch}"),
            branch: Some(branch.into()),
        }
    }

    fn tabs(files: &[&str]) -> TabStash {
        TabStash {
            key: key("ignored"),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
            pinned: Vec::new(),
            recent: Vec::new(),
            active: 0,
        }
    }

    #[test]
    fn the_first_set_adopts_the_open_tabs() {
        let mut sets = Sets::default();
        let plan = sets.switch(key("main"), tabs(&["/a"]), &[false]).unwrap();
        assert_eq!(
            plan,
            SwitchPlan {
                close: vec![],
                open: None
            }
        );
        assert_eq!(sets.current, Some(key("main")));
        assert!(sets.stashes.is_empty() && sets.previous().is_none());
        assert_eq!(sets.switch(key("main"), tabs(&[]), &[]), None, "same set");
    }

    #[test]
    fn sets_stash_and_come_back_with_pins_recency_and_active() {
        let mut sets = Sets {
            current: Some(key("main")),
            stashes: Vec::new(),
        };
        let main = TabStash {
            pinned: vec![0],
            recent: vec![1, 0],
            active: 1,
            ..tabs(&["/r/main/a", "/r/main/b"])
        };
        let plan = sets
            .switch(key("x"), main.clone(), &[false, false])
            .unwrap();
        assert_eq!(plan.close, vec![0, 1]);
        assert_eq!(plan.open, None, "x is new: empty");
        assert_eq!(sets.previous(), Some(&key("main")));
        let back = sets
            .switch(key("main"), tabs(&["/r/x/c"]), &[false])
            .unwrap();
        assert_eq!(
            back.open,
            Some(TabStash {
                key: key("main"),
                ..main
            })
        );
        assert_eq!(sets.previous(), Some(&key("x")), "Back goes to x now");
        assert_eq!(sets.stashes.len(), 1, "main's stash was taken out");
        assert_eq!(sets.stashes[0].files, vec!["/r/x/c".to_owned()]);
    }

    #[test]
    fn unsaved_tabs_stay_open_and_stashes_are_capped() {
        let mut sets = Sets {
            current: Some(key("main")),
            stashes: Vec::new(),
        };
        let plan = sets
            .switch(key("x"), tabs(&["/a", "/b", "/c"]), &[false, true, false])
            .unwrap();
        assert_eq!(plan.close, vec![0, 2], "the unsaved /b stays");
        for i in 0..12 {
            sets.switch(key(&format!("k{i}")), tabs(&[]), &[]);
        }
        assert_eq!(sets.stashes.len(), MAX_STASHES);
        assert_eq!(
            sets.stashes[0].key,
            key("k3"),
            "least recently stashed dropped"
        );
        assert_eq!(sets.previous(), Some(&key("k10")));
    }

    #[test]
    fn a_set_without_a_branch_is_named_after_its_folder() {
        let detached = SetKey {
            branch: None,
            ..key("x")
        };
        assert_eq!(detached.label(), "x");
        assert_eq!(key("main").label(), "main");
    }
}
