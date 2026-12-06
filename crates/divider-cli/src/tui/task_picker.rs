//! `^B t`: a new task from a tracker issue (spec 020 contracts/tui.md "Task
//! picker"): the account, the issues (assigned to me or a search), then
//! the task form over the whole pane area with the prompt below it. Tokens
//! come from this machine's vault (password prompt on first use) or `gh` on
//! the host; the form's state is a shared [`Draft`].

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use divider_client::draft::{Draft, SETTLE_CHOICES};
use divider_client::task::{
    IssueInput, IssueSummary, RepoInfo, TaskCreateResult, Tracker, TrackerAuth, TrackerIssueParams,
    TrackerIssueResult, TrackerSearchParams,
};
use divider_client::tracker::refs;
use divider_client::trackers::{self, Account, Purpose, Trackers};
use divider_client::vault::{audit, grant};
use divider_client::{AuditEvent, Error, GrantMode, VaultResolveResult};

use super::app::{App, Mode, Msg, PromptKind, PromptLine, Target};
use super::tasks_view::TasksView;
use super::vault::{Checklist, NO_PROJECT, PASSWORD_LABEL};

/// Search runs this long after the last key.
pub const SEARCH_AFTER: Duration = Duration::from_millis(300);
pub const NO_ACCOUNT: &str =
    "no tracker account: add one with `divider task accounts` or in the desktop's Tracker accounts";

/// contracts/tui.md: a host without `tasks`.
pub fn too_old(host: &str) -> String {
    format!("Divider on {host} is too old for tasks")
}

/// What the task calls send back.
pub enum TaskMsg {
    /// `task.repo` of the space's project folder.
    Repo(Result<RepoInfo, Error>),
    Issues {
        seq: u64,
        result: Result<Vec<IssueSummary>, Error>,
    },
    Issue(Result<Box<TrackerIssueResult>, Error>),
    /// `task.repo` of a repository typed in the form.
    RepoChecked(Result<RepoInfo, Error>),
    /// The vault project folder of the form's repository (keys).
    KeysResolved(Result<VaultResolveResult, Error>),
    Created(Result<Box<TaskCreateResult>, Error>),
    /// The prompt back from `$EDITOR`.
    Edited(Result<String, String>),
}

/// The issue list of step 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issues {
    Loading,
    Ready(Vec<IssueSummary>),
    /// One line instead of the list.
    Failed(String),
    /// Search with fewer than 2 characters.
    Short,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Repository,
    Branch,
    Base,
    Worktree,
    Agent,
    WriteBack,
    Finish,
    Settle,
    Keys,
}

impl Field {
    /// The form's fields; `finish status` only for Jira.
    pub fn all(tracker: Tracker) -> &'static [Field] {
        use Field::*;
        match tracker {
            Tracker::Jira => &[
                Repository, Branch, Base, Worktree, Agent, WriteBack, Finish, Settle, Keys,
            ],
            Tracker::Github => &[
                Repository, Branch, Base, Worktree, Agent, WriteBack, Settle, Keys,
            ],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Field::Repository => "repository",
            Field::Branch => "branch",
            Field::Base => "base",
            Field::Worktree => "worktree",
            Field::Agent => "agent",
            Field::WriteBack => "write-back",
            Field::Finish => "finish status",
            Field::Settle => "settle",
            Field::Keys => "keys",
        }
    }

    fn text(self) -> bool {
        matches!(
            self,
            Field::Repository | Field::Branch | Field::Base | Field::Agent
        )
    }
}

/// Step 3.
pub struct TaskForm {
    pub draft: Draft,
    pub field: usize,
    /// The field being edited on its row.
    pub edit: Option<String>,
    /// The spec 010 checklist while picking keys.
    pub keys: Option<Checklist>,
    /// The vault project and folder the picked keys come from.
    pub keys_project: Option<(String, String)>,
    pub scroll: u16,
    pub error: Option<String>,
    pub starting: bool,
}

impl TaskForm {
    pub fn new(draft: Draft) -> TaskForm {
        TaskForm {
            draft,
            field: 0,
            edit: None,
            keys: None,
            keys_project: None,
            scroll: 0,
            error: None,
            starting: false,
        }
    }

    pub fn fields(&self) -> &'static [Field] {
        Field::all(self.draft.tracker())
    }

    pub fn current(&self) -> Field {
        let f = self.fields();
        f[self.field.min(f.len() - 1)]
    }

    /// A field's value as its row shows it.
    pub fn value(&self, f: Field) -> String {
        let d = &self.draft;
        let tick = |b: bool| if b { "[x]" } else { "[ ]" }.to_owned();
        match f {
            Field::Repository => d.repo.clone(),
            Field::Branch if !d.worktree => format!("{} (no worktree: not used)", d.branch),
            Field::Branch => d.branch.clone(),
            Field::Base if d.base.is_empty() => "HEAD".into(),
            Field::Base => d.base.clone(),
            Field::Worktree => tick(d.worktree),
            Field::Agent => d.agent.clone(),
            Field::WriteBack => tick(d.write_back),
            Field::Finish => d.finish_status.clone().unwrap_or_else(|| "none".into()),
            Field::Settle => format!("{} min", d.settle_minutes),
            Field::Keys if d.keys.is_empty() => "none".into(),
            Field::Keys => d.keys.join(", "),
        }
    }

    fn text_of(&self, f: Field) -> String {
        match f {
            Field::Repository => self.draft.repo.clone(),
            Field::Branch => self.draft.branch.clone(),
            Field::Base => self.draft.base.clone(),
            Field::Agent => self.draft.agent.clone(),
            _ => String::new(),
        }
    }

    /// Enter on a text field: the typed value goes into the draft.
    fn commit(&mut self, f: Field, text: String) {
        let text = text.trim().to_owned();
        match f {
            Field::Repository => {
                self.draft.repo = text;
                self.keys_project = None;
                self.draft.keys.clear();
            }
            Field::Branch => self.draft.set_branch(text),
            Field::Base => self.draft.base = text,
            Field::Agent => self.draft.agent = text,
            _ => {}
        }
    }

    fn toggle(&mut self, f: Field) {
        match f {
            Field::Worktree => {
                let on = !self.draft.worktree;
                self.draft.set_worktree(on);
            }
            Field::WriteBack => self.draft.write_back = !self.draft.write_back,
            Field::Finish => self.draft.cycle_finish(),
            Field::Settle => {
                let now = self.draft.settle_minutes;
                self.draft.settle_minutes = SETTLE_CHOICES
                    .iter()
                    .copied()
                    .find(|m| *m > now)
                    .unwrap_or(SETTLE_CHOICES[0]);
            }
            _ => {}
        }
    }
}

/// The `^B t` overlay.
pub struct TaskPicker {
    pub trackers: Trackers,
    /// The chosen account (index into `trackers.accounts()`); `None` on
    /// step 1.
    pub account: Option<usize>,
    pub cursor: usize,
    /// `assigned to me`, else `search`.
    pub mine: bool,
    pub query: String,
    pub search_at: Option<Instant>,
    pub seq: u64,
    pub issues: Issues,
    /// GitHub: only the space repository's issues.
    pub this_repo: bool,
    /// The space's project folder and its repository once known.
    pub folder: String,
    pub repo: Option<RepoInfo>,
    pub repo_pending: bool,
    /// `Opening PROJ-1…`.
    pub busy: Option<String>,
    pub form: Option<Box<TaskForm>>,
}

impl TaskPicker {
    pub fn new(trackers: Trackers, folder: String) -> TaskPicker {
        let single = trackers.accounts().len() == 1;
        TaskPicker {
            trackers,
            account: single.then_some(0),
            cursor: 0,
            mine: true,
            query: String::new(),
            search_at: None,
            seq: 0,
            issues: Issues::Loading,
            this_repo: true,
            folder,
            repo: None,
            repo_pending: false,
            busy: None,
            form: None,
        }
    }

    pub fn chosen(&self) -> Option<Account<'_>> {
        self.trackers.accounts().get(self.account?).copied()
    }

    pub fn tracker(&self) -> Option<Tracker> {
        self.chosen().map(|a| a.tracker())
    }

    pub fn rows(&self) -> &[IssueSummary] {
        match &self.issues {
            Issues::Ready(r) => r,
            _ => &[],
        }
    }

    /// The repository filter of a GitHub search.
    pub fn repo_filter(&self) -> Option<String> {
        (self.tracker() == Some(Tracker::Github) && self.this_repo)
            .then(|| self.repo.as_ref().and_then(|r| r.github.clone()))
            .flatten()
    }

    /// The title: `New task` on step 1, `Issues · <account>` on step 2.
    pub fn title(&self) -> String {
        match (&self.form, self.chosen()) {
            (Some(f), _) => format!(
                " {} · {} ",
                f.draft.issue.issue.issue.key, f.draft.issue.issue.title
            ),
            (None, Some(a)) => format!(" Issues · {} ", a.name()),
            (None, None) => " New task · account ".into(),
        }
    }
}

/// An issue as `tracker.issue` returned it, as a list row.
fn summary_of(r: &TrackerIssueResult) -> IssueSummary {
    IssueSummary {
        issue: r.issue.issue.clone(),
        title: r.issue.title.clone(),
        status: r.issue.status.clone(),
        kind: r.issue.kind.clone(),
        priority: r.issue.priority.clone(),
        updated: String::new(),
        project: None,
    }
}

/// What to do once the vault is open.
pub enum AfterUnlock {
    Issues,
    Open,
    Keys,
    Start,
}

/// The view the vault password prompt returns to.
pub enum Resume {
    Picker(Box<TaskPicker>, AfterUnlock),
    /// `r` in the tasks view: re-arm task `.1`, then retry.
    Retry(Box<TasksView>, String),
}

impl App {
    fn task_send(&self, f: impl Future<Output = TaskMsg> + Send + 'static) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Msg::Task(f.await));
        });
    }

    /// The account's credential for `purpose`: `Ok(None)` when its token is
    /// in the vault and the vault is locked.
    pub(super) fn tracker_auth(
        &mut self,
        account: Account<'_>,
        purpose: Purpose,
    ) -> Result<Option<TrackerAuth>, String> {
        if account.vault_item().is_some() && self.vault.is_none() {
            return Ok(None);
        }
        let vault = self.vault.as_mut().map(|u| {
            u.used = Instant::now();
            &u.vault
        });
        trackers::auth_for(account, vault, &self.vault_host, purpose).map(Some)
    }

    /// The vault password prompt; `resume` comes back after it.
    pub(super) fn ask_vault(&mut self, resume: Resume) {
        self.mode = Mode::Prompt(PromptLine {
            label: PASSWORD_LABEL.into(),
            text: String::with_capacity(128),
            secret: true,
            kind: PromptKind::TaskVault(Box::new(resume)),
            error: None,
        });
    }

    /// After the vault password: back to the view, doing what waited.
    pub(super) fn resume_task(&mut self, resume: Resume, unlocked: bool) {
        match resume {
            Resume::Picker(p, then) if unlocked => match then {
                AfterUnlock::Issues => self.load_issues(p),
                AfterUnlock::Open => self.open_issue(p),
                AfterUnlock::Keys => self.open_keys(p),
                AfterUnlock::Start => self.start_task(p),
            },
            Resume::Picker(p, _) => self.mode = Mode::TaskPicker(p),
            Resume::Retry(v, id) if unlocked => self.retry_task(v, id),
            Resume::Retry(v, _) => self.mode = Mode::Tasks(v),
        }
    }

    /// `^B t`.
    pub(super) fn open_task_picker(&mut self) {
        let Some(client) = self.client.clone() else {
            return self.note("not connected yet");
        };
        if !client.has_tasks() {
            return self.note(too_old(&self.host));
        }
        let trackers = match Trackers::load() {
            Ok(t) => t,
            Err(e) => return self.note(e),
        };
        if trackers.accounts().is_empty() {
            return self.note(NO_ACCOUNT);
        }
        let folder = self
            .layout
            .space()
            .map(|s| s.project.clone())
            .unwrap_or_default();
        let mut p = Box::new(TaskPicker::new(trackers, folder.clone()));
        if !folder.is_empty() {
            p.repo_pending = true;
            self.task_send(async move { TaskMsg::Repo(client.task_repo(&folder, None).await) });
        }
        if p.account.is_some() && !p.repo_pending {
            self.load_issues(p);
        } else {
            self.mode = Mode::TaskPicker(p);
        }
    }

    pub(super) fn on_task(&mut self, msg: TaskMsg) {
        if !matches!(self.mode, Mode::TaskPicker(_)) {
            // The picker was closed: only a finished start still matters.
            if let TaskMsg::Created(Ok(r)) = msg {
                self.task_started(r);
            }
            return;
        }
        match msg {
            TaskMsg::Repo(r) => {
                let Mode::TaskPicker(mut p) = std::mem::replace(&mut self.mode, Mode::Normal)
                else {
                    return;
                };
                p.repo_pending = false;
                p.repo = r.ok();
                if p.account.is_some() && p.form.is_none() {
                    self.load_issues(p);
                } else {
                    self.mode = Mode::TaskPicker(p);
                }
            }
            TaskMsg::Issues { seq, result } => {
                if let Mode::TaskPicker(p) = &mut self.mode
                    && p.seq == seq
                {
                    p.cursor = 0;
                    p.issues = match result {
                        Ok(rows) => Issues::Ready(rows),
                        Err(e) => Issues::Failed(e.to_string()),
                    };
                }
            }
            TaskMsg::Issue(r) => self.issue_opened(r),
            TaskMsg::RepoChecked(r) => {
                let host = self.host.clone();
                if let Some(f) = self.form() {
                    match r {
                        Ok(info) => {
                            f.draft.repo = info.root;
                            f.error = None;
                        }
                        Err(e) => f.error = Some(format!("Not a git repository on {host}: {e}")),
                    }
                }
            }
            TaskMsg::KeysResolved(r) => self.keys_resolved(r),
            TaskMsg::Created(Ok(r)) => {
                self.mode = Mode::Normal;
                self.task_started(r);
            }
            TaskMsg::Created(Err(e)) => {
                if let Some(f) = self.form() {
                    f.starting = false;
                    f.error = Some(e.to_string());
                }
            }
            TaskMsg::Edited(r) => {
                if let Some(f) = self.form() {
                    match r {
                        Ok(text) if text.trim().is_empty() => {
                            f.error = Some("the prompt is empty; kept the previous one".into());
                        }
                        Ok(text) => {
                            f.draft.set_prompt(text);
                            f.error = None;
                        }
                        Err(e) => f.error = Some(e),
                    }
                }
            }
        }
    }

    fn form(&mut self) -> Option<&mut TaskForm> {
        match &mut self.mode {
            Mode::TaskPicker(p) => p.form.as_deref_mut(),
            _ => None,
        }
    }

    /// The search is due (300 ms after the last key).
    pub(super) fn task_deadline(&self) -> Option<Instant> {
        match &self.mode {
            Mode::TaskPicker(p) => p.search_at,
            Mode::Tasks(v) => Some(v.refresh_at),
            _ => None,
        }
    }

    pub(super) fn task_tick(&mut self, now: Instant) {
        if let Mode::TaskPicker(p) = &self.mode
            && p.search_at.is_some_and(|t| now >= t)
            && let Mode::TaskPicker(p) = std::mem::replace(&mut self.mode, Mode::Normal)
        {
            self.load_issues(p);
        }
        self.tasks_tick(now);
    }

    /// `tracker.search` (or `tracker.issue` for a key or URL typed in the
    /// search).
    fn load_issues(&mut self, mut p: Box<TaskPicker>) {
        p.search_at = None;
        let query = p.query.trim().to_owned();
        if !p.mine && query.chars().count() < 2 {
            p.issues = Issues::Short;
            self.mode = Mode::TaskPicker(p);
            return;
        }
        let (Some(client), Some(account)) = (self.client.clone(), p.chosen()) else {
            self.mode = Mode::TaskPicker(p);
            return;
        };
        let auth = match self.tracker_auth(account, Purpose::Read) {
            Ok(Some(a)) => a,
            Ok(None) => return self.ask_vault(Resume::Picker(p, AfterUnlock::Issues)),
            Err(e) => {
                p.issues = Issues::Failed(e);
                self.mode = Mode::TaskPicker(p);
                return;
            }
        };
        p.seq += 1;
        p.issues = Issues::Loading;
        p.cursor = 0;
        let (seq, mine, repo) = (p.seq, p.mine, p.repo_filter());
        let root = p.repo.as_ref().map(|r| r.root.clone());
        let direct = !mine && refs::parse(&query, true).is_ok() && query.contains(['-', '#', '/']);
        self.mode = Mode::TaskPicker(p);
        self.task_send(async move {
            let result = if direct {
                client
                    .tracker_issue(TrackerIssueParams {
                        auth,
                        issue: IssueInput::Text(query),
                        repo: root,
                    })
                    .await
                    .map(|r| vec![summary_of(&r)])
            } else {
                client
                    .tracker_search(TrackerSearchParams {
                        auth,
                        query: (!mine).then_some(query),
                        mine,
                        repo,
                        limit: None,
                    })
                    .await
                    .map(|r| r.issues)
            };
            TaskMsg::Issues { seq, result }
        });
    }

    /// Enter on an issue: `tracker.issue`, then the form.
    fn open_issue(&mut self, mut p: Box<TaskPicker>) {
        let (Some(client), Some(account)) = (self.client.clone(), p.chosen()) else {
            self.mode = Mode::TaskPicker(p);
            return;
        };
        let Some(row) = p.rows().get(p.cursor).cloned() else {
            self.mode = Mode::TaskPicker(p);
            return;
        };
        let auth = match self.tracker_auth(account, Purpose::Read) {
            Ok(Some(a)) => a,
            Ok(None) => return self.ask_vault(Resume::Picker(p, AfterUnlock::Open)),
            Err(e) => {
                p.issues = Issues::Failed(e);
                self.mode = Mode::TaskPicker(p);
                return;
            }
        };
        p.busy = Some(format!("Opening {}…", row.issue.key));
        let root = p.repo.as_ref().map(|r| r.root.clone());
        self.mode = Mode::TaskPicker(p);
        self.task_send(async move {
            TaskMsg::Issue(
                client
                    .tracker_issue(TrackerIssueParams {
                        auth,
                        issue: IssueInput::Ref(row.issue),
                        repo: root,
                    })
                    .await
                    .map(Box::new),
            )
        });
    }

    fn issue_opened(&mut self, r: Result<Box<TrackerIssueResult>, Error>) {
        let Mode::TaskPicker(p) = &mut self.mode else {
            return;
        };
        p.busy = None;
        match r {
            Ok(issue) => {
                let repo = p
                    .repo
                    .as_ref()
                    .map_or_else(|| p.folder.clone(), |r| r.root.clone());
                let draft = p.chosen().map(|a| Draft::new(&p.trackers, a, *issue, repo));
                if let Some(d) = draft {
                    p.form = Some(Box::new(TaskForm::new(d)));
                }
            }
            Err(e) => p.issues = Issues::Failed(e.to_string()),
        }
    }

    pub(super) fn task_picker_key(&mut self, mut p: Box<TaskPicker>, ev: &KeyEvent) {
        if p.form.is_some() {
            return self.task_form_key(p, ev);
        }
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
        if p.account.is_none() {
            let last = p.trackers.accounts().len().saturating_sub(1);
            match ev.code {
                KeyCode::Esc => return,
                KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
                KeyCode::Down => p.cursor = (p.cursor + 1).min(last),
                KeyCode::Enter => {
                    p.account = Some(p.cursor);
                    p.cursor = 0;
                    if !p.repo_pending {
                        return self.load_issues(p);
                    }
                }
                _ if self.prefix.matches(ev) => {
                    self.mode = Mode::Prefix;
                    return;
                }
                _ => {}
            }
            self.mode = Mode::TaskPicker(p);
            return;
        }
        let last = p.rows().len().saturating_sub(1);
        match ev.code {
            KeyCode::Esc => return,
            KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
            KeyCode::Down => p.cursor = (p.cursor + 1).min(last),
            KeyCode::Enter if p.busy.is_none() => return self.open_issue(p),
            KeyCode::Tab | KeyCode::BackTab => {
                p.mine = !p.mine;
                return self.load_issues(p);
            }
            KeyCode::Char('a') if ctrl && p.tracker() == Some(Tracker::Github) => {
                p.this_repo = !p.this_repo;
                return self.load_issues(p);
            }
            KeyCode::Backspace if !p.mine => {
                p.query.pop();
                p.search_at = Some(Instant::now() + SEARCH_AFTER);
            }
            KeyCode::Char(c)
                if !ev
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                // Typing on "assigned to me" starts a search.
                p.mine = false;
                p.query.push(c);
                p.search_at = Some(Instant::now() + SEARCH_AFTER);
            }
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::TaskPicker(p);
    }

    fn task_form_key(&mut self, mut p: Box<TaskPicker>, ev: &KeyEvent) {
        let Some(f) = p.form.as_deref_mut() else {
            return;
        };
        // The keys checklist.
        if let Some(c) = f.keys.as_mut() {
            let last = c.rows.len().saturating_sub(1);
            match ev.code {
                KeyCode::Up => c.cursor = c.cursor.saturating_sub(1),
                KeyCode::Down => c.cursor = (c.cursor + 1).min(last),
                KeyCode::Char(' ') => c.toggle(c.cursor),
                KeyCode::Enter | KeyCode::Esc => {
                    f.draft.keys = c
                        .rows
                        .iter()
                        .filter(|r| r.picked)
                        .map(|r| r.name.clone())
                        .collect();
                    f.keys = None;
                }
                _ => {}
            }
            self.mode = Mode::TaskPicker(p);
            return;
        }
        // A field being edited on its row.
        if let Some(text) = f.edit.as_mut() {
            match ev.code {
                KeyCode::Esc => f.edit = None,
                KeyCode::Enter => {
                    let field = f.current();
                    let text = f.edit.take().unwrap_or_default();
                    f.commit(field, text);
                    if field == Field::Repository && !f.draft.repo.is_empty() {
                        let repo = f.draft.repo.clone();
                        if let Some(client) = self.client.clone() {
                            self.task_send(async move {
                                TaskMsg::RepoChecked(client.task_repo(&repo, None).await)
                            });
                        }
                    }
                }
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c)
                    if !ev
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    text.push(c);
                }
                _ => {}
            }
            self.mode = Mode::TaskPicker(p);
            return;
        }
        let last = f.fields().len() - 1;
        match ev.code {
            KeyCode::Esc => p.form = None,
            KeyCode::Up => f.field = f.field.saturating_sub(1),
            KeyCode::Down => f.field = (f.field + 1).min(last),
            KeyCode::PageUp => f.scroll = f.scroll.saturating_sub(10),
            KeyCode::PageDown => f.scroll = f.scroll.saturating_add(10),
            KeyCode::Enter => match f.current() {
                Field::Keys => return self.open_keys(p),
                field if field.text() => f.edit = Some(f.text_of(field)),
                field => f.toggle(field),
            },
            KeyCode::Char(' ') => {
                let field = f.current();
                if matches!(field, Field::Worktree | Field::WriteBack) {
                    f.toggle(field);
                }
            }
            KeyCode::Char('e') => self.edit_request = Some(f.draft.prompt.clone()),
            KeyCode::Char('s') => return self.start_task(p),
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::TaskPicker(p);
    }

    /// `keys`: the spec 010 checklist of the repository's vault project.
    fn open_keys(&mut self, p: Box<TaskPicker>) {
        if self.vault.is_none() {
            return self.ask_vault(Resume::Picker(p, AfterUnlock::Keys));
        }
        let (Some(client), Some(f)) = (self.client.clone(), p.form.as_deref()) else {
            self.mode = Mode::TaskPicker(p);
            return;
        };
        let repo = f.draft.repo.clone();
        self.mode = Mode::TaskPicker(p);
        self.task_send(async move { TaskMsg::KeysResolved(client.vault_resolve(&repo).await) });
    }

    fn keys_resolved(&mut self, r: Result<VaultResolveResult, Error>) {
        let host = self.host.clone();
        let vault_host = self.vault_host.clone();
        let Mode::TaskPicker(p) = &mut self.mode else {
            return;
        };
        let Some(f) = p.form.as_deref_mut() else {
            return;
        };
        let resolved = match r {
            Ok(r) => r,
            Err(Error::NoVault) => {
                f.error = Some(super::vault::too_old(&host));
                return;
            }
            Err(e) => {
                f.error = Some(format!("cannot find the project folder: {e}"));
                return;
            }
        };
        let Some(u) = self.vault.as_mut() else {
            return;
        };
        u.used = Instant::now();
        match u.vault.project_for(&vault_host, &resolved) {
            Some((project, folder)) => {
                let mut c = Checklist::new(project, folder.clone(), resolved.project.clone());
                for r in &mut c.rows {
                    r.picked = f.draft.keys.contains(&r.name);
                }
                f.keys_project = Some((project.name.clone(), folder));
                f.keys = Some(c);
            }
            None => f.error = Some(NO_PROJECT.into()),
        }
    }

    /// `s`: `task.create` with the picked keys and the write-back token.
    fn start_task(&mut self, mut p: Box<TaskPicker>) {
        let Some(client) = self.client.clone() else {
            self.mode = Mode::TaskPicker(p);
            return self.note("not connected yet");
        };
        let account_vault = p.chosen().is_some_and(|a| a.vault_item().is_some());
        let Some(f) = p.form.as_deref_mut() else {
            self.mode = Mode::TaskPicker(p);
            return;
        };
        if f.starting {
            self.mode = Mode::TaskPicker(p);
            return;
        }
        if let Some(why) = f.draft.problem() {
            f.error = Some(why.into());
            self.mode = Mode::TaskPicker(p);
            return;
        }
        let needs_vault = !f.draft.keys.is_empty() || (f.draft.write_back && account_vault);
        if needs_vault && self.vault.is_none() {
            return self.ask_vault(Resume::Picker(p, AfterUnlock::Start));
        }
        // Keys: values leave this process only in `task.create`.
        let mut sent: Vec<(String, GrantMode)> = Vec::new();
        let mut grants = Vec::new();
        let mut audit_to = None;
        if !f.draft.keys.is_empty() {
            let (Some((project, folder)), Some(u)) = (f.keys_project.clone(), self.vault.as_mut())
            else {
                f.error = Some("pick the keys again (Enter on keys)".into());
                self.mode = Mode::TaskPicker(p);
                return;
            };
            u.used = Instant::now();
            let names: Vec<&str> = f.draft.keys.iter().map(String::as_str).collect();
            let r = u
                .vault
                .project(&project)
                .ok_or_else(|| format!("project {project} is no longer in the vault"))
                .and_then(|pr| grant::grants_for(pr, &folder, &names));
            match r {
                Ok(g) => {
                    sent = g.iter().map(|g| (g.name.clone(), g.mode)).collect();
                    grants = g;
                    audit_to = Some((u.vault.path().to_owned(), folder));
                }
                Err(e) => {
                    f.error = Some(e);
                    self.mode = Mode::TaskPicker(p);
                    return;
                }
            }
        }
        let auth = if f.draft.write_back {
            let account = p.trackers.by_name(&f.draft.account);
            let r = match account {
                Some(a) => self.tracker_auth(a, Purpose::WriteBack),
                None => Err(format!("no tracker account named {}", f.draft.account)),
            };
            let Some(f) = p.form.as_deref_mut() else {
                return;
            };
            match r {
                Ok(a) => a,
                Err(e) => {
                    f.error = Some(e);
                    self.mode = Mode::TaskPicker(p);
                    return;
                }
            }
        } else {
            None
        };
        let Some(f) = p.form.as_deref_mut() else {
            return;
        };
        let (cols, rows) = (
            self.geo.main.width.saturating_sub(2).max(10),
            self.geo.main.height.saturating_sub(2).max(3),
        );
        let params = f.draft.create(grants, auth, cols, rows);
        f.starting = true;
        f.error = None;
        let host = self.vault_host.clone();
        self.mode = Mode::TaskPicker(p);
        self.task_send(async move {
            let r = client.task_create(params).await.map(Box::new);
            if let (Ok(r), Some((vault, folder))) = (&r, audit_to) {
                for (name, mode) in sent {
                    let mut e = audit::entry(AuditEvent::GrantSent, &host);
                    e.session = Some(r.session.id);
                    e.project = Some(folder.clone());
                    e.key = Some(name);
                    e.mode = Some(mode);
                    audit::record(&vault, &e);
                }
            }
            TaskMsg::Created(r)
        });
    }

    /// The new session in a tab of its worktree's space.
    fn task_started(&mut self, r: Box<TaskCreateResult>) {
        let t = &r.task;
        let note = match &t.branch {
            Some(b) => format!("task {} started · branch {b}", t.issue.key),
            None => format!("task {} started", t.issue.key),
        };
        self.handle(Msg::Created {
            target: Target::NewTab,
            result: Ok(r.session),
        });
        self.note(note);
    }
}
