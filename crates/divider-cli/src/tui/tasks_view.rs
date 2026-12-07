//! `^B T`: the host's tasks (spec 020 contracts/tui.md "Tasks view"):
//! `task.list {git: true}` every 5 s while open, with finish, retry,
//! deliver, write-back on/off, remove (refusals offer force), clean up and
//! copying the issue URL. Confirmations take the view's last line.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use divider_client::task::{
    Credential, PromptState, RemoveOptions, SessionState, TaskCleanupResult, TaskInfo,
    WriteBackState,
};
use divider_client::trackers::{Purpose, Trackers};
use divider_client::{Error, code};

use super::app::{App, Mode, Msg};
use super::pane::osc52;
use super::task_picker::{Resume, too_old};

pub const REFRESH: Duration = Duration::from_secs(5);

/// What the tasks view's calls send back.
pub enum TasksMsg {
    Listed(Result<Vec<TaskInfo>, Error>),
    /// An action finished: its notice, or the error.
    Acted(Result<String, Error>),
    /// `task.remove` refused for these reasons.
    Refused {
        task: String,
        key: String,
        reasons: Vec<String>,
    },
    /// `task.cleanup {dry_run: true}`.
    Candidates(Result<TaskCleanupResult, Error>),
}

/// A question on the view's last line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirm {
    /// `remove PROJ-12 worktree? y/N`; after a refusal, its reasons and
    /// `F force` (never for `running`).
    Remove {
        task: String,
        key: String,
        reasons: Vec<String>,
    },
    /// The merged, clean, ended tasks `task.cleanup` would remove.
    Cleanup(Vec<(String, String)>),
}

impl Confirm {
    pub fn text(&self) -> String {
        match self {
            Confirm::Remove { key, reasons, .. } if reasons.is_empty() => {
                format!("remove {key} worktree? y/N")
            }
            Confirm::Remove { reasons, .. } if reasons.iter().any(|r| r == "running") => {
                format!(
                    "not removed: {} — end the session first · esc",
                    reasons.join(", ")
                )
            }
            Confirm::Remove { reasons, .. } => {
                format!("not removed: {} · F force · esc cancel", reasons.join(", "))
            }
            Confirm::Cleanup(c) => {
                let keys: Vec<&str> = c.iter().map(|(_, k)| k.as_str()).collect();
                format!(
                    "remove {} merged worktrees ({})? y/N",
                    c.len(),
                    keys.join(", ")
                )
            }
        }
    }
}

pub struct TasksView {
    pub rows: Vec<TaskInfo>,
    pub cursor: usize,
    pub loading: bool,
    /// The list failed: shown instead of the rows.
    pub error: Option<String>,
    /// The last action's result.
    pub notice: Option<String>,
    pub confirm: Option<Confirm>,
    pub refresh_at: Instant,
}

impl Default for TasksView {
    fn default() -> Self {
        TasksView {
            rows: Vec::new(),
            cursor: 0,
            loading: true,
            error: None,
            notice: None,
            confirm: None,
            refresh_at: Instant::now() + REFRESH,
        }
    }
}

impl TasksView {
    /// New rows, running first, then newest; the cursor stays on its task.
    pub fn set_rows(&mut self, mut rows: Vec<TaskInfo>) {
        let at = self.rows.get(self.cursor).map(|t| t.id.clone());
        rows.sort_by_key(|t| {
            (
                t.session_state != SessionState::Running,
                std::cmp::Reverse(t.created_ms),
            )
        });
        self.cursor = at
            .and_then(|id| rows.iter().position(|t| t.id == id))
            .unwrap_or(self.cursor)
            .min(rows.len().saturating_sub(1));
        self.rows = rows;
        self.loading = false;
        self.error = None;
    }

    pub fn current(&self) -> Option<&TaskInfo> {
        self.rows.get(self.cursor)
    }
}

/// The write-back column (`posted 3m`, `pending · retry 4m`, …).
pub fn write_back_text(t: &TaskInfo) -> String {
    crate::task::write_back_text(t)
}

/// The git column: `missing`, `dirty`, `↑2`, `merged`.
pub fn git_text(t: &TaskInfo) -> String {
    crate::task::git_text(t)
}

/// Removal options for a refusal's reasons: force covers dirty and
/// unpushed (and then never deletes the branch: `-D` would lose commits);
/// pending write-backs are dropped only when they were the reason.
pub fn forced(reasons: &[String]) -> RemoveOptions {
    let force = reasons.iter().any(|r| r == "dirty" || r == "unpushed");
    RemoveOptions {
        force,
        delete_branch: !force,
        drop_pending: reasons.iter().any(|r| r == "pending_write_back"),
    }
}

impl App {
    fn tasks_send(&self, f: impl Future<Output = TasksMsg> + Send + 'static) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Msg::Tasks(f.await));
        });
    }

    /// `^B T`.
    pub(super) fn open_tasks(&mut self) {
        let Some(client) = self.client.as_ref() else {
            return self.note("not connected yet");
        };
        if !client.has_tasks() {
            return self.note(too_old(&self.host));
        }
        self.mode = Mode::Tasks(Box::default());
        self.load_tasks();
    }

    fn load_tasks(&self) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.tasks_send(async move { TasksMsg::Listed(client.task_list(true).await) });
    }

    fn view_mut(&mut self) -> Option<&mut TasksView> {
        match &mut self.mode {
            Mode::Tasks(v) => Some(v),
            _ => None,
        }
    }

    pub(super) fn tasks_tick(&mut self, now: Instant) {
        if let Some(v) = self.view_mut()
            && now >= v.refresh_at
        {
            v.refresh_at = now + REFRESH;
            self.load_tasks();
        }
    }

    pub(super) fn on_tasks(&mut self, msg: TasksMsg) {
        let Some(v) = self.view_mut() else {
            return;
        };
        match msg {
            TasksMsg::Listed(Ok(rows)) => v.set_rows(rows),
            TasksMsg::Listed(Err(e)) => {
                v.loading = false;
                v.error = Some(e.to_string());
            }
            TasksMsg::Acted(r) => {
                v.notice = Some(match r {
                    Ok(n) => n,
                    Err(e) => e.to_string(),
                });
                self.load_tasks();
            }
            TasksMsg::Refused { task, key, reasons } => {
                v.confirm = Some(Confirm::Remove { task, key, reasons });
            }
            TasksMsg::Candidates(Ok(r)) if r.candidates.is_empty() => {
                v.notice = Some("nothing to clean up".into());
            }
            TasksMsg::Candidates(Ok(r)) => {
                v.confirm = Some(Confirm::Cleanup(
                    r.candidates
                        .iter()
                        .map(|t| (t.id.clone(), t.issue.key.clone()))
                        .collect(),
                ));
            }
            TasksMsg::Candidates(Err(e)) => v.notice = Some(e.to_string()),
        }
    }

    /// Runs `call` for the task and reports `done` (or the error).
    fn task_action<F>(&self, done: String, call: F)
    where
        F: Future<Output = Result<TaskInfo, Error>> + Send + 'static,
    {
        self.tasks_send(async move { TasksMsg::Acted(call.await.map(|_| done)) });
    }

    /// `r`: re-arm from this machine's accounts first, then retry.
    pub(super) fn retry_task(&mut self, v: Box<TasksView>, id: String) {
        let Some(client) = self.client.clone() else {
            self.mode = Mode::Tasks(v);
            return;
        };
        let Some(t) = v.rows.iter().find(|t| t.id == id).cloned() else {
            self.mode = Mode::Tasks(v);
            return;
        };
        let needs = t.write_back.state == WriteBackState::NeedsCredential
            || t.write_back.credential == Credential::Needs;
        let trackers = if needs {
            Trackers::load().unwrap_or_default()
        } else {
            Trackers::default()
        };
        let mut auth = None;
        if let Some(account) = trackers
            .by_id(&t.issue.account)
            .filter(|a| a.vault_item().is_some())
        {
            match self.tracker_auth(account, Purpose::Arm) {
                Ok(Some(a)) => auth = Some(a),
                Ok(None) => return self.ask_vault(Resume::Retry(v, id)),
                Err(e) => {
                    let mut v = v;
                    v.notice = Some(e);
                    self.mode = Mode::Tasks(v);
                    return;
                }
            }
        }
        self.mode = Mode::Tasks(v);
        let key = t.issue.key.clone();
        self.tasks_send(async move {
            if let Some(a) = auth
                && let Err(e) = client.task_arm(a, Some(&id)).await
            {
                return TasksMsg::Acted(Err(e));
            }
            TasksMsg::Acted(
                client
                    .task_retry(&id)
                    .await
                    .map(|_| format!("{key}: retrying now")),
            )
        });
    }

    pub(super) fn tasks_key(&mut self, mut v: Box<TasksView>, ev: &KeyEvent) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if let Some(c) = v.confirm.take() {
            match (&c, ev.code) {
                (Confirm::Remove { task, key, reasons }, KeyCode::Char('y' | 'Y'))
                    if reasons.is_empty() =>
                {
                    let (task, key) = (task.clone(), key.clone());
                    self.tasks_send(async move {
                        let opts = RemoveOptions {
                            force: false,
                            delete_branch: true,
                            drop_pending: false,
                        };
                        match client.task_remove(&task, opts).await {
                            Err(Error::Rpc(e)) if e.code == code::TASK_REFUSED => {
                                let reasons = e
                                    .data
                                    .as_ref()
                                    .and_then(|d| serde_json::from_value(d["reasons"].clone()).ok())
                                    .unwrap_or_default();
                                TasksMsg::Refused { task, key, reasons }
                            }
                            r => TasksMsg::Acted(r.map(|_| format!("removed {key}"))),
                        }
                    });
                }
                (Confirm::Remove { task, key, reasons }, KeyCode::Char('F'))
                    if !reasons.is_empty() && !reasons.iter().any(|r| r == "running") =>
                {
                    let (task, key, opts) = (task.clone(), key.clone(), forced(reasons));
                    self.tasks_send(async move {
                        TasksMsg::Acted(
                            client
                                .task_remove(&task, opts)
                                .await
                                .map(|_| format!("removed {key}")),
                        )
                    });
                }
                (Confirm::Cleanup(_), KeyCode::Char('y' | 'Y')) => {
                    self.tasks_send(async move {
                        TasksMsg::Acted(client.task_cleanup(false).await.map(|r| {
                            let mut s = format!("removed {} tasks", r.removed.len());
                            for f in &r.failed {
                                s.push_str(&format!(" · not {}: {}", f.task, f.reason));
                            }
                            s
                        }))
                    });
                }
                _ => {}
            }
            self.mode = Mode::Tasks(v);
            return;
        }
        let current = v.current().cloned();
        let last = v.rows.len().saturating_sub(1);
        match (ev.code, current) {
            (KeyCode::Esc, _) => return,
            (KeyCode::Up, _) => v.cursor = v.cursor.saturating_sub(1),
            (KeyCode::Down, _) => v.cursor = (v.cursor + 1).min(last),
            (KeyCode::Enter, Some(t)) => {
                let live = t
                    .session
                    .filter(|id| self.sessions.contains_key(id))
                    .filter(|_| t.session_state == SessionState::Running);
                match live {
                    Some(id) => return self.open(id),
                    None => v.notice = Some("session ended".into()),
                }
            }
            (KeyCode::Char('f'), Some(t)) => {
                let done = format!("{}: finished, writing back", t.issue.key);
                self.task_action(done, async move { client.task_finish(&t.id).await });
            }
            (KeyCode::Char('r'), Some(t)) => return self.retry_task(v, t.id),
            (KeyCode::Char('d'), Some(t)) if t.prompt_state != PromptState::Delivered => {
                let done = format!("{}: prompt sent", t.issue.key);
                self.task_action(done, async move { client.task_deliver(&t.id).await });
            }
            (KeyCode::Char('d'), Some(_)) => v.notice = Some("the prompt was delivered".into()),
            (KeyCode::Char('w'), Some(t)) => {
                let on = !t.write_back.settings.enabled;
                let done = format!(
                    "{}: write-back {}",
                    t.issue.key,
                    if on { "on" } else { "off" }
                );
                self.task_action(done, async move { client.task_write_back(&t.id, on).await });
            }
            (KeyCode::Char('x'), Some(t)) => {
                v.confirm = Some(Confirm::Remove {
                    task: t.id,
                    key: t.issue.key,
                    reasons: Vec::new(),
                });
            }
            (KeyCode::Char('C'), _) => {
                self.tasks_send(
                    async move { TasksMsg::Candidates(client.task_cleanup(true).await) },
                );
            }
            (KeyCode::Char('y'), Some(t)) => {
                self.out.extend(osc52(t.issue.url.as_bytes()));
                v.notice = Some(format!("copied {}", t.issue.url));
            }
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::Tasks(v);
    }
}
