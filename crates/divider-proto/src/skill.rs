//! The agent manual (spec 004, contracts/skill.md): printed by
//! `divider --skill`, installed by `divider skill install`, and given to
//! Claude Code inside sessions as a session-only plugin. Lives here because
//! every client and the daemon share this crate.

/// The manual: what an agent reads once to use Divider.
pub const MANUAL: &str = include_str!("skill.md");

/// When an agent should load the skill (frontmatter `description`).
pub const DESCRIPTION: &str = "Run programs and helper agents in persistent Divider terminal \
    sessions: start (divider run), wait (divider wait), read (divider read), type (divider send). \
    Use when DIVIDER_SESSION is set, the user mentions Divider or dv, or to delegate work or get a \
    second opinion from another agent.";

/// `SKILL.md`: frontmatter, then the manual.
pub fn skill_md() -> String {
    format!("---\nname: divider\ndescription: \"{DESCRIPTION}\"\n---\n\n{MANUAL}")
}

/// `.claude-plugin/plugin.json` of the session-only Claude Code plugin.
pub fn plugin_json() -> String {
    serde_json::json!({
        "name": "divider",
        "description": "Divider session tools: run, wait for and read helper agents",
        "version": crate::VERSION,
        "author": {"name": "Divider"},
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_is_short_and_covers_the_contract() {
        assert!(MANUAL.len() < 8192, "{} bytes", MANUAL.len());
        for needle in [
            "divider run",
            "divider wait",
            "divider read",
            "divider send",
            "divider keys",
            "divider interrupt",
            "divider search",
            "divider history show",
            "One `divider wait` per tool call",
            "Never `sleep`",
            "<divider from=",
            "124",
        ] {
            assert!(MANUAL.contains(needle), "manual lacks {needle:?}");
        }
    }

    #[test]
    fn skill_md_has_valid_frontmatter() {
        let md = skill_md();
        let front = md
            .strip_prefix("---\n")
            .unwrap()
            .split("\n---\n")
            .next()
            .unwrap();
        let lines: Vec<&str> = front.lines().collect();
        assert_eq!(lines[0], "name: divider");
        let desc = lines[1].strip_prefix("description: \"").unwrap();
        assert!(desc.ends_with('"') && !desc[..desc.len() - 1].contains('"'));
        assert!(DESCRIPTION.len() <= 1024);
        assert!(md.ends_with(MANUAL));
    }
}
