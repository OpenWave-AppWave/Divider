//! `^B D`: the changes overview (spec 017 contracts/tui.md). What changed
//! in the active space's repository since the last commit and the focused
//! session's turns; Enter on a file opens its diff in a pager tab, Enter on
//! a turn lists that turn's files. No revert here.

use crossterm::event::{KeyCode, KeyEvent};
use divider_client::changes::{ChangeEntry, Group, ListResult, Namespace, Scope, Turn, TurnState};
use divider_client::{Client, CreateParams, Error, HostPlatform};

use super::app::{App, Mode, Msg, Target};

pub const OLDER: &str = "This host runs an older Divider without changes.";

/// What `changes_list` + `changes_turns` gave for the overlay.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub list: ListResult,
    pub turns: Option<Namespace>,
}

#[derive(Default)]
pub struct ChangesOverlay {
    /// The folder asked about (space project or session cwd).
    pub root: Option<String>,
    /// The focused session (its turns are shown).
    pub session: Option<(u64, String)>,
    pub loaded: Option<Loaded>,
    /// Enter on a turn: its files.
    pub drill: Option<(u64, ListResult)>,
    pub cursor: usize,
    pub problem: Option<String>,
    pub platform: Option<HostPlatform>,
    pub seq: u64,
    /// Forwards `changes.changed` while open.
    pub events: Option<EventTask>,
}

/// The forwarding task, stopped when the overlay closes.
pub struct EventTask(tokio::task::JoinHandle<()>);

impl Drop for EventTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl std::fmt::Debug for ChangesOverlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangesOverlay")
            .field("root", &self.root)
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

/// One overlay row.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Header(String),
    File(ChangeEntry),
    Turn(Turn),
    /// Muted text (no file changes, capped, no turns, a skipped capture).
    Note(String),
}

impl Row {
    pub fn selectable(&self) -> bool {
        matches!(self, Row::File(_) | Row::Turn(_))
    }
}

/// The rows of the overview, or of a drilled-into turn.
pub fn rows(o: &ChangesOverlay) -> Vec<Row> {
    let mut out = Vec::new();
    if let Some((_, l)) = &o.drill {
        files(&mut out, l, false);
        return out;
    }
    let Some(loaded) = &o.loaded else {
        return out;
    };
    files(&mut out, &loaded.list, true);
    let who = o.session.as_ref().map_or("this session", |s| s.1.as_str());
    match &loaded.turns {
        Some(n) => {
            out.push(Row::Header(format!("TURNS · {}", n.name)));
            if n.turns.is_empty() {
                out.push(Row::Note("no turns kept".into()));
            }
            out.extend(n.turns.iter().cloned().map(Row::Turn));
        }
        None => out.push(Row::Note(format!(
            "No turns for {who} (not an agent session in this repository)"
        ))),
    }
    out
}

fn files(out: &mut Vec<Row>, l: &ListResult, groups: bool) {
    if let Some(e) = &l.error {
        out.push(Row::Note(format!("not captured: {e}")));
        return;
    }
    let changed: Vec<&ChangeEntry> = l
        .entries
        .iter()
        .filter(|e| e.group == Group::Changed)
        .collect();
    let untracked: Vec<&ChangeEntry> = l
        .entries
        .iter()
        .filter(|e| e.group == Group::Untracked)
        .collect();
    let untracked_total = untracked.len() as u32;
    if !changed.is_empty() || !groups {
        if groups {
            let n = l.total - untracked_total.min(l.total);
            out.push(Row::Header(format!("CHANGED {n}")));
        }
        out.extend(changed.into_iter().cloned().map(Row::File));
    }
    if !untracked.is_empty() {
        out.push(Row::Header(format!("UNTRACKED {}", untracked.len())));
        out.extend(untracked.into_iter().cloned().map(Row::File));
    }
    if l.capped {
        out.push(Row::Note(format!(
            "and {} more",
            l.total as usize - l.entries.len()
        )));
    }
    if l.entries.is_empty() && groups {
        out.push(Row::Note("No changes since the last commit".into()));
    }
    if l.entries.is_empty() && !groups {
        out.push(Row::Note("no file changes".into()));
    }
}

/// The right-hand text of a file row.
pub fn file_counts(e: &ChangeEntry) -> String {
    if e.skipped {
        "not captured".into()
    } else if e.group == Group::Untracked {
        e.size.map(size).unwrap_or_default()
    } else if e.binary {
        "binary".into()
    } else {
        match (e.adds, e.dels) {
            (Some(a), Some(d)) => format!("+{a} −{d}"),
            _ => String::new(),
        }
    }
}

fn size(n: u64) -> String {
    let s = crate::files::size(n);
    match s.char_indices().last() {
        Some((i, u)) if u.is_ascii_alphabetic() => format!("{} {u}B", &s[..i]),
        _ => format!("{s} B"),
    }
}

pub fn file_name(e: &ChangeEntry) -> String {
    match &e.old_path {
        Some(o) => format!("{} ← {o}", e.path),
        None => e.path.clone(),
    }
}

pub fn letter(e: &ChangeEntry) -> char {
    if e.group == Group::Untracked {
        '?'
    } else {
        e.kind.letter()
    }
}

/// `12  working` / `11  4m   3 files  +40 −2` and muted suffixes.
pub fn turn_text(t: &Turn, now_ms: u64) -> (String, String) {
    let age = |ms: u64| {
        let s = now_ms.saturating_sub(ms) / 1000;
        match s {
            0..60 => format!("{s}s"),
            60..3600 => format!("{}m", s / 60),
            3600..86_400 => format!("{}h", s / 3600),
            _ => format!("{}d", s / 86_400),
        }
    };
    let main = match t.state {
        TurnState::Running => format!("{:<3} working", t.turn),
        TurnState::Interrupted => format!("{:<3} {:<4} interrupted", t.turn, age(t.start_ms)),
        TurnState::Ended => {
            let when = age(t.end_ms.unwrap_or(t.start_ms));
            match (&t.error, t.files, t.adds, t.dels) {
                (Some(_), ..) => format!("{:<3} {when:<4}", t.turn),
                (None, Some(0), ..) => format!("{:<3} {when:<4} no file changes", t.turn),
                (None, Some(f), Some(a), Some(d)) => {
                    let files = if f == 1 {
                        "1 file".into()
                    } else {
                        format!("{f} files")
                    };
                    format!("{:<3} {when:<4} {files}  +{a} −{d}", t.turn)
                }
                _ => format!("{:<3} {when:<4}", t.turn),
            }
        }
    };
    let mut extra = Vec::new();
    if t.late {
        extra.push("late".to_string());
    }
    if !t.overlap.is_empty() {
        extra.push(format!("overlap: {}", t.overlap.join(", ")));
    }
    if let Some(e) = &t.error {
        extra.push(format!("not captured: {e}"));
    } else if t.skipped > 0 {
        extra.push(format!("not captured: {} large", t.skipped));
    }
    (main, extra.join(" · "))
}

/// `'…'` with `'` escaped for `sh`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The diff tab's command: `divider changes … --patch` into a pager.
pub fn diff_command(
    platform: HostPlatform,
    root: &str,
    turn: Option<(&str, u64)>,
    path: &str,
) -> Vec<String> {
    match platform {
        HostPlatform::Unix => {
            let mut c = format!("divider changes --root {}", sh_quote(root));
            if let Some((ns, n)) = turn {
                c.push_str(&format!(" --session {} --turn {n}", sh_quote(ns)));
            }
            c.push_str(&format!(
                " --path {} --patch --color always | ${{PAGER:-less -R}}",
                sh_quote(path)
            ));
            vec!["sh".into(), "-c".into(), c]
        }
        HostPlatform::Windows => {
            let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
            let mut c = format!("divider changes --root {}", q(root));
            if let Some((ns, n)) = turn {
                c.push_str(&format!(" --session {} --turn {n}", q(ns)));
            }
            c.push_str(&format!(
                " --path {} --patch --color always | more",
                q(path)
            ));
            vec!["cmd".into(), "/c".into(), c]
        }
    }
}

/// A space key usable as a root on the host.
fn as_root(project: &str) -> Option<String> {
    let b = project.as_bytes();
    let windows =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    (project.starts_with('/') || project.starts_with('~') || project.starts_with("\\\\") || windows)
        .then(|| project.to_owned())
}

impl App {
    pub(super) fn open_changes(&mut self) {
        let session = self
            .focus()
            .and_then(|p| self.panes.get(&p))
            .and_then(|p| self.sessions.get(&p.session))
            .map(|s| (s.id, s.name.clone(), s.cwd.clone()));
        let root = self
            .layout
            .space()
            .and_then(|s| as_root(&s.project))
            .or_else(|| session.as_ref().and_then(|s| as_root(&s.2)));
        let mut o = ChangesOverlay {
            root,
            session: session.map(|s| (s.0, s.1)),
            ..Default::default()
        };
        match self.client.clone() {
            None => o.problem = Some("not connected yet".into()),
            Some(c) if !c.has_changes() => o.problem = Some(OLDER.into()),
            Some(c) => match o.root.clone() {
                None => o.problem = Some("no folder for this space".into()),
                Some(root) => {
                    let tx = self.tx.clone();
                    let mut events = c.changes_events();
                    let (c2, r2) = (c.clone(), root.clone());
                    o.events = Some(EventTask(tokio::spawn(async move {
                        let _ = c2.changes_watch(&r2).await;
                        while let Ok(e) = events.recv().await {
                            if tx.send(Msg::ChangesChanged(e.root)).is_err() {
                                return;
                            }
                        }
                    })));
                    if c.has_files() {
                        let tx = self.tx.clone();
                        let c3 = c.clone();
                        tokio::spawn(async move {
                            if let Ok(info) = c3.fs_info().await {
                                let _ = tx.send(Msg::ChangesPlatform(info.platform));
                            }
                        });
                    }
                }
            },
        }
        self.mode = Mode::Changes(Box::new(o));
        self.load_changes();
    }

    /// Lists the root and the focused session's turns.
    pub(super) fn load_changes(&mut self) {
        let Mode::Changes(o) = &mut self.mode else {
            return;
        };
        let (Some(root), Some(client)) = (o.root.clone(), self.client.clone()) else {
            return;
        };
        if o.problem.is_some() {
            return;
        }
        o.seq += 1;
        let (seq, tx, session) = (o.seq, self.tx.clone(), o.session.as_ref().map(|s| s.0));
        tokio::spawn(async move {
            let result = load(&client, &root, session).await;
            let _ = tx.send(Msg::ChangesLoaded { seq, result });
        });
    }

    pub(super) fn on_changes_loaded(&mut self, seq: u64, result: Result<Loaded, Error>) {
        let Mode::Changes(o) = &mut self.mode else {
            return;
        };
        if seq < o.seq {
            return;
        }
        match result {
            Ok(l) => {
                o.loaded = Some(l);
                let n = rows(o).len();
                o.cursor = o.cursor.min(n.saturating_sub(1));
                fix_cursor(o, 1);
            }
            Err(e) => o.problem = Some(problem(&e, o.root.as_deref().unwrap_or("this folder"))),
        }
    }

    pub(super) fn on_changes_changed(&mut self, root: String) {
        let Mode::Changes(o) = &self.mode else {
            return;
        };
        let ours = o.loaded.as_ref().is_some_and(|l| l.list.root == root);
        if ours {
            self.load_changes();
        }
    }

    pub(super) fn on_changes_drill(&mut self, turn: u64, result: Result<ListResult, Error>) {
        let Mode::Changes(o) = &mut self.mode else {
            return;
        };
        match result {
            Ok(l) => {
                o.drill = Some((turn, l));
                o.cursor = 0;
                fix_cursor(o, 1);
            }
            Err(e) => self.note(format!("cannot list turn {turn}: {e}")),
        }
    }

    pub(super) fn changes_key(&mut self, mut o: ChangesOverlay, ev: &KeyEvent) {
        if o.problem.is_some() {
            return; // any key closes
        }
        let all = rows(&o);
        let n = all.len();
        match ev.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if o.drill.take().is_some() {
                    o.cursor = 0;
                    fix_cursor(&mut o, 1);
                    self.mode = Mode::Changes(Box::new(o));
                }
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => step(&mut o, &all, -1),
            KeyCode::Down | KeyCode::Char('j') => step(&mut o, &all, 1),
            KeyCode::PageUp => {
                o.cursor = o.cursor.saturating_sub(10);
                fix_cursor(&mut o, -1);
            }
            KeyCode::PageDown => {
                o.cursor = (o.cursor + 10).min(n.saturating_sub(1));
                fix_cursor(&mut o, 1);
            }
            KeyCode::Char('g') => {
                o.cursor = 0;
                fix_cursor(&mut o, 1);
            }
            KeyCode::Char('G') => {
                o.cursor = n.saturating_sub(1);
                fix_cursor(&mut o, -1);
            }
            KeyCode::Char('r') => {
                self.mode = Mode::Changes(Box::new(o));
                return self.load_changes();
            }
            KeyCode::Enter => match all.get(o.cursor) {
                Some(Row::File(e)) => {
                    let e = e.clone();
                    self.open_diff_tab(&o, &e);
                    return;
                }
                Some(Row::Turn(t)) => {
                    let (turn, client) = (t.turn, self.client.clone());
                    let ns = o
                        .loaded
                        .as_ref()
                        .and_then(|l| l.turns.as_ref())
                        .map(|n| n.ns.clone());
                    let root = o.loaded.as_ref().map(|l| l.list.root.clone());
                    if let (Some(c), Some(ns), Some(root)) = (client, ns, root) {
                        let tx = self.tx.clone();
                        tokio::spawn(async move {
                            let result = c.changes_list(&root, &Scope::Turn { ns, turn }).await;
                            let _ = tx.send(Msg::ChangesDrill { turn, result });
                        });
                    }
                }
                _ => {}
            },
            _ => {}
        }
        self.mode = Mode::Changes(Box::new(o));
    }

    /// A new tab showing one file's patch in the host's pager.
    fn open_diff_tab(&mut self, o: &ChangesOverlay, e: &ChangeEntry) {
        let Some(client) = self.client.clone() else {
            return self.note("not connected yet");
        };
        let Some(loaded) = &o.loaded else { return };
        let turn = match (&o.drill, &loaded.turns) {
            (Some((t, _)), Some(n)) => Some((n.ns.as_str(), *t)),
            _ => None,
        };
        let root = loaded.list.root.clone();
        let platform = o.platform.unwrap_or(HostPlatform::Unix);
        let name = e.path.rsplit('/').next().unwrap_or(&e.path).to_owned();
        let params = CreateParams {
            name: Some(format!("diff {name}")),
            command: diff_command(platform, &root, turn, &e.path),
            cwd: Some(root),
            cols: self.geo.main.width.saturating_sub(2).max(10),
            rows: self.geo.main.height.saturating_sub(2).max(3),
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match client.create_session(params.clone()).await {
                Err(Error::Rpc(_)) => {
                    client
                        .create_session(CreateParams {
                            name: None,
                            ..params
                        })
                        .await
                }
                r => r,
            };
            let _ = tx.send(Msg::Created {
                target: Target::NewTab,
                result,
            });
        });
    }
}

async fn load(client: &Client, root: &str, session: Option<u64>) -> Result<Loaded, Error> {
    let list = client.changes_list(root, &Scope::Head).await?;
    let turns = client.changes_turns(&list.root).await?;
    let turns = session.and_then(|id| turns.namespaces.into_iter().find(|n| n.session == Some(id)));
    Ok(Loaded { list, turns })
}

/// The one-line message for a failed load.
pub fn problem(e: &Error, folder: &str) -> String {
    match e {
        Error::Rpc(r) if r.code == divider_client::code::CHANGES_NOT_A_REPOSITORY => {
            format!("{folder} is not in a git repository")
        }
        Error::Rpc(r) if r.code == divider_client::code::CHANGES_UNSUPPORTED => OLDER.into(),
        Error::Rpc(r) => r.message.clone(),
        other => other.to_string(),
    }
}

/// Moves the cursor by one selectable row.
fn step(o: &mut ChangesOverlay, all: &[Row], dir: isize) {
    let mut i = o.cursor as isize;
    loop {
        i += dir;
        if i < 0 || i as usize >= all.len() {
            return;
        }
        if all[i as usize].selectable() {
            o.cursor = i as usize;
            return;
        }
    }
}

/// Puts the cursor on a selectable row, looking in `dir` first.
fn fix_cursor(o: &mut ChangesOverlay, dir: isize) {
    let all = rows(o);
    if all.get(o.cursor).is_some_and(Row::selectable) {
        return;
    }
    let before = o.cursor;
    step(o, &all, dir);
    if o.cursor == before {
        step(o, &all, -dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_commands_quote_paths_with_spaces_and_quotes() {
        let c = diff_command(
            HostPlatform::Unix,
            "/home/kc/my api",
            Some(("0123456789abcdef-4", 11)),
            "src/it's here.rs",
        );
        assert_eq!(c[..2], ["sh", "-c"]);
        assert_eq!(
            c[2],
            "divider changes --root '/home/kc/my api' --session '0123456789abcdef-4' --turn 11 \
             --path 'src/it'\\''s here.rs' --patch --color always | ${PAGER:-less -R}"
        );
        let w = diff_command(HostPlatform::Windows, "C:\\work\\api", None, "a \"b\".rs");
        assert_eq!(w[..2], ["cmd", "/c"]);
        assert_eq!(
            w[2],
            "divider changes --root \"C:\\work\\api\" --path \"a \"\"b\"\".rs\" --patch --color always | more"
        );
    }
}
