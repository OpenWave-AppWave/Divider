//! The explorer's model (spec 015 data-model.md "ExplorerModel"), without GPUI: the root
//! (following the focused session or pinned), loaded folders, expansion, the tree nodes the
//! view turns into gpui-kit `TreeItem`s (with "Loading…", "(empty)", "Show N more" and error
//! placeholders), selection re-application, and which folders a change makes stale.

use std::collections::{BTreeSet, HashMap};

use divider_client::{Entry, EntryKind, FsChanged, LinkTarget};

/// Entries asked for per page.
pub const PAGE: u32 = divider_client::LIST_PAGE_MAX;
/// Separator of placeholder ids (never in a path).
const SEP: char = '\u{0}';

/// What the explorer shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Root {
    /// The focused session's project (else cwd, else the host's home).
    Following { session: String, path: String },
    /// Chosen with "Open folder…": focus changes keep it.
    Pinned { path: String },
}

impl Root {
    pub fn path(&self) -> &str {
        match self {
            Root::Following { path, .. } | Root::Pinned { path } => path,
        }
    }
}

/// The root a focused session gives: its project, else its working directory.
pub fn session_root(project: &str, cwd: &str) -> Option<String> {
    [project, cwd]
        .into_iter()
        .find(|p| !p.is_empty())
        .map(str::to_owned)
}

/// One loaded folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirState {
    pub entries: Vec<Entry>,
    pub total: u32,
    /// The OS watches it (else "not live").
    pub live: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// The folder itself is ignored.
    pub ignored: bool,
}

/// A row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Folder {
        expanded: bool,
    },
    File,
    Link {
        target: Option<LinkTarget>,
    },
    Other,
    /// Disabled text row: "Loading…", "(empty)", an error.
    Placeholder,
    /// "Show N more": loads the folder's next page.
    More {
        dir: String,
        shown: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// The absolute path (placeholders: `<folder>\0<what>`).
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    pub ignored: bool,
    pub lossy: bool,
    pub children: Vec<Node>,
}

impl Node {
    fn placeholder(dir: &str, what: &str, label: String) -> Node {
        Node {
            id: format!("{dir}{SEP}{what}"),
            label,
            kind: NodeKind::Placeholder,
            ignored: false,
            lossy: false,
            children: Vec::new(),
        }
    }
}

/// Whether a tree id is a real path (not a placeholder row).
pub fn is_path(id: &str) -> bool {
    !id.contains(SEP)
}

/// The explorer of one host.
#[derive(Debug)]
pub struct ExplorerModel {
    pub host: String,
    pub root: Option<Root>,
    pub dirs: HashMap<String, DirState>,
    pub expanded: BTreeSet<String>,
    pub selected: Option<String>,
    pub connected: bool,
    /// The host has no file features (older daemon).
    pub unsupported: bool,
}

impl ExplorerModel {
    pub fn new(host: impl Into<String>) -> ExplorerModel {
        ExplorerModel {
            host: host.into(),
            root: None,
            dirs: HashMap::new(),
            expanded: BTreeSet::new(),
            selected: None,
            connected: true,
            unsupported: false,
        }
    }

    /// The focused pane changed: a session pane gives the root unless pinned; anything else
    /// keeps it. `true` when the root changed (the tree resets).
    pub fn focus_session(&mut self, session: Option<(&str, String)>) -> bool {
        let Some((key, path)) = session else {
            return false;
        };
        if matches!(self.root, Some(Root::Pinned { .. })) {
            return false;
        }
        let next = Root::Following {
            session: key.to_owned(),
            path,
        };
        if self.root.as_ref().map(Root::path) == Some(next.path()) {
            self.root = Some(next);
            return false;
        }
        self.set_root(next);
        true
    }

    /// Nothing focused and nothing pinned: the host's home.
    pub fn default_root(&mut self, home: &str) -> bool {
        if self.root.is_some() {
            return false;
        }
        self.set_root(Root::Following {
            session: String::new(),
            path: home.to_owned(),
        });
        true
    }

    pub fn pin(&mut self, path: String) {
        self.set_root(Root::Pinned { path });
    }

    /// "Follow focused session": back to following (the next focus sets the path).
    pub fn follow(&mut self, session: Option<(&str, String)>) -> bool {
        if let Some(Root::Pinned { path }) = &self.root {
            let path = path.clone();
            self.root = Some(Root::Following {
                session: String::new(),
                path,
            });
        }
        self.focus_session(session)
    }

    fn set_root(&mut self, root: Root) {
        self.dirs.clear();
        self.expanded.clear();
        self.expanded.insert(root.path().to_owned());
        self.selected = None;
        self.root = Some(root);
    }

    /// Folders to list and watch now: the expanded ones.
    pub fn watched(&self) -> Vec<String> {
        self.expanded.iter().cloned().collect()
    }

    /// Expands `dir`; `true` when it must be listed.
    pub fn expand(&mut self, dir: &str) -> bool {
        self.expanded.insert(dir.to_owned());
        let d = self.dirs.entry(dir.to_owned()).or_default();
        if d.entries.is_empty() && d.error.is_none() && !d.loading {
            d.loading = true;
            return true;
        }
        false
    }

    /// Collapses `dir` and the folders under it; the folders to unwatch.
    pub fn collapse(&mut self, dir: &str) -> Vec<String> {
        let gone: Vec<String> = self
            .expanded
            .iter()
            .filter(|p| *p == dir || is_under(p, dir))
            .cloned()
            .collect();
        for p in &gone {
            self.expanded.remove(p);
        }
        gone
    }

    /// A listing page arrived (`offset` 0 replaces the folder's entries).
    pub fn listed(
        &mut self,
        dir: &str,
        offset: u32,
        entries: Vec<Entry>,
        total: u32,
        ignored: bool,
    ) {
        let d = self.dirs.entry(dir.to_owned()).or_default();
        if offset == 0 {
            d.entries = entries;
        } else {
            d.entries.extend(entries);
        }
        d.total = total;
        d.ignored = ignored;
        d.loading = false;
        d.error = None;
    }

    pub fn list_failed(&mut self, dir: &str, error: String) {
        let d = self.dirs.entry(dir.to_owned()).or_default();
        d.loading = false;
        d.error = Some(error);
    }

    pub fn set_live(&mut self, dir: &str, live: bool) {
        self.dirs.entry(dir.to_owned()).or_default().live = live;
    }

    /// Some expanded folder is not watched by the OS.
    pub fn some_not_live(&self) -> bool {
        self.expanded
            .iter()
            .any(|p| self.dirs.get(p).is_some_and(|d| !d.live && !d.loading))
    }

    /// Folders to re-list for a change notification: the changed folders that are expanded
    /// (a file change re-lists its folder), everything on `rescan`.
    pub fn stale(&self, changed: &FsChanged) -> Vec<String> {
        if changed.rescan {
            return self.watched();
        }
        let mut out = BTreeSet::new();
        for p in &changed.paths {
            if self.expanded.contains(p) {
                out.insert(p.clone());
            } else if let Some(parent) = parent_of(p)
                && self.expanded.contains(parent)
            {
                out.insert(parent.to_owned());
            }
        }
        out.into_iter().collect()
    }

    /// The entry at `path`, when loaded.
    pub fn entry(&self, path: &str) -> Option<&Entry> {
        let parent = parent_of(path)?;
        self.dirs
            .get(parent)?
            .entries
            .iter()
            .find(|e| e.path == path)
    }

    /// The selection to apply after a rebuild: the selected path if still shown, else its
    /// nearest shown ancestor.
    pub fn reselect(&mut self, nodes: &[Node]) -> Option<String> {
        let mut ids = BTreeSet::new();
        collect_ids(nodes, &mut ids);
        let mut cur = self.selected.clone()?;
        loop {
            if ids.contains(&cur) {
                self.selected = Some(cur.clone());
                return Some(cur);
            }
            match parent_of(&cur) {
                Some(p) if !p.is_empty() => cur = p.to_owned(),
                _ => {
                    self.selected = None;
                    return None;
                }
            }
        }
    }

    /// The tree: the root's children (the root folder itself is the root line).
    pub fn nodes(&self) -> Vec<Node> {
        match &self.root {
            Some(r) => self.children(r.path(), false),
            None => Vec::new(),
        }
    }

    fn children(&self, dir: &str, parent_ignored: bool) -> Vec<Node> {
        let Some(d) = self.dirs.get(dir) else {
            return vec![Node::placeholder(dir, "loading", "Loading…".into())];
        };
        if let Some(e) = &d.error {
            return vec![Node::placeholder(dir, "error", e.clone())];
        }
        if d.loading && d.entries.is_empty() {
            return vec![Node::placeholder(dir, "loading", "Loading…".into())];
        }
        if d.entries.is_empty() {
            return vec![Node::placeholder(dir, "empty", "(empty)".into())];
        }
        let mut out: Vec<Node> = d
            .entries
            .iter()
            .map(|e| {
                let ignored = e.ignored || parent_ignored || d.ignored;
                let kind = match e.kind {
                    _ if e.is_dir() => NodeKind::Folder {
                        expanded: self.expanded.contains(&e.path),
                    },
                    EntryKind::File => NodeKind::File,
                    EntryKind::Symlink => NodeKind::Link { target: e.target },
                    _ => NodeKind::Other,
                };
                let children = match kind {
                    NodeKind::Folder { expanded: true } => self.children(&e.path, ignored),
                    // Folder affordance before loading (research R12).
                    NodeKind::Folder { expanded: false } => {
                        vec![Node::placeholder(&e.path, "loading", "Loading…".into())]
                    }
                    _ => Vec::new(),
                };
                Node {
                    id: e.path.clone(),
                    label: e.name.clone(),
                    kind,
                    ignored,
                    lossy: e.lossy,
                    children,
                }
            })
            .collect();
        let shown = d.entries.len() as u32;
        if shown < d.total {
            out.push(Node {
                id: format!("{dir}{SEP}more"),
                label: format!("Show {} more", d.total - shown),
                kind: NodeKind::More {
                    dir: dir.to_owned(),
                    shown,
                },
                ignored: false,
                lossy: false,
                children: Vec::new(),
            });
        }
        out
    }

    /// `path` relative to the root (host separator kept), for "Copy relative path".
    pub fn relative(&self, path: &str) -> Option<String> {
        let root = self.root.as_ref()?.path();
        let rest = path.strip_prefix(root)?;
        Some(rest.trim_start_matches(['/', '\\']).to_owned())
    }
}

fn collect_ids(nodes: &[Node], out: &mut BTreeSet<String>) {
    for n in nodes {
        out.insert(n.id.clone());
        collect_ids(&n.children, out);
    }
}

/// The folder of a host path (`/` or `\`).
pub fn parent_of(path: &str) -> Option<&str> {
    let i = path.rfind(['/', '\\'])?;
    Some(if i == 0 { &path[..1] } else { &path[..i] })
}

fn is_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|r| r.starts_with(['/', '\\']))
}

/// The name of a host path.
pub fn name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Accessible name / tooltip of a row (state as text, never colour alone).
pub fn describe(node: &Node, entry: Option<&Entry>, live: bool) -> String {
    let mut s = node.label.clone();
    if node.lossy {
        s.push_str(" — Name is not valid Unicode; Divider cannot open it");
        return s;
    }
    match &node.kind {
        NodeKind::Link {
            target: Some(LinkTarget::Missing),
        } => s.push_str(" — Broken link"),
        NodeKind::Link { target } => {
            let t = match target {
                Some(LinkTarget::Dir) => "folder",
                _ => "file",
            };
            s.push_str(&format!(" — Link to {t}"));
        }
        _ => {}
    }
    if node.ignored {
        s.push_str(if node.label == ".git" {
            " — repository data"
        } else {
            " — ignored by .gitignore"
        });
    }
    if !live && matches!(node.kind, NodeKind::Folder { expanded: true }) {
        s.push_str(" — Not updated live (system limit); press F5 to refresh");
    }
    if let Some(e) = entry
        && e.kind == EntryKind::File
    {
        s.push_str(&format!(" — {}", crate::files::human_size(e.size)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(dir: &str, name: &str, kind: EntryKind, ignored: bool) -> Entry {
        Entry {
            name: name.into(),
            path: format!("{dir}/{name}"),
            kind,
            target: None,
            size: 1,
            mtime_ms: 0,
            ignored,
            lossy: false,
            mode: None,
        }
    }

    fn loaded() -> ExplorerModel {
        let mut m = ExplorerModel::new("vps");
        m.focus_session(Some(("vps/1", "/p".into())));
        m.listed(
            "/p",
            0,
            vec![
                e("/p", "src", EntryKind::Dir, false),
                e("/p", "target", EntryKind::Dir, true),
                e("/p", "a.rs", EntryKind::File, false),
            ],
            3,
            false,
        );
        m
    }

    #[test]
    fn root_follows_focus_until_pinned() {
        let mut m = ExplorerModel::new("vps");
        assert_eq!(session_root("", "/cwd").as_deref(), Some("/cwd"));
        assert_eq!(session_root("/proj", "/cwd").as_deref(), Some("/proj"));
        assert_eq!(session_root("", ""), None);
        assert!(m.default_root("/home/kc"));
        assert!(m.focus_session(Some(("vps/1", "/proj".into()))));
        assert!(!m.focus_session(None), "a file card keeps the root");
        assert!(
            !m.focus_session(Some(("vps/2", "/proj".into()))),
            "same folder"
        );
        m.pin("/etc".into());
        assert!(!m.focus_session(Some(("vps/3", "/other".into()))));
        assert_eq!(m.root.as_ref().unwrap().path(), "/etc");
        assert!(m.follow(Some(("vps/3", "/other".into()))));
        assert_eq!(m.root.as_ref().unwrap().path(), "/other");
    }

    #[test]
    fn placeholders_and_paging() {
        let mut m = ExplorerModel::new("vps");
        m.focus_session(Some(("vps/1", "/p".into())));
        assert_eq!(m.nodes()[0].label, "Loading…");
        m.listed("/p", 0, vec![], 0, false);
        assert_eq!(m.nodes()[0].label, "(empty)");
        let mut m = loaded();
        let n = m.nodes();
        assert_eq!(n.len(), 3);
        assert_eq!(
            n[0].children[0].kind,
            NodeKind::Placeholder,
            "unloaded folder"
        );
        assert!(n[1].ignored);
        assert!(m.expand("/p/target"));
        m.listed(
            "/p/target",
            0,
            vec![e("/p/target", "x", EntryKind::File, false)],
            7001,
            true,
        );
        let n = m.nodes();
        let t = &n[1].children;
        assert!(t[0].ignored, "children of an ignored folder are ignored");
        assert_eq!(t[1].label, "Show 7000 more");
        assert!(matches!(t[1].kind, NodeKind::More { shown: 1, .. }));
        m.list_failed("/p/src", "Permission denied".into());
        m.expand("/p/src");
        assert_eq!(m.nodes()[0].children[0].label, "Permission denied");
        assert!(!is_path(&t[1].id) && is_path(&n[0].id));
    }

    #[test]
    fn changes_relist_only_affected_folders() {
        let mut m = loaded();
        m.expand("/p/src");
        let c = |paths: &[&str], rescan| FsChanged {
            paths: paths.iter().map(|p| (*p).to_owned()).collect(),
            rescan,
        };
        assert_eq!(m.stale(&c(&["/p/src"], false)), ["/p/src"]);
        assert_eq!(m.stale(&c(&["/p/src/x.rs"], false)), ["/p/src"]);
        assert!(m.stale(&c(&["/elsewhere"], false)).is_empty());
        assert_eq!(m.stale(&c(&[], true)), ["/p", "/p/src"]);
        assert_eq!(m.collapse("/p/src"), ["/p/src"]);
        assert_eq!(m.watched(), ["/p"]);
    }

    #[test]
    fn selection_survives_reloads_or_moves_to_the_parent() {
        let mut m = loaded();
        m.expand("/p/src");
        m.listed(
            "/p/src",
            0,
            vec![e("/p/src", "main.rs", EntryKind::File, false)],
            1,
            false,
        );
        m.selected = Some("/p/src/main.rs".into());
        assert_eq!(m.reselect(&m.nodes()).as_deref(), Some("/p/src/main.rs"));
        m.listed("/p/src", 0, vec![], 0, false);
        assert_eq!(m.reselect(&m.nodes()).as_deref(), Some("/p/src"));
        assert_eq!(m.relative("/p/src/a.rs").as_deref(), Some("src/a.rs"));
        assert_eq!(parent_of("/p"), Some("/"));
        assert_eq!(parent_of("C:\\x\\y"), Some("C:\\x"));
        assert_eq!(name_of("C:\\x\\y.txt"), "y.txt");
    }

    #[test]
    fn descriptions_carry_state_as_text() {
        let m = loaded();
        let n = m.nodes();
        assert!(describe(&n[1], None, true).ends_with("ignored by .gitignore"));
        let link = Node {
            kind: NodeKind::Link {
                target: Some(LinkTarget::Missing),
            },
            ..n[2].clone()
        };
        assert!(describe(&link, None, true).contains("Broken link"));
        let mut open = n[0].clone();
        open.kind = NodeKind::Folder { expanded: true };
        assert!(describe(&open, None, false).contains("Not updated live"));
    }
}
