//! A task being prepared from an issue before `task.create` (spec 020
//! contracts/desktop.md "New task from issue", contracts/tui.md "Task
//! form"): defaults from the account and `trackers.toml`, the prompt's
//! branch line following the branch while the owner has not edited it, the
//! notes shown above the prompt and the reason a start is not possible yet.
//! Shared by the desktop dialog and the TUI form; no UI in here.

use divider_proto::rpc::Grant;
use divider_proto::task::{
    PromptNotes, TaskCreate, Tracker, TrackerAuth, TrackerIssueResult, WriteBackSettings,
};
use divider_tracker::prompt::replace_branch_line;

use crate::trackers::{Account, Trackers};

/// Settle times the pickers offer (minutes).
pub const SETTLE_CHOICES: [u32; 5] = [0, 1, 5, 15, 60];

/// One shell string with spaces or shell syntax runs through `sh -c`
/// (the spec 004 rule for agent commands).
pub fn agent_argv(command: &str) -> Vec<String> {
    const SHELL: &str = "|&;<>()$`\"'*?[]#~=%";
    let command = command.trim();
    if command.is_empty() {
        return Vec::new();
    }
    if command
        .chars()
        .any(|c| c.is_whitespace() || SHELL.contains(c))
    {
        vec!["sh".into(), "-c".into(), command.to_owned()]
    } else {
        vec![command.to_owned()]
    }
}

/// The notes above the prompt (contracts/prompt.md T-EXTERNAL, T-INVISIBLE,
/// T-HTML, T-CUT): the first line always, the others when they apply.
pub fn notes(tracker: Tracker, host: &str, n: &PromptNotes) -> Vec<String> {
    let mut out = vec![format!(
        "This text comes from {} and was written by other people. The agent will act on it with full permissions on {host}. Read it before you start.",
        tracker.label()
    )];
    if n.removed_invisible > 0 {
        out.push(format!(
            "Removed {} invisible characters from the issue.",
            n.removed_invisible
        ));
    }
    if n.html_comments > 0 {
        out.push(format!(
            "The issue contains {} HTML comments, hidden on GitHub but visible to the agent.",
            n.html_comments
        ));
    }
    if n.dropped_comments > 0 || n.description_cut {
        let mut parts = Vec::new();
        if n.dropped_comments > 0 {
            parts.push(format!("{} older comments", n.dropped_comments));
        }
        if n.description_cut {
            parts.push("the end of the description".into());
        }
        out.push(format!(
            "The prompt was shortened: {} were left out.",
            parts.join(" and ")
        ));
    }
    out
}

/// Milliseconds since the epoch of a tracker timestamp: GitHub's
/// `2024-01-15T10:30:00Z`, Jira's `2024-01-15T10:30:00.000+0100` (offsets
/// with or without a colon). `None` for anything else.
pub fn updated_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = s.get(r)?;
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())
            .flatten()
    };
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut i = 19;
    let mut millis = 0;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let frac = s.get(start..i.min(start + 3))?;
        millis = format!("{frac:0<3}").parse::<i64>().ok()?;
    }
    let offset_min = match b.get(i) {
        Some(b'Z') if i + 1 == b.len() => 0,
        Some(&sign @ (b'+' | b'-')) => {
            let rest = s.get(i + 1..)?.replace(':', "");
            if rest.len() != 4 || !rest.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let v = rest[..2].parse::<i64>().ok()? * 60 + rest[2..].parse::<i64>().ok()?;
            if sign == b'+' { v } else { -v }
        }
        _ => return None,
    };
    // Days from 1970-01-01 (Howard Hinnant's civil algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hh * 3600 + mm * 60 + ss - offset_min * 60;
    u64::try_from(secs * 1000 + millis).ok()
}

/// Everything `task.create` needs except the credentials and the size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub issue: TrackerIssueResult,
    /// The account's name in `trackers.toml`.
    pub account: String,
    /// The repository folder on the host.
    pub repo: String,
    pub branch: String,
    /// Empty = the repository's current branch.
    pub base: String,
    pub worktree: bool,
    pub agent: String,
    pub write_back: bool,
    pub start_status: Option<String>,
    pub finish_status: Option<String>,
    pub settle_minutes: u32,
    /// Picked vault key names.
    pub keys: Vec<String>,
    pub prompt: String,
    /// The branch the prompt's branch line names now (`None`: "Work in
    /// this folder."); `None` with `line_kept == false` once the owner
    /// edited that line away.
    prompt_branch: Option<String>,
    line_kept: bool,
}

impl Draft {
    /// A draft for `issue` with `account`'s and `trackers`' defaults.
    pub fn new(
        trackers: &Trackers,
        account: Account<'_>,
        issue: TrackerIssueResult,
        repo: String,
    ) -> Draft {
        let (start_status, finish_status) = match account {
            Account::Jira(j) => (j.start_status.clone(), j.finish_status.clone()),
            Account::GitHub(_) => (None, None),
        };
        let mut d = Draft {
            account: account.name().to_owned(),
            repo,
            branch: issue.branch.clone(),
            base: String::new(),
            worktree: true,
            agent: trackers.task.agent().to_owned(),
            write_back: account.write_back(),
            start_status,
            finish_status,
            settle_minutes: trackers.task.settle_minutes,
            keys: Vec::new(),
            prompt: issue.prompt.clone(),
            prompt_branch: Some(issue.branch.clone()),
            line_kept: true,
            issue,
        };
        d.set_worktree(trackers.task.worktree);
        d
    }

    pub fn tracker(&self) -> Tracker {
        self.issue.issue.issue.tracker
    }

    /// The issue's transitions (Jira; empty for GitHub).
    pub fn transitions(&self) -> &[String] {
        &self.issue.issue.transitions
    }

    /// The prompt as generated for the current branch and worktree choice.
    pub fn generated(&self) -> String {
        replace_branch_line(
            &self.issue.prompt,
            Some(&self.issue.branch),
            self.worktree.then_some(self.branch.as_str()),
        )
        .unwrap_or_else(|| self.issue.prompt.clone())
    }

    fn rewrite_line(&mut self) {
        if !self.line_kept {
            return;
        }
        let new = self.worktree.then(|| self.branch.clone());
        match replace_branch_line(&self.prompt, self.prompt_branch.as_deref(), new.as_deref()) {
            Some(p) => {
                self.prompt = p;
                self.prompt_branch = new;
            }
            None => self.line_kept = false,
        }
    }

    /// Changes the branch; the prompt's branch line follows unless the
    /// owner edited it.
    pub fn set_branch(&mut self, branch: String) {
        self.branch = branch.trim().to_owned();
        self.rewrite_line();
    }

    pub fn set_worktree(&mut self, on: bool) {
        self.worktree = on;
        self.rewrite_line();
    }

    /// The owner's own prompt text; the branch line keeps following only
    /// while it is still there unchanged.
    pub fn set_prompt(&mut self, prompt: String) {
        self.prompt = prompt;
        let line = format!(
            "\n{}\n",
            divider_tracker::prompt::branch_line(self.prompt_branch.as_deref())
        );
        self.line_kept = self.line_kept && self.prompt.contains(&line);
    }

    /// "Reset to generated".
    pub fn reset_prompt(&mut self) {
        self.prompt = self.generated();
        self.prompt_branch = self.worktree.then(|| self.branch.clone());
        self.line_kept = true;
    }

    /// The prompt differs from the generated one.
    pub fn prompt_edited(&self) -> bool {
        self.prompt != self.generated()
    }

    /// The next finish status: `None`, then each transition (Jira).
    pub fn cycle_finish(&mut self) {
        let t = self.transitions();
        self.finish_status = match &self.finish_status {
            None => t.first().cloned(),
            Some(cur) => t
                .iter()
                .position(|x| x == cur)
                .and_then(|i| t.get(i + 1))
                .cloned(),
        };
    }

    /// Why the task cannot start yet (the start button's tooltip).
    pub fn problem(&self) -> Option<&'static str> {
        if self.repo.trim().is_empty() {
            Some("Choose the repository")
        } else if self.worktree && self.branch.trim().is_empty() {
            Some("Give the branch a name")
        } else if self.worktree && self.branch.chars().any(char::is_whitespace) {
            Some("Branch names cannot contain spaces")
        } else if agent_argv(&self.agent).is_empty() {
            Some("Choose the agent")
        } else if self.prompt.trim().is_empty() {
            Some("The prompt is empty")
        } else if self.settle_minutes > 1440 {
            Some("Settle time is 0-1440 minutes")
        } else {
            None
        }
    }

    pub fn settings(&self) -> WriteBackSettings {
        let jira = self.tracker() == Tracker::Jira;
        WriteBackSettings {
            enabled: self.write_back,
            comment: true,
            start_status: self.start_status.clone().filter(|_| jira),
            finish_status: self.finish_status.clone().filter(|_| jira),
            settle_secs: self.settle_minutes * 60,
        }
    }

    /// The `task.create` parameters.
    pub fn create(
        &self,
        grants: Vec<Grant>,
        auth: Option<TrackerAuth>,
        cols: u16,
        rows: u16,
    ) -> TaskCreate {
        let base = self.base.trim();
        TaskCreate {
            issue: self.issue.issue.issue.clone(),
            title: self.issue.issue.title.clone(),
            repo: self.repo.trim().to_owned(),
            base: (!base.is_empty()).then(|| base.to_owned()),
            worktree: self.worktree,
            branch: self.worktree.then(|| self.branch.clone()),
            agent: agent_argv(&self.agent),
            prompt: self.prompt.clone(),
            grants,
            write_back: self.settings(),
            auth: auth.filter(|_| self.write_back),
            cols,
            rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issue(tracker: &str, transitions: &[&str]) -> TrackerIssueResult {
        serde_json::from_value(json!({
            "issue": {
                "ref": {"tracker": tracker, "account": "jira:acme.atlassian.net",
                    "key": "PROJ-1", "url": "https://acme.atlassian.net/browse/PROJ-1"},
                "title": "Fix login", "status": "To Do", "description": "",
                "comments": [], "comments_total": 0, "attachments": [],
                "transitions": transitions,
            },
            "prompt": "Intro\nWork in this folder on branch PROJ-1-fix-login. Commit your work there.\nBody\n",
            "notes": {"removed_invisible": 0, "html_comments": 0, "dropped_comments": 0,
                "description_cut": false},
            "branch": "PROJ-1-fix-login",
        }))
        .unwrap()
    }

    const FILE: &str = "[task]\nagent = \"claude --model x\"\nworktree = true\nsettle_minutes = 15\n[[jira]]\nname = \"acme\"\nsite = \"acme.atlassian.net\"\nemail = \"a@b.c\"\nvault_item = \"i1\"\nfinish_status = \"In Review\"\n";

    fn draft(transitions: &[&str]) -> Draft {
        let t = Trackers::parse(FILE).unwrap();
        let a = t.by_name("acme").unwrap();
        Draft::new(&t, a, issue("jira", transitions), "/src/shop".into())
    }

    #[test]
    fn defaults_come_from_the_account_and_the_file() {
        let d = draft(&["In Review", "Done"]);
        assert_eq!(d.branch, "PROJ-1-fix-login");
        assert!(d.worktree && d.write_back);
        assert_eq!(d.finish_status.as_deref(), Some("In Review"));
        assert_eq!(d.settle_minutes, 15);
        let c = d.create(Vec::new(), None, 100, 30);
        assert_eq!(c.agent, ["sh", "-c", "claude --model x"]);
        assert_eq!(c.write_back.settle_secs, 900);
        assert_eq!(c.branch.as_deref(), Some("PROJ-1-fix-login"));
        assert_eq!(c.base, None);
        assert_eq!(d.problem(), None);
    }

    #[test]
    fn the_branch_line_follows_until_the_owner_edits_it() {
        let mut d = draft(&[]);
        d.set_branch("PROJ-1-other".into());
        assert!(d.prompt.contains("on branch PROJ-1-other."));
        d.set_worktree(false);
        assert!(d.prompt.contains("\nWork in this folder.\n"));
        assert_eq!(d.create(Vec::new(), None, 1, 1).branch, None);
        d.set_worktree(true);
        assert!(d.prompt.contains("on branch PROJ-1-other."));
        assert!(!d.prompt_edited());
        // The owner rewrites the line: later branch changes leave it alone.
        d.set_prompt(d.prompt.replace("on branch PROJ-1-other", "on my branch"));
        d.set_branch("PROJ-1-third".into());
        assert!(d.prompt.contains("on my branch"));
        assert!(!d.prompt.contains("PROJ-1-third"));
        // An edit elsewhere keeps the line following.
        d.reset_prompt();
        d.set_prompt(d.prompt.replace("Body", "Body, and tests"));
        d.set_branch("PROJ-1-fourth".into());
        assert!(d.prompt.contains("on branch PROJ-1-fourth.") && d.prompt.contains("and tests"));
        assert!(d.prompt_edited());
    }

    #[test]
    fn finish_cycles_through_none_and_the_transitions() {
        let mut d = draft(&["In Review", "Done"]);
        d.cycle_finish();
        assert_eq!(d.finish_status.as_deref(), Some("Done"));
        d.cycle_finish();
        assert_eq!(d.finish_status, None);
        d.cycle_finish();
        assert_eq!(d.finish_status.as_deref(), Some("In Review"));
    }

    #[test]
    fn problems_name_the_missing_field() {
        let mut d = draft(&[]);
        d.set_branch(String::new());
        assert_eq!(d.problem(), Some("Give the branch a name"));
        d.set_worktree(false);
        assert_eq!(d.problem(), None);
        d.agent = "  ".into();
        assert_eq!(d.problem(), Some("Choose the agent"));
        d.agent = "claude".into();
        d.set_prompt(" \n".into());
        assert_eq!(d.problem(), Some("The prompt is empty"));
    }

    #[test]
    fn write_back_off_sends_no_credential_and_github_has_no_statuses() {
        let t = Trackers::parse("[[github]]\nname = \"gh\"\ntoken = \"gh\"\nwrite_back = false\n")
            .unwrap();
        let mut d = Draft::new(
            &t,
            t.by_name("gh").unwrap(),
            issue("github", &[]),
            "/r".into(),
        );
        d.finish_status = Some("Done".into());
        let c = d.create(
            Vec::new(),
            Some(TrackerAuth::Gh {
                account: "github.com".into(),
            }),
            1,
            1,
        );
        assert!(c.auth.is_none() && !c.write_back.enabled);
        assert_eq!(c.write_back.finish_status, None);
        assert_eq!(agent_argv("claude"), ["claude"]);
    }

    #[test]
    fn notes_list_what_applies() {
        let n = PromptNotes {
            removed_invisible: 3,
            html_comments: 1,
            dropped_comments: 2,
            description_cut: true,
        };
        let lines = notes(Tracker::Github, "vps", &n);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("This text comes from GitHub"));
        assert!(lines[3].contains("2 older comments and the end of the description"));
        assert_eq!(
            notes(Tracker::Jira, "vps", &PromptNotes::default()).len(),
            1
        );
    }

    #[test]
    fn tracker_timestamps() {
        assert_eq!(updated_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(updated_ms("2024-01-15T10:30:00Z"), Some(1_705_314_600_000));
        assert_eq!(
            updated_ms("2024-01-15T11:30:00.250+0100"),
            Some(1_705_314_600_250)
        );
        assert_eq!(
            updated_ms("2024-01-15T05:30:00-05:00"),
            Some(1_705_314_600_000)
        );
        for bad in [
            "",
            "2024-01-15",
            "2024-13-01T00:00:00Z",
            "2024-01-15T10:30:00",
            "x",
        ] {
            assert_eq!(updated_ms(bad), None, "{bad}");
        }
    }
}
