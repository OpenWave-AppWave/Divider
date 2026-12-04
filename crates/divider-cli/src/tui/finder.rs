//! `^B f`: find a file and open it in the host's `$EDITOR` (spec 015
//! contracts/tui.md). Quick open runs on the daemon (`fs.find` over the
//! active space's project, else the home); Enter starts the editor as a new
//! session tab where the files are.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use divider_client::{CreateParams, Error, FindResult, FsInfo, HostPlatform};

use super::app::{App, Mode, Msg, Target};

pub const OLDER: &str = "This host runs an older Divider without file features.";
/// Result rows.
pub const LIMIT: u16 = 20;
/// While the index is being built the query runs again this often.
const REPEAT: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub struct Finder {
    pub root: Option<String>,
    pub home: Option<String>,
    pub platform: Option<HostPlatform>,
    pub query: String,
    pub result: FindResult,
    pub cursor: usize,
    /// Requests sent, and the newest whose answer is shown.
    pub sent: u64,
    pub shown: u64,
    /// Shown instead of results (an older daemon, not connected).
    pub problem: Option<String>,
    pub repeat_at: Option<Instant>,
}

/// The editor command for `path` on a host of `platform` (research R15).
pub fn editor_command(platform: HostPlatform, path: &str) -> Vec<String> {
    match platform {
        HostPlatform::Unix => vec![
            "sh".into(),
            "-c".into(),
            "exec \"${VISUAL:-${EDITOR:-vi}}\" \"$1\"".into(),
            "divider-edit".into(),
            path.into(),
        ],
        HostPlatform::Windows => vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-Command".into(),
            "& { param($p) if ($env:EDITOR) { & $env:EDITOR $p } elseif (Get-Command edit -ErrorAction SilentlyContinue) { edit $p } else { notepad $p } }".into(),
            path.into(),
        ],
    }
}

/// `root` with the home shortened to `~`.
pub fn short_root(root: &str, home: Option<&str>) -> String {
    match home.and_then(|h| root.strip_prefix(h)) {
        Some("") => "~".into(),
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => root.to_owned(),
    }
}

/// A space key usable as a root on the host: a host path or `~…` (remote
/// helpers' spaces are `host:path`).
fn as_root(project: &str) -> Option<String> {
    let b = project.as_bytes();
    let windows =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    (project.starts_with('/') || project.starts_with('~') || project.starts_with("\\\\") || windows)
        .then(|| project.to_owned())
}

/// The footer: `indexing… 12,345 files` or `<matched> of <indexed> files`.
pub fn footer(r: &FindResult) -> String {
    let n = |v: u32| {
        let s = v.to_string();
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    };
    if !r.complete {
        return format!("indexing… {} files", n(r.indexed));
    }
    let capped = if r.capped {
        " · capped at 300,000"
    } else {
        ""
    };
    format!("{} of {} files{capped}", n(r.matched), n(r.indexed))
}

impl App {
    pub(super) fn open_finder(&mut self) {
        let root = self.layout.space().and_then(|s| as_root(&s.project));
        let mut f = Finder {
            root,
            ..Default::default()
        };
        match self.client.clone() {
            None => f.problem = Some("not connected yet".into()),
            Some(c) if !c.has_files() => f.problem = Some(OLDER.into()),
            Some(c) => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(Msg::FinderInfo(c.fs_info().await));
                });
            }
        }
        self.mode = Mode::Finder(f);
    }

    pub(super) fn on_finder_info(&mut self, r: Result<FsInfo, Error>) {
        let Mode::Finder(f) = &mut self.mode else {
            return;
        };
        match r {
            Ok(info) => {
                f.platform = Some(info.platform);
                f.root.get_or_insert_with(|| info.home.clone());
                f.home = Some(info.home);
                self.ask_finder();
            }
            Err(e) => f.problem = Some(format!("cannot read the host's files: {e}")),
        }
    }

    /// `fs.find` for the current query (answers out of order are dropped).
    fn ask_finder(&mut self) {
        let Mode::Finder(f) = &mut self.mode else {
            return;
        };
        let (Some(root), Some(client)) = (f.root.clone(), self.client.clone()) else {
            return;
        };
        f.sent += 1;
        f.repeat_at = None;
        let (seq, query, tx) = (f.sent, f.query.clone(), self.tx.clone());
        tokio::spawn(async move {
            let result = client.fs_find(&root, &query, LIMIT).await;
            let _ = tx.send(Msg::Found { seq, result });
        });
    }

    pub(super) fn on_found(&mut self, seq: u64, result: Result<FindResult, Error>) {
        let Mode::Finder(f) = &mut self.mode else {
            return;
        };
        if seq < f.shown {
            return;
        }
        match result {
            Ok(r) => {
                f.shown = seq;
                f.repeat_at = (!r.complete && seq == f.sent).then(|| Instant::now() + REPEAT);
                f.cursor = f.cursor.min(r.items.len().saturating_sub(1));
                f.result = r;
            }
            Err(e) => self.note(format!("find failed: {e}")),
        }
    }

    /// When the open finder repeats its query next.
    pub(super) fn finder_deadline(&self) -> Option<Instant> {
        match &self.mode {
            Mode::Finder(f) => f.repeat_at,
            _ => None,
        }
    }

    pub(super) fn finder_tick(&mut self, now: Instant) {
        if self.finder_deadline().is_some_and(|t| now >= t) {
            self.ask_finder();
        }
    }

    pub(super) fn finder_key(&mut self, mut f: Finder, ev: &KeyEvent) {
        if f.problem.is_some() {
            return; // any key closes
        }
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
        let rows = f.result.items.len();
        let mut changed = false;
        match ev.code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                if let Some(item) = f.result.items.get(f.cursor).cloned() {
                    return self.open_in_editor(&f, &item.path, &item.rel);
                }
            }
            KeyCode::Up => f.cursor = f.cursor.saturating_sub(1),
            KeyCode::Char('p') if ctrl => f.cursor = f.cursor.saturating_sub(1),
            KeyCode::Down => f.cursor = (f.cursor + 1).min(rows.saturating_sub(1)),
            KeyCode::Char('n') if ctrl => f.cursor = (f.cursor + 1).min(rows.saturating_sub(1)),
            KeyCode::Backspace => {
                changed = f.query.pop().is_some();
            }
            KeyCode::Char(c) if !ctrl && !ev.modifiers.contains(KeyModifiers::ALT) => {
                f.query.push(c);
                changed = true;
            }
            _ => {}
        }
        if changed {
            f.cursor = 0;
        }
        self.mode = Mode::Finder(f);
        if changed {
            self.ask_finder();
        }
    }

    /// A new tab running the host's editor on `path`, in the root.
    fn open_in_editor(&mut self, f: &Finder, path: &str, rel: &str) {
        let Some(client) = self.client.clone() else {
            return self.note("not connected yet");
        };
        let platform = f.platform.unwrap_or(HostPlatform::Unix);
        let name = rel.rsplit(['/', '\\']).next().unwrap_or(rel).to_owned();
        let params = CreateParams {
            name: Some(name),
            command: editor_command(platform, path),
            cwd: f.root.clone(),
            cols: self.geo.main.width.saturating_sub(2).max(10),
            rows: self.geo.main.height.saturating_sub(2).max(3),
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            // The file's name, unless a session has it already.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_commands_per_platform() {
        let u = editor_command(HostPlatform::Unix, "/p/a b.rs");
        assert_eq!(u[0], "sh");
        assert_eq!(u[3..], ["divider-edit", "/p/a b.rs"]);
        let w = editor_command(HostPlatform::Windows, "C:\\p\\a.rs");
        assert_eq!(w[..3], ["powershell", "-NoProfile", "-Command"]);
        assert!(w[3].contains("notepad"));
        assert_eq!(w[4], "C:\\p\\a.rs");
    }

    #[test]
    fn roots_and_footer() {
        assert_eq!(short_root("/home/kc/proj", Some("/home/kc")), "~/proj");
        assert_eq!(short_root("/home/kc", Some("/home/kc")), "~");
        assert_eq!(short_root("/home/kcx", Some("/home/kc")), "/home/kcx");
        assert_eq!(as_root("gpu:/data"), None);
        assert_eq!(as_root("/src").as_deref(), Some("/src"));
        assert_eq!(as_root("C:\\x").as_deref(), Some("C:\\x"));
        let mut r = FindResult {
            indexed: 12345,
            ..Default::default()
        };
        assert_eq!(footer(&r), "indexing… 12,345 files");
        r.complete = true;
        r.matched = 7;
        r.capped = true;
        assert_eq!(footer(&r), "7 of 12,345 files · capped at 300,000");
    }
}
