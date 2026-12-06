//! Tasks from tracker issues (spec 020 data-model.md "Protocol types"):
//! `tracker.*` and `task.*` behind capability `tasks`. Tokens travel only
//! inside [`TrackerAuth`] as a [`Secret`] (`***` in `Debug`).

use serde::{Deserialize, Serialize};

pub use crate::rpc::Secret;
use crate::rpc::{Grant, SessionInfo};

/// Largest prompt `task.create` accepts (the renderer stays ≤ 48 KiB).
pub const PROMPT_MAX: usize = 64 * 1024;
/// Largest title `task.create` accepts.
pub const TITLE_MAX: usize = 512;
/// Largest search query.
pub const QUERY_MAX: usize = 256;
/// Most search results.
pub const SEARCH_LIMIT_MAX: u32 = 50;
/// Longest settle time (24 h).
pub const SETTLE_MAX_SECS: u32 = 86_400;
/// Default settle time (5 min).
pub const SETTLE_DEFAULT_SECS: u32 = 300;
/// Most agent argv entries.
pub const AGENT_ARGS_MAX: usize = 64;

/// The tracker an issue lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tracker {
    Jira,
    Github,
}

impl Tracker {
    /// The name shown to people (`Jira`, `GitHub`).
    pub fn label(self) -> &'static str {
        match self {
            Tracker::Jira => "Jira",
            Tracker::Github => "GitHub",
        }
    }

    /// The prompt frame's `source` attribute.
    pub fn as_str(self) -> &'static str {
        match self {
            Tracker::Jira => "jira",
            Tracker::Github => "github",
        }
    }
}

/// Which Jira address a token works with: the site (classic tokens) or
/// Atlassian's gateway (scoped tokens).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JiraApi {
    Site,
    Gateway,
}

/// The vault item a token came from (names only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultKey {
    pub item: String,
    pub name: String,
}

/// How the host gets the tracker token for one request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum TrackerAuth {
    /// A token from the vault of the owner's machine, sent only to `hosts`
    /// (the vault item's allowed domains).
    Vault {
        tracker: Tracker,
        account: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        email: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api: Option<JiraApi>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cloud_id: Option<String>,
        token: Secret,
        #[serde(default)]
        hosts: Vec<String>,
        key: VaultKey,
    },
    /// GitHub only: `gh auth token` on the host, read at each use.
    Gh { account: String },
}

impl TrackerAuth {
    pub fn tracker(&self) -> Tracker {
        match self {
            TrackerAuth::Vault { tracker, .. } => *tracker,
            TrackerAuth::Gh { .. } => Tracker::Github,
        }
    }

    pub fn account(&self) -> &str {
        match self {
            TrackerAuth::Vault { account, .. } | TrackerAuth::Gh { account } => account,
        }
    }

    /// The key name for audit entries (`gh` for the GitHub CLI).
    pub fn key_name(&self) -> &str {
        match self {
            TrackerAuth::Vault { key, .. } => &key.name,
            TrackerAuth::Gh { .. } => "gh",
        }
    }

    /// The data-model rules (Jira site, email, api, cloud id; account ids).
    pub fn check(&self) -> Result<(), String> {
        match self {
            TrackerAuth::Gh { account } => {
                if account != GITHUB_ACCOUNT {
                    return Err(format!("a gh account is {GITHUB_ACCOUNT:?}"));
                }
                Ok(())
            }
            TrackerAuth::Vault {
                tracker,
                account,
                site,
                email,
                api,
                cloud_id,
                token,
                key,
                ..
            } => {
                if token.expose().is_empty() || token.expose().len() > 4096 {
                    return Err("the token is empty or too long".into());
                }
                if key.item.is_empty() || key.item.len() > 128 || key.name.len() > 128 {
                    return Err("bad vault key".into());
                }
                match tracker {
                    Tracker::Github => {
                        if account != GITHUB_ACCOUNT {
                            return Err(format!("a GitHub account is {GITHUB_ACCOUNT:?}"));
                        }
                        Ok(())
                    }
                    Tracker::Jira => {
                        let site = site.as_deref().ok_or("a Jira account needs its site")?;
                        check_jira_site(site)?;
                        if *account != jira_account(site) {
                            return Err(format!("the account of {site} is jira:{site}"));
                        }
                        let email = email.as_deref().unwrap_or("");
                        if email.is_empty() || email.len() > 256 || !email.contains('@') {
                            return Err("a Jira account needs its email".into());
                        }
                        // No `api`: the site (`tracker.check` detects it).
                        match api {
                            Some(JiraApi::Gateway)
                                if !cloud_id.as_deref().is_some_and(check_cloud_id) =>
                            {
                                Err("a scoped Jira token needs its cloud id".into())
                            }
                            _ => Ok(()),
                        }
                    }
                }
            }
        }
    }
}

/// The account id of GitHub.com.
pub const GITHUB_ACCOUNT: &str = "github.com";

/// The account id of Jira site `site`.
pub fn jira_account(site: &str) -> String {
    format!("jira:{site}")
}

/// Jira Cloud sites only: `^[a-z0-9-]+\.atlassian\.net$`.
pub fn check_jira_site(site: &str) -> Result<(), String> {
    let ok = site.strip_suffix(".atlassian.net").is_some_and(|name| {
        !name.is_empty()
            && name.len() <= 63
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    });
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{site:?} is not a Jira Cloud site (<name>.atlassian.net)"
        ))
    }
}

fn check_cloud_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// An issue (data-model.md `IssueRef`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IssueRef {
    pub tracker: Tracker,
    pub account: String,
    /// Jira `PROJ-123`; GitHub `owner/repo#12`.
    pub key: String,
    /// The browser URL (filled by the daemon).
    #[serde(default)]
    pub url: String,
}

/// A search row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSummary {
    #[serde(rename = "ref")]
    pub issue: IssueRef,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// ISO time from the tracker.
    #[serde(default)]
    pub updated: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueComment {
    pub author: String,
    pub created: String,
    /// Markdown.
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub name: String,
    pub url: String,
}

/// An issue as read for the prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueContext {
    #[serde(rename = "ref")]
    pub issue: IssueRef,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporter: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    /// Markdown (ADF converted for Jira).
    #[serde(default)]
    pub description: String,
    /// Newest 20, oldest first.
    #[serde(default)]
    pub comments: Vec<IssueComment>,
    #[serde(default)]
    pub comments_total: u32,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// Jira transition names available now; empty for GitHub.
    #[serde(default)]
    pub transitions: Vec<String>,
}

/// What the prompt renderer removed or found (contracts/prompt.md).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptNotes {
    pub removed_invisible: u32,
    pub html_comments: u32,
    pub dropped_comments: u32,
    pub description_cut: bool,
}

/// `task.repo`'s result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    /// The asked folder's repository root (a linked worktree's own root).
    pub root: String,
    /// The main worktree's root.
    pub main: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_branch: Option<String>,
    pub head_sha: String,
    /// `owner/repo` of a GitHub `origin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_exists: Option<bool>,
    /// Where the asked branch is checked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_worktree: Option<String>,
    /// Where a new worktree for the asked branch would go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
}

fn yes() -> bool {
    true
}

fn settle_default() -> u32 {
    SETTLE_DEFAULT_SECS
}

/// Per-task write-back settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteBackSettings {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "yes")]
    pub comment: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_status: Option<String>,
    #[serde(default = "settle_default")]
    pub settle_secs: u32,
}

impl Default for WriteBackSettings {
    fn default() -> Self {
        WriteBackSettings {
            enabled: true,
            comment: true,
            start_status: None,
            finish_status: None,
            settle_secs: SETTLE_DEFAULT_SECS,
        }
    }
}

/// Params of `task.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCreate {
    pub issue: IssueRef,
    pub title: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default = "yes")]
    pub worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub agent: Vec<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<Grant>,
    #[serde(default)]
    pub write_back: WriteBackSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<TrackerAuth>,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Running,
    Exited,
    /// The daemon that ran it is gone.
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptState {
    Waiting,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteBackState {
    Idle,
    Settling,
    Pending,
    Posted,
    NeedsCredential,
    Failed,
    Off,
}

impl WriteBackState {
    pub fn as_str(self) -> &'static str {
        match self {
            WriteBackState::Idle => "idle",
            WriteBackState::Settling => "settling",
            WriteBackState::Pending => "pending",
            WriteBackState::Posted => "posted",
            WriteBackState::NeedsCredential => "needs_credential",
            WriteBackState::Failed => "failed",
            WriteBackState::Off => "off",
        }
    }
}

/// Where a task's write-back token comes from now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Credential {
    /// The daemon holds the token in memory.
    Held,
    /// `gh` on the host.
    Gh,
    None,
    /// Lost (restart) or rejected: waits for `task.arm`.
    Needs,
}

/// A task's write-back state as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteBackInfo {
    pub settings: WriteBackSettings,
    pub state: WriteBackState,
    pub credential: Credential,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_attempt_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_posted_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transitions_available: Option<Vec<String>>,
    #[serde(default)]
    pub pending: u32,
}

/// A worktree's git state (`task.list {git: true}`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitState {
    pub dirty: bool,
    pub unpushed: u32,
    pub merged: bool,
    pub missing: bool,
    #[serde(default)]
    pub head: String,
}

/// A task as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    pub id: String,
    pub issue: IssueRef,
    pub title: String,
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub base_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    pub agent: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<u64>,
    pub session_state: SessionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
    pub prompt_state: PromptState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_error: Option<String>,
    pub write_back: WriteBackInfo,
    pub created_ms: u64,
    /// The owning daemon, when it is another running instance (spec 009).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitState>,
}

/// How the session ended, for a write-back comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "code", rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Error,
    Exited(u32),
    Killed,
    Lost,
    FinishNow,
}

impl Outcome {
    /// The comment's wording (contracts/tracker.md).
    pub fn text(self) -> String {
        match self {
            Outcome::Done => "finished its turn".into(),
            Outcome::Error => "reported an error".into(),
            Outcome::Exited(n) => format!("exited with code {n}"),
            Outcome::Killed => "was stopped".into(),
            Outcome::Lost => "ended when Divider on the host restarted".into(),
            Outcome::FinishNow => "was marked finished by the owner".into(),
        }
    }
}

/// What a write-back comment says (frozen when enqueued).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentFacts {
    pub outcome: Outcome,
    /// `None` without a worktree on a detached `HEAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Without a worktree: the repository folder's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub host: String,
    /// The base's name (branch) or short sha.
    pub base: String,
    pub commits: u32,
    /// Newest first, ≤ 20.
    #[serde(default)]
    pub subjects: Vec<String>,
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
    pub marker: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Comment,
    StartTransition,
    FinishTransition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryState {
    Pending,
    Posted,
    Failed,
    NeedsCredential,
}

/// One write-back (queue and history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteBackEntry {
    pub seq: u32,
    pub kind: EntryKind,
    pub marker: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<CommentFacts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub state: EntryState,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub first_ms: u64,
    #[serde(default)]
    pub next_ms: u64,
    #[serde(default)]
    pub in_flight: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted_ms: Option<u64>,
    /// After a missing transition: what the issue offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transitions_available: Option<Vec<String>>,
}

/// `SessionInfo.task`: the issue a session works on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskLink {
    pub id: String,
    pub key: String,
    pub title: String,
    pub url: String,
}

// ---- params and results ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerCheckParams {
    pub auth: TrackerAuth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerCheckResult {
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<JiraApi>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerSearchParams {
    pub auth: TrackerAuth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default)]
    pub mine: bool,
    /// GitHub `owner/repo` filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerSearchResult {
    pub issues: Vec<IssueSummary>,
}

/// An issue as given to `tracker.issue`: any reference form, or a ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IssueInput {
    Text(String),
    Ref(IssueRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerIssueParams {
    pub auth: TrackerAuth,
    #[serde(rename = "ref")]
    pub issue: IssueInput,
    /// The repository folder that resolves `gh:#N`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerIssueResult {
    pub issue: IssueContext,
    pub prompt: String,
    pub notes: PromptNotes,
    /// The suggested branch.
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRepoParams {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCreateResult {
    pub task: TaskInfo,
    pub session: SessionInfo,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskListParams {
    #[serde(default)]
    pub git: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskListResult {
    pub tasks: Vec<TaskInfo>,
}

/// A task by id, unique issue key or unique branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRef {
    pub task: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskShowResult {
    pub task: TaskInfo,
    pub prompt: String,
    pub entries: Vec<WriteBackEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskResult {
    pub task: TaskInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskArmParams {
    pub auth: TrackerAuth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskArmResult {
    pub armed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWriteBackParams {
    pub task: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveOptions {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub delete_branch: bool,
    #[serde(default)]
    pub drop_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRemoveParams {
    pub task: String,
    #[serde(flatten)]
    pub options: RemoveOptions,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRemoveResult {
    pub removed_worktree: bool,
    pub deleted_branch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_branch_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCleanupParams {
    #[serde(default = "yes")]
    pub dry_run: bool,
}

/// A task clean-up could not remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupFailure {
    pub task: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCleanupResult {
    pub candidates: Vec<TaskInfo>,
    pub removed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<CleanupFailure>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jira() -> TrackerAuth {
        TrackerAuth::Vault {
            tracker: Tracker::Jira,
            account: "jira:acme.atlassian.net".into(),
            site: Some("acme.atlassian.net".into()),
            email: Some("kc@example.com".into()),
            api: Some(JiraApi::Site),
            cloud_id: None,
            token: Secret::new("ATATT3xSECRETTOKEN".into()),
            hosts: vec!["acme.atlassian.net".into()],
            key: VaultKey {
                item: "b2a0".into(),
                name: "Jira".into(),
            },
        }
    }

    #[test]
    fn auth_round_trips_tagged_by_source_and_debug_hides_the_token() {
        let a = jira();
        let v = serde_json::to_value(&a).unwrap();
        assert_eq!(v["source"], "vault");
        assert_eq!(v["token"], "ATATT3xSECRETTOKEN");
        assert_eq!(serde_json::from_value::<TrackerAuth>(v).unwrap(), a);
        let dbg = format!("{a:?}");
        assert!(dbg.contains("***") && !dbg.contains("SECRETTOKEN"), "{dbg}");
        let gh: TrackerAuth =
            serde_json::from_str(r#"{"source":"gh","account":"github.com"}"#).unwrap();
        assert_eq!(gh.tracker(), Tracker::Github);
        assert!(gh.check().is_ok());
        assert!(a.check().is_ok());
    }

    #[test]
    fn auth_rules() {
        let with = |f: &dyn Fn(&mut TrackerAuth)| {
            let mut a = jira();
            f(&mut a);
            a.check()
        };
        let set_site = |s: &str| {
            let s = s.to_owned();
            move |a: &mut TrackerAuth| {
                if let TrackerAuth::Vault { site, .. } = a {
                    *site = Some(s.clone());
                }
            }
        };
        assert!(with(&set_site("evil.com")).is_err());
        assert!(with(&set_site("Acme.atlassian.net")).is_err());
        assert!(
            with(&|a| if let TrackerAuth::Vault { api, .. } = a {
                *api = Some(JiraApi::Gateway)
            })
            .is_err()
        );
        assert!(
            with(&|a| if let TrackerAuth::Vault { api, .. } = a {
                *api = None
            })
            .is_ok()
        );
        assert!(
            with(&|a| if let TrackerAuth::Vault { api, cloud_id, .. } = a {
                *api = Some(JiraApi::Gateway);
                *cloud_id = Some("0f1e-22".into());
            })
            .is_ok()
        );
        assert!(
            with(&|a| if let TrackerAuth::Vault { email, .. } = a {
                *email = None
            })
            .is_err()
        );
        assert!(
            with(&|a| if let TrackerAuth::Vault { account, .. } = a {
                *account = "jira:other.atlassian.net".into()
            })
            .is_err()
        );
        assert!(
            TrackerAuth::Gh {
                account: "x".into()
            }
            .check()
            .is_err()
        );
    }

    #[test]
    fn issue_input_is_a_string_or_a_ref() {
        let p: TrackerIssueParams = serde_json::from_str(
            r#"{"auth":{"source":"gh","account":"github.com"},"ref":"gh:o/r#1"}"#,
        )
        .unwrap();
        assert_eq!(p.issue, IssueInput::Text("gh:o/r#1".into()));
        let p: TrackerIssueParams = serde_json::from_str(
            r#"{"auth":{"source":"gh","account":"github.com"},"ref":{"tracker":"github","account":"github.com","key":"o/r#1"}}"#,
        )
        .unwrap();
        assert!(matches!(p.issue, IssueInput::Ref(r) if r.key == "o/r#1" && r.url.is_empty()));
    }

    #[test]
    fn defaults_and_outcome_encoding() {
        let w: WriteBackSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(w, WriteBackSettings::default());
        let c: TaskCleanupParams = serde_json::from_str("{}").unwrap();
        assert!(c.dry_run);
        assert_eq!(
            serde_json::to_value(Outcome::Exited(3)).unwrap(),
            serde_json::json!({"kind": "exited", "code": 3})
        );
        assert_eq!(
            serde_json::to_value(Outcome::Done).unwrap(),
            serde_json::json!({"kind": "done"})
        );
        let r: TaskRemoveParams = serde_json::from_str(r#"{"task":"a","force":true}"#).unwrap();
        assert!(r.options.force && !r.options.drop_pending);
    }
}
