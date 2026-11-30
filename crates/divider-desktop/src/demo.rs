//! The demo workspace (`--demo`, research R14): 30 realistic sessions across four hosts in every
//! state, and a canned terminal screen for each, so the owner can capture every key state on
//! Windows without any host. Nothing here touches the network.

use std::io;

use divider_client::{AgentState, BlockedKind};

use crate::roster::{Row, RowKey};
use crate::terminal::{ByteHandle, ByteSink, ByteSource, ExitStatus, Viewport};

const MINUTE: u64 = 60_000;

/// One fixture line: host, agent, project, state, detail, minutes ago.
struct Fixture {
    host: &'static str,
    agent: &'static str,
    project: &'static str,
    state: AgentState,
    message: Option<&'static str>,
    progress: Option<u8>,
    minutes: u64,
    exit: Option<Option<u32>>,
}

const fn f(
    host: &'static str,
    agent: &'static str,
    project: &'static str,
    state: AgentState,
    message: Option<&'static str>,
    minutes: u64,
) -> Fixture {
    Fixture {
        host,
        agent,
        project,
        state,
        message,
        progress: None,
        minutes,
        exit: None,
    }
}

use AgentState::{Blocked, Done, Error, Idle, Working};

const FIXTURES: [Fixture; 30] = [
    f(
        "vps",
        "claude",
        "api-server",
        Blocked,
        Some("Allow cargo test -p api-server?"),
        0,
    ),
    f(
        "vps",
        "codex",
        "docs-site",
        Blocked,
        Some("Which branch should I merge into?"),
        2,
    ),
    Fixture {
        progress: Some(46),
        ..f(
            "local",
            "omp",
            "divider-core",
            Working,
            Some("Running cargo test"),
            4,
        )
    },
    f(
        "build-box",
        "claude",
        "website",
        Working,
        Some("Editing 4 files"),
        9,
    ),
    f(
        "wsl:Ubuntu",
        "omp",
        "bench",
        Working,
        Some("Profiling scanner"),
        21,
    ),
    f(
        "vps",
        "claude",
        "migrations",
        Working,
        Some("Writing 0042_orders.sql"),
        33,
    ),
    f(
        "vps",
        "codex",
        "payments",
        Working,
        Some("Refactoring the refund flow"),
        12,
    ),
    f(
        "build-box",
        "opencode",
        "infra",
        Working,
        Some("terraform plan"),
        6,
    ),
    Fixture {
        progress: Some(72),
        ..f(
            "local",
            "claude",
            "mobile-app",
            Working,
            Some("Updating snapshots"),
            15,
        )
    },
    f(
        "vps",
        "omp",
        "search",
        Working,
        Some("Indexing 18k documents"),
        48,
    ),
    f(
        "wsl:Ubuntu",
        "gemini",
        "analytics",
        Working,
        Some("Reading 12 files"),
        3,
    ),
    f(
        "vps",
        "claude",
        "release-notes",
        Done,
        Some("Finished · 3 files changed"),
        1,
    ),
    Fixture {
        exit: Some(Some(1)),
        ..f("vps", "omp", "deploy", Error, Some("deploy.sh failed"), 40)
    },
    Fixture {
        exit: Some(Some(0)),
        ..f("build-box", "codex", "old-spike", Idle, None, 26 * 60)
    },
    f("local", "zsh", "~", Idle, None, 120),
    f(
        "vps",
        "claude",
        "auth-service",
        Idle,
        Some("Waiting for the next task"),
        55,
    ),
    f("vps", "bash", "~", Idle, None, 180),
    f("local", "claude", "design-tokens", Idle, None, 75),
    f("build-box", "codex", "cli", Idle, None, 300),
    f("local", "omp", "notes", Idle, None, 480),
    f("local", "pwsh", "~", Idle, None, 26),
    f("build-box", "claude", "scraper", Idle, None, 240),
    f("vps", "bash", "logs", Idle, None, 1200),
    f("local", "claude", "storybook", Idle, None, 600),
    f("build-box", "codex", "e2e-tests", Idle, None, 420),
    f("wsl:Ubuntu", "omp", "dotfiles", Idle, None, 2 * 1440),
    f("wsl:Ubuntu", "zsh", "~", Idle, None, 30),
    f("vps", "claude", "billing", Idle, None, 780),
    f("build-box", "bash", "backups", Idle, None, 1800),
    f("vps", "claude", "onboarding", Idle, None, 360),
];

/// The demo rows, ages relative to `now_ms`.
#[must_use]
pub fn rows(now_ms: u64) -> Vec<Row> {
    FIXTURES
        .iter()
        .zip(1_u64..)
        .map(|(fx, id)| {
            let label = crate::remote::host_label(fx.host);
            let cwd = if fx.project == "~" {
                "~".to_owned()
            } else {
                format!("~/code/{}", fx.project)
            };
            let mut row = Row::for_pane(id, fx.agent, "demo", 0);
            row.key = RowKey::Session {
                host: fx.host.to_owned(),
                id,
            };
            row.host = fx.host.to_owned();
            row.host_label = label;
            row.project = fx.project.to_owned();
            row.cwd = cwd;
            row.state = fx.state;
            row.kind = (fx.state == Blocked).then_some(if id == 1 {
                BlockedKind::Permission
            } else {
                BlockedKind::Question
            });
            row.message = fx.message.map(str::to_owned);
            row.progress = fx.progress;
            row.exited = fx.exit;
            row.changed_ms = now_ms.saturating_sub(fx.minutes * MINUTE);
            row.note = None;
            row
        })
        .collect()
}

/// The canned screen of `row` (ANSI), chosen by its state.
#[must_use]
pub fn screen(row: &Row) -> Vec<u8> {
    let host = if row.host == "local" {
        "me@desk"
    } else {
        "me@box"
    };
    let prompt = format!("\x1b[38;5;8m{host}\x1b[0m:\x1b[34m{}\x1b[0m$ ", row.cwd);
    let body = match row.state {
        _ if row.exited.is_some() && row.state != Error => {
            format!("{prompt}{} --resume\r\nSession ended.\r\n", row.agent)
        }
        Blocked if row.kind == Some(BlockedKind::Permission) => format!(
            "\x1b[1m●\x1b[0m Read src/routes/orders.rs (214 lines)\r\n\
             \x1b[90m  ⎿ Found 3 handlers without input validation\x1b[0m\r\n\
             \x1b[1m●\x1b[0m Update src/routes/orders.rs\r\n\
             \x1b[32m   42 +     validate(&body)?;\x1b[0m\r\n\
             \x1b[31m   43 -     let order = body.into_inner();\x1b[0m\r\n\
             \x1b[32m   43 +     let order = body.into_inner().normalize();\x1b[0m\r\n\r\n\
             \x1b[1m●\x1b[0m I'd like to run the test suite to confirm nothing else breaks.\r\n\r\n\
             \x1b[33m╭──────────────────────────────────────────────────────────╮\x1b[0m\r\n\
             \x1b[33m│\x1b[0m \x1b[1;33mBash command\x1b[0m                                             \x1b[33m│\x1b[0m\r\n\
             \x1b[33m│\x1b[0m   cargo test -p {}                              \x1b[33m│\x1b[0m\r\n\
             \x1b[33m│\x1b[0m                                                          \x1b[33m│\x1b[0m\r\n\
             \x1b[33m│\x1b[0m \x1b[1m❯ 1. Yes\x1b[0m                                                 \x1b[33m│\x1b[0m\r\n\
             \x1b[33m│\x1b[0m \x1b[90m  2. No, and tell Claude what to do differently\x1b[0m           \x1b[33m│\x1b[0m\r\n\
             \x1b[33m╰──────────────────────────────────────────────────────────╯\x1b[0m\r\n",
            row.project
        ),
        Blocked => format!(
            "\x1b[1m●\x1b[0m The docs build passes on both branches.\r\n\r\n\
             \x1b[1m●\x1b[0m {}\r\n\
             \x1b[90m  main · release/2.4 · next\x1b[0m\r\n\r\n\
             \x1b[36m›\x1b[0m ",
            row.message.as_deref().unwrap_or("What next?")
        ),
        Working => format!(
            "{prompt}cargo test --workspace\r\n\
             \x1b[32m   Compiling\x1b[0m {} v0.4.2\r\n\
             \x1b[32m    Finished\x1b[0m `test` profile [unoptimized] in 41.3s\r\n\
             \x1b[32m     Running\x1b[0m unittests src/lib.rs\r\n\
             test roster::tests::groups_follow_state ... \x1b[32mok\x1b[0m\r\n\
             test roster::tests::exited_rows_go_last ... \x1b[32mok\x1b[0m\r\n\
             test glass::tests::every_text_colour_passes ... \x1b[32mok\x1b[0m\r\n\
             test palette::tests::ansi_band ... \x1b[32mok\x1b[0m\r\n\
             test remote::tests::host_labels ... \x1b[33mignored\x1b[0m\r\n\
             \x1b[90m412/880 tests\x1b[0m\r\n",
            row.project
        ),
        Done => format!(
            "\x1b[1m●\x1b[0m Release notes drafted for 2.4.0.\r\n\
             \x1b[90m  ⎿ CHANGELOG.md, docs/release/2.4.md, README.md\x1b[0m\r\n\r\n\
             \x1b[32m✓\x1b[0m {}\r\n\r\n{prompt}",
            row.message.as_deref().unwrap_or("Finished")
        ),
        Error => format!(
            "{prompt}./deploy.sh production\r\n\
             → building image \x1b[90m(cache hit)\x1b[0m\r\n\
             → pushing registry.local/{}:2.4.0\r\n\
             \x1b[31merror:\x1b[0m health check failed after 3 attempts (503)\r\n\
             \x1b[31mdeploy.sh failed\x1b[0m with exit code 1\r\n{prompt}",
            row.project
        ),
        Idle | AgentState::Unknown => format!(
            "{prompt}git status --short\r\n\
             \x1b[32m M\x1b[0m src/main.rs\r\n\
             \x1b[31m??\x1b[0m notes.md\r\n{prompt}"
        ),
    };
    body.into_bytes()
}

/// A [`ByteSource`] showing a fixed screen and staying alive (no "process exited" pill).
pub struct ScreenSource {
    bytes: Vec<u8>,
}

impl ScreenSource {
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
}

struct ScreenHandle;

impl ByteSource for ScreenSource {
    fn start(
        self: Box<Self>,
        sink: ByteSink,
        _viewport: Viewport,
    ) -> io::Result<Box<dyn ByteHandle>> {
        sink.write(&self.bytes);
        Ok(Box::new(ScreenHandle))
    }
}

impl ByteHandle for ScreenHandle {
    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        // A demo screen does not react to typing.
        Ok(bytes.len())
    }

    fn resize(&self, _viewport: Viewport) -> io::Result<()> {
        Ok(())
    }

    fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        Ok(None)
    }

    fn close(&self) {}
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;
    use crate::roster::{Group, Mark, Roster};

    #[test]
    fn thirty_sessions_on_four_hosts_in_every_state() {
        let rows = rows(10 * 1440 * MINUTE);
        assert_eq!(rows.len(), 30);
        let keys: HashSet<_> = rows.iter().map(|r| r.key.clone()).collect();
        assert_eq!(keys.len(), 30, "unique keys");
        let mut per_host: HashMap<&str, usize> = HashMap::new();
        for row in &rows {
            *per_host.entry(row.host.as_str()).or_default() += 1;
        }
        assert_eq!(per_host.len(), 4);
        assert_eq!(per_host["local"], 7);
        assert_eq!(per_host["vps"], 12);
        assert_eq!(per_host["build-box"], 7);
        assert_eq!(per_host["wsl:Ubuntu"], 4);

        let roster = Roster::from_rows(rows.clone());
        let counts = roster.counts();
        assert_eq!(
            (counts.needs_you, counts.working, counts.done, counts.idle),
            (2, 9, 1, 18)
        );
        assert_eq!(roster.groups().len(), Group::ALL.len());
        let marks: HashSet<Mark> = rows.iter().map(Row::mark).collect();
        for mark in [
            Mark::Diamond,
            Mark::Arc,
            Mark::Check,
            Mark::Cross,
            Mark::Ring,
            Mark::DashedRing,
        ] {
            assert!(marks.contains(&mark), "{mark:?}");
        }
        assert_eq!(roster.window_title(), "(2) Divider — 2 need you");
        assert_eq!(
            roster.status_summary(),
            "4 hosts · 30 sessions · all hosts connected"
        );
    }

    #[test]
    fn the_permission_prompt_leads_and_every_row_has_a_screen() {
        let rows = rows(10 * 1440 * MINUTE);
        let roster = Roster::from_rows(rows.clone());
        let first = roster.groups()[0].1[0];
        assert_eq!(first.title(), "claude · api-server");
        assert_eq!(first.age(10 * 1440 * MINUTE), "now");
        for row in &rows {
            let screen = screen(row);
            assert!(!screen.is_empty());
            assert!(std::str::from_utf8(&screen).is_ok());
        }
        assert!(
            String::from_utf8(screen(first))
                .unwrap()
                .contains("Bash command")
        );
    }
}
