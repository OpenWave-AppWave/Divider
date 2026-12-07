//! Tasks from tracker issues on the desktop (spec 020 contracts/desktop.md): every decision and
//! text behind "New task from issue…", "Tasks on <host>…", "Tracker accounts…" and the
//! write-back notifications. Platform-independent, so the Linux build host tests it;
//! `ui::task` only draws it. The task form itself is the shared [`Draft`].
//!
//! No token is ever held here: credentials are built from the vault at the moment of a call
//! ([`divider_client::trackers::auth_for`]) and leave with that call.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use divider_client::draft::{Draft, updated_ms};
use divider_client::task::{
    IssueSummary, JiraApi, PromptState, RemoveOptions, RepoInfo, SessionState, TaskInfo, Tracker,
    TrackerCheckResult, WriteBackState,
};
use divider_client::trackers::{
    Account, GitHubAccount, GitHubToken, JiraAccount, Trackers, domains_allow,
};
use divider_client::vault::Vault;
use divider_client::{Error, code};

/// Search runs this long after the last key (contracts/desktop.md).
pub const SEARCH_AFTER: Duration = Duration::from_millis(300);
/// The tasks overlay re-reads `task.list {git: true}` this often while open.
pub const TASKS_REFRESH: Duration = Duration::from_secs(5);
/// Write-back states are checked for notifications this often on hosts with tasks.
pub const WATCH_EVERY: Duration = Duration::from_secs(30);

pub const T_NO_ACCOUNT: &str = "No tracker account yet. Add one to see your issues here.";
pub const T_UNLOCK: &str = "Unlock the vault to see issues";
pub const T_LOADING: &str = "Loading issues…";
pub const T_NO_ISSUES: &str = "No issues";
pub const T_SHORT: &str = "Type at least 2 characters";
pub const T_NO_HOST: &str = "Connect to a host with a current Divider first.";

/// contracts/desktop.md: a host without `tasks`.
#[must_use]
pub fn t_too_old(host_label: &str) -> String {
    format!("Divider on {host_label} is too old for tasks. Reconnect to update it.")
}

/// `45s`, `3m`, `2h`, `4d`.
#[must_use]
pub fn short_age(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

/// How an account shows in the account select: Jira its site; GitHub "GitHub CLI on <host>" or
/// "token from vault".
#[must_use]
pub fn account_label(account: Account<'_>, host_label: &str) -> String {
    match account {
        Account::Jira(j) => format!("{} · {}", j.name, j.site),
        Account::GitHub(GitHubAccount {
            name,
            token: GitHubToken::Gh,
            ..
        }) => format!("{name} · GitHub CLI on {host_label}"),
        Account::GitHub(g) => format!("{} · token from vault", g.name),
    }
}

/// What fixes a failed issue list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    Unlock,
    TestAccount,
    Retry,
}

impl Fix {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Fix::Unlock => "Unlock vault",
            Fix::TestAccount => "Test account",
            Fix::Retry => "Retry",
        }
    }
}

/// The action next to a tracker error: sign-in and domain problems are the account's.
#[must_use]
pub fn fix_for(error: &Error) -> Fix {
    match error {
        Error::Rpc(e) if e.code == code::TRACKER_AUTH || e.code == code::TRACKER_DOMAIN => {
            Fix::TestAccount
        }
        _ => Fix::Retry,
    }
}

/// The left column's list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum IssueList {
    /// No account chosen yet, or no account at all.
    #[default]
    Idle,
    Loading,
    Ready(Vec<IssueSummary>),
    Failed {
        message: String,
        fix: Fix,
    },
    /// The account's token is in the vault and the vault is locked.
    Locked,
    /// Search with fewer than 2 characters.
    Short,
}

/// The branch field's hint after `task.repo {branch}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchHint {
    pub text: String,
    pub error: bool,
}

/// What `task.repo {branch}` says about the branch.
#[must_use]
pub fn branch_hint(info: &RepoInfo) -> Option<BranchHint> {
    if let Some(path) = &info.branch_worktree {
        return Some(BranchHint {
            text: format!("Checked out in {path}"),
            error: true,
        });
    }
    if info.branch_exists == Some(true) {
        return Some(BranchHint {
            text: "Branch exists — the task continues on it".into(),
            error: false,
        });
    }
    info.worktree_path.as_ref().map(|p| BranchHint {
        text: format!("New worktree in {p}"),
        error: false,
    })
}

/// The repositories offered for a host: its recent projects from sessions, then from tasks,
/// each once, at most 8.
#[must_use]
pub fn repo_choices<'a>(
    sessions: impl IntoIterator<Item = &'a str>,
    tasks: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for path in sessions.into_iter().chain(tasks) {
        let path = path.trim();
        if !path.is_empty() && !out.iter().any(|p| p == path) {
            out.push(path.to_owned());
        }
    }
    out.truncate(8);
    out
}

/// Line 2 of an issue row: `status · type · 3h`.
#[must_use]
pub fn issue_second_line(issue: &IssueSummary, now_ms: u64) -> String {
    let mut parts = vec![issue.status.clone()];
    parts.extend(issue.kind.clone());
    parts.extend(updated_ms(&issue.updated).map(|ms| short_age(now_ms.saturating_sub(ms))));
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

/// The "New task from issue" dialog's state (the form is `draft` once an issue is open).
#[derive(Debug, Default)]
pub struct NewTask {
    /// The chosen account (index into `Trackers::accounts`).
    pub account: usize,
    /// `Assigned to me`, else `Search`.
    pub mine: bool,
    pub query: String,
    search_at: Option<Instant>,
    /// Answers of older searches are dropped.
    pub seq: u64,
    /// GitHub: "Only <owner/repo>".
    pub only_repo: bool,
    pub issues: IssueList,
    pub selected: Option<usize>,
    /// The repository's `task.repo` answer.
    pub repo: Option<RepoInfo>,
    pub repo_error: Option<String>,
    pub draft: Option<Draft>,
    /// `Opening PROJ-1…`.
    pub opening: Option<String>,
    pub branch: Option<BranchHint>,
    /// The start's error, above the footer.
    pub error: Option<String>,
    pub starting: bool,
}

impl NewTask {
    #[must_use]
    pub fn new() -> Self {
        NewTask {
            mine: true,
            only_repo: true,
            ..NewTask::default()
        }
    }

    /// A new query: the search runs [`SEARCH_AFTER`] after the last change, from 2 characters.
    pub fn set_query(&mut self, text: &str, now: Instant) {
        self.query = text.trim().to_owned();
        if self.mine {
            return;
        }
        if self.query.chars().count() < 2 {
            self.search_at = None;
            self.issues = IssueList::Short;
        } else {
            self.search_at = Some(now + SEARCH_AFTER);
        }
    }

    /// When the pending search is due.
    #[must_use]
    pub fn search_at(&self) -> Option<Instant> {
        self.search_at
    }

    /// True once when the debounced search is due.
    pub fn take_search(&mut self, now: Instant) -> bool {
        if self.search_at.is_some_and(|t| now >= t) {
            self.search_at = None;
            return true;
        }
        false
    }

    /// A list request goes out: returns its sequence number.
    pub fn loading(&mut self) -> u64 {
        self.seq += 1;
        self.search_at = None;
        self.issues = IssueList::Loading;
        self.selected = None;
        self.seq
    }

    /// An answer for request `seq` (older ones are dropped).
    pub fn listed(&mut self, seq: u64, result: Result<Vec<IssueSummary>, Error>) {
        if seq != self.seq {
            return;
        }
        self.issues = match result {
            Ok(rows) => IssueList::Ready(rows),
            Err(e) => IssueList::Failed {
                fix: fix_for(&e),
                message: e.to_string(),
            },
        };
    }

    #[must_use]
    pub fn rows(&self) -> &[IssueSummary] {
        match &self.issues {
            IssueList::Ready(rows) => rows,
            _ => &[],
        }
    }

    /// The GitHub search's repository filter.
    #[must_use]
    pub fn repo_filter(&self, tracker: Tracker) -> Option<String> {
        (tracker == Tracker::Github && self.only_repo)
            .then(|| self.repo.as_ref().and_then(|r| r.github.clone()))
            .flatten()
    }

    /// Why "Start task" is disabled (its tooltip), or `None`.
    #[must_use]
    pub fn start_problem(&self) -> Option<String> {
        if self.starting {
            return Some("Starting…".into());
        }
        let Some(draft) = &self.draft else {
            return Some("Choose an issue".into());
        };
        if let Some(why) = draft.problem() {
            return Some(why.into());
        }
        if let Some(e) = &self.repo_error {
            return Some(e.clone());
        }
        self.branch
            .as_ref()
            .filter(|h| h.error && draft.worktree)
            .map(|h| h.text.clone())
    }
}

// ----- Tasks on <host> ---------------------------------------------------------------------------

/// Running tasks first, then the newest.
pub fn sort_tasks(tasks: &mut [TaskInfo]) {
    tasks.sort_by_key(|t| {
        (
            t.session_state != SessionState::Running,
            std::cmp::Reverse(t.created_ms),
        )
    });
}

/// The write-back column: `Posted 3m ago`, `Settling · 2m`, `Pending · retry in 4m`,
/// `Sign-in needed`, `Failed`, `Off`.
#[must_use]
pub fn write_back_label(t: &TaskInfo, now_ms: u64) -> String {
    let w = &t.write_back;
    let until = |ms: u64| short_age(ms.saturating_sub(now_ms));
    match w.state {
        WriteBackState::Off => "Off".into(),
        WriteBackState::Idle => "Waiting for the agent".into(),
        WriteBackState::Settling => match w.settle_at_ms {
            Some(at) => format!("Settling · {}", until(at)),
            None => "Settling".into(),
        },
        WriteBackState::Pending => match w.next_attempt_ms {
            Some(at) => format!("Pending · retry in {}", until(at)),
            None => "Pending".into(),
        },
        WriteBackState::Posted => match w.last_posted_ms {
            Some(at) => format!("Posted {} ago", short_age(now_ms.saturating_sub(at))),
            None => "Posted".into(),
        },
        WriteBackState::NeedsCredential => "Sign-in needed".into(),
        WriteBackState::Failed => "Failed".into(),
    }
}

/// The git column's tags: `dirty`, `↑n`, `merged` (and `missing` for the branch column).
#[must_use]
pub fn git_tags(t: &TaskInfo) -> Vec<String> {
    let Some(g) = &t.git else {
        return Vec::new();
    };
    let mut tags = Vec::new();
    if g.dirty {
        tags.push("dirty".to_owned());
    }
    if g.unpushed > 0 {
        tags.push(format!("↑{}", g.unpushed));
    }
    if g.merged {
        tags.push("merged".to_owned());
    }
    tags
}

#[must_use]
pub fn worktree_missing(t: &TaskInfo) -> bool {
    t.git.as_ref().is_some_and(|g| g.missing)
}

/// A row's `…` menu entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAction {
    OpenSession,
    OpenIssue,
    FinishNow,
    RetryWriteBack,
    SendPrompt,
    WriteBack(bool),
    ShowPrompt,
    Remove,
}

impl TaskAction {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            TaskAction::OpenSession => "Open session",
            TaskAction::OpenIssue => "Open issue",
            TaskAction::FinishNow => "Finish now",
            TaskAction::RetryWriteBack => "Retry write-back",
            TaskAction::SendPrompt => "Send prompt",
            TaskAction::WriteBack(true) => "Write-back on",
            TaskAction::WriteBack(false) => "Write-back off",
            TaskAction::ShowPrompt => "Show prompt",
            TaskAction::Remove => "Remove…",
        }
    }
}

/// The actions a task offers now.
#[must_use]
pub fn task_actions(t: &TaskInfo) -> Vec<TaskAction> {
    let mut out = Vec::new();
    if t.session.is_some() && t.session_state == SessionState::Running {
        out.push(TaskAction::OpenSession);
    }
    out.push(TaskAction::OpenIssue);
    out.push(TaskAction::FinishNow);
    if t.write_back.settings.enabled {
        out.push(TaskAction::RetryWriteBack);
    }
    if t.prompt_state != PromptState::Delivered {
        out.push(TaskAction::SendPrompt);
    }
    out.push(TaskAction::WriteBack(!t.write_back.settings.enabled));
    out.push(TaskAction::ShowPrompt);
    out.push(TaskAction::Remove);
    out
}

/// What `Remove…` will do.
#[must_use]
pub fn remove_description(t: &TaskInfo) -> String {
    let mut s = match &t.worktree {
        Some(path) => format!("Removes the worktree folder {path}."),
        None => "Removes the task (the repository folder stays as it is).".to_owned(),
    };
    if let Some(b) = &t.branch {
        s.push_str(&format!(" Deletes branch {b} if it is merged."));
    }
    s
}

/// A refused removal, as the AlertDialog shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub text: String,
    /// `Remove anyway` is offered (never while the session runs).
    pub force: bool,
    /// Pending write-backs to drop (the checkbox "Drop n pending write-backs").
    pub pending: u32,
}

#[must_use]
pub fn refusal(t: &TaskInfo, reasons: &[String]) -> Refusal {
    let words: Vec<String> = reasons
        .iter()
        .map(|r| match r.as_str() {
            "running" => "the session is still running (end it first)".to_owned(),
            "dirty" => "the worktree has uncommitted changes".to_owned(),
            "unpushed" => match t.git.as_ref().map(|g| g.unpushed) {
                Some(n) if n > 0 => format!("{n} commits are not pushed"),
                _ => "commits are not pushed".to_owned(),
            },
            "pending_write_back" => "write-backs are still pending".to_owned(),
            other => other.to_owned(),
        })
        .collect();
    let running = reasons.iter().any(|r| r == "running");
    Refusal {
        text: format!("Not removed: {}.", words.join("; ")),
        force: !running && reasons.iter().any(|r| r == "dirty" || r == "unpushed"),
        pending: if reasons.iter().any(|r| r == "pending_write_back") {
            t.write_back.pending.max(1)
        } else {
            0
        },
    }
}

/// Removal options: `force` covers dirty and unpushed and never deletes the branch (`-D` would
/// lose commits); `drop` drops pending write-backs.
#[must_use]
pub fn remove_options(force: bool, drop: bool) -> RemoveOptions {
    RemoveOptions {
        force,
        delete_branch: !force,
        drop_pending: drop,
    }
}

/// The clean-up confirmation: exactly the candidates.
#[must_use]
pub fn cleanup_description(candidates: &[TaskInfo]) -> String {
    let names: Vec<String> = candidates
        .iter()
        .map(|t| match &t.branch {
            Some(b) => format!("{} ({b})", t.issue.key),
            None => t.issue.key.clone(),
        })
        .collect();
    format!(
        "Removes {} merged, clean, ended tasks and their worktrees: {}.",
        candidates.len(),
        names.join(", ")
    )
}

// ----- notifications -------------------------------------------------------------------------------

/// Write-back states already notified, per (host, task): a notification goes out once per task
/// and state change into `Failed` or `Sign-in needed`.
#[derive(Debug, Default)]
pub struct WriteBackWatch {
    seen: HashMap<(String, String), WriteBackState>,
}

/// A notification to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteBackNote {
    pub host: String,
    pub task: String,
    pub message: String,
}

impl WriteBackWatch {
    /// The notes for `tasks` of `host` whose state changed into a problem since last seen.
    pub fn changes(&mut self, host: &str, tasks: &[TaskInfo]) -> Vec<WriteBackNote> {
        let mut out = Vec::new();
        for t in tasks.iter().filter(|t| t.instance.is_none()) {
            let key = (host.to_owned(), t.id.clone());
            let state = t.write_back.state;
            let before = self.seen.insert(key, state);
            if before == Some(state) {
                continue;
            }
            let reason = match state {
                WriteBackState::Failed => t
                    .write_back
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "the tracker refused the update".into()),
                WriteBackState::NeedsCredential => "sign-in needed (unlock the vault)".into(),
                _ => continue,
            };
            out.push(WriteBackNote {
                host: host.to_owned(),
                task: t.id.clone(),
                message: format!("Couldn't update {}: {reason}", t.issue.key),
            });
        }
        out
    }
}

// ----- Tracker accounts ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountKind {
    Jira,
    GitHub,
}

/// Where an edited account's token comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenSource {
    /// A vault item id (empty: not chosen yet).
    Vault(String),
    /// GitHub: the GitHub CLI on the task's host.
    Gh,
}

/// The account editor's fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountForm {
    pub kind: AccountKind,
    pub name: String,
    pub site: String,
    pub email: String,
    pub token: TokenSource,
    pub start_status: String,
    pub finish_status: String,
    pub write_back: bool,
    /// The edited account's name (`None`: a new account).
    pub original: Option<String>,
    /// Detected by Test, kept until saved.
    api: Option<JiraApi>,
    cloud_id: Option<String>,
}

impl AccountForm {
    #[must_use]
    pub fn new(kind: AccountKind) -> Self {
        AccountForm {
            kind,
            name: String::new(),
            site: String::new(),
            email: String::new(),
            token: match kind {
                AccountKind::Jira => TokenSource::Vault(String::new()),
                AccountKind::GitHub => TokenSource::Gh,
            },
            start_status: String::new(),
            finish_status: String::new(),
            write_back: true,
            original: None,
            api: None,
            cloud_id: None,
        }
    }

    #[must_use]
    pub fn edit(account: Account<'_>) -> Self {
        match account {
            Account::Jira(j) => AccountForm {
                kind: AccountKind::Jira,
                name: j.name.clone(),
                site: j.site.clone(),
                email: j.email.clone(),
                token: TokenSource::Vault(j.vault_item.clone()),
                start_status: j.start_status.clone().unwrap_or_default(),
                finish_status: j.finish_status.clone().unwrap_or_default(),
                write_back: j.write_back,
                original: Some(j.name.clone()),
                api: j.api,
                cloud_id: j.cloud_id.clone(),
            },
            Account::GitHub(g) => AccountForm {
                kind: AccountKind::GitHub,
                name: g.name.clone(),
                site: String::new(),
                email: String::new(),
                token: match &g.token {
                    GitHubToken::Gh => TokenSource::Gh,
                    GitHubToken::Vault(item) => TokenSource::Vault(item.clone()),
                },
                start_status: String::new(),
                finish_status: String::new(),
                write_back: g.write_back,
                original: Some(g.name.clone()),
                api: None,
                cloud_id: None,
            },
        }
    }

    fn opt(s: &str) -> Option<String> {
        Some(s.trim().to_owned()).filter(|s| !s.is_empty())
    }

    /// `trackers` with this account saved (replacing the edited one), validated as the file.
    pub fn apply(&self, trackers: &Trackers) -> Result<Trackers, String> {
        let mut out = trackers.clone();
        if let Some(old) = &self.original {
            out.jira.retain(|j| &j.name != old);
            out.github.retain(|g| &g.name != old);
        }
        let name = self.name.trim().to_owned();
        match self.kind {
            AccountKind::Jira => {
                let TokenSource::Vault(item) = &self.token else {
                    return Err("a Jira account keeps its token in the vault".into());
                };
                if item.is_empty() {
                    return Err("choose the vault key with the API token".into());
                }
                let site = self.site.trim().trim_start_matches("https://");
                out.jira.push(JiraAccount {
                    name,
                    site: site.trim_end_matches('/').to_owned(),
                    email: self.email.trim().to_owned(),
                    vault_item: item.clone(),
                    api: self.api,
                    cloud_id: self.cloud_id.clone(),
                    start_status: Self::opt(&self.start_status),
                    finish_status: Self::opt(&self.finish_status),
                    write_back: self.write_back,
                });
            }
            AccountKind::GitHub => {
                let token = match &self.token {
                    TokenSource::Gh => GitHubToken::Gh,
                    TokenSource::Vault(item) if item.is_empty() => {
                        return Err("choose the vault key with the token".into());
                    }
                    TokenSource::Vault(item) => GitHubToken::Vault(item.clone()),
                };
                out.github.push(GitHubAccount {
                    name,
                    token,
                    write_back: self.write_back,
                });
            }
        }
        Trackers::parse(&out.to_toml())
    }

    /// What Test detected (`api`, `cloud_id`), kept for the next save.
    pub fn checked(&mut self, result: &TrackerCheckResult) {
        if result.api.is_some() {
            self.api = result.api;
        }
        if result.cloud_id.is_some() {
            self.cloud_id.clone_from(&result.cloud_id);
        }
    }
}

/// `trackers` without the account `name`.
#[must_use]
pub fn remove_account(trackers: &Trackers, name: &str) -> Trackers {
    let mut out = trackers.clone();
    out.jira.retain(|j| j.name != name);
    out.github.retain(|g| g.name != name);
    out
}

/// One vault key for the token picker: names and domains, never the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultKeyRow {
    pub project: String,
    pub id: String,
    pub name: String,
    pub hosts: Vec<String>,
}

#[must_use]
pub fn vault_keys(vault: &Vault) -> Vec<VaultKeyRow> {
    vault
        .projects()
        .iter()
        .flat_map(|p| {
            p.items.iter().map(|i| VaultKeyRow {
                project: p.name.clone(),
                id: i.id.clone(),
                name: i.name.clone(),
                hosts: i.inject.hosts.clone(),
            })
        })
        .collect()
}

/// The warning when the chosen key's allowed domains do not include the address the account
/// needs (contracts/desktop.md "Tracker accounts").
#[must_use]
pub fn domain_warning(account: Account<'_>, hosts: &[String]) -> Option<String> {
    (!domains_allow(account, hosts)).then(|| {
        format!(
            "Add {} to the key's allowed domains in the vault",
            account.api_host()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_client::RpcError;
    use serde_json::json;

    const NOW: u64 = 1_800_000_000_000;

    fn task(id: &str, key: &str, extra: serde_json::Value) -> TaskInfo {
        let mut v = json!({"id": id, "issue": {"tracker": "jira",
                "account": "jira:acme.atlassian.net", "key": key, "url": "https://x"},
            "title": "T", "repo": "/src/shop", "base_sha": "abc", "branch": format!("{key}-b"),
            "worktree": format!("/src/shop.worktrees/{key}-b"), "agent": ["claude"],
            "session_state": "exited", "prompt_state": "delivered",
            "write_back": {"settings": {}, "state": "idle", "credential": "held"},
            "created_ms": 1});
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        serde_json::from_value(v).unwrap()
    }

    fn wb(state: &str, extra: serde_json::Value) -> serde_json::Value {
        let mut w = json!({"settings": {}, "state": state, "credential": "held"});
        if let (Some(o), Some(e)) = (w.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        json!({ "write_back": w })
    }

    fn summary(status: &str, kind: Option<&str>, updated: &str) -> IssueSummary {
        serde_json::from_value(
            json!({"ref": {"tracker": "jira", "account": "a", "key": "P-1"},
            "title": "t", "status": status, "kind": kind, "updated": updated}),
        )
        .unwrap()
    }

    #[test]
    fn every_write_back_state_has_its_words() {
        let cases = [
            (wb("off", json!({})), "Off"),
            (
                wb("settling", json!({"settle_at_ms": NOW + 120_000})),
                "Settling · 2m",
            ),
            (
                wb("pending", json!({"next_attempt_ms": NOW + 240_000})),
                "Pending · retry in 4m",
            ),
            (
                wb("posted", json!({"last_posted_ms": NOW - 180_000})),
                "Posted 3m ago",
            ),
            (wb("needs_credential", json!({})), "Sign-in needed"),
            (wb("failed", json!({})), "Failed"),
        ];
        for (extra, want) in cases {
            assert_eq!(write_back_label(&task("t", "P-1", extra), NOW), want);
        }
    }

    #[test]
    fn git_tags_and_order() {
        let t = task(
            "t",
            "P-1",
            json!({"git": {"dirty": true, "unpushed": 2, "merged": true, "missing": true}}),
        );
        assert_eq!(git_tags(&t), ["dirty", "↑2", "merged"]);
        assert!(worktree_missing(&t));
        let mut list = vec![
            task("old", "P-1", json!({"created_ms": 1})),
            task("new", "P-2", json!({"created_ms": 9})),
            task(
                "run",
                "P-3",
                json!({"created_ms": 2, "session_state": "running"}),
            ),
        ];
        sort_tasks(&mut list);
        let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["run", "new", "old"]);
    }

    #[test]
    fn actions_follow_the_task() {
        let t = task(
            "t",
            "P-1",
            json!({"session": 4, "session_state": "running", "prompt_state": "failed"}),
        );
        let a = task_actions(&t);
        assert_eq!(a[0], TaskAction::OpenSession);
        assert!(a.contains(&TaskAction::SendPrompt));
        assert!(a.contains(&TaskAction::WriteBack(false)));
        let done = task(
            "t",
            "P-1",
            wb("off", json!({"settings": {"enabled": false}})),
        );
        let a = task_actions(&done);
        assert!(!a.contains(&TaskAction::OpenSession));
        assert!(!a.contains(&TaskAction::SendPrompt));
        assert!(!a.contains(&TaskAction::RetryWriteBack));
        assert!(a.contains(&TaskAction::WriteBack(true)));
    }

    #[test]
    fn remove_refusal_then_force() {
        let t = task(
            "t",
            "P-1",
            json!({"git": {"dirty": true, "unpushed": 3, "merged": false, "missing": false}}),
        );
        assert_eq!(
            remove_description(&t),
            "Removes the worktree folder /src/shop.worktrees/P-1-b. Deletes branch P-1-b if it is merged."
        );
        let r = refusal(&t, &["dirty".into(), "unpushed".into()]);
        assert!(r.force && r.pending == 0, "{r:?}");
        assert!(r.text.contains("3 commits are not pushed"), "{}", r.text);
        let r = refusal(&t, &["running".into(), "dirty".into()]);
        assert!(!r.force);
        let r = refusal(&t, &["pending_write_back".into()]);
        assert!(!r.force && r.pending == 1);
        let o = remove_options(true, true);
        assert!(o.force && o.drop_pending && !o.delete_branch);
        assert!(remove_options(false, false).delete_branch);
    }

    #[test]
    fn cleanup_lists_exactly_the_candidates() {
        let c = [
            task("a", "P-1", json!({})),
            task("b", "P-4", json!({"branch": null})),
        ];
        assert_eq!(
            cleanup_description(&c),
            "Removes 2 merged, clean, ended tasks and their worktrees: P-1 (P-1-b), P-4."
        );
    }

    #[test]
    fn notifications_once_per_state_change() {
        let mut w = WriteBackWatch::default();
        let failed = task(
            "t",
            "P-1",
            wb("failed", json!({"last_error": "403 Forbidden"})),
        );
        let notes = w.changes("vps", std::slice::from_ref(&failed));
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].message, "Couldn't update P-1: 403 Forbidden");
        assert!(w.changes("vps", std::slice::from_ref(&failed)).is_empty());
        let posted = task("t", "P-1", wb("posted", json!({})));
        assert!(w.changes("vps", &[posted]).is_empty());
        let needs = task("t", "P-1", wb("needs_credential", json!({})));
        assert_eq!(w.changes("vps", &[needs]).len(), 1);
        // The same task id on another host is another task.
        assert_eq!(w.changes("gpu", &[failed]).len(), 1);
    }

    #[test]
    fn search_is_debounced_from_two_characters() {
        let now = Instant::now();
        let mut n = NewTask::new();
        n.mine = false;
        n.set_query("a", now);
        assert_eq!(n.issues, IssueList::Short);
        assert!(!n.take_search(now + SEARCH_AFTER));
        n.set_query("ab", now);
        assert!(!n.take_search(now + Duration::from_millis(100)));
        assert!(n.take_search(now + SEARCH_AFTER));
        assert!(!n.take_search(now + SEARCH_AFTER));
        // Only the newest answer counts.
        let first = n.loading();
        let second = n.loading();
        n.listed(first, Ok(vec![summary("To Do", None, "")]));
        assert_eq!(n.issues, IssueList::Loading);
        n.listed(
            second,
            Err(Error::Rpc(RpcError::new(code::TRACKER_AUTH, "401"))),
        );
        assert!(matches!(
            n.issues,
            IssueList::Failed {
                fix: Fix::TestAccount,
                ..
            }
        ));
    }

    #[test]
    fn start_needs_an_issue_and_a_free_branch() {
        let mut n = NewTask::new();
        assert_eq!(n.start_problem().as_deref(), Some("Choose an issue"));
        let trackers = Trackers::parse("[[github]]\nname = \"gh\"\ntoken = \"gh\"\n").unwrap();
        let issue = serde_json::from_value(json!({
            "issue": {"ref": {"tracker": "github", "account": "github.com", "key": "o/r#1"},
                "title": "Bug", "status": "open"},
            "prompt": "x\nWork in this folder on branch 1-bug. Commit your work there.\n",
            "notes": {"removed_invisible": 0, "html_comments": 0, "dropped_comments": 0,
                "description_cut": false},
            "branch": "1-bug"}))
        .unwrap();
        n.draft = Some(Draft::new(
            &trackers,
            trackers.by_name("gh").unwrap(),
            issue,
            "/r".into(),
        ));
        assert_eq!(n.start_problem(), None);
        let info = RepoInfo {
            branch_worktree: Some("/r.worktrees/1-bug".into()),
            ..RepoInfo::default()
        };
        n.branch = branch_hint(&info);
        assert_eq!(
            n.start_problem().as_deref(),
            Some("Checked out in /r.worktrees/1-bug")
        );
        let info = RepoInfo {
            branch_exists: Some(true),
            ..RepoInfo::default()
        };
        assert_eq!(
            branch_hint(&info).unwrap().text,
            "Branch exists — the task continues on it"
        );
        assert_eq!(n.repo_filter(Tracker::Github), None);
    }

    #[test]
    fn rows_choices_and_labels() {
        assert_eq!(
            issue_second_line(
                &summary("To Do", Some("Bug"), "2027-01-15T07:00:00Z"),
                1_800_000_000_000
            ),
            "To Do · Bug · 1h"
        );
        assert_eq!(
            repo_choices(["/a", " ", "/b"], ["/a", "/c"]),
            ["/a", "/b", "/c"]
        );
        let t = Trackers::parse(
            "[[jira]]\nname = \"acme\"\nsite = \"acme.atlassian.net\"\nemail = \"a@b.c\"\nvault_item = \"i\"\n[[github]]\nname = \"gh\"\ntoken = \"gh\"\n",
        )
        .unwrap();
        let a = t.accounts();
        assert_eq!(account_label(a[0], "vps"), "acme · acme.atlassian.net");
        assert_eq!(account_label(a[1], "vps"), "gh · GitHub CLI on vps");
        assert_eq!(
            t_too_old("vps"),
            "Divider on vps is too old for tasks. Reconnect to update it."
        );
    }

    #[test]
    fn account_editor_saves_detection_and_validates() {
        let base = Trackers::default();
        let mut f = AccountForm::new(AccountKind::Jira);
        f.name = "acme".into();
        f.site = "https://acme.atlassian.net/".into();
        f.email = "kc@example.com".into();
        assert!(f.apply(&base).unwrap_err().contains("vault key"));
        f.token = TokenSource::Vault("i1".into());
        f.finish_status = "In Review".into();
        f.checked(&TrackerCheckResult {
            user: "KC".into(),
            api: Some(JiraApi::Gateway),
            cloud_id: Some("abc-123".into()),
        });
        let saved = f.apply(&base).unwrap();
        let j = &saved.jira[0];
        assert_eq!(j.site, "acme.atlassian.net");
        assert_eq!(j.api, Some(JiraApi::Gateway));
        assert_eq!(j.cloud_id.as_deref(), Some("abc-123"));
        assert_eq!(j.finish_status.as_deref(), Some("In Review"));
        // Renaming replaces, never duplicates.
        let mut e = AccountForm::edit(saved.by_name("acme").unwrap());
        e.name = "work".into();
        let renamed = e.apply(&saved).unwrap();
        assert_eq!(renamed.jira.len(), 1);
        assert_eq!(renamed.jira[0].name, "work");
        assert!(remove_account(&renamed, "work").jira.is_empty());
        // The domain warning names the address the token must reach.
        let a = renamed.by_name("work").unwrap();
        assert_eq!(
            domain_warning(a, &["acme.atlassian.net".into()]).as_deref(),
            Some("Add api.atlassian.com to the key's allowed domains in the vault")
        );
        let mut g = AccountForm::new(AccountKind::GitHub);
        g.name = "Bad Name".into();
        assert!(g.apply(&base).unwrap_err().contains("account name"));
    }
}
