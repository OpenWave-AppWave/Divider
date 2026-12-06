//! Tasks from tracker issues (spec 020): records on the host, worktrees,
//! the agent session and its prompt, settle detection and automatic
//! write-back. Capability `tasks`; methods `tracker.*` and `task.*`
//! (contracts/rpc.md).

pub mod calls;
pub mod deliver;
pub mod gh;
pub mod git;
pub mod handover;
pub mod http;
pub mod record;
pub mod settle;
pub mod worker;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use divider_proto::rpc::{
    AuditEntry, AuditEvent, CreateOptions, CreateParams, RpcError, SessionInfo, code, method,
};
use divider_proto::task::{
    CleanupFailure, Credential, EntryKind, EntryState, GitState, PromptState, SessionState,
    TaskArmParams, TaskArmResult, TaskCleanupParams, TaskCleanupResult, TaskCreate,
    TaskCreateResult, TaskInfo, TaskLink, TaskListParams, TaskListResult, TaskRemoveParams,
    TaskRemoveResult, TaskRepoParams, TaskResult, TaskShowResult, TaskWriteBackParams, Tracker,
    TrackerAuth, WriteBackEntry, WriteBackInfo, WriteBackState,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::changes::git::Git;
use crate::server::{Daemon, answer};
use crate::vault::Vault;
use crate::{Outbox, log, now_ms};

use record::{Ownership, Record};
use settle::Settle;

/// How long a handover waits for task creations.
const CREATE_WAIT: Duration = Duration::from_secs(10);
/// `task.list {git: true}` results are reused this long.
const GIT_CACHE: Duration = Duration::from_secs(10);

/// Memory-only state (tokens never leave it except through a handover).
#[derive(Default)]
pub(crate) struct State {
    pub records: BTreeMap<String, Record>,
    pub tokens: HashMap<String, TrackerAuth>,
    pub settle: HashMap<String, Settle>,
}

pub struct Tasks {
    pub(crate) dir: PathBuf,
    root: PathBuf,
    pub(crate) instance: String,
    pub(crate) host: String,
    pub(crate) git: Arc<Git>,
    pub(crate) vault: Arc<Vault>,
    pub(crate) gh: Mutex<gh::GhCommand>,
    pub(crate) state: Mutex<State>,
    pub(crate) wake: Notify,
    create_lock: tokio::sync::Mutex<()>,
    creating: AtomicUsize,
    /// A handover is preparing: the worker and deliveries stay stopped.
    pub(crate) stopped: AtomicBool,
    pub(crate) worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
    daemon: OnceLock<Weak<Daemon>>,
    loaded: AtomicBool,
    git_cache: Mutex<HashMap<String, (Instant, GitState)>>,
    pub(crate) deliveries: deliver::Deliveries,
}

/// `Err` → the answer; `Ok` → JSON.
type Answer = Result<Value, RpcError>;

pub(crate) fn not_found(r: &str) -> RpcError {
    RpcError::new(code::TASK_NOT_FOUND, format!("no task {r:?}"))
}

fn refused(reasons: Vec<String>, message: String) -> RpcError {
    RpcError::new(code::TASK_REFUSED, message).with_data(json!({ "reasons": reasons }))
}

fn invalid(m: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, m)
}

fn internal(m: impl std::fmt::Display) -> RpcError {
    RpcError::new(code::INTERNAL, m.to_string())
}

/// Runs blocking `f` (git, files) off the runtime's workers.
pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.expect("blocking task")
}

impl Tasks {
    pub fn new(paths: &crate::paths::Paths, git: Arc<Git>, vault: Arc<Vault>) -> Arc<Tasks> {
        Arc::new(Tasks {
            dir: paths.state.join("tasks"),
            root: paths.root.clone(),
            instance: paths.instance.clone(),
            host: crate::vault::hostname(),
            git,
            vault,
            gh: Mutex::new(gh::GhCommand::default()),
            state: Mutex::new(State::default()),
            wake: Notify::new(),
            create_lock: tokio::sync::Mutex::new(()),
            creating: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
            worker: Mutex::new(None),
            daemon: OnceLock::new(),
            loaded: AtomicBool::new(false),
            git_cache: Mutex::new(HashMap::new()),
            deliveries: deliver::Deliveries::default(),
        })
    }

    pub(crate) fn attach(&self, d: Weak<Daemon>) {
        let _ = self.daemon.set(d);
    }

    pub(crate) fn daemon(&self) -> Option<Arc<Daemon>> {
        self.daemon.get().and_then(Weak::upgrade)
    }

    /// Tests: how `gh` runs.
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_gh(&self, how: gh::GhCommand) {
        *self.gh.lock().expect("gh") = how;
    }

    /// Records this daemon owns (tests).
    #[cfg(any(test, feature = "testkit"))]
    pub fn record(&self, id: &str) -> Option<Record> {
        self.state.lock().expect("tasks").records.get(id).cloned()
    }

    /// Whether a token is held for `id` (tests).
    #[cfg(any(test, feature = "testkit"))]
    pub fn holds_token(&self, id: &str) -> bool {
        self.state.lock().expect("tasks").tokens.contains_key(id)
    }

    // ---- records ----

    /// Applies `f` to own record `id` and writes it.
    pub(crate) fn update<R>(&self, id: &str, f: impl FnOnce(&mut Record) -> R) -> Option<R> {
        let mut st = self.state.lock().expect("tasks");
        let r = st.records.get_mut(id)?;
        let out = f(r);
        r.updated_ms = now_ms();
        r.prune();
        if let Err(e) = record::save(&self.dir, r) {
            log!("task {id}: cannot write its record: {e}");
        }
        Some(out)
    }

    pub(crate) fn audit(&self, event: AuditEvent, task: &str, auth: &TrackerAuth) {
        let mut e = AuditEntry::new(event, &self.host);
        e.task = Some(task.to_owned());
        e.account = Some(auth.account().to_owned());
        e.key = Some(auth.key_name().to_owned());
        self.vault.audit_log().append(&e);
    }

    /// Forgets the held token of `id` (audited).
    pub(crate) fn drop_token(&self, st: &mut State, id: &str) {
        if let Some(auth) = st.tokens.remove(id) {
            self.audit(AuditEvent::TaskDrop, id, &auth);
        }
    }

    /// Keeps `auth` for `id` (audited).
    fn hold_token(&self, st: &mut State, id: &str, auth: TrackerAuth) {
        self.audit(AuditEvent::TaskHold, id, &auth);
        st.tokens.insert(id.to_owned(), auth);
    }

    /// Drops the token once the session ended and nothing is left to send.
    pub(crate) fn maybe_drop_token(&self, id: &str) {
        let mut st = self.state.lock().expect("tasks");
        let done = st
            .records
            .get(id)
            .is_some_and(|r| !r.running() && r.open_entries() == 0);
        if done {
            self.drop_token(&mut st, id);
        }
    }

    // ---- start-up, adoption ----

    /// Loads records once: own ones, ones of `from` (the build that handed
    /// over), and ones whose owner is gone (adopted). Sessions no longer in
    /// this daemon are lost.
    pub(crate) fn load(self: &Arc<Self>, from: Option<&str>, handed: Option<handover::Handed>) {
        if self.loaded.swap(true, Ordering::AcqRel) {
            return;
        }
        let live: HashMap<u64, SessionInfo> = self
            .daemon()
            .map(|d| {
                d.sessions
                    .lock()
                    .expect("sessions")
                    .iter()
                    .map(|(id, s)| (*id, s.info()))
                    .collect()
            })
            .unwrap_or_default();
        let mut lost = Vec::new();
        for mut r in record::load_all(&self.dir) {
            let mine = from == Some(r.instance.as_str())
                || record::ownership(&r, &self.instance, |i| {
                    record::instance_alive(&self.root, i)
                }) != Ownership::Foreign;
            if !mine {
                continue;
            }
            r.instance = self.instance.clone();
            if r.running() {
                match r.session.and_then(|s| live.get(&s)) {
                    Some(info)
                        if from.is_some()
                            && info.state == divider_proto::rpc::SessionState::Running => {}
                    Some(info) if from.is_some() => {
                        r.session_state = SessionState::Exited;
                        r.exit_code = info.exit_code;
                        lost.push((r.id.clone(), exit_outcome(info.exit_code)));
                    }
                    _ => {
                        r.session_state = SessionState::Lost;
                        r.session = None;
                        lost.push((r.id.clone(), divider_proto::task::Outcome::Lost));
                    }
                }
                if r.session_state != SessionState::Running
                    && r.prompt_state == PromptState::Waiting
                {
                    r.prompt_state = PromptState::Failed;
                    r.prompt_error =
                        Some("the session ended before the prompt was delivered".into());
                }
            }
            if r.credential == Credential::Held {
                r.credential = Credential::Needs;
            }
            if let Err(e) = record::save(&self.dir, &r) {
                log!("task {}: cannot write its record: {e}", r.id);
            }
            self.state
                .lock()
                .expect("tasks")
                .records
                .insert(r.id.clone(), r);
        }
        if let Some(h) = handed {
            let mut st = self.state.lock().expect("tasks");
            for c in h.credentials {
                if let Some(r) = st.records.get_mut(&c.task) {
                    r.credential = Credential::Held;
                    let _ = record::save(&self.dir, r);
                    st.tokens.insert(c.task, c.auth);
                }
            }
        }
        // Waiting for sign-in: entries without a usable token.
        let ids: Vec<String> = self
            .state
            .lock()
            .expect("tasks")
            .records
            .keys()
            .cloned()
            .collect();
        for id in &ids {
            self.update(id, |r| {
                if r.credential == Credential::Needs {
                    for e in &mut r.entries {
                        if e.state == EntryState::Pending {
                            e.state = EntryState::NeedsCredential;
                        }
                    }
                }
            });
        }
        let me = self.clone();
        if !lost.is_empty() {
            tokio::spawn(async move {
                for (id, outcome) in lost {
                    me.settle_task(&id, outcome).await;
                }
            });
        }
    }

    /// Starts the background parts (`Daemon::serve`).
    pub(crate) fn start(self: &Arc<Self>, daemon: &Arc<Daemon>) {
        self.load(None, None);
        let me = self.clone();
        let mut rx = daemon.status.observe();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                if let crate::status::hub::Observed::Changed(sid, st) = ev {
                    me.on_status(sid, &st);
                }
            }
        });
        self.resume();
    }

    /// Worker and deliveries run (start, or a handover that did not happen).
    pub(crate) fn resume(self: &Arc<Self>) {
        self.stopped.store(false, Ordering::Release);
        let me = self.clone();
        *self.worker.lock().expect("worker") = Some(tokio::spawn(me.run_worker()));
        let waiting: Vec<String> = self
            .state
            .lock()
            .expect("tasks")
            .records
            .values()
            .filter(|r| r.running() && r.prompt_state == PromptState::Waiting)
            .map(|r| r.id.clone())
            .collect();
        for id in waiting {
            self.spawn_delivery(&id);
        }
    }

    /// A session's status changed: settle candidates.
    fn on_status(&self, session: u64, s: &divider_proto::rpc::SessionStatus) {
        let mut st = self.state.lock().expect("tasks");
        let Some((id, turn)) = st
            .records
            .values()
            .find(|r| r.session == Some(session) && r.running())
            .map(|r| (r.id.clone(), r.delivered_turn))
        else {
            return;
        };
        let before = st.settle.get(&id).and_then(|x| x.since_ms);
        let entry = st.settle.entry(id).or_default();
        entry.on_status(s, turn, now_ms());
        if entry.since_ms != before {
            drop(st);
            self.wake.notify_one();
        }
    }

    /// The program of `session` exited (the daemon's `ended` channel).
    pub(crate) fn session_ended(self: &Arc<Self>, session: u64, exit_code: Option<u32>) {
        let id = {
            let st = self.state.lock().expect("tasks");
            st.records
                .values()
                .find(|r| r.session == Some(session) && r.running())
                .map(|r| r.id.clone())
        };
        let Some(id) = id else { return };
        self.update(&id, |r| {
            r.session_state = SessionState::Exited;
            r.exit_code = exit_code;
            if r.prompt_state == PromptState::Waiting {
                r.prompt_state = PromptState::Failed;
                r.prompt_error = Some("the session ended before the prompt was delivered".into());
            }
        });
        self.state.lock().expect("tasks").settle.remove(&id);
        let me = self.clone();
        tokio::spawn(async move {
            me.settle_task(&id, exit_outcome(exit_code)).await;
        });
    }

    // ---- addressing ----

    /// Own task `r`: id, unique key, unique branch.
    fn find_own(&self, r: &str) -> Result<String, RpcError> {
        let st = self.state.lock().expect("tasks");
        find_in(st.records.values(), r)
    }

    /// Where request `r` is handled: own, or the owning daemon's relay.
    async fn resolve(self: &Arc<Self>, r: &str) -> Result<Target, RpcError> {
        if let Ok(id) = self.find_own(r) {
            return Ok(Target::Own(id));
        }
        let all = record::load_all(&self.dir);
        let id = find_in(all.iter(), r)?;
        let rec = all.into_iter().find(|x| x.id == id).expect("found");
        if record::instance_alive(&self.root, &rec.instance) {
            let relay = self
                .daemon()
                .and_then(|d| d.relays.lock().expect("relays").get(&rec.instance).cloned())
                .filter(|relay| relay.has_tasks() && !relay.is_dead())
                .ok_or_else(|| {
                    RpcError::new(
                        code::TASK_REFUSED,
                        format!(
                            "Divider {} holds task {id} and cannot be reached",
                            rec.instance
                        ),
                    )
                })?;
            return Ok(Target::Relay(relay, id));
        }
        // Its daemon is gone: take it over (R12), then handle it here.
        self.adopt(rec).await;
        Ok(Target::Own(id))
    }

    async fn adopt(self: &Arc<Self>, mut r: Record) {
        log!("task {}: taking it over from {}", r.id, r.instance);
        r.instance = self.instance.clone();
        let was_running = r.running();
        if was_running {
            r.session_state = SessionState::Lost;
            r.session = None;
            if r.prompt_state == PromptState::Waiting {
                r.prompt_state = PromptState::Failed;
                r.prompt_error = Some("the session ended before the prompt was delivered".into());
            }
        }
        if r.credential == Credential::Held {
            r.credential = Credential::Needs;
        }
        for e in &mut r.entries {
            if r.credential == Credential::Needs && e.state == EntryState::Pending {
                e.state = EntryState::NeedsCredential;
            }
        }
        let id = r.id.clone();
        let _ = record::save(&self.dir, &r);
        self.state
            .lock()
            .expect("tasks")
            .records
            .insert(id.clone(), r);
        if was_running {
            self.settle_task(&id, divider_proto::task::Outcome::Lost)
                .await;
        }
    }

    // ---- RPC ----

    /// One `tracker.*`/`task.*` request; answered on `out`.
    pub(crate) fn request(self: &Arc<Self>, out: &Outbox, id: u64, name: &str, params: Value) {
        let (me, out, name) = (self.clone(), out.clone(), name.to_owned());
        tokio::spawn(async move {
            let r = me.handle(&name, params).await;
            answer(&out, id, r);
        });
    }

    async fn handle(self: &Arc<Self>, name: &str, params: Value) -> Answer {
        // Requests with `auth` never echo their parameters.
        macro_rules! parse {
            ($t:ty) => {
                serde_json::from_value::<$t>(params.clone())
                    .map_err(|_| invalid(format!("{name}: malformed parameters")))?
            };
        }
        match name {
            method::TRACKER_CHECK => {
                self.tracker_check(parse!(divider_proto::task::TrackerCheckParams))
                    .await
            }
            method::TRACKER_SEARCH => {
                self.tracker_search(parse!(divider_proto::task::TrackerSearchParams))
                    .await
            }
            method::TRACKER_ISSUE => {
                self.tracker_issue(parse!(divider_proto::task::TrackerIssueParams))
                    .await
            }
            method::TASK_REPO => self.repo(parse!(TaskRepoParams)).await,
            method::TASK_CREATE => self.create(parse!(TaskCreate)).await,
            method::TASK_LIST => self.list(parse!(TaskListParams)).await,
            method::TASK_ARM => self.arm(parse!(TaskArmParams)).await,
            method::TASK_CLEANUP => self.cleanup(parse!(TaskCleanupParams)).await,
            method::TASK_SHOW
            | method::TASK_FINISH
            | method::TASK_RETRY
            | method::TASK_DELIVER
            | method::TASK_WRITE_BACK
            | method::TASK_REMOVE => {
                let r = params["task"]
                    .as_str()
                    .ok_or_else(|| invalid(format!("{name}: give task")))?
                    .to_owned();
                match self.resolve(&r).await? {
                    Target::Relay(relay, id) => {
                        let mut params = params;
                        params["task"] = json!(id);
                        relay.task_call(name, params).await
                    }
                    Target::Own(id) => match name {
                        method::TASK_SHOW => self.show(&id),
                        method::TASK_FINISH => self.finish(&id).await,
                        method::TASK_RETRY => self.retry(&id),
                        method::TASK_DELIVER => self.deliver_again(&id),
                        method::TASK_WRITE_BACK => {
                            let p = parse!(TaskWriteBackParams);
                            self.set_write_back(&id, p.enabled)
                        }
                        _ => {
                            let p = parse!(TaskRemoveParams);
                            self.remove(&id, &p.options).await
                        }
                    },
                }
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        }
    }

    async fn repo(self: &Arc<Self>, p: TaskRepoParams) -> Answer {
        let path = expand(&p.path);
        let git = self.git.clone();
        blocking(move || {
            let repo = git::inspect(&git, &path)?;
            let mut info = divider_proto::task::RepoInfo {
                root: repo.root.to_string_lossy().into_owned(),
                main: repo.main.to_string_lossy().into_owned(),
                head_branch: repo.head_branch.clone(),
                head_sha: repo.head_sha.clone(),
                github: repo.github.clone(),
                ..Default::default()
            };
            if let Some(b) = p.branch.as_deref().filter(|b| !b.is_empty()) {
                git::check_branch_name(&git, &repo.main, b)?;
                let (exists, at, wt) = git::branch_facts(&git, &repo, b);
                info.branch_exists = Some(exists);
                info.branch_worktree = at.map(|p| p.to_string_lossy().into_owned());
                info.worktree_path = Some(wt.to_string_lossy().into_owned());
            }
            Ok(json!(info))
        })
        .await
    }

    fn check_create(&self, p: &TaskCreate) -> Result<(), RpcError> {
        use divider_proto::task::{AGENT_ARGS_MAX, PROMPT_MAX, SETTLE_MAX_SECS, TITLE_MAX};
        if p.prompt.is_empty() || p.prompt.len() > PROMPT_MAX {
            return Err(invalid(format!("the prompt has 1-{PROMPT_MAX} bytes")));
        }
        if p.title.len() > TITLE_MAX {
            return Err(invalid(format!("the title has at most {TITLE_MAX} bytes")));
        }
        if p.agent.is_empty()
            || p.agent.len() > AGENT_ARGS_MAX
            || p.agent[0].trim().is_empty()
            || p.agent.iter().any(|a| a.len() > 4096 || a.contains('\0'))
        {
            return Err(invalid(format!(
                "give the agent command (1-{AGENT_ARGS_MAX} arguments)"
            )));
        }
        if p.worktree && p.branch.as_deref().is_none_or(str::is_empty) {
            return Err(invalid("a task with a worktree needs a branch"));
        }
        if p.write_back.settle_secs > SETTLE_MAX_SECS {
            return Err(invalid(format!("settle_secs is 0-{SETTLE_MAX_SECS}")));
        }
        match p.issue.tracker {
            Tracker::Jira if !divider_tracker::refs::is_jira_key(&p.issue.key) => {
                return Err(invalid(format!("not a Jira issue key: {}", p.issue.key)));
            }
            Tracker::Github if divider_tracker::refs::split_github_key(&p.issue.key).is_none() => {
                return Err(invalid(format!("not a GitHub issue: {}", p.issue.key)));
            }
            _ => {}
        }
        if let Some(a) = &p.auth {
            a.check().map_err(invalid)?;
            if a.tracker() != p.issue.tracker || a.account() != p.issue.account {
                return Err(invalid("the token's account is not the issue's"));
            }
            // A write-back token that may not go to the tracker's API is
            // refused now, not after the agent finished.
            let host = calls::api_host(a);
            let allow = calls::allow_of(a);
            if !allow.permits(&host) {
                return Err(allow.refuse(&host).rpc());
            }
        }
        Ok(())
    }

    /// `task.create` (contracts/rpc.md "task.create order").
    async fn create(self: &Arc<Self>, p: TaskCreate) -> Answer {
        self.check_create(&p)?;
        let daemon = self
            .daemon()
            .ok_or_else(|| internal("the daemon is stopping"))?;
        self.creating.fetch_add(1, Ordering::AcqRel);
        let r = self.create_inner(&daemon, p).await;
        self.creating.fetch_sub(1, Ordering::AcqRel);
        r
    }

    async fn create_inner(self: &Arc<Self>, daemon: &Arc<Daemon>, p: TaskCreate) -> Answer {
        let guard = self.create_lock.lock().await;
        if self.stopped.load(Ordering::Acquire) {
            return Err(RpcError::new(
                code::HANDOVER,
                "Divider is being updated; try again",
            ));
        }
        let git = self.git.clone();
        let (repo_path, base, branch, worktree) = (
            expand(&p.repo),
            p.base.clone(),
            p.branch.clone(),
            p.worktree,
        );
        // Steps 2–4: repository, branch, worktree.
        let (repo, base_name, base_sha, created) = blocking(move || {
            let repo = git::inspect(&git, &repo_path)?;
            let (base_name, base_sha) = git::resolve_base(&git, &repo, base.as_deref())?;
            let created = match (worktree, branch.as_deref()) {
                (true, Some(b)) => Some(git::create(&git, &repo, b, &base_sha)?),
                _ => None,
            };
            Ok::<_, RpcError>((repo, base_name, base_sha, created))
        })
        .await?;
        let id = loop {
            let id = record::new_id();
            if !record::path(&self.dir, &id).exists() {
                break id;
            }
        };
        let now = now_ms();
        let (cwd, branch, worktree_path, base_sha) = match &created {
            Some(c) => (
                c.path.clone(),
                p.branch.clone(),
                Some(c.path.to_string_lossy().into_owned()),
                c.base_sha.clone(),
            ),
            None => (repo.root.clone(), repo.head_branch.clone(), None, base_sha),
        };
        let credential = match (&p.auth, p.write_back.enabled) {
            (_, false) => Credential::None,
            (Some(TrackerAuth::Gh { .. }), true) => Credential::Gh,
            (Some(TrackerAuth::Vault { .. }), true) => Credential::Held,
            (None, true) => Credential::Needs,
        };
        let mut rec = Record {
            format: record::FORMAT,
            id: id.clone(),
            issue: p.issue.clone(),
            title: p.title.clone(),
            repo: repo.main.to_string_lossy().into_owned(),
            base: base_name,
            base_sha,
            branch,
            worktree: worktree_path,
            agent: p.agent.clone(),
            created_branch: created.as_ref().is_some_and(|c| c.created_branch),
            created_worktree: created.is_some(),
            instance: self.instance.clone(),
            session: None,
            session_state: SessionState::Running,
            exit_code: None,
            prompt: p.prompt.clone(),
            prompt_state: PromptState::Waiting,
            prompt_error: None,
            delivered_turn: None,
            write_back: p.write_back.clone(),
            last_written_head: None,
            written: false,
            finish_transition_done: false,
            entries: Vec::new(),
            next_seq: 1,
            credential,
            created_ms: now,
            updated_ms: now,
            extra: Default::default(),
        };
        // Step 5: the record exists before the session.
        let rollback = |me: &Arc<Self>, created: Option<git::Created>, branch: Option<String>| {
            let (git, main) = (me.git.clone(), repo.main.clone());
            let _ = record::remove(&me.dir, &id);
            async move {
                if let Some(c) = created {
                    let b = c.created_branch.then_some(branch).flatten();
                    blocking(move || git::rollback(&git, &main, Some(&c.path), b.as_deref())).await;
                }
            }
        };
        if let Err(e) = record::save(&self.dir, &rec) {
            rollback(self, created, p.branch.clone()).await;
            return Err(internal(format!("cannot write the task record: {e}")));
        }
        // Step 6: the session.
        let mut opts = CreateOptions::default();
        opts.grants = p.grants;
        let params = CreateParams {
            name: None,
            command: p.agent.clone(),
            cwd: Some(cwd.to_string_lossy().into_owned()),
            cols: p.cols,
            rows: p.rows,
        };
        let session = match daemon.create(params, opts) {
            Ok(v) => serde_json::from_value::<SessionInfo>(v).map_err(internal)?,
            Err(e) => {
                rollback(self, created, p.branch.clone()).await;
                return Err(e);
            }
        };
        drop(guard);
        let link = TaskLink {
            id: id.clone(),
            key: p.issue.key.clone(),
            title: p.title.clone(),
            url: p.issue.url.clone(),
        };
        if let Some(s) = daemon.sessions.lock().expect("sessions").get(&session.id) {
            s.set_task(link.clone());
        }
        rec.session = Some(session.id);
        // Step 7: the held token, the start transition.
        {
            let mut st = self.state.lock().expect("tasks");
            if let (Some(auth @ TrackerAuth::Vault { .. }), true) = (&p.auth, p.write_back.enabled)
            {
                self.hold_token(&mut st, &id, auth.clone());
            }
            if p.write_back.enabled
                && p.issue.tracker == Tracker::Jira
                && let Some(target) = p.write_back.start_status.clone().filter(|s| !s.is_empty())
            {
                let state = if rec.credential == Credential::Needs {
                    EntryState::NeedsCredential
                } else {
                    EntryState::Pending
                };
                push_entry(
                    &mut rec,
                    EntryKind::StartTransition,
                    None,
                    Some(target),
                    state,
                    now,
                );
            }
            let _ = record::save(&self.dir, &rec);
            st.records.insert(id.clone(), rec);
        }
        self.wake.notify_one();
        // Step 8: answer; the prompt is delivered in the background.
        self.spawn_delivery(&id);
        let task = self.info_of(&id).ok_or_else(|| not_found(&id))?;
        Ok(json!(TaskCreateResult {
            task,
            session: SessionInfo {
                task: Some(link),
                ..session
            },
        }))
    }

    // ---- views ----

    pub(crate) fn info_of(&self, id: &str) -> Option<TaskInfo> {
        let st = self.state.lock().expect("tasks");
        let r = st.records.get(id)?;
        Some(info(r, st.settle.get(id), st.tokens.contains_key(id), None))
    }

    async fn list(self: &Arc<Self>, p: TaskListParams) -> Answer {
        let mut tasks: Vec<TaskInfo> = {
            let st = self.state.lock().expect("tasks");
            st.records
                .values()
                .map(|r| info(r, st.settle.get(&r.id), st.tokens.contains_key(&r.id), None))
                .collect()
        };
        // Records of other running daemons (spec 009 instances).
        let daemon = self.daemon();
        for r in record::load_all(&self.dir) {
            if r.instance == self.instance || tasks.iter().any(|t| t.id == r.id) {
                continue;
            }
            if !record::instance_alive(&self.root, &r.instance) {
                continue;
            }
            let mut t = info(&r, None, false, Some(r.instance.clone()));
            if let (Some(s), Some(d)) = (t.session, daemon.as_ref())
                && let Some(relay) = d.relays.lock().expect("relays").get(&r.instance)
            {
                t.session = Some(relay.local_session(s));
            }
            tasks.push(t);
        }
        if p.git {
            for t in &mut tasks {
                t.git = Some(self.git_state(t).await);
            }
        }
        tasks.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.id.cmp(&b.id)));
        Ok(json!(TaskListResult { tasks }))
    }

    async fn git_state(self: &Arc<Self>, t: &TaskInfo) -> GitState {
        if let Some((at, g)) = self.git_cache.lock().expect("cache").get(&t.id)
            && at.elapsed() < GIT_CACHE
        {
            return g.clone();
        }
        let git = self.git.clone();
        let (repo, wt, branch, base, base_sha, running) = (
            PathBuf::from(&t.repo),
            t.worktree.clone().map(PathBuf::from),
            t.branch.clone().filter(|_| t.worktree.is_some()),
            t.base.clone(),
            t.base_sha.clone(),
            t.session_state == SessionState::Running,
        );
        let g = blocking(move || {
            git::state(
                &git,
                &git::StateInput {
                    repo: &repo,
                    worktree: wt.as_deref(),
                    branch: branch.as_deref(),
                    base: base.as_deref(),
                    base_sha: &base_sha,
                    running,
                },
            )
        })
        .await;
        self.git_cache
            .lock()
            .expect("cache")
            .insert(t.id.clone(), (Instant::now(), g.clone()));
        g
    }

    fn show(&self, id: &str) -> Answer {
        let st = self.state.lock().expect("tasks");
        let r = st.records.get(id).ok_or_else(|| not_found(id))?;
        Ok(json!(TaskShowResult {
            task: info(r, st.settle.get(id), st.tokens.contains_key(id), None),
            prompt: r.prompt.clone(),
            entries: r.entries.clone(),
        }))
    }

    fn task_result(&self, id: &str) -> Answer {
        Ok(json!(TaskResult {
            task: self.info_of(id).ok_or_else(|| not_found(id))?
        }))
    }

    // ---- actions ----

    async fn finish(self: &Arc<Self>, id: &str) -> Answer {
        self.state.lock().expect("tasks").settle.remove(id);
        self.settle_task(id, divider_proto::task::Outcome::FinishNow)
            .await;
        self.task_result(id)
    }

    fn retry(&self, id: &str) -> Answer {
        let now = now_ms();
        let usable = {
            let st = self.state.lock().expect("tasks");
            let r = st.records.get(id).ok_or_else(|| not_found(id))?;
            st.tokens.contains_key(id) || r.credential == Credential::Gh
        };
        self.update(id, |r| {
            for e in &mut r.entries {
                let again = match e.state {
                    EntryState::Failed | EntryState::Pending => true,
                    EntryState::NeedsCredential => usable,
                    EntryState::Posted => false,
                };
                if again {
                    if e.state == EntryState::Failed {
                        e.first_ms = now;
                        e.attempts = 0;
                    }
                    e.state = EntryState::Pending;
                    e.next_ms = now;
                }
            }
        });
        self.wake.notify_one();
        self.task_result(id)
    }

    fn deliver_again(self: &Arc<Self>, id: &str) -> Answer {
        let st = {
            let st = self.state.lock().expect("tasks");
            let r = st.records.get(id).ok_or_else(|| not_found(id))?;
            (r.prompt_state, r.running())
        };
        match st {
            (PromptState::Delivered, _) => {
                return Err(refused(
                    vec!["delivered".into()],
                    "the prompt was delivered already".into(),
                ));
            }
            (PromptState::Waiting, _) => {
                return Err(refused(
                    vec!["waiting".into()],
                    "the prompt is still waiting for the agent".into(),
                ));
            }
            (PromptState::Failed, false) => {
                return Err(refused(
                    vec!["ended".into()],
                    "the task's session has ended".into(),
                ));
            }
            (PromptState::Failed, true) => {}
        }
        self.update(id, |r| {
            r.prompt_state = PromptState::Waiting;
            r.prompt_error = None;
        });
        self.spawn_delivery(id);
        self.task_result(id)
    }

    fn set_write_back(&self, id: &str, enabled: bool) -> Answer {
        {
            let mut st = self.state.lock().expect("tasks");
            let r = st.records.get(id).ok_or_else(|| not_found(id))?;
            let gh = r.issue.tracker == Tracker::Github && matches!(r.credential, Credential::Gh);
            if !enabled {
                self.drop_token(&mut st, id);
            }
            let held = st.tokens.contains_key(id);
            let r = st.records.get_mut(id).expect("checked");
            r.write_back.enabled = enabled;
            if enabled {
                r.credential = if held {
                    Credential::Held
                } else if gh || r.credential == Credential::Gh {
                    Credential::Gh
                } else {
                    Credential::Needs
                };
            } else {
                r.entries.retain(|e| {
                    !matches!(e.state, EntryState::Pending | EntryState::NeedsCredential)
                });
                r.credential = if r.credential == Credential::Gh {
                    Credential::Gh
                } else {
                    Credential::None
                };
            }
            r.updated_ms = now_ms();
            let _ = record::save(&self.dir, r);
        }
        self.task_result(id)
    }

    async fn arm(self: &Arc<Self>, p: TaskArmParams) -> Answer {
        p.auth.check().map_err(invalid)?;
        let TrackerAuth::Vault { .. } = &p.auth else {
            return Err(invalid("task.arm takes a token from the vault"));
        };
        let wanted = match &p.task {
            Some(r) => Some(self.find_own(r)?),
            None => None,
        };
        let now = now_ms();
        let mut armed = Vec::new();
        {
            let mut st = self.state.lock().expect("tasks");
            let ids: Vec<String> = st
                .records
                .values()
                .filter(|r| wanted.as_ref().is_none_or(|w| *w == r.id))
                .filter(|r| r.issue.account == p.auth.account() && r.write_back.enabled)
                .filter(|r| {
                    r.credential == Credential::Needs
                        || r.entries
                            .iter()
                            .any(|e| e.state == EntryState::NeedsCredential)
                })
                .map(|r| r.id.clone())
                .collect();
            for id in ids {
                self.hold_token(&mut st, &id, p.auth.clone());
                let r = st.records.get_mut(&id).expect("listed");
                r.credential = Credential::Held;
                for e in &mut r.entries {
                    if e.state == EntryState::NeedsCredential {
                        e.state = EntryState::Pending;
                        e.next_ms = now;
                    }
                }
                r.updated_ms = now;
                let _ = record::save(&self.dir, r);
                armed.push(id);
            }
        }
        self.wake.notify_one();
        Ok(json!(TaskArmResult { armed }))
    }

    /// Removal reasons that apply now (contracts/worktree.md "Removal").
    async fn removal_reasons(
        self: &Arc<Self>,
        id: &str,
        o: &divider_proto::task::RemoveOptions,
    ) -> Result<(TaskInfo, Vec<String>), RpcError> {
        let t = self.info_of(id).ok_or_else(|| not_found(id))?;
        let mut reasons = Vec::new();
        if t.session_state == SessionState::Running {
            reasons.push("running".to_owned());
        }
        if t.worktree.is_some() && !o.force {
            self.git_cache.lock().expect("cache").remove(id);
            let g = self.git_state(&t).await;
            if g.dirty {
                reasons.push("dirty".into());
            }
            if g.unpushed > 0 && !g.merged {
                reasons.push("unpushed".into());
            }
        }
        if !o.drop_pending && t.write_back.pending > 0 {
            reasons.push("pending_write_back".into());
        }
        Ok((t, reasons))
    }

    async fn remove(self: &Arc<Self>, id: &str, o: &divider_proto::task::RemoveOptions) -> Answer {
        let (t, reasons) = self.removal_reasons(id, o).await?;
        if !reasons.is_empty() {
            let text = reasons
                .iter()
                .map(|r| match r.as_str() {
                    "running" => "its session is running (end it first)".to_owned(),
                    "dirty" => "the worktree has uncommitted changes".to_owned(),
                    "unpushed" => {
                        "the branch has commits that are neither merged nor pushed".to_owned()
                    }
                    "pending_write_back" => {
                        format!("{} write-backs are pending", t.write_back.pending)
                    }
                    other => other.to_owned(),
                })
                .collect::<Vec<_>>()
                .join("; ");
            return Err(refused(reasons, format!("not removed: {text}")));
        }
        let rec = self
            .state
            .lock()
            .expect("tasks")
            .records
            .get(id)
            .cloned()
            .ok_or_else(|| not_found(id))?;
        let git = self.git.clone();
        let opts = o.clone();
        let result = blocking(move || {
            let mut out = TaskRemoveResult::default();
            let main = PathBuf::from(&rec.repo);
            if let Some(wt) = &rec.worktree {
                out.removed_worktree = git::remove_worktree(&git, &main, Path::new(wt), opts.force)
                    .map_err(|e| internal(format!("git worktree remove failed: {e}")))?;
                if let Some(b) = &rec.branch {
                    if rec.created_branch || opts.delete_branch {
                        match git::delete_branch(&git, &main, b, opts.force && opts.delete_branch) {
                            Ok(()) => out.deleted_branch = true,
                            Err(e) => out.kept_branch_reason = Some(e),
                        }
                    } else {
                        out.kept_branch_reason = Some("the branch existed before the task".into());
                    }
                }
                git::prune(&git, &main);
            }
            Ok::<_, RpcError>(out)
        })
        .await?;
        {
            let mut st = self.state.lock().expect("tasks");
            self.drop_token(&mut st, id);
            st.records.remove(id);
            st.settle.remove(id);
        }
        self.deliveries.cancel(id);
        let _ = record::remove(&self.dir, id);
        Ok(json!(result))
    }

    async fn cleanup(self: &Arc<Self>, p: TaskCleanupParams) -> Answer {
        let all: Vec<TaskInfo> = {
            let st = self.state.lock().expect("tasks");
            st.records
                .values()
                .filter(|r| r.worktree.is_some())
                .map(|r| info(r, st.settle.get(&r.id), st.tokens.contains_key(&r.id), None))
                .collect()
        };
        let mut candidates = Vec::new();
        for mut t in all {
            let g = self.git_state(&t).await;
            if g.merged
                && t.session_state != SessionState::Running
                && (!g.dirty || g.missing)
                && t.write_back.pending == 0
            {
                t.git = Some(g);
                candidates.push(t);
            }
        }
        let mut removed = Vec::new();
        let mut failed = Vec::new();
        if !p.dry_run {
            for t in &candidates {
                match self.remove(&t.id, &Default::default()).await {
                    Ok(_) => removed.push(t.id.clone()),
                    Err(e) => failed.push(CleanupFailure {
                        task: t.id.clone(),
                        reason: e.message,
                    }),
                }
            }
        }
        Ok(json!(TaskCleanupResult {
            candidates,
            removed,
            failed,
        }))
    }
}

/// Where a task request goes.
enum Target {
    Own(String),
    Relay(Arc<crate::relay::Relay>, String),
}

fn find_in<'a>(records: impl Iterator<Item = &'a Record>, r: &str) -> Result<String, RpcError> {
    let all: Vec<&Record> = records.collect();
    if let Some(x) = all.iter().find(|x| x.id == r) {
        return Ok(x.id.clone());
    }
    for matches in [
        all.iter().filter(|x| x.issue.key == r).collect::<Vec<_>>(),
        all.iter()
            .filter(|x| x.branch.as_deref() == Some(r))
            .collect::<Vec<_>>(),
    ] {
        match matches.as_slice() {
            [] => continue,
            [one] => return Ok(one.id.clone()),
            many => {
                let ids: Vec<&str> = many.iter().map(|x| x.id.as_str()).collect();
                return Err(invalid(format!("{r:?} matches tasks {}", ids.join(", "))));
            }
        }
    }
    Err(not_found(r))
}

fn exit_outcome(code: Option<u32>) -> divider_proto::task::Outcome {
    match code {
        Some(c) => divider_proto::task::Outcome::Exited(c),
        None => divider_proto::task::Outcome::Killed,
    }
}

/// `~` and `~/…` → the home folder.
pub(crate) fn expand(p: &str) -> PathBuf {
    let home = crate::paths::home_dir();
    match (p, home) {
        ("~", Some(h)) => h,
        (p, Some(h)) if p.starts_with("~/") => h.join(&p[2..]),
        (p, _) => PathBuf::from(p),
    }
}

/// Appends an entry (marker `divider-task <id>#<seq>`).
pub(crate) fn push_entry(
    r: &mut Record,
    kind: EntryKind,
    facts: Option<divider_proto::task::CommentFacts>,
    target: Option<String>,
    state: EntryState,
    now: u64,
) -> u32 {
    let seq = r.next_seq;
    r.next_seq += 1;
    let marker = marker(&r.id, seq);
    let facts = facts.map(|mut f| {
        f.marker = marker.clone();
        f
    });
    r.entries.push(WriteBackEntry {
        seq,
        kind,
        marker,
        facts,
        target,
        state,
        attempts: 0,
        first_ms: now,
        next_ms: now,
        in_flight: false,
        last_error: None,
        link: None,
        posted_ms: None,
        transitions_available: None,
    });
    seq
}

pub fn marker(id: &str, seq: u32) -> String {
    format!("divider-task {id}#{seq}")
}

/// A record as listed (data-model.md `TaskInfo`, `WriteBackInfo` precedence).
pub(crate) fn info(
    r: &Record,
    settle: Option<&Settle>,
    held: bool,
    instance: Option<String>,
) -> TaskInfo {
    let open = r.open_entries() as u32;
    let failed_open = r.entries.iter().any(|e| {
        e.state == EntryState::Failed
            && !r.entries.iter().any(|later| {
                later.seq > e.seq && later.kind == e.kind && later.state == EntryState::Posted
            })
    });
    let needs = r
        .entries
        .iter()
        .any(|e| e.state == EntryState::NeedsCredential);
    let pending = r.entries.iter().any(|e| e.state == EntryState::Pending);
    let settle_at = settle.and_then(|s| s.due_ms(r.write_back.settle_secs));
    let last_posted = r
        .entries
        .iter()
        .filter(|e| e.state == EntryState::Posted && e.kind == EntryKind::Comment)
        .max_by_key(|e| e.posted_ms.unwrap_or(0));
    let state = if !r.write_back.enabled {
        WriteBackState::Off
    } else if failed_open {
        WriteBackState::Failed
    } else if needs {
        WriteBackState::NeedsCredential
    } else if pending {
        WriteBackState::Pending
    } else if settle_at.is_some() && r.running() {
        WriteBackState::Settling
    } else if r.entries.iter().any(|e| e.state == EntryState::Posted) {
        WriteBackState::Posted
    } else {
        WriteBackState::Idle
    };
    let credential = match r.credential {
        Credential::Held if !held => Credential::Needs,
        c => c,
    };
    TaskInfo {
        id: r.id.clone(),
        issue: r.issue.clone(),
        title: r.title.clone(),
        repo: r.repo.clone(),
        base: r.base.clone(),
        base_sha: r.base_sha.clone(),
        branch: r.branch.clone(),
        worktree: r.worktree.clone(),
        agent: r.agent.clone(),
        session: r.session,
        session_state: r.session_state,
        exit_code: r.exit_code,
        prompt_state: r.prompt_state,
        prompt_error: r.prompt_error.clone(),
        write_back: WriteBackInfo {
            settings: r.write_back.clone(),
            state,
            credential,
            settle_at_ms: settle_at.filter(|_| r.running()),
            next_attempt_ms: r
                .entries
                .iter()
                .filter(|e| e.state == EntryState::Pending)
                .map(|e| e.next_ms)
                .min(),
            last_error: r
                .entries
                .iter()
                .filter(|e| e.state != EntryState::Posted)
                .rev()
                .find_map(|e| e.last_error.clone()),
            last_posted_ms: last_posted.and_then(|e| e.posted_ms),
            last_link: last_posted.and_then(|e| e.link.clone()),
            transitions_available: r
                .entries
                .iter()
                .rev()
                .find_map(|e| e.transitions_available.clone()),
            pending: open,
        },
        created_ms: r.created_ms,
        instance,
        git: None,
    }
}

#[cfg(all(test, unix))]
mod e2e;
#[cfg(test)]
mod tests;
