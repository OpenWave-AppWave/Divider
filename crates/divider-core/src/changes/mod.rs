//! Agent changes (spec 017): what changed in a working tree since HEAD and
//! per agent turn, with checkpoints, diffs and restores, behind capability
//! `changes`. git runs only through `git.rs`; host path forms only in
//! `paths.rs`. Nothing is handed over: refs and scratch indexes live on
//! disk, the rest is rebuilt (research R18).

pub mod capture;
pub mod diff;
pub mod git;
pub mod list;
pub mod paths;
pub mod restore;
pub mod sweep;
#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;
pub mod turns;
pub mod watch;

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use divider_proto::changes::{
    ChangeEntry, DiffHeader, DiffParams, HOOK_WAIT, ListParams, ListResult, MAX_WATCHED, Namespace,
    RestoreParams, RootParams, Scope, ToKind, ToSide, Turn, TurnState, TurnsResult, WatchResult,
    check_path,
};
use divider_proto::fs::close_message;
use divider_proto::rpc::{RpcError, SessionStatus, code, method};
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore, oneshot};

use self::capture::{CHECKPOINTS, Edge, Meta, RefRow, Scratch, Snap};
use self::git::{Git, GitError, Kind};
use self::paths::{ResolveError, Root, Roots};
use self::turns::{Overlaps, TurnTrack, Want};
use self::watch::{Source, TreeWatch, Trigger};
use crate::fs::watch::WatchHub;
use crate::server::Daemon;
use crate::streams::{Opener, StreamIo};
use crate::{Outbox, log};

/// Diff streams running at once on this daemon.
const DIFF_STREAMS: usize = 4;
/// Turn file lists kept per working tree.
const LIST_CACHE: usize = 64;
/// The first sweep after start, then this often.
const SWEEP_FIRST: Duration = Duration::from_secs(60);
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
/// Captures and restores running at a handover freeze get this long.
const QUIESCE: Duration = Duration::from_secs(2);

fn invalid(m: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, m)
}

fn no_such_turn(ns: &str, turn: u64) -> RpcError {
    RpcError::new(
        code::CHANGES_NO_SUCH_TURN,
        format!("turn {turn} of {ns} is not kept in this working tree"),
    )
}

/// A pending checkpoint edge.
#[derive(Debug, Clone)]
struct CaptureReq {
    sid: u64,
    ns: String,
    name: String,
    agent: Option<String>,
    want: Want,
    at_ms: u64,
    overlap: Vec<(String, String)>,
}

/// A cached turn list: (ns, turn key) → (entries, total, capped).
type CachedList = ((String, String), Arc<(Vec<ChangeEntry>, u32, bool)>);

/// One working tree.
pub struct Tree {
    pub root: Root,
    /// One capture or restore at a time (the scratch index).
    job: Mutex<()>,
    queue: Mutex<VecDeque<CaptureReq>>,
    worker: AtomicBool,
    overlaps: Mutex<Overlaps>,
    lists: Mutex<VecDeque<CachedList>>,
    /// The last live tree: when, how long it took, its id.
    live: Mutex<Option<(Instant, Duration, String)>>,
    last_sweep: Mutex<Option<Instant>>,
}

impl Tree {
    fn new(root: Root) -> Tree {
        Tree {
            root,
            job: Mutex::new(()),
            queue: Mutex::new(VecDeque::new()),
            worker: AtomicBool::new(false),
            overlaps: Mutex::new(Overlaps::default()),
            lists: Mutex::new(VecDeque::new()),
            live: Mutex::new(None),
            last_sweep: Mutex::new(None),
        }
    }
}

/// One own session's tracking.
struct Track {
    tt: TurnTrack,
    /// `None`: the session's project is not a git working tree.
    tree: Option<Arc<Tree>>,
    ns: String,
    name: String,
    agent: Option<String>,
}

#[derive(Default)]
struct Turns {
    tracks: HashMap<u64, Track>,
    /// Sessions adopted at a handover: rebuilt from refs when first seen.
    rebuild: HashSet<u64>,
    /// Hook acknowledgements waiting for a start checkpoint.
    waiters: HashMap<u64, Vec<(u64, oneshot::Sender<()>)>>,
    /// Highest turn whose start checkpoint is settled, per session.
    started: HashMap<u64, u64>,
}

/// The daemon's changes service.
pub struct ChangesService {
    git: Arc<Git>,
    home: PathBuf,
    /// `~/.divider/state/changes` (0700).
    state: PathBuf,
    lineage: String,
    roots: Roots,
    trees: Mutex<HashMap<PathBuf, Arc<Tree>>>,
    diffs: Arc<Semaphore>,
    turns: Mutex<Turns>,
    watches: Mutex<HashMap<PathBuf, TreeWatch>>,
    conn_roots: Mutex<HashMap<u64, HashSet<PathBuf>>>,
    hub: Option<Arc<WatchHub>>,
    daemon: OnceLock<Weak<Daemon>>,
    /// Tests without a daemon: own sessions (id → name, project).
    #[cfg(test)]
    test_sessions: Mutex<HashMap<u64, (String, String)>>,
    /// A handover froze the service: no new capture or restore starts.
    frozen: AtomicBool,
    busy: AtomicUsize,
    idle: Notify,
}

impl ChangesService {
    /// The git runner (spec 020 tasks share it).
    pub(crate) fn git(&self) -> Arc<Git> {
        self.git.clone()
    }

    /// `state` = `~/.divider/state/changes`; its `no-hooks/` folder (empty,
    /// 0500) is every git command's `core.hooksPath`.
    pub fn new(
        state: PathBuf,
        home: PathBuf,
        lineage: String,
        hub: Option<Arc<WatchHub>>,
    ) -> Arc<ChangesService> {
        let hooks = state.join("no-hooks");
        if let Err(e) = crate::paste::store::ensure_dir(&state)
            .map_err(|e| e.to_string())
            .and_then(|()| no_hooks_dir(&hooks).map_err(|e| e.to_string()))
        {
            log!("changes: cannot prepare {}: {e}", state.display());
        }
        Arc::new(ChangesService {
            git: Git::new(if cfg!(windows) { "git.exe" } else { "git" }, hooks),
            home,
            state,
            lineage,
            roots: Roots::default(),
            trees: Mutex::new(HashMap::new()),
            diffs: Arc::new(Semaphore::new(DIFF_STREAMS)),
            turns: Mutex::new(Turns::default()),
            watches: Mutex::new(HashMap::new()),
            conn_roots: Mutex::new(HashMap::new()),
            hub,
            daemon: OnceLock::new(),
            #[cfg(test)]
            test_sessions: Mutex::new(HashMap::new()),
            frozen: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
            idle: Notify::new(),
        })
    }

    /// The daemon whose sessions are tracked.
    pub fn attach(&self, daemon: Weak<Daemon>) {
        let _ = self.daemon.set(daemon);
    }

    /// Removes stale scratch locks (a capture killed by a handover or
    /// crash), starts turn tracking on `status` and the sweep schedule.
    pub fn start(self: &Arc<Self>, status: &crate::status::hub::Hub) {
        for (dir, _) in sweep::registry(&self.state) {
            let _ = std::fs::remove_file(dir.join("index.lock"));
        }
        let mut rx = status.observe();
        let me = self.clone();
        tokio::spawn(async move {
            while let Some(e) = rx.recv().await {
                match e {
                    crate::status::hub::Observed::Changed(sid, s) => me.on_status(sid, s).await,
                    crate::status::hub::Observed::Removed(sid) => me.session_ended(sid, true),
                }
            }
        });
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(SWEEP_FIRST).await;
            loop {
                let Some(svc) = me.upgrade() else { return };
                let _ = tokio::task::spawn_blocking(move || svc.sweep_all()).await;
                tokio::time::sleep(SWEEP_EVERY).await;
            }
        });
    }

    /// Sessions restored by a handover: their tracking is rebuilt from
    /// the restored status and the refs.
    pub fn adopted(&self, ids: impl IntoIterator<Item = u64>) {
        self.turns.lock().expect("turns").rebuild.extend(ids);
    }

    fn own_session(&self, sid: u64) -> Option<(String, String)> {
        #[cfg(test)]
        if let Some(s) = self.test_sessions.lock().expect("test").get(&sid) {
            return Some(s.clone());
        }
        let d = self.daemon.get()?.upgrade()?;
        let sessions = d.sessions.lock().expect("sessions");
        let info = sessions.get(&sid)?.info();
        Some((info.name, info.project))
    }

    /// Live namespaces: own sessions and other daemons' shown sessions,
    /// with their local id and name.
    fn live_namespaces(&self) -> HashMap<String, (u64, String)> {
        let mut out = HashMap::new();
        #[cfg(test)]
        for (id, (name, _)) in self.test_sessions.lock().expect("test").iter() {
            out.insert(format!("{}-{id}", self.lineage), (*id, name.clone()));
        }
        let Some(d) = self.daemon.get().and_then(Weak::upgrade) else {
            return out;
        };
        for (id, s) in d.sessions.lock().expect("sessions").iter() {
            out.insert(format!("{}-{id}", self.lineage), (*id, s.info().name));
        }
        let relays: Vec<_> = d.relays.lock().expect("relays").values().cloned().collect();
        let names: HashMap<u64, String> = d.list().into_iter().map(|s| (s.id, s.name)).collect();
        for r in relays {
            for (ns, local) in r.namespaces() {
                let name = names.get(&local).cloned().unwrap_or_default();
                out.insert(ns, (local, name));
            }
        }
        out
    }

    fn tree(&self, root: Root) -> Arc<Tree> {
        self.trees
            .lock()
            .expect("trees")
            .entry(root.root.clone())
            .or_insert_with(|| Arc::new(Tree::new(root)))
            .clone()
    }

    async fn tree_for_project(self: &Arc<Self>, project: String) -> Option<Arc<Tree>> {
        if project.is_empty() {
            return None;
        }
        let me = self.clone();
        let r = tokio::task::spawn_blocking(move || me.roots.resolve(&me.git, Path::new(&project)))
            .await
            .ok()?;
        r.ok().map(|root| self.tree(root))
    }

    /// A request's `root` as a working tree.
    async fn resolve(self: &Arc<Self>, raw: &str) -> Result<Arc<Tree>, RpcError> {
        let dir = crate::fs::path::resolve(raw, &self.home, crate::fs::path::Platform::HOST)
            .map_err(invalid)?;
        let me = self.clone();
        let root = tokio::task::spawn_blocking(move || me.roots.resolve(&me.git, &dir))
            .await
            .map_err(|e| RpcError::new(code::INTERNAL, e.to_string()))?
            .map_err(|e: ResolveError| e.rpc())?;
        Ok(self.tree(root))
    }

    // ---- turn tracking -------------------------------------------------

    async fn on_status(self: &Arc<Self>, sid: u64, s: SessionStatus) {
        let known = self.turns.lock().expect("turns").tracks.contains_key(&sid);
        let mut wants: Vec<Want> = Vec::new();
        if !known {
            // Relayed sessions are captured by their own daemon.
            let Some((name, project)) = self.own_session(sid) else {
                return;
            };
            let tree = self.tree_for_project(project).await;
            let ns = format!("{}-{sid}", self.lineage);
            let rebuild = self.turns.lock().expect("turns").rebuild.remove(&sid);
            let tt = match (&tree, rebuild) {
                (Some(t), true) => {
                    let (git, root, prefix) = (
                        self.git.clone(),
                        t.root.clone(),
                        format!("{CHECKPOINTS}{ns}/{}/", s.turn),
                    );
                    let edges = tokio::task::spawn_blocking(move || {
                        capture::read_refs(&git, &root, &prefix).unwrap_or_default()
                    })
                    .await
                    .unwrap_or_default();
                    let has = |e: &str| edges.iter().any(|r| r.refname.ends_with(e));
                    let (tt, w) = TurnTrack::rebuild(&s, has("/start"), has("/end"));
                    if tt.open {
                        t.overlaps.lock().expect("overlaps").start(sid, &ns, &name);
                    }
                    wants.extend(w);
                    tt
                }
                _ => TurnTrack::default(),
            };
            self.turns.lock().expect("turns").tracks.insert(
                sid,
                Track {
                    tt,
                    tree,
                    ns,
                    name,
                    agent: s.agent.clone(),
                },
            );
        }
        let (tree, ns, name, agent, turn) = {
            let mut g = self.turns.lock().expect("turns");
            let Some(t) = g.tracks.get_mut(&sid) else {
                return;
            };
            t.agent = s.agent.clone().or(t.agent.take());
            wants.extend(t.tt.step(&s));
            (
                t.tree.clone(),
                t.ns.clone(),
                t.name.clone(),
                t.agent.clone(),
                t.tt.turn,
            )
        };
        let Some(tree) = tree else {
            self.settle_start(sid, u64::MAX);
            return;
        };
        let started = wants
            .iter()
            .any(|w| w.edge == Edge::Start && w.turn == turn);
        for w in wants {
            self.enqueue(&tree, sid, &ns, &name, agent.clone(), w);
        }
        if !started {
            self.fire_waiters(sid, turn);
        }
        self.trigger(&tree.root.root, Trigger::Status);
    }

    /// The session exited (`removed`: and is gone): its open turn ends.
    pub fn session_ended(self: &Arc<Self>, sid: u64, removed: bool) {
        let job = {
            let mut g = self.turns.lock().expect("turns");
            let Some(t) = g.tracks.get_mut(&sid) else {
                return;
            };
            let wants = t.tt.exit();
            let job = t
                .tree
                .clone()
                .map(|tree| (tree, t.ns.clone(), t.name.clone(), t.agent.clone(), wants));
            if removed {
                g.tracks.remove(&sid);
                g.started.remove(&sid);
            }
            job
        };
        if let Some((tree, ns, name, agent, wants)) = job {
            for w in wants {
                self.enqueue(&tree, sid, &ns, &name, agent.clone(), w);
            }
        }
        self.fire_waiters(sid, u64::MAX);
    }

    fn enqueue(
        self: &Arc<Self>,
        tree: &Arc<Tree>,
        sid: u64,
        ns: &str,
        name: &str,
        agent: Option<String>,
        want: Want,
    ) {
        let overlap = {
            let mut o = tree.overlaps.lock().expect("overlaps");
            match want.edge {
                Edge::Start => {
                    o.start(sid, ns, name);
                    Vec::new()
                }
                Edge::End => o.end(sid),
            }
        };
        tree.queue.lock().expect("queue").push_back(CaptureReq {
            sid,
            ns: ns.to_owned(),
            name: name.to_owned(),
            agent,
            want,
            at_ms: crate::now_ms(),
            overlap,
        });
        self.kick(tree);
    }

    /// Runs the tree's queued captures one after another.
    fn kick(self: &Arc<Self>, tree: &Arc<Tree>) {
        if self.frozen.load(Ordering::Acquire) || tree.worker.swap(true, Ordering::AcqRel) {
            return;
        }
        let (me, tree) = (self.clone(), tree.clone());
        tokio::spawn(async move {
            loop {
                if me.frozen.load(Ordering::Acquire) {
                    tree.worker.store(false, Ordering::Release);
                    return;
                }
                let next = tree.queue.lock().expect("queue").pop_front();
                let Some(req) = next else {
                    tree.worker.store(false, Ordering::Release);
                    if tree.queue.lock().expect("queue").is_empty()
                        || tree.worker.swap(true, Ordering::AcqRel)
                    {
                        return;
                    }
                    continue;
                };
                me.busy.fetch_add(1, Ordering::AcqRel);
                let (m, t, r) = (me.clone(), tree.clone(), req.clone());
                let started = Instant::now();
                let result = tokio::task::spawn_blocking(move || m.capture(&t, &r)).await;
                me.busy.fetch_sub(1, Ordering::AcqRel);
                me.idle.notify_waiters();
                let edge = req.want.edge.as_str();
                match result {
                    Ok(Ok(c)) => log!(
                        "changes: checkpoint {} turn {} {edge}{} in {} ({} ms{})",
                        req.ns,
                        req.want.turn,
                        if req.want.late { " (late)" } else { "" },
                        tree.root.root.display(),
                        started.elapsed().as_millis(),
                        if c.created {
                            ""
                        } else {
                            ", kept the existing ref"
                        }
                    ),
                    Ok(Err(e)) => log!(
                        "changes: checkpoint {} turn {} {edge} in {} failed: {}",
                        req.ns,
                        req.want.turn,
                        tree.root.root.display(),
                        e.rpc().message
                    ),
                    Err(e) => log!("changes: checkpoint task failed: {e}"),
                }
                if req.want.edge == Edge::Start {
                    me.settle_start(req.sid, req.want.turn);
                }
                me.trigger(&tree.root.root, Trigger::Turns);
                if req.want.edge == Edge::End {
                    let due = tree
                        .last_sweep
                        .lock()
                        .expect("sweep")
                        .is_none_or(|t| t.elapsed() > SWEEP_EVERY);
                    if due {
                        let (m, t) = (me.clone(), tree.clone());
                        tokio::task::spawn_blocking(move || m.sweep_tree(&t));
                    }
                }
            }
        });
    }

    fn capture(&self, tree: &Tree, req: &CaptureReq) -> Result<capture::Checkpoint, GitError> {
        let _job = tree.job.lock().expect("job");
        let scratch = Scratch::open(&self.state, &tree.root)?;
        let start = if req.want.edge == Edge::End {
            let r = format!("{CHECKPOINTS}{}/{}/start", req.ns, req.want.turn);
            let out = self
                .git
                .cmd(&tree.root.root)
                .args(["rev-parse", "--verify", "-q", &r])
                .run(Kind::Capture)?;
            out.ok().then(|| out.line())
        } else {
            None
        };
        let meta = Meta {
            ns: req.ns.clone(),
            name: req.name.clone(),
            agent: req.agent.clone(),
            turn: req.want.turn,
            edge: Some(req.want.edge),
            time_ms: req.at_ms,
            worktree: tree.root.shown(),
            late: req.want.late,
            overlap: req.overlap.clone(),
            ..Meta::default()
        };
        capture::checkpoint(&self.git, &tree.root, &scratch, meta, start.as_deref())
    }

    fn settle_start(&self, sid: u64, turn: u64) {
        {
            let mut g = self.turns.lock().expect("turns");
            let s = g.started.entry(sid).or_default();
            *s = (*s).max(turn);
        }
        self.fire_waiters(sid, turn);
    }

    fn fire_waiters(&self, sid: u64, upto: u64) {
        let ready: Vec<oneshot::Sender<()>> = {
            let mut g = self.turns.lock().expect("turns");
            let Some(w) = g.waiters.get_mut(&sid) else {
                return;
            };
            let (now, later): (Vec<_>, Vec<_>) = w.drain(..).partition(|(t, _)| *t <= upto);
            *w = later;
            now.into_iter().map(|(_, tx)| tx).collect()
        };
        for tx in ready {
            let _ = tx.send(());
        }
    }

    /// The hook wait (FR-007): resolves once turn `turn`'s start checkpoint
    /// of session `sid` is recorded, or after 2 s (the capture goes on).
    pub async fn wait_start(&self, sid: u64, turn: u64) {
        let rx = {
            let mut g = self.turns.lock().expect("turns");
            if g.started.get(&sid).is_some_and(|&t| t >= turn)
                || g.tracks.get(&sid).is_some_and(|t| t.tree.is_none())
            {
                return;
            }
            let (tx, rx) = oneshot::channel();
            g.waiters.entry(sid).or_default().push((turn, tx));
            rx
        };
        if tokio::time::timeout(HOOK_WAIT, rx).await.is_err() {
            log!("changes: session {sid} turn {turn}: start checkpoint took longer than 2 s");
        }
    }

    // ---- handover --------------------------------------------------------

    /// The handover freeze: no new capture or restore starts; running ones
    /// get up to 2 s (queued edges are captured late by the next daemon).
    pub async fn quiesce(&self) {
        self.frozen.store(true, Ordering::Release);
        let deadline = tokio::time::Instant::now() + QUIESCE;
        while self.busy.load(Ordering::Acquire) > 0 {
            let notified = self.idle.notified();
            if self.busy.load(Ordering::Acquire) == 0 {
                break;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                log!("changes: a capture or restore is still running at the handover");
                break;
            }
        }
        // Pending hook acknowledgements answer before the connections close.
        let sids: Vec<u64> = self
            .turns
            .lock()
            .expect("turns")
            .waiters
            .keys()
            .copied()
            .collect();
        for sid in sids {
            self.fire_waiters(sid, u64::MAX);
        }
    }

    /// A handover was aborted: work goes on.
    pub fn thaw(self: &Arc<Self>) {
        self.frozen.store(false, Ordering::Release);
        let trees: Vec<Arc<Tree>> = self
            .trees
            .lock()
            .expect("trees")
            .values()
            .cloned()
            .collect();
        for t in trees {
            self.kick(&t);
        }
    }

    // ---- RPC -------------------------------------------------------------

    /// The connection ended: its watches go.
    pub fn release_conn(&self, conn: u64) {
        let roots = self.conn_roots.lock().expect("conn roots").remove(&conn);
        for root in roots.into_iter().flatten() {
            self.unwatch_root(conn, &root);
        }
    }

    fn unwatch_root(&self, conn: u64, root: &Path) {
        let mut w = self.watches.lock().expect("watches");
        if let Some(tw) = w.get(root) {
            let empty = {
                let mut c = tw.conns.lock().expect("conns");
                c.remove(&conn);
                c.is_empty()
            };
            if empty {
                w.remove(root);
            }
        }
    }

    fn trigger(&self, root: &Path, t: Trigger) {
        if let Some(w) = self.watches.lock().expect("watches").get(root) {
            w.trigger(t);
        }
    }

    /// Answers a `changes.*` request (later, on `out`).
    pub fn request(self: &Arc<Self>, conn: u64, out: &Outbox, id: u64, name: &str, params: Value) {
        let (me, out, name) = (self.clone(), out.clone(), name.to_owned());
        tokio::spawn(async move {
            let started = Instant::now();
            let params = if params.is_null() { json!({}) } else { params };
            let r = me.call(conn, &out, &name, params).await;
            match &r {
                Ok(_) => log!("changes: {name} ok in {} ms", started.elapsed().as_millis()),
                Err(e) => log!(
                    "changes: {name} failed in {} ms: {} {}",
                    started.elapsed().as_millis(),
                    e.code,
                    e.message
                ),
            }
            crate::server::answer(&out, id, r);
        });
    }

    async fn call(
        self: &Arc<Self>,
        conn: u64,
        out: &Outbox,
        name: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        match name {
            method::CHANGES_LIST => {
                let p: ListParams = divider_proto::rpc::params(params)?;
                p.scope.check().map_err(invalid)?;
                if matches!(p.scope, Scope::Backup { .. }) {
                    return Err(invalid("changes.list takes scope head or turn"));
                }
                let tree = self.resolve(&p.root).await?;
                let me = self.clone();
                blocking(move || me.list(&tree, &p.scope))
                    .await
                    .map(|r| json!(r))
            }
            method::CHANGES_TURNS => {
                let p: RootParams = divider_proto::rpc::params(params)?;
                let tree = self.resolve(&p.root).await?;
                let me = self.clone();
                blocking(move || me.turns(&tree)).await.map(|r| json!(r))
            }
            method::CHANGES_RESTORE => {
                let p: RestoreParams = divider_proto::rpc::params(params)?;
                self.restore(p).await.map(|r| json!(r))
            }
            method::CHANGES_WATCH => {
                let p: RootParams = divider_proto::rpc::params(params)?;
                let tree = self.resolve(&p.root).await?;
                self.watch(conn, out, &tree)?;
                Ok(json!(WatchResult {
                    root: tree.root.shown()
                }))
            }
            method::CHANGES_UNWATCH => {
                let p: RootParams = divider_proto::rpc::params(params)?;
                if let Ok(tree) = self.resolve(&p.root).await {
                    if let Some(s) = self.conn_roots.lock().expect("conn roots").get_mut(&conn) {
                        s.remove(&tree.root.root);
                    }
                    self.unwatch_root(conn, &tree.root.root);
                }
                Ok(json!({}))
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        }
    }

    fn watch(self: &Arc<Self>, conn: u64, out: &Outbox, tree: &Arc<Tree>) -> Result<(), RpcError> {
        let root = tree.root.root.clone();
        {
            let mut cr = self.conn_roots.lock().expect("conn roots");
            let mine = cr.entry(conn).or_default();
            if !mine.contains(&root) && mine.len() >= MAX_WATCHED {
                return Err(invalid("too many watched repositories"));
            }
            mine.insert(root.clone());
        }
        let mut w = self.watches.lock().expect("watches");
        let tw = w.entry(root.clone()).or_insert_with(|| {
            let (git, t1, t2) = (self.git.clone(), tree.clone(), tree.clone());
            TreeWatch::start(
                tree.root.shown(),
                Source {
                    list: Box::new(move || {
                        let l = list::head(&git, &t1.root).ok()?;
                        let mut folders: Vec<PathBuf> = Vec::new();
                        for e in &l.entries {
                            let p = paths::file(&t1.root.root, &e.path);
                            if let Some(d) = p.parent()
                                && !folders.iter().any(|f| f == d)
                            {
                                folders.push(d.to_path_buf());
                            }
                            if folders.len() >= watch::MAX_FOLDERS {
                                break;
                            }
                        }
                        Some((l.fingerprint, folders))
                    }),
                    working: Box::new(move || t2.overlaps.lock().expect("overlaps").any()),
                    fixed: vec![
                        tree.root.root.clone(),
                        tree.root.git_dir.clone(),
                        tree.root.common_dir.join("refs").join("heads"),
                    ],
                    hub: self.hub.clone(),
                },
            )
        });
        tw.conns.lock().expect("conns").insert(conn, out.clone());
        Ok(())
    }

    // ---- lists -------------------------------------------------------------

    fn list(&self, tree: &Tree, scope: &Scope) -> Result<ListResult, RpcError> {
        let root = &tree.root;
        match scope {
            Scope::Head => {
                let l = list::head(&self.git, root).map_err(|e| e.rpc())?;
                Ok(ListResult {
                    root: root.shown(),
                    head: l.head,
                    scope: scope.clone(),
                    entries: l.entries,
                    total: l.total,
                    capped: l.capped,
                    to: ToSide {
                        kind: ToKind::Work,
                        at_ms: None,
                    },
                    error: None,
                })
            }
            Scope::Turn { ns, turn } => {
                let head = list::head_info(&self.git, root).map_err(|e| e.rpc())?;
                let tr = self.turn_refs(tree, ns, *turn)?;
                let error = tr
                    .start
                    .meta
                    .error
                    .clone()
                    .or_else(|| tr.end.as_ref().and_then(|e| e.meta.error.clone()));
                let mut result = ListResult {
                    root: root.shown(),
                    head,
                    scope: scope.clone(),
                    entries: Vec::new(),
                    total: 0,
                    capped: false,
                    to: tr.to,
                    error,
                };
                if result.error.is_some() {
                    return Ok(result);
                }
                let to = match &tr.newer {
                    Some(c) => c.clone(),
                    None => self.live_tree(tree).map_err(|e| e.rpc())?,
                };
                let key = (tr.start.commit.clone(), to.clone());
                let cached = tree
                    .lists
                    .lock()
                    .expect("lists")
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.clone());
                let l = match cached {
                    Some(l) => l,
                    None => {
                        let skipped = capture::skipped_of(&tr.start.meta, tr.end_or_next());
                        let l = Arc::new(
                            list::between(&self.git, root, &tr.start.commit, &to, &skipped)
                                .map_err(|e| e.rpc())?,
                        );
                        let mut c = tree.lists.lock().expect("lists");
                        c.push_back((key, l.clone()));
                        while c.len() > LIST_CACHE {
                            c.pop_front();
                        }
                        l
                    }
                };
                result.entries = l.0.clone();
                result.total = l.1;
                result.capped = l.2;
                Ok(result)
            }
            Scope::Backup { .. } => Err(invalid("changes.list takes scope head or turn")),
        }
    }

    /// A live tree of the working files, reused for `max(2 s, 10 × took)`.
    fn live_tree(&self, tree: &Tree) -> Result<String, GitError> {
        if let Some((at, took, id)) = tree.live.lock().expect("live").as_ref()
            && at.elapsed() < Duration::from_secs(2).max(*took * 10)
        {
            return Ok(id.clone());
        }
        let _job = tree.job.lock().expect("job");
        let scratch = Scratch::open(&self.state, &tree.root)?;
        let started = Instant::now();
        let id = match capture::snapshot(&self.git, &tree.root, &scratch)? {
            Snap::Taken(s) => s.tree,
            Snap::Skipped(reason) => {
                return Err(GitError::Failed {
                    code: 1,
                    stderr: format!("the working tree is too large to snapshot now: {reason}"),
                });
            }
        };
        *tree.live.lock().expect("live") = Some((Instant::now(), started.elapsed(), id.clone()));
        Ok(id)
    }

    /// The refs of one turn in this working tree, and what its newer side
    /// is.
    fn turn_refs(&self, tree: &Tree, ns: &str, turn: u64) -> Result<TurnRefs, RpcError> {
        let rows = capture::read_refs(&self.git, &tree.root, &format!("{CHECKPOINTS}{ns}/"))
            .map_err(|e| e.rpc())?;
        let shown = tree.root.shown();
        let mine: Vec<RefRow> = rows
            .into_iter()
            .filter(|r| r.meta.worktree == shown)
            .collect();
        let find = |t: u64, edge: &str| {
            mine.iter()
                .find(|r| sweep::parse_ref(&r.refname) == Some((ns, t, edge)))
                .cloned()
        };
        let start = find(turn, "start").ok_or_else(|| no_such_turn(ns, turn))?;
        let end = find(turn, "end");
        let next = mine
            .iter()
            .filter_map(|r| sweep::parse_ref(&r.refname).map(|(_, t, e)| (t, e, r)))
            .filter(|(t, e, _)| *t > turn && *e == "start")
            .min_by_key(|(t, _, _)| *t)
            .map(|(_, _, r)| r.clone());
        let running = end.is_none() && self.turn_open(ns, turn, &mine);
        let (newer, to) = match (&end, running, &next) {
            (Some(e), _, _) => (
                Some(e.commit.clone()),
                ToSide {
                    kind: ToKind::End,
                    at_ms: Some(e.meta.time_ms),
                },
            ),
            (None, false, Some(n)) => (
                Some(n.commit.clone()),
                ToSide {
                    kind: ToKind::Next,
                    at_ms: Some(n.meta.time_ms),
                },
            ),
            _ => (
                None,
                ToSide {
                    kind: ToKind::Live,
                    at_ms: None,
                },
            ),
        };
        Ok(TurnRefs {
            start,
            end,
            next,
            newer,
            to,
            running,
        })
    }

    /// Turn `turn` of `ns` is still being worked on: an own session with it
    /// open, or another daemon's shown session whose newest turn it is.
    fn turn_open(&self, ns: &str, turn: u64, rows: &[RefRow]) -> bool {
        if let Some(sid) = ns
            .strip_prefix(&format!("{}-", self.lineage))
            .and_then(|s| s.parse::<u64>().ok())
        {
            return self
                .turns
                .lock()
                .expect("turns")
                .tracks
                .get(&sid)
                .is_some_and(|t| t.tt.open && t.tt.turn == turn);
        }
        let newest = rows
            .iter()
            .filter_map(|r| sweep::parse_ref(&r.refname))
            .map(|(_, t, _)| t)
            .max();
        newest == Some(turn) && self.live_namespaces().contains_key(ns)
    }

    fn turns(&self, tree: &Tree) -> Result<TurnsResult, RpcError> {
        let rows = capture::read_refs(&self.git, &tree.root, CHECKPOINTS).map_err(|e| e.rpc())?;
        let shown = tree.root.shown();
        let live = self.live_namespaces();
        let mut by_ns: HashMap<String, Vec<RefRow>> = HashMap::new();
        for r in rows.into_iter().filter(|r| r.meta.worktree == shown) {
            if let Some((ns, _, _)) = sweep::parse_ref(&r.refname) {
                by_ns.entry(ns.to_owned()).or_default().push(r);
            }
        }
        let mut namespaces: Vec<Namespace> = by_ns
            .into_iter()
            .map(|(ns, rows)| self.namespace(&ns, &rows, live.get(&ns)))
            .collect();
        namespaces.sort_by(|a, b| {
            let newest = |n: &Namespace| n.turns.first().map_or(0, |t| t.start_ms);
            a.ended
                .cmp(&b.ended)
                .then(newest(b).cmp(&newest(a)))
                .then(a.ns.cmp(&b.ns))
        });
        Ok(TurnsResult {
            root: shown,
            namespaces,
        })
    }

    fn namespace(&self, ns: &str, rows: &[RefRow], live: Option<&(u64, String)>) -> Namespace {
        let mut by_turn: std::collections::BTreeMap<u64, (Option<&RefRow>, Option<&RefRow>)> =
            Default::default();
        for r in rows {
            if let Some((_, t, e)) = sweep::parse_ref(&r.refname) {
                let slot = by_turn.entry(t).or_default();
                match e {
                    "start" => slot.0 = Some(r),
                    "end" => slot.1 = Some(r),
                    _ => {}
                }
            }
        }
        let newest_row = rows.iter().max_by_key(|r| r.meta.time_ms);
        let mut turns = Vec::new();
        for (&t, &(start, end)) in by_turn.iter().rev() {
            let Some(start) = start else { continue };
            let state = if end.is_some() {
                TurnState::Ended
            } else if self.turn_open(ns, t, rows) {
                TurnState::Running
            } else {
                TurnState::Interrupted
            };
            let stats = end.and_then(|e| e.meta.stats);
            turns.push(Turn {
                turn: t,
                state,
                start_ms: start.meta.time_ms,
                end_ms: end.map(|e| e.meta.time_ms),
                files: stats.map(|s| s.0),
                adds: stats.map(|s| s.1),
                dels: stats.map(|s| s.2),
                late: start.meta.late || end.is_some_and(|e| e.meta.late),
                overlap: end
                    .map(|e| e.meta.overlap.iter().map(|o| o.1.clone()).collect())
                    .unwrap_or_default(),
                skipped: (start.meta.skipped.len() + end.map_or(0, |e| e.meta.skipped.len()))
                    as u32,
                error: start
                    .meta
                    .error
                    .clone()
                    .or_else(|| end.and_then(|e| e.meta.error.clone())),
            });
        }
        Namespace {
            ns: ns.to_owned(),
            session: live.map(|l| l.0),
            name: live
                .map(|l| l.1.clone())
                .filter(|n| !n.is_empty())
                .or_else(|| newest_row.map(|r| r.meta.name.clone()))
                .unwrap_or_default(),
            agent: newest_row.and_then(|r| r.meta.agent.clone()),
            ended: live.is_none(),
            turns,
        }
    }

    // ---- diff stream -------------------------------------------------------

    /// The `changes.diff` stream kind.
    pub fn opener(self: &Arc<Self>) -> Opener {
        let me = Arc::downgrade(self);
        Arc::new(
            move |params: Value, io: StreamIo| -> crate::streams::Handler {
                match me.upgrade() {
                    Some(svc) => Box::pin(diff_kind(svc, params, io)),
                    None => Box::pin(async move { io.refuse("the daemon is stopping") }),
                }
            },
        )
    }

    /// The header and patch of one file in one scope (blocking).
    fn file_diff(&self, tree: &Tree, p: &DiffParams) -> Result<(DiffHeader, Vec<u8>), RpcError> {
        let root = &tree.root;
        let (older, newer, skipped) = match &p.scope {
            Scope::Head => {
                let h = list::head_info(&self.git, root).map_err(|e| e.rpc())?;
                (h.commit, diff::Newer::Work, false)
            }
            Scope::Turn { ns, turn } => {
                let tr = self.turn_refs(tree, ns, *turn)?;
                let skipped = capture::skipped_of(&tr.start.meta, tr.end_or_next());
                let newer = match tr.newer {
                    Some(c) => diff::Newer::Commit(c),
                    None => diff::Newer::Work,
                };
                (Some(tr.start.commit), newer, skipped.contains(&p.path))
            }
            Scope::Backup { .. } => return Err(invalid("changes.diff takes scope head or turn")),
        };
        diff::file_diff(
            &self.git,
            root,
            &diff::Spec {
                older: older.as_deref(),
                newer,
                path: &p.path,
                old_path: p.old_path.as_deref(),
                skipped,
            },
        )
        .map_err(|e| e.rpc())
    }

    // ---- restore -----------------------------------------------------------

    async fn restore(
        self: &Arc<Self>,
        p: RestoreParams,
    ) -> Result<divider_proto::changes::RestoreResult, RpcError> {
        p.scope.check().map_err(invalid)?;
        check_path(&p.path).map_err(invalid)?;
        if p.hunk.is_some() != p.hunk_header.is_some() {
            return Err(invalid("give hunk and hunk_header together"));
        }
        if p.hunk.is_some() && matches!(p.scope, Scope::Backup { .. }) {
            return Err(invalid("an undo restores the whole file"));
        }
        if let Some(e) = &p.expect
            && !divider_proto::changes::valid_oid(e)
        {
            return Err(invalid("expect is a blob id or null"));
        }
        let tree = self.resolve(&p.root).await?;
        if self.frozen.load(Ordering::Acquire) {
            return Err(RpcError::new(
                code::HANDOVER,
                "the daemon is being replaced; retry after reconnecting",
            ));
        }
        self.busy.fetch_add(1, Ordering::AcqRel);
        let me = self.clone();
        let t = tree.clone();
        let started = Instant::now();
        let r = blocking(move || me.restore_blocking(&t, &p)).await;
        self.busy.fetch_sub(1, Ordering::AcqRel);
        self.idle.notify_waiters();
        match &r {
            Ok(res) => log!(
                "changes: restored {} in {} ({} ms)",
                res.path,
                tree.root.root.display(),
                started.elapsed().as_millis()
            ),
            Err(e) => log!("changes: restore refused: {} {}", e.code, e.message),
        }
        self.trigger(&tree.root.root, Trigger::Status);
        r
    }

    fn restore_blocking(
        &self,
        tree: &Tree,
        p: &RestoreParams,
    ) -> Result<divider_proto::changes::RestoreResult, RpcError> {
        let root = &tree.root;
        let (source, skipped): (Option<String>, bool) = match &p.scope {
            Scope::Head => (
                list::head_info(&self.git, root)
                    .map_err(|e| e.rpc())?
                    .commit,
                false,
            ),
            Scope::Turn { ns, turn } => {
                let tr = self.turn_refs(tree, ns, *turn)?;
                let skipped: BTreeSet<String> =
                    capture::skipped_of(&tr.start.meta, tr.end_or_next());
                (Some(tr.start.commit), skipped.contains(&p.path))
            }
            Scope::Backup { backup } => {
                if !restore::backup_known(&self.git, root, backup).map_err(|e| e.rpc())? {
                    return Err(RpcError::new(
                        code::CHANGES_NO_SUCH_TURN,
                        "this backup is not kept in this working tree",
                    ));
                }
                (Some(backup.clone()), false)
            }
        };
        let _job = tree.job.lock().expect("job");
        let scratch = Scratch::open(&self.state, root).map_err(|e| e.rpc())?;
        restore::restore(
            &self.git,
            root,
            &scratch,
            &restore::Request {
                source: source.as_deref(),
                path: &p.path,
                skipped,
                expect: p.expect.as_deref(),
                hunk: p.hunk.zip(p.hunk_header.as_deref()),
            },
            &|| {},
        )
    }

    // ---- retention ---------------------------------------------------------

    /// Every registered working tree (blocking).
    fn sweep_all(&self) {
        for (dir, meta) in sweep::registry(&self.state) {
            let root = PathBuf::from(&meta.root);
            match paths::resolve(&self.git, &root) {
                Ok(r) if r.root == root => {
                    let t = self.tree(r);
                    self.sweep_tree(&t);
                }
                Ok(_) | Err(ResolveError::NotARepository(_)) => {
                    self.sweep_vanished(&dir, &meta);
                }
                Err(ResolveError::Git(e)) => {
                    log!(
                        "changes: sweep of {} skipped: {}",
                        meta.root,
                        e.rpc().message
                    );
                }
            }
        }
    }

    fn sweep_tree(&self, tree: &Tree) {
        *tree.last_sweep.lock().expect("sweep") = Some(Instant::now());
        let shown = tree.root.shown();
        let rows = match capture::read_refs(&self.git, &tree.root, CHECKPOINTS) {
            Ok(r) => r
                .into_iter()
                .filter(|r| r.meta.worktree == shown)
                .collect::<Vec<_>>(),
            Err(e) => return log!("changes: sweep of {shown}: {}", e.rpc().message),
        };
        let backups =
            sweep::backups(&self.git, &tree.root.root, &tree.root.root).unwrap_or_default();
        let live: HashSet<String> = self.live_namespaces().into_keys().collect();
        let gone = sweep::expired(&rows, &backups, &live, crate::now_ms());
        if gone.is_empty() {
            return;
        }
        if let Ok(true) = sweep::delete(&self.git, &tree.root.root, &gone) {
            log!("changes: swept {} refs in {shown}", gone.len());
            self.trigger(&tree.root.root, Trigger::Turns);
        }
    }

    fn sweep_vanished(&self, dir: &Path, meta: &capture::ScratchMeta) {
        let common = PathBuf::from(&meta.common_dir);
        if common.is_dir() {
            let rows = capture::read_refs_in(&self.git, &common, CHECKPOINTS).unwrap_or_default();
            let mut gone: Vec<(String, String)> = rows
                .into_iter()
                .filter(|r| r.meta.worktree == meta.root)
                .map(|r| (r.refname, r.commit))
                .collect();
            gone.extend(
                sweep::backups(&self.git, &common, Path::new(&meta.root))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|b| (b.refname, b.commit)),
            );
            if !matches!(sweep::delete(&self.git, &common, &gone), Ok(true)) {
                return;
            }
            log!(
                "changes: {} is gone; removed its {} refs",
                meta.root,
                gone.len()
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// One turn's refs.
struct TurnRefs {
    start: RefRow,
    end: Option<RefRow>,
    next: Option<RefRow>,
    /// The newer side's commit (end or next); `None` = a live tree.
    newer: Option<String>,
    to: ToSide,
    #[allow(dead_code)]
    running: bool,
}

impl TurnRefs {
    /// The checkpoint the newer side is, when it is one.
    fn end_or_next(&self) -> Option<&Meta> {
        match (&self.end, &self.newer) {
            (Some(e), _) => Some(&e.meta),
            (None, Some(_)) => self.next.as_ref().map(|n| &n.meta),
            _ => None,
        }
    }
}

/// An empty folder git can never run anything from (0500).
fn no_hooks_dir(p: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(p)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o500))?;
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, RpcError> + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| RpcError::new(code::INTERNAL, e.to_string()))?
}

/// The `changes.diff` handler: one JSON header line, `patch_len` bytes,
/// END.
async fn diff_kind(svc: Arc<ChangesService>, params: Value, mut io: StreamIo) {
    let refuse = |io: StreamIo, e: RpcError| {
        log!("changes: diff refused: {} {}", e.code, e.message);
        io.refuse(&close_message(&e));
    };
    let p: DiffParams = match serde_json::from_value(params) {
        Ok(p) => p,
        Err(e) => return refuse(io, invalid(format!("bad changes.diff params: {e}"))),
    };
    if let Err(e) = p.scope.check().and_then(|()| check_path(&p.path)) {
        return refuse(io, invalid(e));
    }
    if let Some(o) = &p.old_path
        && let Err(e) = check_path(o)
    {
        return refuse(io, invalid(e));
    }
    let Ok(_permit) = svc.diffs.clone().try_acquire_owned() else {
        return refuse(io, RpcError::new(code::CHANGES_GIT_FAILED, "busy, retry"));
    };
    let tree = match svc.resolve(&p.root).await {
        Ok(t) => t,
        Err(e) => return refuse(io, e),
    };
    let started = Instant::now();
    let (s, t, params) = (svc.clone(), tree.clone(), p.clone());
    let r = blocking(move || s.file_diff(&t, &params)).await;
    let (header, patch) = match r {
        Ok(x) => x,
        Err(e) => return refuse(io, e),
    };
    io.accept();
    let mut line = serde_json::to_vec(&header).expect("serializes");
    line.push(b'\n');
    if io.send(&line).await.is_err() || io.send(&patch).await.is_err() {
        log!("changes: diff of {} cancelled", p.path);
        return;
    }
    io.finish();
    log!(
        "changes: diff {} in {}: {} hunks, {} bytes in {} ms",
        p.path,
        tree.root.root.display(),
        header.hunks.len(),
        header.patch_len,
        started.elapsed().as_millis()
    );
}
