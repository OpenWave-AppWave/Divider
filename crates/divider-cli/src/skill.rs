//! `divider skill install` (contracts/skill.md): the agent manual as a
//! `SKILL.md` for Claude Code and `~/.agents` (Codex, omp), or a short
//! AGENTS.md section pointing to `divider --skill`. Idempotent.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use divider_client::skill;
use serde_json::json;

use crate::agent::{exit, fail, json_out};

#[derive(Subcommand, Debug)]
pub enum Action {
    /// Install the manual for agents (no flag: Claude Code and ~/.agents for Codex and omp)
    Install {
        /// ~/.claude/skills/divider/SKILL.md
        #[arg(long)]
        claude: bool,
        /// ~/.agents/skills/divider/SKILL.md
        #[arg(long)]
        codex: bool,
        /// ~/.agents/skills/divider/SKILL.md (omp reads it too)
        #[arg(long)]
        omp: bool,
        /// A section in FILE pointing to `divider --skill` (default ./AGENTS.md)
        #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = "AGENTS.md")]
        agents_md: Option<PathBuf>,
    },
}

const START: &str = "<!-- divider:start -->";
const END: &str = "<!-- divider:end -->";
const SECTION: &str = "## Divider\n\n\
    This project is worked on inside Divider sessions. Before delegating work to another agent or\n\
    running long programs, run `divider --skill` once to learn `divider run`, `wait`, `read` and\n\
    `send`.\n";

pub fn run(action: &Action) -> ExitCode {
    let Action::Install {
        claude,
        codex,
        omp,
        agents_md,
    } = action;
    let Some(home) = home() else {
        return fail(exit::ERROR, "HOME is not set");
    };
    let all = !claude && !codex && !omp && agents_md.is_none();
    let mut done = Vec::new();
    let md = skill::skill_md();
    let mut targets = Vec::new();
    if *claude || all {
        targets.push(home.join(".claude/skills/divider/SKILL.md"));
    }
    if *codex || *omp || all {
        targets.push(home.join(".agents/skills/divider/SKILL.md"));
    }
    for path in targets {
        match write_if_changed(&path, &md) {
            Ok(status) => done.push((path, status)),
            Err(e) => return fail(exit::ERROR, &format!("{}: {e}", path.display())),
        }
    }
    if let Some(file) = agents_md {
        let old = std::fs::read_to_string(file).unwrap_or_default();
        match write_if_changed(file, &with_section(&old)) {
            Ok(status) => done.push((file.clone(), status)),
            Err(e) => return fail(exit::ERROR, &format!("{}: {e}", file.display())),
        }
    }
    if json_out() {
        let list: Vec<_> = done
            .iter()
            .map(|(p, s)| json!({"path": p.display().to_string(), "status": s}))
            .collect();
        println!("{}", serde_json::Value::Array(list));
    } else {
        for (path, status) in &done {
            println!("{status} {}", path.display());
        }
    }
    ExitCode::SUCCESS
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Writes `content` unless the file already holds it (temp file + rename;
/// a symlinked skill directory is written through).
fn write_if_changed(path: &Path, content: &str) -> std::io::Result<&'static str> {
    let old = std::fs::read_to_string(path).ok();
    if old.as_deref() == Some(content) {
        return Ok("up to date");
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)?;
    Ok(if old.is_some() {
        "updated"
    } else {
        "installed"
    })
}

/// `text` with the Divider section added or replaced.
fn with_section(text: &str) -> String {
    let block = format!("{START}\n{SECTION}{END}\n");
    if let (Some(s), Some(e)) = (text.find(START), text.find(END))
        && s < e
    {
        let after = &text[e + END.len()..];
        return format!(
            "{}{block}{}",
            &text[..s],
            after.strip_prefix('\n').unwrap_or(after)
        );
    }
    match text {
        "" => block,
        t if t.ends_with("\n\n") => format!("{t}{block}"),
        t if t.ends_with('\n') => format!("{t}\n{block}"),
        t => format!("{t}\n\n{block}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_md_section_is_added_once_and_replaced() {
        let once = with_section("# Project\n");
        assert!(once.starts_with("# Project\n\n<!-- divider:start -->\n## Divider"));
        assert_eq!(with_section(&once), once, "idempotent");
        let stale = once.replace("Before delegating", "OLD");
        assert_eq!(with_section(&stale), once);
        let around = format!("{once}\n## Other\n");
        assert_eq!(with_section(&around), around);
        assert_eq!(with_section("").matches(START).count(), 1);
    }

    #[test]
    fn install_writes_once_then_reports_up_to_date() {
        let dir = std::env::temp_dir().join(format!("divider-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("a/b/SKILL.md");
        assert_eq!(write_if_changed(&path, "x").unwrap(), "installed");
        assert_eq!(write_if_changed(&path, "x").unwrap(), "up to date");
        assert_eq!(write_if_changed(&path, "y").unwrap(), "updated");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "y");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
