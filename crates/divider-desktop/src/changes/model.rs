//! The Changes mode's model (spec 017 data-model.md "ChangesModel", contracts/desktop.md
//! "Changes mode"), without GPUI: the working tree of the explorer root, the since-HEAD list,
//! the turn timeline with lazily loaded turn files, expansion and selection kept across
//! reloads, out-of-order answers dropped by `seq`, and which calls a `changes.changed` needs.
//! The view turns [`Node`]s into gpui-kit `TreeItem`s.

use std::collections::{HashMap, HashSet};

use divider_client::changes::{
    ChangeEntry, ChangesChanged, Group, HeadInfo, ListResult, Namespace, Scope, Turn, TurnState,
    TurnsResult,
};
use divider_client::{Error, code};

use crate::changes::diff_card::DiffTarget;
use crate::files::explorer::{name_of, parent_of};
use crate::files::human_size;

/// Separator inside row ids (never in a repository path or a namespace).
const SEP: char = '\u{0}';
pub const GROUP_CHANGED: &str = "g\u{0}changed";
pub const GROUP_UNTRACKED: &str = "g\u{0}untracked";
pub const GROUP_TURNS: &str = "g\u{0}turns";

/// What the mode shows instead of (or with) the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// No root yet, or the mode was never shown.
    Idle,
    /// The first `changes.list` is out.
    Loading,
    Ready,
    /// The host has no `changes` capability.
    Unsupported,
    /// The explorer root is not inside a git repository (its folder name).
    NotRepository(String),
    /// Git missing, timed out or failed: the daemon's sentence.
    Failed(String),
}

/// A failed call, as the mode treats it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Unsupported,
    NotRepository,
    Disconnected,
    Other(String),
}

/// The mode's reading of a client error.
#[must_use]
pub fn failure(e: &Error) -> Failure {
    match e {
        Error::Rpc(r) if r.code == code::CHANGES_UNSUPPORTED => Failure::Unsupported,
        Error::Rpc(r) if r.code == code::CHANGES_NOT_A_REPOSITORY => Failure::NotRepository,
        Error::Rpc(r) => Failure::Other(r.message.clone()),
        Error::Disconnected | Error::Ssh(_) => Failure::Disconnected,
        e => Failure::Other(e.to_string()),
    }
}

/// A call the mode makes; also the `seq` slot of its answers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    /// `changes.list {scope: head}` (also resolves the working tree).
    Head,
    /// `changes.turns`.
    Turns,
    /// `changes.list {scope: turn}`.
    TurnFiles { ns: String, turn: u64 },
}

/// A turn's files, loaded on expand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnFiles {
    Loading,
    Ready(ListResult),
    Failed(String),
}

/// What a row is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// "CHANGED · 5", "UNTRACKED · 2", "TURNS".
    Group,
    File {
        scope: Scope,
        entry: ChangeEntry,
    },
    /// A session's namespace; `live` = not ended.
    Session {
        ns: String,
        live: bool,
    },
    Turn {
        ns: String,
        turn: u64,
        running: bool,
    },
    /// Muted text: "and 4,996 more", "Loading…", "No file changes", a reason.
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    pub expanded: bool,
    pub children: Vec<Node>,
}

impl Node {
    fn leaf(id: String, label: String, kind: NodeKind) -> Self {
        Self {
            id,
            label,
            kind,
            expanded: false,
            children: Vec::new(),
        }
    }
}

/// The Changes mode of one explorer card.
#[derive(Debug)]
pub struct ChangesModel {
    pub host: String,
    /// The explorer root the mode follows.
    pub source: Option<String>,
    /// The working tree's root (`changes.list` answer).
    pub root: Option<String>,
    pub state: State,
    pub head: Option<HeadInfo>,
    pub since_head: Option<ListResult>,
    pub turns: Vec<Namespace>,
    pub turn_files: HashMap<(String, u64), TurnFiles>,
    /// Rows expanded / collapsed by the user (others follow their default).
    expanded: HashSet<String>,
    collapsed: HashSet<String>,
    pub selected: Option<String>,
    pub connected: bool,
    /// The focused pane's session on this host.
    pub focused_session: Option<u64>,
    seq: u64,
    /// Answers numbered up to here belong to an older root.
    floor: u64,
    applied: HashMap<Request, u64>,
}

impl ChangesModel {
    #[must_use]
    pub fn new(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            source: None,
            root: None,
            state: State::Idle,
            head: None,
            since_head: None,
            turns: Vec::new(),
            turn_files: HashMap::new(),
            expanded: HashSet::new(),
            collapsed: HashSet::new(),
            selected: None,
            connected: true,
            focused_session: None,
            seq: 0,
            floor: 0,
            applied: HashMap::new(),
        }
    }

    /// Follows another explorer root: everything of the old tree is dropped. Returns whether
    /// it changed.
    pub fn set_source(&mut self, source: Option<String>) -> bool {
        if self.source == source {
            return false;
        }
        let host = std::mem::take(&mut self.host);
        let (focused, seq) = (self.focused_session, self.seq);
        *self = Self::new(&host);
        self.source = source;
        self.focused_session = focused;
        // Answers for the old root carry older numbers and are dropped.
        self.seq = seq;
        self.floor = seq;
        true
    }

    /// Numbers a call; its answer is applied only if no newer answer of the same slot was.
    pub fn begin(&mut self, request: &Request) -> u64 {
        self.seq += 1;
        match request {
            Request::Head if self.since_head.is_none() => self.state = State::Loading,
            Request::TurnFiles { ns, turn } => {
                self.turn_files
                    .entry((ns.clone(), *turn))
                    .or_insert(TurnFiles::Loading);
            }
            _ => {}
        }
        self.seq
    }

    fn fresh(&mut self, request: Request, seq: u64) -> bool {
        if seq <= self.floor || self.applied.get(&request).is_some_and(|s| *s >= seq) {
            return false;
        }
        self.applied.insert(request, seq);
        true
    }

    /// The `changes.list {scope: head}` answer. Returns whether it was applied.
    pub fn head_listed(&mut self, seq: u64, result: Result<ListResult, Failure>) -> bool {
        if !self.fresh(Request::Head, seq) {
            return false;
        }
        match result {
            Ok(list) => {
                self.connected = true;
                self.root = Some(list.root.clone());
                self.head = Some(list.head.clone());
                self.since_head = Some(list);
                self.state = State::Ready;
            }
            Err(Failure::Disconnected) => self.connected = false,
            Err(Failure::Unsupported) => self.clear(State::Unsupported),
            Err(Failure::NotRepository) => {
                let folder = name_of(self.source.as_deref().unwrap_or_default()).to_owned();
                self.clear(State::NotRepository(folder));
            }
            Err(Failure::Other(message)) => self.clear(State::Failed(message)),
        }
        true
    }

    fn clear(&mut self, state: State) {
        self.root = None;
        self.head = None;
        self.since_head = None;
        self.turns.clear();
        self.turn_files.clear();
        self.state = state;
    }

    /// The `changes.turns` answer; returns the turn lists to (re)load: expanded turns not
    /// loaded yet or whose state changed.
    pub fn turns_listed(&mut self, seq: u64, result: Result<TurnsResult, Failure>) -> Vec<Request> {
        if !self.fresh(Request::Turns, seq) {
            return Vec::new();
        }
        let turns = match result {
            Ok(t) => t.namespaces,
            Err(Failure::Disconnected) => {
                self.connected = false;
                return Vec::new();
            }
            // The list still shows; the timeline keeps what it had.
            Err(_) => return Vec::new(),
        };
        let old: HashMap<(String, u64), TurnState> = self
            .turns
            .iter()
            .flat_map(|n| n.turns.iter().map(|t| ((n.ns.clone(), t.turn), t.state)))
            .collect();
        self.turns = turns;
        let alive: HashSet<(String, u64)> = self
            .turns
            .iter()
            .flat_map(|n| n.turns.iter().map(|t| (n.ns.clone(), t.turn)))
            .collect();
        self.turn_files.retain(|k, _| alive.contains(k));
        let open = self.open_turn();
        let mut out = Vec::new();
        for ns in &self.turns {
            for t in &ns.turns {
                let key = (ns.ns.clone(), t.turn);
                let id = turn_id(&ns.ns, t.turn);
                let default = open.as_ref() == Some(&key);
                if !self.is_expanded(&id, default) || !expandable(t) {
                    continue;
                }
                let changed = old.get(&key) != Some(&t.state);
                if changed || !self.turn_files.contains_key(&key) {
                    out.push(Request::TurnFiles {
                        ns: key.0,
                        turn: key.1,
                    });
                }
            }
        }
        out
    }

    /// A turn's `changes.list` answer. Returns whether it was applied.
    pub fn turn_listed(
        &mut self,
        ns: &str,
        turn: u64,
        seq: u64,
        result: Result<ListResult, Failure>,
    ) -> bool {
        let request = Request::TurnFiles {
            ns: ns.to_owned(),
            turn,
        };
        if !self.fresh(request, seq) {
            return false;
        }
        let files = match result {
            Ok(list) => TurnFiles::Ready(list),
            Err(Failure::Disconnected) => {
                self.connected = false;
                return true;
            }
            Err(Failure::Other(m)) => TurnFiles::Failed(m),
            Err(_) => TurnFiles::Failed("Not available".into()),
        };
        self.turn_files.insert((ns.to_owned(), turn), files);
        true
    }

    /// The calls a `changes.changed` needs: `list` → the head list and every expanded running
    /// turn; `turns` → the timeline (expanded turns follow from its answer).
    #[must_use]
    pub fn on_changed(&self, c: &ChangesChanged) -> Vec<Request> {
        if self.root.as_deref() != Some(c.root.as_str()) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if c.list {
            out.push(Request::Head);
            let open = self.open_turn();
            for ns in &self.turns {
                for t in ns.turns.iter().filter(|t| t.state == TurnState::Running) {
                    let key = (ns.ns.clone(), t.turn);
                    let default = open.as_ref() == Some(&key);
                    if self.is_expanded(&turn_id(&ns.ns, t.turn), default) {
                        out.push(Request::TurnFiles {
                            ns: key.0,
                            turn: key.1,
                        });
                    }
                }
            }
        }
        if c.turns {
            out.push(Request::Turns);
        }
        out
    }

    /// The user expanded `id`; returns the turn list to load, if any.
    pub fn expand(&mut self, id: &str) -> Option<Request> {
        self.collapsed.remove(id);
        self.expanded.insert(id.to_owned());
        let (ns, turn) = parse_turn_id(id)?;
        let t = self.turn(&ns, turn)?;
        if !expandable(t) || self.turn_files.contains_key(&(ns.clone(), turn)) {
            return None;
        }
        Some(Request::TurnFiles { ns, turn })
    }

    pub fn collapse(&mut self, id: &str) {
        self.expanded.remove(id);
        self.collapsed.insert(id.to_owned());
    }

    fn is_expanded(&self, id: &str, default: bool) -> bool {
        !self.collapsed.contains(id) && (default || self.expanded.contains(id))
    }

    fn turn(&self, ns: &str, turn: u64) -> Option<&Turn> {
        self.turns
            .iter()
            .find(|n| n.ns == ns)?
            .turns
            .iter()
            .find(|t| t.turn == turn)
    }

    /// Namespaces in timeline order: the focused session's first, other live sessions by
    /// newest turn, ended sessions last.
    #[must_use]
    pub fn ordered(&self) -> Vec<&Namespace> {
        let newest = |n: &Namespace| n.turns.iter().map(|t| t.start_ms).max().unwrap_or(0);
        let mut v: Vec<&Namespace> = self.turns.iter().collect();
        v.sort_by_key(|n| {
            let focused = !n.ended && n.session.is_some() && n.session == self.focused_session;
            (!focused, n.ended, std::cmp::Reverse(newest(n)))
        });
        v
    }

    /// The namespace expanded by default: the focused session's, else the first live one.
    fn open_ns(&self) -> Option<&Namespace> {
        self.ordered().into_iter().find(|n| !n.ended)
    }

    /// The turn expanded by default: the newest of [`Self::open_ns`].
    fn open_turn(&self) -> Option<(String, u64)> {
        let ns = self.open_ns()?;
        let t = ns.turns.iter().max_by_key(|t| t.turn)?;
        Some((ns.ns.clone(), t.turn))
    }

    /// Nothing changed since HEAD and no turns.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.since_head
            .as_ref()
            .is_none_or(|l| l.entries.is_empty())
            && self.turns.is_empty()
    }

    /// The tree rows (`now_ms` for turn ages).
    #[must_use]
    pub fn nodes(&self, now_ms: u64) -> Vec<Node> {
        let mut out = Vec::new();
        if let Some(list) = &self.since_head {
            for (group, id, title) in [
                (Group::Changed, GROUP_CHANGED, "CHANGED"),
                (Group::Untracked, GROUP_UNTRACKED, "UNTRACKED"),
            ] {
                let rows: Vec<Node> = list
                    .entries
                    .iter()
                    .filter(|e| e.group == group)
                    .map(|e| file_node(&Scope::Head, e))
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                out.push(Node {
                    id: id.to_owned(),
                    label: format!("{title} · {}", thousands(rows.len() as u64)),
                    kind: NodeKind::Group,
                    expanded: self.is_expanded(id, true),
                    children: rows,
                });
            }
            if let Some(more) = more_row(list, "head") {
                out.push(more);
            }
        }
        if self.turns.is_empty() {
            return out;
        }
        let open_ns = self.open_ns().map(|n| n.ns.clone());
        let open_turn = self.open_turn();
        let sessions = self
            .ordered()
            .into_iter()
            .map(|ns| {
                let id = session_id(&ns.ns);
                let mut turns: Vec<&Turn> = ns.turns.iter().collect();
                turns.sort_by_key(|t| std::cmp::Reverse(t.turn));
                let children = turns
                    .into_iter()
                    .map(|t| {
                        let default = open_turn.as_ref() == Some(&(ns.ns.clone(), t.turn));
                        self.turn_node(ns, t, default, now_ms)
                    })
                    .collect();
                Node {
                    label: session_label(ns),
                    kind: NodeKind::Session {
                        ns: ns.ns.clone(),
                        live: !ns.ended,
                    },
                    expanded: self.is_expanded(&id, open_ns.as_deref() == Some(ns.ns.as_str())),
                    id,
                    children,
                }
            })
            .collect();
        out.push(Node {
            id: GROUP_TURNS.to_owned(),
            label: "TURNS".into(),
            kind: NodeKind::Group,
            expanded: self.is_expanded(GROUP_TURNS, true),
            children: sessions,
        });
        out
    }

    fn turn_node(&self, ns: &Namespace, t: &Turn, default: bool, now_ms: u64) -> Node {
        let id = turn_id(&ns.ns, t.turn);
        let kind = NodeKind::Turn {
            ns: ns.ns.clone(),
            turn: t.turn,
            running: t.state == TurnState::Running,
        };
        let label = turn_label(t, now_ms);
        if !expandable(t) {
            return Node::leaf(id, label, kind);
        }
        let note = |text: String| Node::leaf(format!("{id}{SEP}note"), text, NodeKind::Note);
        let children = if let Some(reason) = &t.error {
            vec![note(format!("Not captured: {reason}"))]
        } else {
            match self.turn_files.get(&(ns.ns.clone(), t.turn)) {
                None | Some(TurnFiles::Loading) => vec![note("Loading…".into())],
                Some(TurnFiles::Failed(m)) => vec![note(m.clone())],
                Some(TurnFiles::Ready(list)) => {
                    let scope = Scope::Turn {
                        ns: ns.ns.clone(),
                        turn: t.turn,
                    };
                    let mut rows: Vec<Node> =
                        list.entries.iter().map(|e| file_node(&scope, e)).collect();
                    if let Some(reason) = &list.error {
                        rows.push(note(format!("Not captured: {reason}")));
                    } else if rows.is_empty() {
                        rows.push(note("No file changes".into()));
                    }
                    rows.extend(more_row(list, &id));
                    rows
                }
            }
        };
        Node {
            expanded: self.is_expanded(&id, default),
            id,
            label,
            kind,
            children,
        }
    }

    /// The selection to re-apply after a rebuild (dropped when its row is gone).
    #[must_use]
    pub fn reselect(&self, nodes: &[Node]) -> Option<String> {
        let sel = self.selected.as_deref()?;
        find(nodes, sel).map(|n| n.id.clone())
    }

    /// The root line's branch text: `main`, `detached at 1a2b3c4`, `No commits yet`.
    #[must_use]
    pub fn branch_text(&self) -> String {
        let Some(head) = &self.head else {
            return String::new();
        };
        if head.unborn {
            return "No commits yet".into();
        }
        match (&head.branch, &head.commit) {
            (Some(b), _) => b.clone(),
            (None, Some(c)) => format!("detached at {}", short(c)),
            (None, None) => String::new(),
        }
    }

    /// What a file row opens.
    #[must_use]
    pub fn target(&self, scope: &Scope, entry: &ChangeEntry) -> Option<DiffTarget> {
        let root = self.root.clone()?;
        let (session, running) = match scope {
            Scope::Turn { ns, turn } => {
                let n = self.turns.iter().find(|n| &n.ns == ns);
                let running = self
                    .turn(ns, *turn)
                    .is_some_and(|t| t.state == TurnState::Running);
                (n.map(|n| n.name.clone()), running)
            }
            _ => (None, false),
        };
        Some(DiffTarget {
            host: self.host.clone(),
            root,
            scope: scope.clone(),
            path: entry.path.clone(),
            old_path: entry.old_path.clone(),
            abs: entry.abs.clone(),
            deleted: entry.kind == divider_client::changes::ChangeKind::Deleted,
            session,
            running,
        })
    }

    /// "Copy turn diff command": `divider changes --root <root> --session <id or ns> --turn N
    /// --patch` (the live session id when there is one).
    #[must_use]
    pub fn turn_command(&self, ns: &str, turn: u64) -> Option<String> {
        let root = self.root.as_deref()?;
        let session = self
            .turns
            .iter()
            .find(|n| n.ns == ns)
            .and_then(|n| n.session.filter(|_| !n.ended))
            .map_or_else(|| ns.to_owned(), |id| id.to_string());
        Some(format!(
            "divider changes --root {} --session {session} --turn {turn} --patch",
            shell_quote(root)
        ))
    }
}

/// Whether a turn row has children (files, a reason, or something still to load).
fn expandable(t: &Turn) -> bool {
    t.error.is_some() || t.state != TurnState::Ended || t.files != Some(0)
}

fn find<'a>(nodes: &'a [Node], id: &str) -> Option<&'a Node> {
    nodes
        .iter()
        .find_map(|n| (n.id == id).then_some(n).or_else(|| find(&n.children, id)))
}

fn file_id(scope: &Scope, path: &str) -> String {
    match scope {
        Scope::Turn { ns, turn } => format!("f{SEP}{ns}{SEP}{turn}{SEP}{path}"),
        _ => format!("f{SEP}head{SEP}{path}"),
    }
}

fn session_id(ns: &str) -> String {
    format!("s{SEP}{ns}")
}

fn turn_id(ns: &str, turn: u64) -> String {
    format!("t{SEP}{ns}{SEP}{turn}")
}

fn parse_turn_id(id: &str) -> Option<(String, u64)> {
    let mut parts = id.split(SEP);
    if parts.next()? != "t" {
        return None;
    }
    let ns = parts.next()?.to_owned();
    let turn = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((ns, turn))
}

fn file_node(scope: &Scope, e: &ChangeEntry) -> Node {
    Node::leaf(
        file_id(scope, &e.path),
        file_label(e),
        NodeKind::File {
            scope: scope.clone(),
            entry: e.clone(),
        },
    )
}

fn more_row(list: &ListResult, key: &str) -> Option<Node> {
    let shown = list.entries.len() as u64;
    let rest = u64::from(list.total).saturating_sub(shown);
    (list.capped && rest > 0).then(|| {
        Node::leaf(
            format!("m{SEP}{key}"),
            format!("and {} more", thousands(rest)),
            NodeKind::Note,
        )
    })
}

/// `main.rs`, `old.rs → new.rs`.
#[must_use]
pub fn file_label(e: &ChangeEntry) -> String {
    match &e.old_path {
        Some(old) if name_of(old) != name_of(&e.path) => {
            format!("{} → {}", name_of(old), name_of(&e.path))
        }
        _ => name_of(&e.path).to_owned(),
    }
}

/// The folder column: `src/` (empty at the root).
#[must_use]
pub fn folder_of(e: &ChangeEntry) -> String {
    parent_of(&e.path).map_or_else(String::new, |p| format!("{p}/"))
}

/// The kind column: `M A D R C T U S`, `?` for untracked.
#[must_use]
pub fn kind_letter(e: &ChangeEntry) -> char {
    if e.group == Group::Untracked {
        '?'
    } else {
        e.kind.letter()
    }
}

/// The kind in words (tooltip): "modified", "untracked", "renamed from src/old.rs".
#[must_use]
pub fn kind_words(e: &ChangeEntry) -> String {
    if e.group == Group::Untracked {
        return "untracked".into();
    }
    match &e.old_path {
        Some(old) => format!("{} from {old}", e.kind.word()),
        None => e.kind.word().to_owned(),
    }
}

/// The counts column: `+12 −3`, `binary`, `2.1 KB`, `not captured`.
#[must_use]
pub fn counts_text(e: &ChangeEntry) -> String {
    if e.skipped {
        return "not captured".into();
    }
    if e.binary {
        return "binary".into();
    }
    if e.group == Group::Untracked
        && let Some(size) = e.size
    {
        return human_size(size);
    }
    match (e.adds, e.dels) {
        (Some(a), Some(d)) => format!("+{a} −{d}"),
        _ => String::new(),
    }
}

/// A file row's accessible name: "src/main.rs, modified, 12 lines added, 3 removed".
#[must_use]
pub fn describe(e: &ChangeEntry) -> String {
    let mut s = format!("{}, {}", e.path, kind_words(e));
    if e.skipped {
        s.push_str(", not captured: larger than 16 MB");
    } else if e.binary {
        s.push_str(", binary");
    } else if e.group == Group::Untracked
        && let Some(size) = e.size
    {
        s.push_str(&format!(", {}", human_size(size)));
    } else if let (Some(a), Some(d)) = (e.adds, e.dels) {
        let lines = if a == 1 { "line" } else { "lines" };
        s.push_str(&format!(", {a} {lines} added, {d} removed"));
    }
    if e.lossy {
        s.push_str(", name not valid UTF-8");
    }
    s
}

/// "claude-1 · claude", "reviewer · codex · ended".
#[must_use]
pub fn session_label(ns: &Namespace) -> String {
    let mut s = ns.name.clone();
    if let Some(agent) = &ns.agent {
        s.push_str(&format!(" · {agent}"));
    }
    if ns.ended {
        s.push_str(" · ended");
    }
    s
}

/// "Turn 12 · Working", "Turn 11 · 4m · 3 files +40 −2 · captured late".
#[must_use]
pub fn turn_label(t: &Turn, now_ms: u64) -> String {
    let mut s = format!("Turn {}", t.turn);
    if t.state == TurnState::Running {
        s.push_str(" · Working");
    } else {
        let at = t.end_ms.unwrap_or(t.start_ms);
        s.push_str(&format!(" · {}", age(now_ms.saturating_sub(at))));
        match t.files {
            Some(0) => {
                if t.error.is_none() {
                    s.push_str(" · No file changes");
                }
            }
            Some(n) => {
                let files = if n == 1 { "file" } else { "files" };
                s.push_str(&format!(
                    " · {n} {files} +{} −{}",
                    t.adds.unwrap_or(0),
                    t.dels.unwrap_or(0)
                ));
            }
            None => {}
        }
    }
    if t.late {
        s.push_str(" · captured late");
    }
    if !t.overlap.is_empty() {
        s.push_str(&format!(" · overlapped with {}", t.overlap.join(", ")));
    }
    if let Some(reason) = &t.error {
        s.push_str(&format!(" · not captured: {reason}"));
    }
    if t.state == TurnState::Interrupted {
        s.push_str(" · interrupted");
    }
    s
}

/// `now`, `4m`, `1h`, `3d`.
fn age(ms: u64) -> String {
    let m = ms / 60_000;
    match m {
        0 => "now".into(),
        1..60 => format!("{m}m"),
        60..1440 => format!("{}h", m / 60),
        _ => format!("{}d", m / 1440),
    }
}

/// `4,996`.
#[must_use]
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The first 7 digits of a commit.
#[must_use]
pub fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// POSIX single quotes when needed.
fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+:@%,".contains(c))
    {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_client::changes::{ChangeKind, ToKind, ToSide};

    const NS_A: &str = "0123456789abcdef-4";
    const NS_B: &str = "0123456789abcdef-7";
    const NS_C: &str = "0123456789abcdef-9";

    fn entry(path: &str, group: Group, kind: ChangeKind) -> ChangeEntry {
        ChangeEntry {
            path: path.into(),
            abs: format!("/r/{path}"),
            old_path: None,
            group,
            kind,
            adds: Some(12),
            dels: Some(3),
            binary: false,
            size: None,
            skipped: false,
            lossy: false,
        }
    }

    fn list(scope: Scope, entries: Vec<ChangeEntry>, total: u32) -> ListResult {
        ListResult {
            root: "/r".into(),
            head: HeadInfo {
                commit: Some("1a2b3c4d5e".into()),
                branch: Some("main".into()),
                unborn: false,
            },
            scope,
            capped: total as usize > entries.len(),
            entries,
            total,
            to: ToSide {
                kind: ToKind::Work,
                at_ms: None,
            },
            error: None,
        }
    }

    fn turn(n: u64, state: TurnState, start: u64) -> Turn {
        Turn {
            turn: n,
            state,
            start_ms: start,
            end_ms: (state != TurnState::Running).then_some(start + 1000),
            files: (state != TurnState::Running).then_some(3),
            adds: Some(40),
            dels: Some(2),
            late: false,
            overlap: Vec::new(),
            skipped: 0,
            error: None,
        }
    }

    fn ns(ns: &str, session: u64, name: &str, ended: bool, turns: Vec<Turn>) -> Namespace {
        Namespace {
            ns: ns.into(),
            session: Some(session),
            name: name.into(),
            agent: Some("claude".into()),
            ended,
            turns,
        }
    }

    fn ready() -> ChangesModel {
        let mut m = ChangesModel::new("vps");
        m.set_source(Some("/r/src".into()));
        let s = m.begin(&Request::Head);
        let entries = vec![
            entry("src/main.rs", Group::Changed, ChangeKind::Modified),
            entry("notes.md", Group::Untracked, ChangeKind::Added),
        ];
        assert!(m.head_listed(s, Ok(list(Scope::Head, entries, 2))));
        m
    }

    fn timeline() -> TurnsResult {
        TurnsResult {
            root: "/r".into(),
            namespaces: vec![
                ns(NS_C, 9, "old", true, vec![turn(1, TurnState::Ended, 50)]),
                ns(
                    NS_B,
                    7,
                    "reviewer",
                    false,
                    vec![turn(1, TurnState::Ended, 100)],
                ),
                ns(
                    NS_A,
                    4,
                    "claude-1",
                    false,
                    vec![
                        turn(11, TurnState::Ended, 10),
                        turn(12, TurnState::Running, 20),
                    ],
                ),
            ],
        }
    }

    #[test]
    fn groups_hidden_when_empty_and_capped_row() {
        let mut m = ChangesModel::new("vps");
        m.set_source(Some("/r".into()));
        let s = m.begin(&Request::Head);
        let entries = vec![entry("a.rs", Group::Changed, ChangeKind::Modified)];
        m.head_listed(s, Ok(list(Scope::Head, entries, 5_000)));
        let nodes = m.nodes(0);
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, [GROUP_CHANGED, "m\u{0}head"]);
        assert_eq!(nodes[0].label, "CHANGED · 1");
        assert_eq!(nodes[1].label, "and 4,999 more");
        assert!(!m.is_empty());
        let s = m.begin(&Request::Head);
        m.head_listed(s, Ok(list(Scope::Head, Vec::new(), 0)));
        assert!(m.nodes(0).is_empty() && m.is_empty());
    }

    #[test]
    fn focused_namespace_first_and_expanded_ended_last() {
        let mut m = ready();
        m.focused_session = Some(4);
        let s = m.begin(&Request::Turns);
        let loads = m.turns_listed(s, Ok(timeline()));
        // The focused session's newest turn is expanded by default and loads.
        assert_eq!(
            loads,
            [Request::TurnFiles {
                ns: NS_A.into(),
                turn: 12
            }]
        );
        let nodes = m.nodes(0);
        let turns = nodes.iter().find(|n| n.id == GROUP_TURNS).unwrap();
        let names: Vec<&str> = turns.children.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(
            names,
            [
                "claude-1 · claude",
                "reviewer · claude",
                "old · claude · ended"
            ]
        );
        let expanded: Vec<bool> = turns.children.iter().map(|n| n.expanded).collect();
        assert_eq!(expanded, [true, false, false]);
        let first = &turns.children[0];
        assert_eq!(first.children[0].label, "Turn 12 · Working");
        assert!(first.children[0].expanded && !first.children[1].expanded);
        assert_eq!(first.children[0].children[0].label, "Loading…");
        // Without a focused agent session, the newest live namespace opens.
        m.focused_session = None;
        let order: Vec<&str> = m.ordered().iter().map(|n| n.ns.as_str()).collect();
        assert_eq!(order, [NS_B, NS_A, NS_C]);
    }

    #[test]
    fn selection_and_expansion_survive_reloads() {
        let mut m = ready();
        m.collapse(GROUP_UNTRACKED);
        m.selected = Some(file_id(&Scope::Head, "src/main.rs"));
        let s = m.begin(&Request::Head);
        let entries = vec![
            entry("src/main.rs", Group::Changed, ChangeKind::Modified),
            entry("notes.md", Group::Untracked, ChangeKind::Added),
            entry("b.rs", Group::Changed, ChangeKind::Added),
        ];
        m.head_listed(s, Ok(list(Scope::Head, entries, 3)));
        let nodes = m.nodes(0);
        assert!(nodes[0].expanded && !nodes[1].expanded);
        assert_eq!(m.reselect(&nodes), m.selected);
        // The selected file is gone: nothing re-selected.
        let s = m.begin(&Request::Head);
        m.head_listed(s, Ok(list(Scope::Head, Vec::new(), 0)));
        assert_eq!(m.reselect(&m.nodes(0)), None);
    }

    #[test]
    fn older_answers_are_dropped() {
        let mut m = ready();
        let old = m.begin(&Request::Head);
        let new = m.begin(&Request::Head);
        let one = vec![entry("new.rs", Group::Changed, ChangeKind::Added)];
        assert!(m.head_listed(new, Ok(list(Scope::Head, one, 1))));
        assert!(!m.head_listed(old, Ok(list(Scope::Head, Vec::new(), 0))));
        assert_eq!(m.since_head.as_ref().unwrap().entries.len(), 1);
        // A root change drops answers that started before it, even with nothing newer.
        let before = m.begin(&Request::Turns);
        m.set_source(Some("/other".into()));
        assert!(m.turns_listed(before, Ok(timeline())).is_empty());
        assert!(m.turns.is_empty());
    }

    #[test]
    fn changed_routing_relists_only_running_expanded_turns() {
        let mut m = ready();
        m.focused_session = Some(4);
        let s = m.begin(&Request::Turns);
        m.turns_listed(s, Ok(timeline()));
        // An ended turn expanded by the user is not re-listed on `list`.
        m.expand(&turn_id(NS_A, 11));
        let c = ChangesChanged {
            root: "/r".into(),
            list: true,
            turns: false,
        };
        assert_eq!(
            m.on_changed(&c),
            [
                Request::Head,
                Request::TurnFiles {
                    ns: NS_A.into(),
                    turn: 12
                }
            ]
        );
        let c = ChangesChanged {
            root: "/r".into(),
            list: false,
            turns: true,
        };
        assert_eq!(m.on_changed(&c), [Request::Turns]);
        let other = ChangesChanged {
            root: "/elsewhere".into(),
            list: true,
            turns: true,
        };
        assert!(m.on_changed(&other).is_empty());
        // Turn 12 ends: its expanded list loads again; turn 11 is loaded and unchanged.
        for t in [11, 12] {
            let s = m.begin(&Request::TurnFiles {
                ns: NS_A.into(),
                turn: t,
            });
            m.turn_listed(NS_A, t, s, Ok(list(Scope::Head, Vec::new(), 0)));
        }
        let mut next = timeline();
        next.namespaces[2].turns[1].state = TurnState::Ended;
        let s = m.begin(&Request::Turns);
        assert_eq!(
            m.turns_listed(s, Ok(next)),
            [Request::TurnFiles {
                ns: NS_A.into(),
                turn: 12
            }]
        );
    }

    #[test]
    fn disconnected_keeps_the_list_and_states() {
        let mut m = ready();
        let s = m.begin(&Request::Head);
        m.head_listed(s, Err(Failure::Disconnected));
        assert!(!m.connected && m.since_head.is_some() && m.state == State::Ready);
        let s = m.begin(&Request::Head);
        m.head_listed(s, Err(Failure::NotRepository));
        assert_eq!(m.state, State::NotRepository("src".into()));
        assert!(m.nodes(0).is_empty());
        let s = m.begin(&Request::Head);
        m.head_listed(s, Err(Failure::Unsupported));
        assert_eq!(m.state, State::Unsupported);
        let e = Error::Rpc(divider_client::RpcError::new(
            code::CHANGES_NOT_A_REPOSITORY,
            "x",
        ));
        assert_eq!(failure(&e), Failure::NotRepository);
        assert_eq!(failure(&Error::Disconnected), Failure::Disconnected);
    }

    #[test]
    fn turn_rows_words() {
        let mut t = turn(11, TurnState::Ended, 0);
        t.end_ms = Some(0);
        assert_eq!(turn_label(&t, 4 * 60_000), "Turn 11 · 4m · 3 files +40 −2");
        t.files = Some(0);
        assert_eq!(turn_label(&t, 3_600_000), "Turn 11 · 1h · No file changes");
        assert!(!expandable(&t));
        t.files = None;
        t.late = true;
        t.overlap = vec!["reviewer".into()];
        t.error = Some("too many new files".into());
        t.state = TurnState::Interrupted;
        assert_eq!(
            turn_label(&t, 0),
            "Turn 11 · now · captured late · overlapped with reviewer · not captured: too many \
             new files · interrupted"
        );
        // A turn with an error shows its reason as its only row.
        let mut m = ready();
        let mut tl = timeline();
        t.turn = 12;
        tl.namespaces[2].turns[1] = t;
        m.focused_session = Some(4);
        let s = m.begin(&Request::Turns);
        m.turns_listed(s, Ok(tl));
        let nodes = m.nodes(0);
        let row = &nodes.last().unwrap().children[0].children[0];
        assert_eq!(row.children[0].label, "Not captured: too many new files");
    }

    #[test]
    fn file_row_words() {
        let mut e = entry("src/main.rs", Group::Changed, ChangeKind::Modified);
        assert_eq!(
            describe(&e),
            "src/main.rs, modified, 12 lines added, 3 removed"
        );
        assert_eq!((kind_letter(&e), counts_text(&e)), ('M', "+12 −3".into()));
        assert_eq!(folder_of(&e), "src/");
        e.old_path = Some("src/old.rs".into());
        e.kind = ChangeKind::Renamed;
        assert_eq!(file_label(&e), "old.rs → main.rs");
        assert_eq!(kind_words(&e), "renamed from src/old.rs");
        let mut u = entry("notes.md", Group::Untracked, ChangeKind::Added);
        u.size = Some(2150);
        assert_eq!((kind_letter(&u), counts_text(&u)), ('?', "2.1 KB".into()));
        assert_eq!(describe(&u), "notes.md, untracked, 2.1 KB");
        u.skipped = true;
        assert_eq!(counts_text(&u), "not captured");
    }

    #[test]
    fn root_line_and_turn_command() {
        let mut m = ready();
        assert_eq!(m.branch_text(), "main");
        m.head = Some(HeadInfo {
            commit: Some("1a2b3c4d5e6f".into()),
            branch: None,
            unborn: false,
        });
        assert_eq!(m.branch_text(), "detached at 1a2b3c4");
        m.head = Some(HeadInfo {
            unborn: true,
            ..HeadInfo::default()
        });
        assert_eq!(m.branch_text(), "No commits yet");
        let s = m.begin(&Request::Turns);
        m.turns_listed(s, Ok(timeline()));
        assert_eq!(
            m.turn_command(NS_A, 12).unwrap(),
            "divider changes --root /r --session 4 --turn 12 --patch"
        );
        assert_eq!(
            m.turn_command(NS_C, 1).unwrap(),
            format!("divider changes --root /r --session {NS_C} --turn 1 --patch")
        );
        m.root = Some("/my repo".into());
        assert!(
            m.turn_command(NS_A, 1)
                .unwrap()
                .contains("--root '/my repo'")
        );
    }
}
