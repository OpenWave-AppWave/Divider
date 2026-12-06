//! Agent transcripts, read-only (contracts/sources.md): homes, discovery of
//! the allow-listed files, the extraction rules every agent shares, and
//! chunking. Files are opened only through spec 014 `usage::files`.

pub mod claude;
pub mod codex;
pub mod omp;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use divider_proto::history::{Resume, Role};

use crate::usage::files::{self, Agent};

/// Chunk size of indexed text.
pub const CHUNK: usize = 4096;
pub const TOOL_CALL_MAX: usize = 4096;
pub const TOOL_RESULT_MAX: usize = 1024;
pub const TITLE_CHARS: usize = 80;

pub const AGENTS: [Agent; 3] = [Agent::Claude, Agent::Codex, Agent::Omp];

/// One accepted message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub ts_ms: Option<u64>,
    pub text: String,
    /// Conversation id and folder carried by the line (Claude Code).
    pub id: Option<String>,
    pub cwd: Option<String>,
}

/// What one transcript line is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Message(Message),
    /// Conversation metadata (id, folder, title).
    Meta {
        id: Option<String>,
        cwd: Option<String>,
        title: Option<String>,
    },
    /// A known line type that holds nothing to index.
    Skip,
    /// Not JSON, or a message without its required fields: counted.
    Bad,
}

pub fn parse(agent: Agent, line: &[u8]) -> Parsed {
    match agent {
        Agent::Claude => claude::parse(line),
        Agent::Codex => codex::parse(line),
        Agent::Omp => omp::parse(line),
        Agent::Gemini => Parsed::Skip,
    }
}

/// `s` cut to at most `max` bytes on a character boundary.
pub fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// `<name> <arguments as compact JSON>`, cut at 4 KiB.
pub fn tool_call(name: &str, args: &serde_json::Value) -> String {
    let args = match args {
        serde_json::Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    cut(&format!("{name} {args}"), TOOL_CALL_MAX).to_owned()
}

/// The first 1 KiB of a tool result: a string, or the `text` items of an
/// array joined.
pub fn tool_result(v: &serde_json::Value) -> String {
    let text = match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(|i| match i {
                serde_json::Value::String(s) => Some(s.as_str()),
                o => o.get("text").and_then(|t| t.as_str()),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    cut(&text, TOOL_RESULT_MAX).to_owned()
}

/// A title: whitespace collapsed, at most 80 characters.
pub fn title(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(TITLE_CHARS)
        .collect()
}

/// Pieces of at most 4 KiB, cut on character boundaries.
pub fn chunks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let piece = cut(rest, CHUNK);
        let piece = if piece.is_empty() {
            &rest[..rest.chars().next().map_or(0, char::len_utf8)]
        } else {
            piece
        };
        out.push(piece);
        rest = &rest[piece.len()..];
    }
    out
}

/// Kind number in the index.
pub fn kind_of(agent: Agent) -> i64 {
    match agent {
        Agent::Claude => super::index::KIND_CLAUDE,
        Agent::Codex => super::index::KIND_CODEX,
        _ => super::index::KIND_OMP,
    }
}

pub fn agent_of(kind: i64) -> Option<Agent> {
    match kind {
        super::index::KIND_CLAUDE => Some(Agent::Claude),
        super::index::KIND_CODEX => Some(Agent::Codex),
        super::index::KIND_OMP => Some(Agent::Omp),
        _ => None,
    }
}

/// A transcript file found by discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub agent: Agent,
    pub home: PathBuf,
    /// Canonical path (allow-listed).
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ms: u64,
    pub top_level: bool,
    /// The top-level transcript of a sub-agent, when it exists.
    pub parent: Option<PathBuf>,
}

/// Lists transcripts under the homes, stat only; a directory whose mtime
/// did not change since the last scan is not listed again.
#[derive(Default)]
pub struct Scanner {
    dirs: HashMap<PathBuf, (u64, Vec<PathBuf>)>,
}

impl Scanner {
    fn children(&mut self, dir: &Path) -> Vec<PathBuf> {
        let mtime = files::mtime_ms(dir);
        if let Some((m, kids)) = self.dirs.get(dir)
            && *m == mtime
            && mtime != 0
        {
            return kids.clone();
        }
        let kids: Vec<PathBuf> = files::list(dir).into_iter().map(|(_, p)| p).collect();
        self.dirs.insert(dir.to_owned(), (mtime, kids.clone()));
        kids
    }

    /// Every transcript of `agent` under `home` with mtime ≥ `since_ms`.
    pub fn scan(&mut self, agent: Agent, home: &Path, since_ms: u64) -> Vec<Found> {
        let mut out = Vec::new();
        let mut take = |s: &mut Self, path: PathBuf, top: bool, parent: Option<PathBuf>| {
            let _ = s;
            if path.extension().is_none_or(|e| e != "jsonl") {
                return;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                return;
            };
            let mtime = files::mtime_ms(&path);
            if !meta.is_file() || mtime < since_ms {
                return;
            }
            let Some(canon) = files::allowed(&path, agent, home) else {
                return;
            };
            out.push(Found {
                agent,
                home: home.to_owned(),
                path: canon,
                size: meta.len(),
                mtime_ms: mtime,
                top_level: top,
                parent: parent.filter(|p| p.is_file()),
            });
        };
        match agent {
            Agent::Claude => {
                for project in self.children(&home.join("projects")) {
                    for entry in self.children(&project) {
                        if entry.is_dir() {
                            let sub = entry.join("subagents");
                            let parent = entry.with_extension("jsonl");
                            for f in self.children(&sub) {
                                take(self, f, false, Some(parent.clone()));
                            }
                        } else {
                            take(self, entry, true, None);
                        }
                    }
                }
            }
            Agent::Codex => {
                for y in self.children(&home.join("sessions")) {
                    for m in self.children(&y) {
                        for d in self.children(&m) {
                            for f in self.children(&d) {
                                let rollout = f
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .is_some_and(|n| n.starts_with("rollout-"));
                                if rollout {
                                    take(self, f, true, None);
                                }
                            }
                        }
                    }
                }
            }
            Agent::Omp => {
                for slug in self.children(&home.join("sessions")) {
                    for entry in self.children(&slug) {
                        if entry.is_dir() {
                            let parent = entry.with_extension("jsonl");
                            for f in self.children(&entry) {
                                take(self, f, false, Some(parent.clone()));
                            }
                        } else {
                            take(self, entry, true, None);
                        }
                    }
                }
            }
            Agent::Gemini => {}
        }
        out
    }
}

/// The default homes plus the ones seen in sessions.
pub fn homes(user: Option<&Path>, seen: &[(Agent, PathBuf)]) -> Vec<(Agent, PathBuf)> {
    let mut out: Vec<(Agent, PathBuf)> = Vec::new();
    if let Some(u) = user {
        for a in AGENTS {
            out.push((a, a.default_home(u)));
        }
    }
    for (a, p) in seen {
        if !out.contains(&(*a, p.clone())) {
            out.push((*a, p.clone()));
        }
    }
    out.retain(|(_, p)| p.is_dir());
    out
}

/// `SourceInfo.resume` (contracts/sources.md "Resume rules").
pub fn resume(
    agent: Agent,
    top_level: bool,
    id: Option<&str>,
    cwd: Option<&str>,
) -> Option<Resume> {
    let id = id?;
    let cwd = cwd?;
    // Never a flag: the id follows `--resume` / `resume` in the agent's argv.
    let valid = (1..=128).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !top_level || !valid || !Path::new(cwd).is_dir() {
        return None;
    }
    let argv = match agent {
        Agent::Claude => vec!["claude".into(), "--resume".into(), id.into()],
        Agent::Codex => vec!["codex".into(), "resume".into(), id.into()],
        Agent::Omp => vec!["omp".into(), "--resume".into(), id.into()],
        Agent::Gemini => return None,
    };
    Some(Resume {
        argv,
        cwd: cwd.to_owned(),
    })
}

/// Why Resume is unavailable (desktop/TUI tooltips).
pub fn no_resume_reason(top_level: bool) -> &'static str {
    if top_level {
        "cannot resume: folder no longer exists"
    } else {
        "cannot resume: sub-agent transcript"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_and_chunks_on_char_boundaries() {
        assert_eq!(cut("żółw", 3), "ż");
        let long = "ż".repeat(5000);
        let parts = chunks(&long);
        assert!(parts.iter().all(|p| p.len() <= CHUNK));
        assert_eq!(parts.concat(), long);
        assert_eq!(
            tool_call("bash", &serde_json::json!({"c": "ls"})),
            "bash {\"c\":\"ls\"}"
        );
        assert_eq!(
            tool_call("x", &serde_json::json!("y".repeat(5000))).len(),
            TOOL_CALL_MAX
        );
        assert_eq!(
            tool_result(
                &serde_json::json!([{"type": "text", "text": "a"}, {"type": "image"}, "b"])
            ),
            "a\nb"
        );
        assert_eq!(title("  hello\n  world  "), "hello world");
    }

    #[test]
    fn resume_rules() {
        let dir = std::env::temp_dir();
        let d = dir.to_str().unwrap();
        assert!(resume(Agent::Claude, true, Some("abc-1"), Some(d)).is_some());
        assert_eq!(
            resume(Agent::Omp, true, Some("x"), Some(d)).unwrap().argv,
            ["omp", "--resume", "x"]
        );
        assert!(resume(Agent::Claude, false, Some("abc"), Some(d)).is_none());
        assert!(resume(Agent::Claude, true, Some("a b;rm"), Some(d)).is_none());
        assert!(
            resume(
                Agent::Claude,
                true,
                Some("--dangerously-skip-permissions"),
                Some(d)
            )
            .is_none(),
            "an id never becomes a flag"
        );
        assert!(resume(Agent::Claude, true, Some("abc"), Some("/no/such/dir/019")).is_none());
        assert!(resume(Agent::Codex, true, None, Some(d)).is_none());
    }
}
