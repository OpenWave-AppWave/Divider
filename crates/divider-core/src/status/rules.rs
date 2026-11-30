//! Screen rules: inferred status for agents that send no OSC 7501
//! (contracts/screen-rules.md). Shipped rule sets are compiled in; files in
//! the owner's override directory replace them by agent id and are
//! re-read when they change (checked at most every 2 s, on use).

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use divider_proto::rpc::{AgentState, BlockedKind};
use serde::Deserialize;

use crate::log;

const SHIPPED: [(&str, &str); 2] = [
    ("gemini.toml", include_str!("rules/gemini.toml")),
    ("cursor.toml", include_str!("rules/cursor.toml")),
];
const CHECK_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Matcher {
    #[serde(default)]
    contains: Vec<String>,
    #[serde(default)]
    any: Vec<Matcher>,
}

/// All of `contains` appear, and one of `any` matches (if there are any).
fn matches(contains: &[String], any: &[Matcher], text: &str) -> bool {
    contains.iter().all(|s| text.contains(s.as_str()))
        && (any.is_empty() || any.iter().any(|m| matches(&m.contains, &m.any, text)))
}

fn lowercase(contains: &mut [String], any: &mut [Matcher]) {
    for s in contains {
        *s = s.to_lowercase();
    }
    for m in any {
        lowercase(&mut m.contains, &mut m.any);
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    state: AgentState,
    #[serde(default)]
    kind: Option<BlockedKind>,
    /// Bottom non-empty rows searched; 0 = the whole screen.
    #[serde(default)]
    lines: u16,
    #[serde(default)]
    contains: Vec<String>,
    #[serde(default)]
    any: Vec<Matcher>,
    #[serde(default)]
    title: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    agent: String,
    #[serde(default)]
    processes: Vec<String>,
    #[serde(default)]
    rule: Vec<Rule>,
}

/// The rules of one agent.
#[derive(Debug)]
pub struct RuleSet {
    pub agent: String,
    processes: Vec<String>,
    rules: Vec<Rule>,
}

impl RuleSet {
    pub fn parse(text: &str) -> Result<RuleSet, String> {
        let mut f: File = toml::from_str(text).map_err(|e| e.to_string())?;
        if f.agent.is_empty() || f.agent.len() > 32 {
            return Err("agent must have 1-32 characters".into());
        }
        if f.processes.is_empty() {
            f.processes.push(f.agent.clone());
        }
        for (i, r) in f.rule.iter_mut().enumerate() {
            if r.state == AgentState::Unknown {
                return Err(format!(
                    "rule {}: state must be idle, working, blocked, done or error",
                    i + 1
                ));
            }
            if r.kind.is_some() && r.state != AgentState::Blocked {
                return Err(format!(
                    "rule {}: kind only goes with state = \"blocked\"",
                    i + 1
                ));
            }
            lowercase(&mut r.contains, &mut r.any);
            for s in &mut r.title {
                *s = s.to_lowercase();
            }
        }
        Ok(RuleSet {
            agent: f.agent,
            processes: f.processes,
            rules: f.rule,
        })
    }

    /// The state the screen shows: the first matching rule, else idle.
    pub fn evaluate(&self, screen: &str, title: &str) -> (AgentState, Option<BlockedKind>) {
        let lower = screen.to_lowercase();
        let rows: Vec<&str> = lower.lines().filter(|l| !l.trim().is_empty()).collect();
        let title = title.to_lowercase();
        for r in &self.rules {
            if r.contains.is_empty() && r.any.is_empty() && r.title.is_empty() {
                continue;
            }
            let region = if r.lines == 0 {
                rows.join("\n")
            } else {
                rows[rows.len().saturating_sub(r.lines.into())..].join("\n")
            };
            if matches(&r.contains, &r.any, &region)
                && r.title.iter().all(|t| title.contains(t.as_str()))
            {
                return (r.state, r.kind);
            }
        }
        (AgentState::Idle, None)
    }

    fn selects(&self, process: &str) -> bool {
        self.agent == process || self.processes.iter().any(|p| p == process)
    }
}

/// Shipped rule sets, replaced or extended by the override directory.
pub struct Store {
    dir: Option<PathBuf>,
    sets: Vec<Arc<RuleSet>>,
    /// What the directory held at the last load: (file, mtime).
    seen: Vec<(PathBuf, Option<SystemTime>)>,
    checked: Option<Instant>,
}

impl Store {
    pub fn new(dir: Option<PathBuf>) -> Store {
        let mut s = Store {
            dir,
            sets: Vec::new(),
            seen: Vec::new(),
            checked: None,
        };
        s.load();
        s
    }

    /// The rule set for a process name, if any.
    pub fn lookup(&mut self, process: &str) -> Option<Arc<RuleSet>> {
        self.refresh();
        self.sets.iter().find(|s| s.selects(process)).cloned()
    }

    fn refresh(&mut self) {
        if self.checked.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
            return;
        }
        self.checked = Some(Instant::now());
        if self.listing() != self.seen {
            self.load();
        }
    }

    fn listing(&self) -> Vec<(PathBuf, Option<SystemTime>)> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .map(|p| {
                let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                (p, mtime)
            })
            .collect();
        files.sort();
        files
    }

    fn load(&mut self) {
        self.seen = self.listing();
        let mut sets: Vec<Arc<RuleSet>> = SHIPPED
            .iter()
            .map(|(name, text)| {
                Arc::new(RuleSet::parse(text).unwrap_or_else(|e| panic!("{name}: {e}")))
            })
            .collect();
        for (path, _) in &self.seen {
            match read(path) {
                Ok(set) => {
                    sets.retain(|s| s.agent != set.agent);
                    sets.insert(0, Arc::new(set));
                }
                Err(e) => log!("agent rules {} ignored: {e}", path.display()),
            }
        }
        self.sets = sets;
    }
}

fn read(path: &Path) -> Result<RuleSet, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    RuleSet::parse(&text)
}

/// `$XDG_CONFIG_HOME/divider/agent-detection` (default `~/.config/…`).
pub fn override_dir() -> Option<PathBuf> {
    crate::config_dir().map(|d| d.join("agent-detection"))
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store::new(override_dir())));

/// The daemon-wide rule set for a process name.
pub fn lookup(process: &str) -> Option<Arc<RuleSet>> {
    STORE.lock().expect("rules").lookup(process)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(agent: &str) -> Arc<RuleSet> {
        Store::new(None).lookup(agent).expect("shipped")
    }

    /// Annotated screens: (expected state, screen). Synthesized from Gemini
    /// CLI's UI strings (research.md "Recorded streams").
    fn gemini_screens() -> Vec<(AgentState, &'static str)> {
        vec![
            (
                AgentState::Idle,
                "\n ███ GEMINI\n\nTips for getting started:\n1. Ask questions, edit files, or run commands.\n\n╭──────────────────────────────────────────╮\n│ >   Type your message or @path/to/file   │\n╰──────────────────────────────────────────╯\n~/proj        no sandbox        gemini-2.5-pro (100% context left)",
            ),
            (
                AgentState::Working,
                "> list the files\n\n⠋ Counting electrons (esc to cancel, 2s)\n\n╭────────╮\n│ >      │\n╰────────╯",
            ),
            (
                AgentState::Working,
                "✦ I'll list the files.\n⠙ Reticulating splines (esc to cancel, 5s)\n",
            ),
            (
                AgentState::Blocked,
                "╭──────────────────────────────────────────╮\n│ ?  Shell ls -la                           │\n│ Allow execution of: 'ls'?                 │\n│ ● 1. Yes, allow once                      │\n│   2. Yes, allow always ...                │\n│   3. No, suggest changes (esc)            │\n╰──────────────────────────────────────────╯\n⠏ Waiting for user confirmation...",
            ),
            (
                AgentState::Blocked,
                "│ ?  Edit src/main.rs                       │\n│ Apply this change?                        │\n│ ● 1. Yes, allow once                      │",
            ),
            (
                AgentState::Working,
                "✓ Shell ls -la\n⠼ Thinking about it (esc to cancel, 9s)",
            ),
            (
                AgentState::Idle,
                "✦ Here are the files: a.txt b.txt\n\n╭────────────────────────────────────╮\n│ >   Type your message or @path/to/file │\n╰────────────────────────────────────╯",
            ),
            (
                AgentState::Working,
                "⠴ Considering alternatives (esc to cancel, 1s)",
            ),
            (
                AgentState::Blocked,
                "│ Do you want to proceed?\n│ ● 1. Yes\n│   2. No (esc)",
            ),
            (AgentState::Idle, "> \n~/proj  gemini-2.5-flash"),
        ]
    }

    #[test]
    fn shipped_rules_parse_and_select_by_process() {
        let mut s = Store::new(None);
        assert_eq!(s.lookup("gemini").unwrap().agent, "gemini");
        assert_eq!(s.lookup("gemini-cli").unwrap().agent, "gemini");
        assert_eq!(s.lookup("cursor-agent").unwrap().agent, "cursor");
        assert!(s.lookup("claude").is_none());
    }

    #[test]
    fn gemini_screens_match_the_annotations() {
        let rules = shipped("gemini");
        let screens = gemini_screens();
        let right = screens
            .iter()
            .filter(|(want, screen)| rules.evaluate(screen, "").0 == *want)
            .count();
        // SC-005: at least 90 % of transitions.
        assert!(right * 10 >= screens.len() * 9, "{right}/{}", screens.len());
        assert_eq!(
            rules.evaluate(screens[3].1, ""),
            (AgentState::Blocked, Some(BlockedKind::Permission))
        );
    }

    #[test]
    fn cursor_screens() {
        let rules = shipped("cursor");
        assert_eq!(
            rules
                .evaluate(
                    "  Run this command?\n  $ npm test\n  Run (once) (y)   Skip (esc or n)",
                    ""
                )
                .0,
            AgentState::Blocked
        );
        assert_eq!(
            rules.evaluate("⬢ Generating\n\n  ctrl+c to stop", "").0,
            AgentState::Working
        );
        assert_eq!(rules.evaluate("→ Add a follow-up", "").0, AgentState::Idle);
        // `lines` limits the region to the bottom rows.
        let old = format!("ctrl+c to stop\n{}", "x\n".repeat(10));
        assert_eq!(rules.evaluate(&old, "").0, AgentState::Idle);
    }

    #[test]
    fn invalid_rules_are_rejected() {
        for bad in [
            "agent = \"x\"\n[[rule]]\nstate = \"unknown\"\ncontains = [\"a\"]",
            "agent = \"x\"\n[[rule]]\nstate = \"working\"\nkind = \"auth\"\ncontains = [\"a\"]",
            "agent = \"x\"\n[[rule]]\nstate = \"working\"\nregex = \"a\"",
            "agent = \"\"",
            "processes = []",
        ] {
            assert!(RuleSet::parse(bad).is_err(), "{bad}");
        }
        let empty = RuleSet::parse("agent = \"x\"\n[[rule]]\nstate = \"working\"").unwrap();
        assert_eq!(
            empty.evaluate("anything", "").0,
            AgentState::Idle,
            "an empty rule never matches"
        );
        let titled =
            RuleSet::parse("agent = \"x\"\n[[rule]]\nstate = \"working\"\ntitle = [\"Busy\"]")
                .unwrap();
        assert_eq!(titled.evaluate("", "✳ busy now").0, AgentState::Working);
    }

    #[test]
    fn overrides_replace_shipped_rules_and_reload_without_restart() {
        let dir = std::env::temp_dir().join(format!("divider-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Store::new(Some(dir.clone()));
        assert_eq!(
            s.lookup("gemini").unwrap().evaluate("esc to cancel", "").0,
            AgentState::Working
        );
        std::fs::write(
            dir.join("gemini.toml"),
            "agent = \"gemini\"\n[[rule]]\nstate = \"error\"\ncontains = [\"quota exceeded\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("broken.toml"), "agent = ").unwrap();
        s.checked = None; // skip the 2 s wait
        let g = s.lookup("gemini").unwrap();
        assert_eq!(g.evaluate("Quota exceeded", "").0, AgentState::Error);
        assert_eq!(
            g.evaluate("esc to cancel", "").0,
            AgentState::Idle,
            "replaced, not merged"
        );
        assert!(
            s.lookup("cursor-agent").is_some(),
            "other shipped sets stay"
        );
        std::fs::remove_file(dir.join("gemini.toml")).unwrap();
        s.checked = None;
        assert_eq!(
            s.lookup("gemini").unwrap().evaluate("esc to cancel", "").0,
            AgentState::Working
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
