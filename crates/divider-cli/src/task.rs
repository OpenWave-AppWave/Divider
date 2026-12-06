//! `divider task …` (spec 020 contracts/cli.md): start an agent on a
//! tracker issue in its own worktree, list and manage tasks of a host.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use divider_client::task::{
    Credential, PromptNotes, PromptState, RemoveOptions, SessionState, TaskCreate, TaskInfo,
    Tracker, TrackerAuth, TrackerIssueParams, TrackerSearchParams, WriteBackSettings,
    WriteBackState,
};
use divider_client::tracker::refs::{self, RefInput};
use divider_client::trackers::{self, Account, Purpose, Trackers};
use divider_client::vault::Vault;
use divider_client::{AgentState, Client, Error, code};
use serde_json::json;

use crate::agent::{self, HostArg, exit};
use crate::term::{self, Input};
use crate::vault::{self as v, Fail};

pub const NEW_HELP: &str = "The prompt comes from the issue tracker and was written by other people; the agent will act on it with full permissions. Read it before you confirm.";

#[derive(Args, Debug)]
pub struct TaskArgs {
    #[command(subcommand)]
    pub action: TaskAction,
}

#[derive(Subcommand, Debug)]
pub enum TaskAction {
    /// Start an agent on an issue (jira:KEY, gh:owner/repo#N, gh:#N, an issue URL)
    #[command(after_help = NEW_HELP)]
    New(NewArgs),
    /// Issues assigned to you (not done), or a search
    Issues(IssuesArgs),
    /// Tasks of the host
    List(ListArgs),
    /// A task's details and write-backs
    Show(ShowArgs),
    /// Write back now
    Finish(OneArgs),
    /// Retry failed or pending write-backs now (re-arms tasks waiting for sign-in first)
    Retry(OneArgs),
    /// Send an undelivered prompt (once)
    Deliver(OneArgs),
    /// Turn write-back on or off
    WriteBack(WriteBackArgs),
    /// Remove a task: its worktree, and its branch when merged
    Remove(RemoveArgs),
    /// Remove merged, clean, ended tasks
    Cleanup(CleanupArgs),
    /// Tracker accounts of this computer (trackers.toml)
    Accounts(AccountsArgs),
}

#[derive(Args, Debug)]
pub struct NewArgs {
    /// The issue: jira:KEY, jira@ACCOUNT:KEY, KEY, gh:owner/repo#N, gh:#N or its URL
    pub issue: String,
    #[command(flatten)]
    pub host: HostArg,
    /// Repository folder on the host
    #[arg(long, value_name = "DIR")]
    pub repo: Option<String>,
    /// Start the branch from this ref (default: the checked-out commit)
    #[arg(long, value_name = "REF")]
    pub base: Option<String>,
    /// Branch name (default: <KEY>-<slug>)
    #[arg(long, value_name = "NAME")]
    pub branch: Option<String>,
    /// A separate worktree (the default)
    #[arg(long, conflicts_with = "no_worktree")]
    pub worktree: bool,
    /// Work in the repository folder as it is
    #[arg(long)]
    pub no_worktree: bool,
    /// Agent command (default from trackers.toml, else claude)
    #[arg(long, value_name = "CMD")]
    pub agent: Option<String>,
    /// A vault key for the agent (repeatable)
    #[arg(long = "key", value_name = "NAME")]
    pub keys: Vec<String>,
    /// Post nothing on the issue
    #[arg(long)]
    pub no_write_back: bool,
    /// Jira status at start
    #[arg(long, value_name = "NAME")]
    pub start_status: Option<String>,
    /// Jira status when the agent finishes
    #[arg(long, value_name = "NAME")]
    pub finish_status: Option<String>,
    /// Quiet minutes before writing back (0-1440)
    #[arg(long, value_name = "MINUTES")]
    pub settle: Option<u32>,
    /// Account name from trackers.toml
    #[arg(long, value_name = "NAME")]
    pub account: Option<String>,
    /// Start without asking (required without a terminal)
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct IssuesArgs {
    #[command(flatten)]
    pub host: HostArg,
    #[arg(long, value_name = "NAME")]
    pub account: Option<String>,
    /// GitHub: only this repository's issues (default: the current one)
    #[arg(long, value_name = "DIR")]
    pub repo: Option<String>,
    /// GitHub: every repository
    #[arg(long)]
    pub all_repos: bool,
    /// Text or issue key; none = assigned to you
    pub query: Option<String>,
}

#[derive(Args, Debug)]
pub struct ListArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Uncommitted changes, unpushed commits, merged, missing worktree
    #[arg(long)]
    pub git: bool,
}

#[derive(Args, Debug)]
pub struct ShowArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Print the prompt that was sent
    #[arg(long)]
    pub prompt: bool,
    /// Task id, issue key or branch
    pub task: String,
}

#[derive(Args, Debug)]
pub struct OneArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Task id, issue key or branch
    pub task: String,
}

#[derive(Args, Debug)]
pub struct WriteBackArgs {
    #[command(flatten)]
    pub host: HostArg,
    pub task: String,
    /// on or off
    #[arg(value_parser = ["on", "off"])]
    pub state: String,
}

#[derive(Args, Debug)]
pub struct RemoveArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Also with uncommitted changes or unpushed commits
    #[arg(long)]
    pub force: bool,
    /// Delete the branch even if the task did not create it (-D with --force)
    #[arg(long)]
    pub delete_branch: bool,
    /// Drop pending write-backs without asking
    #[arg(long)]
    pub yes: bool,
    pub task: String,
}

#[derive(Args, Debug)]
pub struct CleanupArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Remove without asking
    #[arg(long)]
    pub yes: bool,
}

#[derive(Args, Debug)]
pub struct AccountsArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Test each account on the host (signed-in user or the error)
    #[arg(long)]
    pub check: bool,
}

/// A step's failure: exit code and message.
type R<T> = Result<T, (u8, String)>;

fn usage(m: impl Into<String>) -> (u8, String) {
    (2, m.into())
}

fn from_client(e: &Error) -> (u8, String) {
    let c = match e {
        Error::Rpc(r) if matches!(r.code, code::TRACKER_ISSUE_NOT_FOUND | code::TASK_NOT_FOUND) => {
            exit::NOT_FOUND
        }
        _ => agent::error_code(e),
    };
    (c, agent::error_message(e))
}

fn from_fail(f: Fail) -> (u8, String) {
    match f {
        Fail::Code(c, m) => (c, m),
        Fail::Client(e) => from_client(&e),
    }
}

fn host_label(h: &HostArg) -> String {
    h.host.clone().unwrap_or_else(|| "local".into())
}

fn too_old(host: &str) -> (u8, String) {
    (
        exit::ERROR,
        format!("Divider on {host} is too old for tasks; reconnect to update it"),
    )
}

pub async fn run(
    a: &TaskArgs,
    input: &Input,
    connect: impl AsyncFn(Option<String>) -> Result<Client, Error>,
) -> ExitCode {
    let trackers = match Trackers::load() {
        Ok(t) => t,
        Err(m) => return agent::fail(2, &m),
    };
    let r = match &a.action {
        TaskAction::Accounts(x) if !x.check => accounts(x, &trackers, None, input).await,
        action => {
            let host = match action {
                TaskAction::New(x) => &x.host,
                TaskAction::Issues(x) => &x.host,
                TaskAction::List(x) => &x.host,
                TaskAction::Show(x) => &x.host,
                TaskAction::Finish(x) | TaskAction::Retry(x) | TaskAction::Deliver(x) => &x.host,
                TaskAction::WriteBack(x) => &x.host,
                TaskAction::Remove(x) => &x.host,
                TaskAction::Cleanup(x) => &x.host,
                TaskAction::Accounts(x) => &x.host,
            };
            match connect(host.host.clone()).await {
                Err(e) => Err(from_client(&e)),
                Ok(c) if !c.has_tasks() => Err(too_old(&host_label(host))),
                Ok(c) => dispatch(action, &trackers, &c, input).await,
            }
        }
    };
    match r {
        Ok(code) => code,
        Err((c, m)) => agent::fail(c, &m),
    }
}

async fn dispatch(
    action: &TaskAction,
    trackers: &Trackers,
    c: &Client,
    input: &Input,
) -> R<ExitCode> {
    match action {
        TaskAction::New(x) => new(x, trackers, c, input).await,
        TaskAction::Issues(x) => issues(x, trackers, c, input).await,
        TaskAction::List(x) => list(x, c).await,
        TaskAction::Show(x) => show(x, c).await,
        TaskAction::Finish(x) => one(c, c.task_finish(&x.task).await, "write-back due now"),
        TaskAction::Retry(x) => retry(x, trackers, c, input).await,
        TaskAction::Deliver(x) => one(c, c.task_deliver(&x.task).await, "sending the prompt"),
        TaskAction::WriteBack(x) => {
            let on = x.state == "on";
            one(
                c,
                c.task_write_back(&x.task, on).await,
                if on {
                    "write-back on"
                } else {
                    "write-back off"
                },
            )
        }
        TaskAction::Remove(x) => remove(x, c, input).await,
        TaskAction::Cleanup(x) => cleanup(x, c, input).await,
        TaskAction::Accounts(x) => accounts(x, trackers, Some(c), input).await,
    }
}

fn one(_c: &Client, r: Result<TaskInfo, Error>, done: &str) -> R<ExitCode> {
    let t = r.map_err(|e| from_client(&e))?;
    if agent::json_out() {
        println!("{}", json!({ "task": t }));
    } else {
        println!(
            "{} · {}: {done} ({})",
            t.id,
            t.issue.key,
            write_back_text(&t)
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// The unlocked vault (asked for once per command).
struct VaultCell<'a> {
    input: &'a Input,
    vault: Option<Vault>,
}

impl VaultCell<'_> {
    async fn auth(&mut self, account: Account<'_>, host: &str, purpose: Purpose) -> R<TrackerAuth> {
        if account.vault_item().is_some() && self.vault.is_none() {
            self.vault = Some(v::unlock(self.input).await.map_err(from_fail)?);
        }
        trackers::auth_for(account, self.vault.as_ref(), host, purpose).map_err(usage)
    }
}

/// The issue's repository: `--repo`, else the current folder when this
/// computer is the host, else the latest task's repository for the same
/// project/repository.
async fn pick_repo(x: &NewArgs, c: &Client, r: &RefInput) -> R<String> {
    if let Some(repo) = &x.repo {
        return Ok(repo.clone());
    }
    let here = x.host.host.as_deref().is_none_or(|h| h == "local");
    if here && let Ok(d) = std::env::current_dir() {
        return Ok(d.to_string_lossy().into_owned());
    }
    let tasks = c.task_list(false).await.map_err(|e| from_client(&e))?;
    let same = |t: &&TaskInfo| match r {
        RefInput::Jira { key, .. } => {
            t.issue.tracker == Tracker::Jira
                && t.issue.key.split('-').next() == key.split('-').next()
        }
        RefInput::GitHub {
            repo: Some(repo), ..
        } => t.issue.key.starts_with(&format!("{repo}#")),
        RefInput::GitHub { .. } => t.issue.tracker == Tracker::Github,
    };
    tasks
        .iter()
        .find(same)
        .map(|t| t.repo.clone())
        .ok_or_else(|| usage("give --repo (the repository folder on the host)"))
}

fn notes_lines(tracker: Tracker, host: &str, n: &PromptNotes) -> Vec<String> {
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

/// `$VISUAL`, `$EDITOR`, else `vi` (`notepad` on Windows) on a private
/// temporary file; the edited text.
fn edit(text: &str) -> R<String> {
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|e| !e.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|e| !e.trim().is_empty())
        })
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".into()
            } else {
                "vi".into()
            }
        });
    let path = temp_file()?;
    let result = (|| {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        opts.open(&path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| (exit::ERROR, format!("{}: {e}", path.display())))?;
        let mut words = editor.split_whitespace();
        let program = words.next().unwrap_or("vi");
        let status = std::process::Command::new(program)
            .args(words)
            .arg(&path)
            .status()
            .map_err(|e| (exit::ERROR, format!("cannot run {program}: {e}")))?;
        if !status.success() {
            return Err((
                exit::ERROR,
                format!("{program} failed ({status}); nothing started"),
            ));
        }
        std::fs::read_to_string(&path)
            .map_err(|e| (exit::ERROR, format!("{}: {e}", path.display())))
    })();
    let _ = std::fs::remove_file(&path);
    result
}

/// A new file name in Divider's temporary folder.
pub(crate) fn temp_file() -> R<PathBuf> {
    let dir = std::env::temp_dir().join("divider");
    divider_client::vault::path::create_dir(&dir)
        .map_err(|e| (exit::ERROR, format!("{}: {e}", dir.display())))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok(dir.join(format!("task-prompt-{}-{stamp}.md", std::process::id())))
}

async fn new(x: &NewArgs, trackers: &Trackers, c: &Client, input: &Input) -> R<ExitCode> {
    let host = host_label(&x.host);
    let r = refs::parse(&x.issue, true).map_err(|m| (exit::NOT_FOUND, m))?;
    let account = trackers.for_ref(&r, x.account.as_deref()).map_err(usage)?;
    let repo = pick_repo(x, c, &r).await?;
    let info = c
        .task_repo(&repo, None)
        .await
        .map_err(|e| from_client(&e))?;
    let mut vault = VaultCell { input, vault: None };
    let auth = vault.auth(account, &host, Purpose::Read).await?;
    let issue = c
        .tracker_issue(TrackerIssueParams {
            auth,
            issue: divider_client::task::IssueInput::Text(x.issue.clone()),
            repo: Some(info.root.clone()),
        })
        .await
        .map_err(|e| from_client(&e))?;
    let worktree = !x.no_worktree && trackers.task.worktree || x.worktree;
    let branch = x.branch.clone().unwrap_or_else(|| issue.branch.clone());
    let mut prompt = divider_client::tracker::prompt::replace_branch_line(
        &issue.prompt,
        Some(&issue.branch),
        worktree.then_some(branch.as_str()),
    )
    .unwrap_or_else(|| issue.prompt.clone());
    let check = if worktree {
        Some(
            c.task_repo(&info.root, Some(&branch))
                .await
                .map_err(|e| from_client(&e))?,
        )
    } else {
        None
    };
    if let Some(at) = check.as_ref().and_then(|i| i.branch_worktree.clone()) {
        return Err((
            exit::ERROR,
            format!("branch {branch} is checked out in {at}"),
        ));
    }
    let tracker = issue.issue.issue.tracker;
    let agent_cmd = x
        .agent
        .clone()
        .unwrap_or_else(|| trackers.task.agent().to_owned());
    let agent_argv = agent::command_argv(std::slice::from_ref(&agent_cmd));
    let enabled = !x.no_write_back && account.write_back();
    let (start_default, finish_default) = match account {
        Account::Jira(j) => (j.start_status.clone(), j.finish_status.clone()),
        Account::GitHub(_) => (None, None),
    };
    let settle = x.settle.unwrap_or(trackers.task.settle_minutes);
    if settle > 1440 {
        return Err(usage("--settle is 0-1440 minutes"));
    }
    let settings = WriteBackSettings {
        enabled,
        comment: true,
        start_status: x
            .start_status
            .clone()
            .or(start_default)
            .filter(|_| tracker == Tracker::Jira),
        finish_status: x
            .finish_status
            .clone()
            .or(finish_default)
            .filter(|_| tracker == Tracker::Jira),
        settle_secs: settle * 60,
    };
    // The preview.
    let tty = std::io::stdout().is_terminal();
    let print = |prompt: &str| {
        let mut lines = vec![
            format!(
                "{} · {} ({})",
                issue.issue.issue.key, issue.issue.title, issue.issue.issue.url
            ),
            format!("repository  {}", info.main),
        ];
        if worktree {
            let wt = check
                .as_ref()
                .and_then(|i| i.worktree_path.clone())
                .unwrap_or_default();
            let exists = if check.as_ref().and_then(|i| i.branch_exists) == Some(true) {
                " (exists — the task continues on it)"
            } else {
                ""
            };
            lines.push(format!("branch      {branch}{exists}"));
            lines.push(format!("worktree    {wt}"));
        } else {
            lines.push("worktree    none (the repository folder as it is)".into());
        }
        lines.push(format!("agent       {agent_cmd}"));
        if !x.keys.is_empty() {
            lines.push(format!("keys        {}", x.keys.join(", ")));
        }
        lines.push(format!(
            "write-back  {}",
            if !settings.enabled {
                "off".to_owned()
            } else {
                let mut s = format!("on, after {settle} quiet minutes");
                if let Some(f) = &settings.finish_status {
                    s.push_str(&format!(", then move to {f:?}"));
                }
                if let Some(st) = &settings.start_status {
                    s.push_str(&format!("; at start move to {st:?}"));
                }
                s
            }
        ));
        lines.push(String::new());
        lines.extend(notes_lines(tracker, &host, &issue.notes));
        lines.push(String::new());
        let out = lines.join("\n");
        if tty {
            println!("{out}\n\n{prompt}");
        } else {
            eprintln!("{out}\n\n{prompt}");
        }
    };
    if !x.yes {
        if !std::io::stdin().is_terminal() {
            return Err(usage(format!(
                "confirm with --yes; the prompt comes from {} and the agent will act on it",
                tracker.label()
            )));
        }
        print(&prompt);
        loop {
            let a = v::ask_line(input, "Start this task? [y]es / [e]dit / [N]o")
                .await
                .map_err(from_fail)?;
            match a.to_ascii_lowercase().as_str() {
                "y" | "yes" => break,
                "e" | "edit" => {
                    prompt = edit(&prompt)?;
                    if prompt.trim().is_empty() {
                        return Err((exit::ERROR, "the prompt is empty; nothing started".into()));
                    }
                    print(&prompt);
                }
                _ => return Err((exit::ERROR, "not started".into())),
            }
        }
    }
    let grants = if x.keys.is_empty() {
        Vec::new()
    } else {
        v::session_keys(c, x.host.host.as_deref(), Some(&info.root), &x.keys, input)
            .await
            .map_err(from_fail)?
            .1
    };
    let wb_auth = if settings.enabled {
        Some(vault.auth(account, &host, Purpose::WriteBack).await?)
    } else {
        None
    };
    let (cols, rows) = if tty { term::size() } else { (120, 40) };
    let created = c
        .task_create(TaskCreate {
            issue: issue.issue.issue.clone(),
            title: issue.issue.title.clone(),
            repo: info.root.clone(),
            base: x.base.clone(),
            worktree,
            branch: worktree.then(|| branch.clone()),
            agent: agent_argv,
            prompt,
            grants,
            write_back: settings,
            auth: wb_auth,
            cols,
            rows,
        })
        .await
        .map_err(|e| from_client(&e))?;
    let t = &created.task;
    if !agent::json_out() {
        println!(
            "task {} · {} · {} · session {} (id {})",
            t.id,
            t.branch.as_deref().unwrap_or("-"),
            t.worktree.as_deref().unwrap_or(&t.repo),
            created.session.name,
            created.session.id
        );
    }
    // Up to 3 minutes for the prompt.
    let deadline = Instant::now() + Duration::from_secs(180);
    let state = loop {
        let s = c.task_show(&t.id).await.map_err(|e| from_client(&e))?;
        if s.task.prompt_state != PromptState::Waiting {
            break (s.task.prompt_state, s.task.prompt_error);
        }
        let blocked = c
            .list_sessions()
            .await
            .ok()
            .and_then(|l| l.into_iter().find(|x| x.id == created.session.id))
            .is_some_and(|x| x.status.state == AgentState::Blocked);
        if blocked || Instant::now() >= deadline {
            break (PromptState::Waiting, None);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    if agent::json_out() {
        let word = match state.0 {
            PromptState::Delivered => "delivered",
            PromptState::Failed => "failed",
            PromptState::Waiting => "waiting",
        };
        println!(
            "{}",
            json!({"task": created.task, "session": created.session, "prompt": word})
        );
    } else {
        match state {
            (PromptState::Delivered, _) => println!("prompt delivered"),
            (PromptState::Failed, why) => println!(
                "prompt not delivered: {} (divider task deliver {})",
                why.unwrap_or_default(),
                t.id
            ),
            (PromptState::Waiting, _) => println!(
                "prompt waiting (the agent needs you: divider attach {})",
                created.session.name
            ),
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn issues(x: &IssuesArgs, trackers: &Trackers, c: &Client, input: &Input) -> R<ExitCode> {
    let host = host_label(&x.host);
    let account = match &x.account {
        Some(n) => trackers
            .by_name(n)
            .ok_or_else(|| usage(format!("no tracker account named {n:?} in trackers.toml")))?,
        None => *trackers
            .accounts()
            .first()
            .ok_or_else(|| usage("no tracker account in trackers.toml"))?,
    };
    let repo = if account.tracker() == Tracker::Github && !x.all_repos {
        let here = x.host.host.as_deref().is_none_or(|h| h == "local");
        let dir = x.repo.clone().or_else(|| {
            here.then(|| {
                std::env::current_dir()
                    .ok()
                    .map(|d| d.to_string_lossy().into_owned())
            })
            .flatten()
        });
        match dir {
            Some(d) => c.task_repo(&d, None).await.ok().and_then(|i| i.github),
            None => None,
        }
    } else {
        None
    };
    let auth = VaultCell { input, vault: None }
        .auth(account, &host, Purpose::Read)
        .await?;
    let query = x.query.clone().filter(|q| !q.trim().is_empty());
    let r = c
        .tracker_search(TrackerSearchParams {
            auth,
            mine: query.is_none(),
            query,
            repo,
            limit: None,
        })
        .await
        .map_err(|e| from_client(&e))?;
    if agent::json_out() {
        println!("{}", json!({ "issues": r.issues }));
    } else if r.issues.is_empty() {
        println!("no issues");
    } else {
        let rows: Vec<[String; 4]> = r
            .issues
            .iter()
            .map(|i| {
                [
                    i.issue.key.clone(),
                    i.title.clone(),
                    i.status.clone(),
                    i.updated.chars().take(10).collect(),
                ]
            })
            .collect();
        table(&["KEY", "TITLE", "STATUS", "UPDATED"], &rows);
    }
    Ok(ExitCode::SUCCESS)
}

/// `posted 3m`, `pending · retry 4m`, `sign-in needed`, …
pub fn write_back_text(t: &TaskInfo) -> String {
    let now = divider_client::vault::now_ms();
    let ago = |ms: u64| short_age(now.saturating_sub(ms));
    let until = |ms: u64| short_age(ms.saturating_sub(now));
    let w = &t.write_back;
    match w.state {
        WriteBackState::Off => "off".into(),
        WriteBackState::Idle => "idle".into(),
        WriteBackState::Settling => match w.settle_at_ms {
            Some(at) => format!("settling {}", until(at)),
            None => "settling".into(),
        },
        WriteBackState::Pending => match w.next_attempt_ms {
            Some(at) => format!("pending · retry {}", until(at)),
            None => "pending".into(),
        },
        WriteBackState::Posted => match w.last_posted_ms {
            Some(at) => format!("posted {}", ago(at)),
            None => "posted".into(),
        },
        WriteBackState::NeedsCredential => "sign-in needed".into(),
        WriteBackState::Failed => "failed".into(),
    }
}

/// `45s`, `3m`, `2h`, `4d`.
pub fn short_age(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

fn session_text(t: &TaskInfo) -> String {
    match t.session_state {
        SessionState::Running => "running".into(),
        SessionState::Exited => match t.exit_code {
            Some(c) => format!("exited {c}"),
            None => "exited".into(),
        },
        SessionState::Lost => "lost".into(),
    }
}

fn prompt_text(s: PromptState) -> &'static str {
    match s {
        PromptState::Waiting => "waiting",
        PromptState::Delivered => "delivered",
        PromptState::Failed => "not delivered",
    }
}

fn git_text(t: &TaskInfo) -> String {
    let Some(g) = &t.git else {
        return String::new();
    };
    let mut f = Vec::new();
    if g.missing {
        f.push("missing".to_owned());
    }
    if g.dirty {
        f.push("dirty".into());
    }
    if g.unpushed > 0 {
        f.push(format!("↑{}", g.unpushed));
    }
    if g.merged {
        f.push("merged".into());
    }
    f.join(" ")
}

fn table<const N: usize>(head: &[&str; N], rows: &[[String; N]]) {
    let mut w = [0usize; N];
    for (i, h) in head.iter().enumerate() {
        w[i] = unicode_width::UnicodeWidthStr::width(*h);
    }
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(unicode_width::UnicodeWidthStr::width(c.as_str()).min(60));
        }
    }
    let line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            let c: String = c.chars().take(60).collect();
            let pad = w[i].saturating_sub(unicode_width::UnicodeWidthStr::width(c.as_str()));
            s.push_str(&c);
            if i + 1 < N {
                s.push_str(&" ".repeat(pad + 2));
            }
        }
        s.trim_end().to_owned()
    };
    println!("{}", line(head.to_vec()));
    for r in rows {
        println!("{}", line(r.iter().map(String::as_str).collect()));
    }
}

async fn list(x: &ListArgs, c: &Client) -> R<ExitCode> {
    let tasks = c.task_list(x.git).await.map_err(|e| from_client(&e))?;
    if agent::json_out() {
        println!("{}", json!({ "tasks": tasks }));
        return Ok(ExitCode::SUCCESS);
    }
    if tasks.is_empty() {
        println!("no tasks");
        return Ok(ExitCode::SUCCESS);
    }
    let rows: Vec<[String; 8]> = tasks
        .iter()
        .map(|t| {
            [
                t.id.clone(),
                t.issue.key.clone(),
                t.title.clone(),
                t.branch.clone().unwrap_or_else(|| "-".into()),
                session_text(t),
                prompt_text(t.prompt_state).into(),
                write_back_text(t),
                git_text(t),
            ]
        })
        .collect();
    table(
        &[
            "ID",
            "KEY",
            "TITLE",
            "BRANCH",
            "SESSION",
            "PROMPT",
            "WRITE-BACK",
            "GIT",
        ],
        &rows,
    );
    Ok(ExitCode::SUCCESS)
}

async fn show(x: &ShowArgs, c: &Client) -> R<ExitCode> {
    let s = c.task_show(&x.task).await.map_err(|e| from_client(&e))?;
    if x.prompt {
        print!("{}", s.prompt);
        return Ok(ExitCode::SUCCESS);
    }
    if agent::json_out() {
        println!("{}", json!(s));
        return Ok(ExitCode::SUCCESS);
    }
    let t = &s.task;
    println!("{} · {}", t.issue.key, t.title);
    println!("issue       {}", t.issue.url);
    println!("task        {}", t.id);
    println!("repository  {}", t.repo);
    println!("branch      {}", t.branch.as_deref().unwrap_or("-"));
    println!("worktree    {}", t.worktree.as_deref().unwrap_or("none"));
    println!("agent       {}", t.agent.join(" "));
    println!(
        "session     {}{}",
        session_text(t),
        t.session.map(|s| format!(" (id {s})")).unwrap_or_default()
    );
    println!(
        "prompt      {}{}",
        prompt_text(t.prompt_state),
        t.prompt_error
            .as_deref()
            .map(|e| format!(": {e}"))
            .unwrap_or_default()
    );
    println!("write-back  {}", write_back_text(t));
    if let Some(e) = &t.write_back.last_error {
        println!("last error  {e}");
    }
    if let Some(ts) = &t.write_back.transitions_available {
        println!("available   {}", ts.join(", "));
    }
    for e in &s.entries {
        let what = match e.kind {
            divider_client::task::EntryKind::Comment => "comment".to_owned(),
            divider_client::task::EntryKind::StartTransition => {
                format!("start → {}", e.target.as_deref().unwrap_or(""))
            }
            divider_client::task::EntryKind::FinishTransition => {
                format!("finish → {}", e.target.as_deref().unwrap_or(""))
            }
        };
        let state = match e.state {
            divider_client::task::EntryState::Pending => "pending",
            divider_client::task::EntryState::Posted => "posted",
            divider_client::task::EntryState::Failed => "failed",
            divider_client::task::EntryState::NeedsCredential => "sign-in needed",
        };
        let extra = e
            .link
            .clone()
            .or_else(|| e.last_error.clone())
            .unwrap_or_default();
        println!("  #{} {what}: {state} {extra}", e.seq);
    }
    Ok(ExitCode::SUCCESS)
}

async fn retry(x: &OneArgs, trackers: &Trackers, c: &Client, input: &Input) -> R<ExitCode> {
    let s = c.task_show(&x.task).await.map_err(|e| from_client(&e))?;
    let t = &s.task;
    let needs = t.write_back.state == WriteBackState::NeedsCredential
        || t.write_back.credential == Credential::Needs;
    if needs
        && let Some(account) = trackers
            .by_id(&t.issue.account)
            .filter(|a| a.vault_item().is_some())
    {
        let auth = VaultCell { input, vault: None }
            .auth(account, &host_label(&x.host), Purpose::Arm)
            .await?;
        c.task_arm(auth, Some(&t.id))
            .await
            .map_err(|e| from_client(&e))?;
    }
    one(c, c.task_retry(&t.id).await, "retrying now")
}

fn confirm_needed(input_yes: bool) -> bool {
    !input_yes && std::io::stdin().is_terminal()
}

async fn remove(x: &RemoveArgs, c: &Client, input: &Input) -> R<ExitCode> {
    let mut opts = RemoveOptions {
        force: x.force,
        delete_branch: x.delete_branch,
        drop_pending: x.yes,
    };
    let r = match c.task_remove(&x.task, opts.clone()).await {
        Err(Error::Rpc(e)) if e.code == code::TASK_REFUSED => {
            let reasons: Vec<String> = e
                .data
                .as_ref()
                .and_then(|d| serde_json::from_value(d["reasons"].clone()).ok())
                .unwrap_or_default();
            if reasons != ["pending_write_back"] || !confirm_needed(x.yes) {
                return Err((exit::ERROR, e.message));
            }
            let ok = v::ask_line(
                input,
                &format!(
                    "{}. Drop them and remove the task? [y/N]",
                    e.message.trim_start_matches("not removed: ")
                ),
            )
            .await
            .map_err(from_fail)?;
            if !ok.eq_ignore_ascii_case("y") && !ok.eq_ignore_ascii_case("yes") {
                return Err((exit::ERROR, "not removed".into()));
            }
            opts.drop_pending = true;
            c.task_remove(&x.task, opts).await
        }
        r => r,
    }
    .map_err(|e| from_client(&e))?;
    if agent::json_out() {
        println!("{}", json!(r));
    } else {
        println!(
            "removed{}{}",
            if r.removed_worktree {
                " the worktree"
            } else {
                ""
            },
            if r.deleted_branch {
                " and the branch"
            } else {
                ""
            }
        );
        if let Some(k) = r.kept_branch_reason {
            println!("branch kept: {k}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn cleanup(x: &CleanupArgs, c: &Client, input: &Input) -> R<ExitCode> {
    let dry = c.task_cleanup(true).await.map_err(|e| from_client(&e))?;
    let names: Vec<String> = dry
        .candidates
        .iter()
        .map(|t| format!("{} ({})", t.issue.key, t.branch.as_deref().unwrap_or("-")))
        .collect();
    let go = if dry.candidates.is_empty() {
        false
    } else if x.yes {
        true
    } else if std::io::stdin().is_terminal() {
        let a = v::ask_line(
            input,
            &format!(
                "Remove {} merged worktrees: {}? [y/N]",
                names.len(),
                names.join(", ")
            ),
        )
        .await
        .map_err(from_fail)?;
        a.eq_ignore_ascii_case("y") || a.eq_ignore_ascii_case("yes")
    } else {
        false
    };
    let done = if go {
        Some(c.task_cleanup(false).await.map_err(|e| from_client(&e))?)
    } else {
        None
    };
    if agent::json_out() {
        println!("{}", json!(done.as_ref().unwrap_or(&dry)));
        return Ok(ExitCode::SUCCESS);
    }
    match done {
        None if names.is_empty() => println!("nothing to clean up"),
        None => println!("merged, clean, ended: {}", names.join(", ")),
        Some(d) => {
            println!("removed {} tasks", d.removed.len());
            for f in &d.failed {
                println!("not removed {}: {}", f.task, f.reason);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn accounts(
    x: &AccountsArgs,
    trackers: &Trackers,
    c: Option<&Client>,
    input: &Input,
) -> R<ExitCode> {
    let host = host_label(&x.host);
    let mut vault = VaultCell { input, vault: None };
    let mut out = Vec::new();
    for a in trackers.accounts() {
        let mut row = json!({"name": a.name(), "tracker": a.tracker(), "id": a.id(), "source": a.source_label()});
        if let Some(c) = c {
            let checked = match vault.auth(a, &host, Purpose::Read).await {
                Ok(auth) => c
                    .tracker_check(auth)
                    .await
                    .map_err(|e| agent::error_message(&e)),
                Err((_, m)) => Err(m),
            };
            match checked {
                Ok(r) => row["user"] = json!(r.user),
                Err(m) => row["error"] = json!(m),
            }
        }
        out.push(row);
    }
    if agent::json_out() {
        println!("{}", json!({ "accounts": out }));
    } else if out.is_empty() {
        println!(
            "no tracker accounts; add them to {}",
            trackers::path()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        );
    } else {
        for r in &out {
            let tail = match (r["user"].as_str(), r["error"].as_str()) {
                (Some(u), _) => format!("  signed in as {u}"),
                (_, Some(e)) => format!("  {e}"),
                _ => String::new(),
            };
            println!(
                "{}  {}  {}{tail}",
                r["name"].as_str().unwrap_or(""),
                r["tracker"].as_str().unwrap_or(""),
                r["source"].as_str().unwrap_or("")
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn new_task_from_a_github_issue_with_yes_and_refusal_without_terminal() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let root = std::env::temp_dir().join(format!("clitask{}", std::process::id() % 100_000));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |dir: &std::path::Path, args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "init.defaultBranch=main",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let repo = root.join("shop");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "first"]);
        git(
            &repo,
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );
        let fake =
            divider_core::testkit::tracker::FakeTracker::start(&["Bearer gho_CLI".into()]).await;
        fake.add_issue("o/r#12", "Crash on start", json!("Steps"));
        let paths = divider_core::paths::Paths::new(&root.join(".divider"), "0.0.1-c");
        paths.create().unwrap();
        let listener = divider_core::ipc::Listener::bind(&paths).unwrap();
        let d = divider_core::server::Daemon::new(paths.clone(), 0);
        d.set_tracker_network(fake.roots(), fake.resolve());
        let gh = root.join("gh");
        std::fs::write(&gh, "#!/bin/sh\necho gho_CLI\n").unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        d.tasks()
            .set_gh(divider_core::task::gh::GhCommand::Program(vec![
                gh.to_string_lossy().into_owned(),
            ]));
        tokio::spawn(d.clone().serve(vec![("0.0.1-c".into(), listener)]));
        let client = crate::target::session_client(paths.socket.clone())
            .await
            .unwrap();
        let trackers = Trackers::parse(
            "[task]\nagent = \"sh -c 'sleep 30'\"\n[[github]]\nname = \"github\"\ntoken = \"gh\"\n",
        )
        .unwrap();
        let input = Input::start();
        let args = |yes: bool| NewArgs {
            issue: "gh:#12".into(),
            host: HostArg { host: None },
            repo: Some(repo.to_string_lossy().into_owned()),
            base: None,
            branch: None,
            worktree: false,
            no_worktree: false,
            agent: None,
            keys: Vec::new(),
            no_write_back: false,
            start_status: None,
            finish_status: None,
            settle: None,
            account: None,
            yes,
        };
        // Tests have no terminal: without --yes nothing starts.
        let e = new(&args(false), &trackers, &client, &input)
            .await
            .unwrap_err();
        assert_eq!(e.0, 2);
        assert!(
            e.1.contains("confirm with --yes; the prompt comes from GitHub"),
            "{}",
            e.1
        );
        assert!(client.task_list(false).await.unwrap().is_empty());
        let _ = new(&args(true), &trackers, &client, &input).await.unwrap();
        let tasks = client.task_list(false).await.unwrap();
        assert_eq!(tasks.len(), 1);
        let t = &tasks[0];
        assert_eq!(
            (t.issue.key.as_str(), t.branch.as_deref()),
            ("o/r#12", Some("12-crash-on-start"))
        );
        assert_eq!(t.write_back.credential, Credential::Gh);
        assert!(root.join("shop.worktrees/12-crash-on-start").is_dir());
        let s = client.task_show("o/r#12").await.unwrap();
        assert!(s.prompt.contains("on branch 12-crash-on-start"));
        // An unknown task is "not found" (exit 3).
        let e = client.task_show("nope").await.unwrap_err();
        assert_eq!(from_client(&e).0, exit::NOT_FOUND);
        if let Some(sid) = t.session {
            let _ = client.kill_session(&sid.to_string()).await;
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ages_and_notes() {
        assert_eq!(short_age(5_000), "5s");
        assert_eq!(short_age(180_000), "3m");
        assert_eq!(short_age(7_200_000), "2h");
        assert_eq!(short_age(3 * 86_400_000), "3d");
        let n = PromptNotes {
            removed_invisible: 3,
            html_comments: 1,
            dropped_comments: 2,
            description_cut: true,
        };
        let lines = notes_lines(Tracker::Github, "vps", &n);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("This text comes from GitHub"));
        assert!(lines[3].contains("2 older comments and the end of the description"));
    }
}
