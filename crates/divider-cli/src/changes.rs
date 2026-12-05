//! `divider changes` (spec 017 contracts/cli.md): files changed since the
//! last commit or in an agent turn, the turn timeline, and patches.

use std::io::IsTerminal;
use std::process::ExitCode;

use clap::{Args, ValueEnum};
use divider_client::changes::{
    ChangeEntry, ChangeKind, FileDiff, Group, ListResult, Namespace, Scope, TurnState, TurnsResult,
};
use divider_client::{Client, Error, code};
use serde_json::json;

use crate::agent::{self, HostArg, exit};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Default)]
pub enum Color {
    #[default]
    Auto,
    Always,
    Never,
}

/// `--turn N|last`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnSel {
    N(u64),
    Last,
}

fn parse_turn(s: &str) -> Result<TurnSel, String> {
    if s == "last" {
        return Ok(TurnSel::Last);
    }
    match s.parse::<u64>() {
        Ok(n) if n > 0 => Ok(TurnSel::N(n)),
        _ => Err("a turn number (1 or more) or `last`".into()),
    }
}

#[derive(Args, Debug)]
pub struct ChangesArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// A folder in the working tree (default: the current folder on this
    /// computer or inside a session)
    #[arg(long, value_name = "PATH")]
    pub root: Option<String>,
    /// What one agent turn changed (N, or `last`: the newest)
    #[arg(long, value_name = "N|last", value_parser = parse_turn, conflicts_with = "turns")]
    pub turn: Option<TurnSel>,
    /// The session's turns (all sessions of the repository without one)
    #[arg(long)]
    pub turns: bool,
    /// The session for --turn/--turns: id, name or namespace (default: your own)
    #[arg(long, value_name = "S")]
    pub session: Option<String>,
    /// Only these repo-relative paths (repeatable)
    #[arg(long = "path", value_name = "P")]
    pub paths: Vec<String>,
    /// Print the diffs (git unified format)
    #[arg(long, conflicts_with = "turns")]
    pub patch: bool,
    /// Colour the patch
    #[arg(long, value_enum, default_value_t = Color::Auto)]
    pub color: Color,
    /// JSON output (default when piped)
    #[arg(long)]
    pub json: bool,
}

pub async fn run(hosts: &crate::Connector, a: &ChangesArgs) -> Result<ExitCode, Error> {
    let local = a.host.host.is_none() || a.host.host.as_deref() == Some("local");
    let root = match (&a.root, local) {
        (Some(r), _) => r.clone(),
        (None, true) => match std::env::current_dir() {
            Ok(d) => d.display().to_string(),
            Err(e) => return Ok(agent::fail(exit::ERROR, &format!("no current folder: {e}"))),
        },
        (None, false) => {
            eprintln!("divider: give --root with --host");
            return Ok(ExitCode::from(2));
        }
    };
    let client = hosts.connect(a.host.host.clone()).await?;
    if !client.has_changes() {
        let host = a.host.host.as_deref().unwrap_or("this host");
        return Ok(agent::fail(
            exit::ERROR,
            &format!("{host} runs an older Divider without the changes view"),
        ));
    }
    let json = a.json || agent::json_out();
    match go(&client, a, &root, json).await {
        Ok(code) => Ok(code),
        Err(e) => Ok(fail(&e)),
    }
}

fn fail(e: &Error) -> ExitCode {
    let code = match e {
        Error::Rpc(r) if r.code == code::CHANGES_NO_SUCH_TURN => exit::NOT_FOUND,
        _ => agent::error_code(e),
    };
    agent::fail(code, &agent::error_message(e))
}

/// The session `s` (or `$DIVIDER_SESSION`) among the repository's
/// namespaces: live id or name, or a namespace.
pub fn find_ns<'a>(turns: &'a TurnsResult, s: &str) -> Option<&'a Namespace> {
    let ns = &turns.namespaces;
    ns.iter()
        .find(|n| n.ns == s || n.session.is_some_and(|id| id.to_string() == s))
        .or_else(|| ns.iter().find(|n| !n.ended && n.name == s))
        .or_else(|| ns.iter().find(|n| n.name == s))
}

async fn go(client: &Client, a: &ChangesArgs, root: &str, json: bool) -> Result<ExitCode, Error> {
    let session = a
        .session
        .clone()
        .or_else(|| std::env::var("DIVIDER_SESSION").ok());
    let color = match a.color {
        Color::Always => true,
        Color::Never => false,
        Color::Auto => std::io::stdout().is_terminal() && !json,
    };
    if a.turns {
        let mut t = client.changes_turns(root).await?;
        if let Some(s) = &session {
            match find_ns(&t, s).cloned() {
                Some(n) => t.namespaces = vec![n],
                None if a.session.is_some() => {
                    return Ok(agent::fail(
                        exit::NOT_FOUND,
                        &format!("no turns of {s} in this repository"),
                    ));
                }
                None => t.namespaces.clear(),
            }
        }
        if json {
            println!("{}", serde_json::to_string(&t).expect("serializes"));
        } else {
            print!("{}", turns_table(&t, divider_core::now_ms()));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let (scope, ns) = match a.turn {
        None => (Scope::Head, None),
        Some(sel) => {
            let Some(s) = &session else {
                return Ok(agent::fail(
                    exit::NEEDS_TARGET,
                    "--turn needs a session: give --session",
                ));
            };
            let t = client.changes_turns(root).await?;
            let Some(n) = find_ns(&t, s).cloned() else {
                return Ok(agent::fail(
                    exit::NOT_FOUND,
                    &format!("no turns of {s} in this repository"),
                ));
            };
            let turn = match sel {
                TurnSel::N(n) => n,
                TurnSel::Last => match n.turns.first() {
                    Some(t) => t.turn,
                    None => {
                        return Ok(agent::fail(exit::NOT_FOUND, &format!("{s} has no turns")));
                    }
                },
            };
            (
                Scope::Turn {
                    ns: n.ns.clone(),
                    turn,
                },
                Some(n),
            )
        }
    };
    let mut list = client.changes_list(root, &scope).await?;
    if !a.paths.is_empty() {
        list.entries
            .retain(|e| a.paths.iter().any(|p| *p == e.path));
    }
    if a.patch {
        let diffs = patches(client, &list).await?;
        // The patch is the result: plain text on a pipe unless --json.
        if a.json {
            let files: Vec<_> = diffs
                .iter()
                .map(|(e, d)| json!({"path": e.path, "header": d.header, "patch": d.patch}))
                .collect();
            println!(
                "{}",
                json!({"root": list.root, "scope": list.scope, "files": files})
            );
        } else {
            for (e, d) in &diffs {
                print!("{}", patch_text(e, d, color));
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    if json {
        println!("{}", serde_json::to_string(&list).expect("serializes"));
    } else {
        let title = match (&ns, &scope) {
            (Some(n), Scope::Turn { turn, .. }) => turn_title(n, *turn, divider_core::now_ms()),
            _ => head_title(&list),
        };
        println!("{title}");
        print!("{}", list_table(&list));
    }
    Ok(ExitCode::SUCCESS)
}

/// One `changes.diff` per file, four at a time, in list order.
async fn patches(
    client: &Client,
    list: &ListResult,
) -> Result<Vec<(ChangeEntry, FileDiff)>, Error> {
    let mut out = Vec::with_capacity(list.entries.len());
    for chunk in list.entries.chunks(4) {
        let mut set = Vec::new();
        for e in chunk {
            let (c, root, scope, e) = (
                client.clone(),
                list.root.clone(),
                list.scope.clone(),
                e.clone(),
            );
            set.push(tokio::spawn(async move {
                let d = c
                    .changes_diff(&root, &scope, &e.path, e.old_path.as_deref())
                    .await;
                (e, d)
            }));
        }
        for h in set {
            let (e, d) = h.await.map_err(|e| Error::Protocol(e.to_string()))?;
            out.push((e, d?));
        }
    }
    Ok(out)
}

/// `2.1 KB`, `840 B` (spec 004 `size` with a unit).
fn sz(n: Option<u64>) -> String {
    let Some(n) = n else { return "?".into() };
    let s = crate::files::size(n);
    match s.char_indices().last() {
        Some((i, u)) if u.is_ascii_alphabetic() => format!("{} {u}B", &s[..i]),
        _ => format!("{s} B"),
    }
}

/// One file's patch, or one comment line when there is no text diff.
pub fn patch_text(e: &ChangeEntry, d: &FileDiff, color: bool) -> String {
    let h = &d.header;
    let note = if h.skipped {
        Some("not captured (larger than 16 MB)".to_string())
    } else if h.too_large {
        Some("diff too large to show (over 4 MB)".to_string())
    } else if h.binary {
        Some(format!(
            "binary file, {} → {}",
            sz(h.old_size),
            sz(h.new_size)
        ))
    } else if h.unchanged() {
        Some("no longer changed".to_string())
    } else {
        None
    };
    if let Some(n) = note {
        return format!("# {}: {n}\n", e.path);
    }
    if !color {
        return d.patch.clone();
    }
    let mut out = String::with_capacity(d.patch.len() + 256);
    let mut in_hunks = false;
    for line in d.patch.split_inclusive('\n') {
        let (body, nl) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        let style = if line.starts_with("@@") {
            in_hunks = true;
            "\x1b[2m"
        } else if !in_hunks {
            "\x1b[1m"
        } else if line.starts_with('+') {
            "\x1b[32m"
        } else if line.starts_with('-') {
            "\x1b[35m"
        } else {
            ""
        };
        if style.is_empty() {
            out.push_str(line);
        } else {
            out.push_str(&format!("{style}{body}\x1b[0m{nl}"));
        }
    }
    out
}

fn kind_letter(e: &ChangeEntry) -> char {
    if e.group == Group::Untracked {
        '?'
    } else {
        e.kind.letter()
    }
}

/// `+12 −3`, `binary`, a size, or `not captured`.
fn counts(e: &ChangeEntry) -> String {
    if e.skipped {
        return "not captured".into();
    }
    if e.group == Group::Untracked {
        return e.size.map(|s| sz(Some(s))).unwrap_or_default();
    }
    if e.binary {
        return "binary".into();
    }
    if e.kind == ChangeKind::Submodule {
        return "submodule".into();
    }
    match (e.adds, e.dels) {
        (Some(a), Some(d)) => format!("+{a} −{d}"),
        _ => String::new(),
    }
}

pub fn list_table(l: &ListResult) -> String {
    if let Some(err) = &l.error {
        return format!("not captured: {err}\n");
    }
    let names: Vec<String> = l
        .entries
        .iter()
        .map(|e| match &e.old_path {
            Some(o) => format!("{} ← {o}", e.path),
            None => e.path.clone(),
        })
        .collect();
    let w = names.iter().map(|n| n.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for (e, n) in l.entries.iter().zip(&names) {
        let pad = w - n.chars().count();
        out.push_str(
            format!("{}  {n}{}  {}", kind_letter(e), " ".repeat(pad), counts(e)).trim_end(),
        );
        out.push('\n');
    }
    if l.capped {
        out.push_str(&format!(
            "… and {} more\n",
            l.total as usize - l.entries.len()
        ));
    }
    out
}

pub fn head_title(l: &ListResult) -> String {
    let branch = match (&l.head.branch, &l.head.commit, l.head.unborn) {
        (_, _, true) => "no commits yet".to_string(),
        (Some(b), _, _) => b.clone(),
        (None, Some(c), _) => format!("detached at {}", &c[..c.len().min(7)]),
        (None, None, _) => "detached".into(),
    };
    let untracked = l
        .entries
        .iter()
        .filter(|e| e.group == Group::Untracked)
        .count();
    let changed = l.total as usize - untracked;
    format!(
        "{} · {branch} · {changed} changed, {untracked} untracked",
        l.root
    )
}

/// `4m ago`.
pub fn ago(now_ms: u64, at_ms: u64) -> String {
    let s = now_ms.saturating_sub(at_ms) / 1000;
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86_400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

fn who(n: &Namespace) -> String {
    match (n.session, n.ended) {
        (Some(id), false) => format!("{} (id {id})", n.name),
        _ => format!("{} (ended)  ns {}", n.name, n.ns),
    }
}

fn files_word(n: u32) -> String {
    if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}

pub fn turn_title(n: &Namespace, turn: u64, now_ms: u64) -> String {
    let mut s = format!("{} · turn {turn}", who(n));
    if let Some(t) = n.turns.iter().find(|t| t.turn == turn) {
        match t.state {
            TurnState::Running => {
                s.push_str(&format!(" · working · started {}", ago(now_ms, t.start_ms)))
            }
            TurnState::Interrupted => s.push_str(" · interrupted"),
            TurnState::Ended => {
                s.push_str(&format!(
                    " · ended {}",
                    ago(now_ms, t.end_ms.unwrap_or(t.start_ms))
                ));
            }
        }
        if let (Some(f), Some(a), Some(d)) = (t.files, t.adds, t.dels) {
            s.push_str(&format!(" · {} +{a} −{d}", files_word(f)));
        }
        if !t.overlap.is_empty() {
            s.push_str(&format!(" · overlapped with {}", t.overlap.join(", ")));
        }
        if t.late {
            s.push_str(" · captured late");
        }
    }
    s
}

pub fn turns_table(t: &TurnsResult, now_ms: u64) -> String {
    if t.namespaces.is_empty() {
        return "no agent turns in this repository\n".into();
    }
    let mut out = String::new();
    for n in &t.namespaces {
        out.push_str(&who(n));
        out.push('\n');
        for turn in &n.turns {
            let (state, when) = match turn.state {
                TurnState::Running => {
                    ("working", format!("started {}", ago(now_ms, turn.start_ms)))
                }
                TurnState::Ended => ("ended", ago(now_ms, turn.end_ms.unwrap_or(turn.start_ms))),
                TurnState::Interrupted => ("interrupted", ago(now_ms, turn.start_ms)),
            };
            let mut line = format!("  {:<3} {state:<11} {when}", turn.turn);
            if let Some(e) = &turn.error {
                line.push_str(&format!("   not captured: {e}"));
            } else if let (Some(f), Some(a), Some(d)) = (turn.files, turn.adds, turn.dels) {
                if f == 0 {
                    line.push_str("   no file changes");
                } else {
                    line.push_str(&format!("   {}  +{a} −{d}", files_word(f)));
                }
            }
            if !turn.overlap.is_empty() {
                line.push_str(&format!("  overlap: {}", turn.overlap.join(", ")));
            }
            if turn.late {
                line.push_str("  late");
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use divider_client::changes::{DiffHeader, HeadInfo, ToKind, ToSide, Turn};

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        a: ChangesArgs,
    }

    fn parse(args: &[&str]) -> Result<ChangesArgs, clap::Error> {
        T::try_parse_from(std::iter::once("changes").chain(args.iter().copied())).map(|t| t.a)
    }

    #[test]
    fn flags_parse_and_turn_excludes_turns() {
        let a = parse(&["--turn", "last", "--patch", "--path", "a", "--path", "b"]).unwrap();
        assert_eq!(a.turn, Some(TurnSel::Last));
        assert_eq!(a.paths, ["a", "b"]);
        assert!(a.patch);
        assert_eq!(parse(&["--turn", "12"]).unwrap().turn, Some(TurnSel::N(12)));
        assert!(parse(&["--turn", "0"]).is_err());
        assert!(parse(&["--turn", "x"]).is_err());
        assert!(parse(&["--turn", "1", "--turns"]).is_err());
        assert!(parse(&["--turns", "--patch"]).is_err());
        assert_eq!(parse(&["--color", "never"]).unwrap().color, Color::Never);
        let a = parse(&[
            "--turns",
            "--session",
            "reviewer",
            "--host",
            "vps",
            "--root",
            "/r",
        ])
        .unwrap();
        assert!(a.turns && a.session.as_deref() == Some("reviewer"));
    }

    fn entry(path: &str, kind: ChangeKind, group: Group) -> ChangeEntry {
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

    fn list() -> ListResult {
        let mut renamed = entry("src/new.rs", ChangeKind::Renamed, Group::Changed);
        renamed.old_path = Some("src/old.rs".into());
        (renamed.adds, renamed.dels) = (Some(0), Some(0));
        let mut logo = entry("assets/logo.png", ChangeKind::Modified, Group::Changed);
        logo.binary = true;
        let mut notes = entry("notes.md", ChangeKind::Added, Group::Untracked);
        notes.size = Some(2150);
        ListResult {
            root: "~/api".into(),
            head: HeadInfo {
                commit: Some("1a2b3c4d".into()),
                branch: Some("main".into()),
                unborn: false,
            },
            scope: Scope::Head,
            entries: vec![
                logo,
                entry("src/main.rs", ChangeKind::Modified, Group::Changed),
                renamed,
                notes,
            ],
            total: 4,
            capped: false,
            to: ToSide {
                kind: ToKind::Work,
                at_ms: None,
            },
            error: None,
        }
    }

    #[test]
    fn the_table_shows_letters_paths_and_counts() {
        let l = list();
        assert_eq!(head_title(&l), "~/api · main · 3 changed, 1 untracked");
        assert_eq!(
            list_table(&l),
            "M  assets/logo.png          binary\n\
             M  src/main.rs              +12 −3\n\
             R  src/new.rs ← src/old.rs  +0 −0\n\
             ?  notes.md                 2.1 KB\n"
        );
    }

    #[test]
    fn patches_are_coloured_green_and_magenta_never_red() {
        let e = entry("a", ChangeKind::Modified, Group::Changed);
        let d = FileDiff {
            header: DiffHeader {
                path: "a".into(),
                old: Some(divider_client::changes::Side {
                    blob: "1".into(),
                    mode: "100644".into(),
                }),
                patch_len: 1,
                ..DiffHeader::default()
            },
            patch: "diff --git a/a b/a\n@@ -1 +1 @@\n-x\n+y\n".into(),
        };
        let plain = patch_text(&e, &d, false);
        assert_eq!(plain, d.patch);
        let c = patch_text(&e, &d, true);
        assert!(c.contains("\x1b[1mdiff --git a/a b/a\x1b[0m\n"));
        assert!(c.contains("\x1b[35m-x\x1b[0m\n"));
        assert!(c.contains("\x1b[32m+y\x1b[0m\n"));
        assert!(!c.contains("\x1b[31m") && !c.contains("\x1b[33m"));
        let bin = FileDiff {
            header: DiffHeader {
                binary: true,
                old_size: Some(12 * 1024),
                new_size: Some(14 * 1024),
                ..d.header.clone()
            },
            patch: String::new(),
        };
        assert_eq!(
            patch_text(&e, &bin, false),
            "# a: binary file, 12 KB → 14 KB\n"
        );
    }

    #[test]
    fn turns_and_namespaces() {
        let now = 10_000_000;
        let t = TurnsResult {
            root: "/r".into(),
            namespaces: vec![
                Namespace {
                    ns: "0123456789abcdef-4".into(),
                    session: Some(4),
                    name: "claude-1".into(),
                    agent: Some("claude".into()),
                    ended: false,
                    turns: vec![
                        Turn {
                            turn: 12,
                            state: TurnState::Running,
                            start_ms: now - 60_000,
                            end_ms: None,
                            files: None,
                            adds: None,
                            dels: None,
                            late: false,
                            overlap: vec![],
                            skipped: 0,
                            error: None,
                        },
                        Turn {
                            turn: 11,
                            state: TurnState::Ended,
                            start_ms: now - 300_000,
                            end_ms: Some(now - 240_000),
                            files: Some(3),
                            adds: Some(40),
                            dels: Some(2),
                            late: false,
                            overlap: vec!["reviewer".into()],
                            skipped: 0,
                            error: None,
                        },
                    ],
                },
                Namespace {
                    ns: "9f3c000000000000-7".into(),
                    session: None,
                    name: "reviewer".into(),
                    agent: None,
                    ended: true,
                    turns: vec![],
                },
            ],
        };
        let s = turns_table(&t, now);
        assert!(
            s.starts_with("claude-1 (id 4)\n  12  working     started 1m ago\n"),
            "{s}"
        );
        assert!(
            s.contains("  11  ended       4m ago   3 files  +40 −2  overlap: reviewer\n"),
            "{s}"
        );
        assert!(s.contains("reviewer (ended)  ns 9f3c000000000000-7\n"));
        assert_eq!(find_ns(&t, "4").unwrap().name, "claude-1");
        assert_eq!(find_ns(&t, "claude-1").unwrap().session, Some(4));
        assert_eq!(find_ns(&t, "9f3c000000000000-7").unwrap().name, "reviewer");
        assert!(find_ns(&t, "nobody").is_none());
        assert_eq!(
            turn_title(&t.namespaces[0], 11, now),
            "claude-1 (id 4) · turn 11 · ended 4m ago · 3 files +40 −2 · overlapped with reviewer"
        );
    }
}
