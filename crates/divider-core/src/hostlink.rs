//! Daemon host links (spec 011 research R9, R12; contracts/rpc.md): this
//! daemon reaches the daemon of another host through a dial closure the
//! `divider` binary gives it (SSH and WSL stay in `divider-client`,
//! constitution VII), runs the spec 009 relay over that stream in link
//! mode, maps the far sessions to ids of its own on demand, and keeps the
//! records of cross-host helpers: reports, ends with the parent, link loss.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use divider_proto::rpc::{
    self, AgentState, CreateOptions, CreateParams, HostInfo, LinkInfo, LinkState, Problem,
    ProblemClass, RemoteRef, RpcError, SessionInfo, SessionState, SessionStatus, StatusEntry, code,
    method,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, watch};

use crate::relay::{LinkHooks, Mode, Relay};
use crate::server::{Daemon, answer};
use crate::session::Cmd;
use crate::{Outbox, log};

pub type BoxRead = Box<dyn AsyncRead + Send + Unpin>;
pub type BoxWrite = Box<dyn AsyncWrite + Send + Unpin>;
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// Opens a byte stream to the daemon on a host (canonical address); a
/// failure comes classified (`divider_client::problem`).
pub type Dial =
    Arc<dyn Fn(String) -> BoxFuture<Result<(BoxRead, BoxWrite), Problem>> + Send + Sync>;
/// Lists this machine's hosts (see [`HostAccess::list`]).
pub type ListHosts = Arc<dyn Fn() -> BoxFuture<Vec<HostInfo>> + Send + Sync>;
/// Parses a host address (see [`HostAccess::parse`]).
pub type ParseHost = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// What the `divider` binary gives the daemon to reach other hosts.
#[derive(Clone)]
pub struct HostAccess {
    pub dial: Dial,
    /// This machine's hosts with targets resolved within 3 s (`link` is
    /// filled in by the daemon).
    pub list: ListHosts,
    /// The canonical address of `text` (`local` for this machine), or why
    /// it is not an address.
    pub parse: ParseHost,
    /// How sessions started from here are labelled on other hosts
    /// (`SessionInfo.origin`): this machine's name.
    pub label: String,
}

/// `session.create {on}` waits this long for the link (contracts/rpc.md).
pub(crate) const CREATE_DEADLINE: Duration = Duration::from_secs(60);
/// A forwarded request waits this long for a link to come back.
pub(crate) const FORWARD_DEADLINE: Duration = Duration::from_secs(10);
/// One dial (ssh `ConnectTimeout` is 20 s, then the bootstrap).
const DIAL_TIMEOUT: Duration = Duration::from_secs(90);
/// A link with no helper, attachment or request is closed after this.
const IDLE_CLOSE: Duration = Duration::from_secs(600);
const RETRY_MAX: Duration = Duration::from_secs(120);

/// Wait before automatic attempt `attempt` (research R5).
fn retry_delay(attempt: u32) -> Duration {
    match attempt {
        0 | 1 => Duration::from_millis(250),
        n => Duration::from_secs(1u64 << (n - 2).min(16)).min(RETRY_MAX),
    }
}

/// A cross-host helper as its parent's daemon records it (data-model.md
/// "RemoteHelper"); the serialised fields travel in the handover state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteHelper {
    pub local: u64,
    pub host: String,
    pub lineage: String,
    pub remote: u64,
    pub parent: u64,
    pub outlive: bool,
    pub report: bool,
    #[serde(default)]
    pub last_reported: Option<String>,
    #[serde(default)]
    pub kill_pending: bool,
    /// Last known session (shown with `reachable: false` while down).
    #[serde(skip)]
    info: Option<SessionInfo>,
    /// The effective state word last seen (report rule).
    #[serde(skip)]
    seen: Option<String>,
    /// Reconnected: one report decided from the next list.
    #[serde(skip)]
    settling: bool,
}

/// Host link records in the spec 009 handover state (field `hosts`).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Handed {
    pub format: u32,
    /// `[host, lineage, remote id, local id]`.
    pub ids: Vec<(String, String, u64, u64)>,
    pub helpers: Vec<RemoteHelper>,
}

/// What `get` found.
pub(crate) enum Got {
    Relay(Arc<Relay>),
    /// The address leads back to this daemon.
    Local,
}

#[derive(Default)]
struct LinkSt {
    info: LinkInfo,
    next_at: Option<Instant>,
    relay: Option<Arc<Relay>>,
    /// The far daemon's lineage of the current (or last) connection.
    lineage: String,
    far_hosts: bool,
    is_self: bool,
    connected_once: bool,
    running: bool,
    /// Requests waiting for this link.
    waiters: u32,
    /// Attempt at once (a new request, `host.connect`).
    now: bool,
    /// A fatal problem: no automatic attempt until a request.
    stopped: bool,
    attempts: u64,
    last_used: Option<Instant>,
    by_far: HashMap<(String, u64), u64>,
    by_local: HashMap<u64, (String, u64)>,
    helpers: BTreeMap<u64, RemoteHelper>,
}

impl LinkSt {
    fn live(&self) -> Option<Arc<Relay>> {
        self.relay.clone().filter(|r| !r.is_dead())
    }

    fn wanted(&self) -> bool {
        self.waiters > 0 || (!self.stopped && !self.helpers.is_empty())
    }
}

/// One host's link (data-model.md "HostLink").
pub(crate) struct HostLink {
    host: String,
    daemon: Weak<Daemon>,
    st: Mutex<LinkSt>,
    /// Bumped on every state change and finished attempt.
    changed: watch::Sender<u64>,
    wake: Notify,
}

/// Every host link of a daemon.
pub(crate) struct HostLinks {
    daemon: Weak<Daemon>,
    access: OnceLock<HostAccess>,
    links: Mutex<BTreeMap<String, Arc<HostLink>>>,
}

fn unreachable_error(host: &str, info: &LinkInfo) -> RpcError {
    RpcError::new(
        code::HOST_UNREACHABLE,
        format!("cannot reach {host}: {}", info.text()),
    )
    .with_data(json!({"host": host, "link": info}))
}

fn keys_not_forwarded() -> RpcError {
    RpcError::new(
        code::KEYS_NOT_FORWARDED,
        "keys cannot be given to a session on another host; start it there directly",
    )
}

/// `done`, `blocked:<kind>`, `error`, … of a status (spec 004 report rule).
fn state_word(status: &SessionStatus) -> String {
    let state = if status.seen {
        AgentState::Done
    } else {
        status.state
    };
    match (state, status.kind) {
        (AgentState::Blocked, Some(kind)) => format!("blocked:{}", kind.as_str()),
        _ => state.as_str().to_owned(),
    }
}

fn reportable(word: &str) -> bool {
    word == "done" || word == "error" || word.starts_with("blocked")
}

fn exit_word(info: &SessionInfo) -> String {
    match info.exit_code {
        Some(c) => format!("exited:{c}"),
        None => "exited".to_owned(),
    }
}

impl HostLinks {
    pub(crate) fn new(daemon: Weak<Daemon>) -> HostLinks {
        HostLinks {
            daemon,
            access: OnceLock::new(),
            links: Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) fn set_access(&self, access: HostAccess) {
        let _ = self.access.set(access);
    }

    fn access(&self) -> Option<&HostAccess> {
        self.access.get()
    }

    /// The canonical address of `text`; `local` for this machine.
    pub(crate) fn canonical(&self, text: &str) -> Result<String, RpcError> {
        if text.len() > rpc::MAX_ON {
            return Err(RpcError::new(
                code::INVALID_PARAMS,
                format!("a host address has at most {} bytes", rpc::MAX_ON),
            ));
        }
        match self.access() {
            Some(a) => (a.parse)(text).map_err(|e| RpcError::new(code::INVALID_PARAMS, e)),
            None if text.trim() == "local" => Ok("local".into()),
            None => Err(RpcError::new(
                code::HOST_UNREACHABLE,
                "this daemon cannot reach other hosts",
            )),
        }
    }

    /// The link to `host` (canonical), created on first use.
    pub(crate) fn link(&self, host: &str) -> Arc<HostLink> {
        self.links
            .lock()
            .expect("links")
            .entry(host.to_owned())
            .or_insert_with(|| {
                Arc::new(HostLink {
                    host: host.to_owned(),
                    daemon: self.daemon.clone(),
                    st: Mutex::new(LinkSt::default()),
                    changed: watch::channel(0).0,
                    wake: Notify::new(),
                })
            })
            .clone()
    }

    fn all(&self) -> Vec<Arc<HostLink>> {
        self.links
            .lock()
            .expect("links")
            .values()
            .cloned()
            .collect()
    }

    /// The link and local id of a mapped session `r` (id, or a helper's
    /// name).
    pub(crate) fn find(&self, r: &str) -> Option<(Arc<HostLink>, u64)> {
        let id = r.parse::<u64>().ok();
        self.all().into_iter().find_map(|l| {
            let st = l.st.lock().expect("link");
            let local = match id {
                Some(id) if st.by_local.contains_key(&id) => Some(id),
                _ => st
                    .helpers
                    .values()
                    .find(|h| h.info.as_ref().is_some_and(|i| i.name == r))
                    .map(|h| h.local),
            }?;
            drop(st);
            Some((l.clone(), local))
        })
    }

    /// Cross-host helpers as `session.list` shows them.
    pub(crate) fn helper_infos(&self) -> Vec<SessionInfo> {
        self.all()
            .iter()
            .flat_map(|l| {
                let st = l.st.lock().expect("link");
                st.helpers
                    .values()
                    .filter_map(|h| l.helper_info(&st, h))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// A helper is named `name` (names are unique per daemon).
    pub(crate) fn name_taken(&self, name: &str) -> bool {
        self.helper_infos().iter().any(|i| i.name == name)
    }

    /// Session `parent` ended: its helpers on other hosts end too, unless
    /// they outlive it; unreachable ones are retried on reconnect.
    pub(crate) fn parent_ended(&self, parent: u64) {
        for l in self.all() {
            let doomed: Vec<u64> = {
                let st = l.st.lock().expect("link");
                st.helpers
                    .values()
                    .filter(|h| h.parent == parent && !h.outlive)
                    .map(|h| h.local)
                    .collect()
            };
            for local in doomed {
                l.kill(local, None);
            }
        }
    }

    /// `host.list`: this machine's hosts with the links' states.
    pub(crate) async fn host_list(&self) -> Vec<HostInfo> {
        let mut list = match self.access() {
            Some(a) => (a.list)().await,
            None => Vec::new(),
        };
        if list.is_empty() {
            list.push(HostInfo {
                host: "local".into(),
                label: "This computer".into(),
                kind: rpc::HostKind::Local,
                target: None,
                link: LinkInfo::default(),
            });
        }
        let links = self.links.lock().expect("links").clone();
        for h in &mut list {
            h.link = if h.host == "local" {
                LinkInfo::connected()
            } else {
                links
                    .get(&h.host)
                    .map(|l| l.link_info())
                    .unwrap_or_default()
            };
        }
        list
    }

    /// The handover state (spec 009 header field `hosts`).
    #[cfg(unix)]
    pub(crate) fn handed(&self) -> Option<Handed> {
        let mut h = Handed {
            format: 1,
            ..Handed::default()
        };
        for l in self.all() {
            let st = l.st.lock().expect("link");
            h.ids.extend(
                st.by_local
                    .iter()
                    .map(|(local, (lin, far))| (l.host.clone(), lin.clone(), *far, *local)),
            );
            h.helpers.extend(st.helpers.values().cloned());
        }
        (!h.ids.is_empty() || !h.helpers.is_empty()).then_some(h)
    }

    /// Records from a handover; links redial on demand (helpers want them).
    #[cfg(unix)]
    pub(crate) fn restore(&self, handed: Handed) {
        if handed.format != 1 {
            log!("host links: unknown handover format {}", handed.format);
            return;
        }
        for (host, lineage, far, local) in handed.ids {
            let l = self.link(&host);
            let mut st = l.st.lock().expect("link");
            st.by_far.insert((lineage.clone(), far), local);
            st.by_local.insert(local, (lineage, far));
        }
        let mut hosts = Vec::new();
        for mut h in handed.helpers {
            let l = self.link(&h.host);
            if let Some(d) = self.daemon.upgrade() {
                d.status.add(h.local);
            }
            h.settling = true;
            let mut st = l.st.lock().expect("link");
            st.lineage.clone_from(&h.lineage);
            st.helpers.insert(h.local, h);
            drop(st);
            hosts.push(l);
        }
        for l in hosts {
            l.ensure_running();
        }
    }

    /// Closes every link (handover commit): their transports end here.
    #[cfg(unix)]
    pub(crate) fn stop_all(&self) {
        for l in self.all() {
            let relay = l.st.lock().expect("link").relay.take();
            if let Some(r) = relay {
                r.stop();
            }
        }
    }

    /// `session.create {on}` (contracts/rpc.md steps 2–7); `None`: `on`
    /// names this daemon, create locally.
    pub(crate) async fn create(
        &self,
        p: CreateParams,
        o: CreateOptions,
        has_grants: bool,
        on: &str,
    ) -> Option<Result<Value, RpcError>> {
        let host = match self.canonical(on) {
            Ok(h) if h == "local" => return None,
            Ok(h) => h,
            Err(e) => return Some(Err(e)),
        };
        if has_grants {
            return Some(Err(keys_not_forwarded()));
        }
        let daemon = self.daemon.upgrade()?;
        let (parent_name, settings) = {
            let sessions = daemon.sessions.lock().expect("sessions");
            let parent = match o.parent {
                Some(id) => match sessions.get(&id) {
                    Some(s) => Some(s.info().name),
                    None => {
                        return Some(Err(RpcError::new(
                            code::INVALID_PARAMS,
                            format!("parent session {id} is not a session of this daemon"),
                        )));
                    }
                },
                None => None,
            };
            if let Some(name) = &p.name
                && (sessions.values().any(|s| s.info().name == *name) || self.name_taken(name))
            {
                return Some(Err(RpcError::new(
                    code::NAME_TAKEN,
                    format!("a session named {name:?} exists"),
                )));
            }
            (parent, crate::settings::load())
        };
        let link = self.link(&host);
        let relay = match link.get(CREATE_DEADLINE).await {
            Ok(Got::Relay(r)) => r,
            Ok(Got::Local) => return None,
            Err(e) => return Some(Err(e)),
        };
        let label = self
            .access()
            .map_or("host", |a| a.label.as_str())
            .to_owned();
        let origin = match (o.parent, &parent_name) {
            (Some(id), Some(name)) => format!("{label}/{id} {name}"),
            _ => label,
        };
        let mut params = json!({
            "name": p.name,
            "command": p.command,
            "cwd": p.cwd,
            "cols": p.cols,
            "rows": p.rows,
            "hooks": o.hooks,
        });
        if link.st.lock().expect("link").far_hosts {
            params["origin"] = json!(rpc::clean_origin(&origin));
        }
        let created = match relay.call(method::SESSION_CREATE, params).await {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };
        let mut info: SessionInfo = match rpc::params(created) {
            Ok(i) => i,
            Err(e) => return Some(Err(e)),
        };
        let far = info.id;
        let local = link.local_id(far);
        if let Some(parent) = o.parent {
            let mut st = link.st.lock().expect("link");
            let lineage = st.lineage.clone();
            st.helpers.insert(
                local,
                RemoteHelper {
                    local,
                    host: host.clone(),
                    lineage,
                    remote: far,
                    parent,
                    outlive: o.outlive,
                    report: o.report && settings.helpers.reports,
                    last_reported: None,
                    kill_pending: false,
                    info: None,
                    seen: None,
                    settling: false,
                },
            );
            drop(st);
            daemon.status.add(local);
            daemon.status.publish(local, &info.status);
            log!("session {local} runs on {host} as {far}, helper of {parent}");
        }
        link.localize(&mut info);
        if o.parent.is_some() {
            let mut st = link.st.lock().expect("link");
            if let Some(h) = st.helpers.get_mut(&local) {
                h.info = Some(info.clone());
            }
        }
        Some(Ok(json!(info)))
    }

    /// `session.list {host}`: that host's own sessions, mapped.
    pub(crate) async fn list_on(&self, host: &str) -> Result<Option<Vec<SessionInfo>>, RpcError> {
        let host = self.canonical(host)?;
        if host == "local" {
            return Ok(None);
        }
        let link = self.link(&host);
        let relay = match link.get(CREATE_DEADLINE).await? {
            Got::Relay(r) => r,
            Got::Local => return Ok(None),
        };
        let list: Vec<SessionInfo> =
            rpc::params(relay.call(method::SESSION_LIST, json!({})).await?)?;
        Ok(Some(
            list.into_iter()
                .filter(|s| s.remote.is_none())
                .map(|mut s| {
                    link.localize(&mut s);
                    s
                })
                .collect(),
        ))
    }

    /// A request about mapped session `local` of `link` (contracts/rpc.md
    /// "Requests on a mapped id"); answered on `out`.
    pub(crate) fn forward(
        &self,
        link: Arc<HostLink>,
        local: u64,
        out: &Outbox,
        id: u64,
        name: &str,
        params: Value,
    ) {
        if params.get("grants").is_some() {
            answer(out, id, Err(keys_not_forwarded()));
            return;
        }
        if name == method::SESSION_KILL {
            link.kill(local, Some((out.clone(), id)));
            return;
        }
        let out = out.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            match link.relay_for(local, FORWARD_DEADLINE).await {
                Ok((relay, far)) => relay.forward(&out, id, &name, params, far),
                Err(e) => answer(&out, id, Err(e)),
            }
        });
    }
}

impl HostLink {
    fn bump(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// The link's state as `LinkInfo` (`next_in_ms` from now).
    pub(crate) fn link_info(&self) -> LinkInfo {
        let st = self.st.lock().expect("link");
        if st.is_self || st.live().is_some() {
            return LinkInfo::connected();
        }
        let mut info = st.info.clone();
        info.next_in_ms = st
            .next_at
            .filter(|_| {
                matches!(
                    info.state,
                    LinkState::Reconnecting | LinkState::Offline | LinkState::Error
                )
            })
            .map(|at| at.saturating_duration_since(Instant::now()).as_millis() as u64);
        info
    }

    fn ensure_running(self: &Arc<Self>) {
        let start = {
            let mut st = self.st.lock().expect("link");
            !std::mem::replace(&mut st.running, true)
        };
        if start {
            tokio::spawn(run(self.clone()));
        } else {
            self.wake.notify_one();
        }
    }

    /// The live relay, dialling first if needed (`deadline`); fatal
    /// problems answer at once.
    pub(crate) async fn get(self: &Arc<Self>, deadline: Duration) -> Result<Got, RpcError> {
        let end = tokio::time::Instant::now() + deadline;
        let mut changed = self.changed.subscribe();
        let start = {
            let mut st = self.st.lock().expect("link");
            st.last_used = Some(Instant::now());
            if st.is_self {
                return Ok(Got::Local);
            }
            if let Some(r) = st.live() {
                return Ok(Got::Relay(r));
            }
            st.waiters += 1;
            st.now = true;
            st.stopped = false;
            st.attempts
        };
        struct Waiter<'a>(&'a HostLink);
        impl Drop for Waiter<'_> {
            fn drop(&mut self) {
                let mut st = self.0.st.lock().expect("link");
                st.waiters = st.waiters.saturating_sub(1);
            }
        }
        let _waiter = Waiter(self);
        self.ensure_running();
        loop {
            {
                let st = self.st.lock().expect("link");
                if st.is_self {
                    return Ok(Got::Local);
                }
                if let Some(r) = st.live() {
                    return Ok(Got::Relay(r));
                }
                if st.attempts > start && st.info.problem.as_ref().is_some_and(|p| p.fatal) {
                    drop(st);
                    return Err(unreachable_error(&self.host, &self.link_info()));
                }
            }
            if tokio::time::timeout_at(end, changed.changed())
                .await
                .is_err()
            {
                return Err(unreachable_error(&self.host, &self.link_info()));
            }
        }
    }

    /// `host.connect`: one attempt now (unless connected); the state after.
    pub(crate) async fn connect_once(self: &Arc<Self>) -> LinkInfo {
        let mut changed = self.changed.subscribe();
        let start = {
            let mut st = self.st.lock().expect("link");
            if st.is_self || st.live().is_some() {
                return LinkInfo::connected();
            }
            st.waiters += 1;
            st.now = true;
            st.stopped = false;
            st.attempts
        };
        self.ensure_running();
        let end = tokio::time::Instant::now() + DIAL_TIMEOUT;
        loop {
            let done = {
                let st = self.st.lock().expect("link");
                st.attempts > start || st.is_self || st.live().is_some()
            };
            if done
                || tokio::time::timeout_at(end, changed.changed())
                    .await
                    .is_err()
            {
                break;
            }
        }
        {
            let mut st = self.st.lock().expect("link");
            st.waiters = st.waiters.saturating_sub(1);
        }
        self.link_info()
    }

    /// The relay and far id for mapped session `local`, waiting up to
    /// `deadline` for the link.
    pub(crate) async fn relay_for(
        self: &Arc<Self>,
        local: u64,
        deadline: Duration,
    ) -> Result<(Arc<Relay>, u64), RpcError> {
        let relay = match self.get(deadline).await? {
            Got::Relay(r) => r,
            Got::Local => {
                return Err(RpcError::new(
                    code::NO_SUCH_SESSION,
                    format!("no session {local}"),
                ));
            }
        };
        let st = self.st.lock().expect("link");
        match st.by_local.get(&local) {
            Some((lineage, far)) if *lineage == st.lineage => Ok((relay, *far)),
            _ => Err(RpcError::new(
                code::NO_SUCH_SESSION,
                format!("session {local} ended: {} restarted", self.host),
            )),
        }
    }

    /// The live relay and far id now (attachments do not wait).
    pub(crate) fn relay_now(self: &Arc<Self>, local: u64) -> Result<(Arc<Relay>, u64), RpcError> {
        let mut st = self.st.lock().expect("link");
        st.last_used = Some(Instant::now());
        if let Some(r) = st.live() {
            return match st.by_local.get(&local) {
                Some((lineage, far)) if *lineage == st.lineage => Ok((r, *far)),
                _ => Err(RpcError::new(
                    code::NO_SUCH_SESSION,
                    format!("session {local} ended: {} restarted", self.host),
                )),
            };
        }
        drop(st);
        // The client reattaches in a few seconds; dial meanwhile.
        let link = self.clone();
        tokio::spawn(async move {
            let _ = link.get(FORWARD_DEADLINE).await;
        });
        Err(unreachable_error(&self.host, &self.link_info()))
    }

    /// Ends cross-host helper `local` on its host; `reply`: a client's
    /// `session.kill` to answer. Unreachable: retried on reconnect.
    fn kill(self: &Arc<Self>, local: u64, reply: Option<(Outbox, u64)>) {
        let now = {
            let mut st = self.st.lock().expect("link");
            let lineage = st.lineage.clone();
            let far = st.by_local.get(&local).cloned();
            match (st.live(), far) {
                (Some(r), Some((lin, far))) if lin == lineage => Some((r, far)),
                (_, Some(_)) if st.helpers.contains_key(&local) => {
                    if let Some(h) = st.helpers.get_mut(&local) {
                        h.kill_pending = true;
                    }
                    st.now = true;
                    None
                }
                _ => {
                    drop(st);
                    if let Some((out, id)) = reply {
                        answer(
                            &out,
                            id,
                            Err(unreachable_error(&self.host, &self.link_info())),
                        );
                    }
                    return;
                }
            }
        };
        let Some((relay, far)) = now else {
            log!(
                "session {local} on {}: end pending until reachable",
                self.host
            );
            self.ensure_running();
            if let Some((out, id)) = reply {
                answer(&out, id, Ok(json!({})));
            }
            return;
        };
        let link = self.clone();
        tokio::spawn(async move {
            let r = relay
                .call(method::SESSION_KILL, json!({"session": far.to_string()}))
                .await;
            let result = match r {
                Ok(_) => {
                    link.forget(local);
                    Ok(json!({}))
                }
                Err(e) if e.code == code::NO_SUCH_SESSION => {
                    link.forget(local);
                    Err(e)
                }
                Err(e) => {
                    let mut st = link.st.lock().expect("link");
                    if let Some(h) = st.helpers.get_mut(&local) {
                        h.kill_pending = true;
                        drop(st);
                        Ok(json!({}))
                    } else {
                        Err(e)
                    }
                }
            };
            if let Some((out, id)) = reply {
                answer(&out, id, result);
            }
        });
    }

    /// A helper is gone from its host: its record goes.
    fn forget(&self, local: u64) {
        let removed = self
            .st
            .lock()
            .expect("link")
            .helpers
            .remove(&local)
            .is_some();
        if removed && let Some(d) = self.daemon.upgrade() {
            d.status.remove(local);
            log!("session {local} on {} ended", self.host);
        }
    }

    fn helper_info(&self, st: &LinkSt, h: &RemoteHelper) -> Option<SessionInfo> {
        let mut info = h.info.clone()?;
        info.id = h.local;
        info.parent = Some(h.parent);
        info.outlive = h.outlive;
        info.instance = None;
        info.remote = Some(RemoteRef {
            host: self.host.clone(),
            id: h.remote,
            lineage: h.lineage.clone(),
            reachable: st.live().is_some() && st.lineage == h.lineage && !h.kill_pending,
        });
        Some(info)
    }

    /// Sends a report of helper `local` into its parent (spec 004 text with
    /// `host`); the screen is read from the far session.
    fn report(&self, st: &mut LinkSt, local: u64, word: String) {
        let Some(h) = st.helpers.get_mut(&local) else {
            return;
        };
        h.last_reported = Some(word.clone());
        if !h.report {
            return;
        }
        let (parent, far) = (h.parent, h.remote);
        let name = h.info.as_ref().map(|i| i.name.clone()).unwrap_or_default();
        let message = h.info.as_ref().and_then(|i| i.status.message.clone());
        let relay = st.live();
        let host = self.host.clone();
        let daemon = self.daemon.clone();
        tokio::spawn(async move {
            let screen = match relay {
                Some(r) => r
                    .call(method::SESSION_READ, json!({"session": far.to_string()}))
                    .await
                    .ok()
                    .and_then(|v| v["text"].as_str().map(str::to_owned))
                    .unwrap_or_default(),
                None => String::new(),
            };
            let blocked = word.starts_with("blocked");
            let text = crate::session::report_text(
                local,
                &name,
                Some(&host),
                &word,
                message.as_deref(),
                &screen,
                blocked,
            );
            let Some(d) = daemon.upgrade() else {
                return;
            };
            if let Some(s) = d.sessions.lock().expect("sessions").get(&parent) {
                s.send(Cmd::Report { from: local, text });
            }
        });
    }

    /// Connected: the far daemon's identity, pending kills, settling.
    fn connected(self: &Arc<Self>, relay: Arc<Relay>, lineage: String, far_hosts: bool) {
        let (kills, gone) = {
            let mut st = self.st.lock().expect("link");
            // A far daemon restarted without handover: its sessions are gone.
            let gone: Vec<u64> = st
                .helpers
                .values()
                .filter(|h| h.lineage != lineage)
                .map(|h| h.local)
                .collect();
            st.lineage = lineage;
            st.far_hosts = far_hosts;
            st.relay = Some(relay);
            st.info = LinkInfo::connected();
            st.next_at = None;
            st.connected_once = true;
            st.stopped = false;
            st.attempts += 1;
            for h in st.helpers.values_mut() {
                h.settling = true;
            }
            let kills: Vec<u64> = st
                .helpers
                .values()
                .filter(|h| h.kill_pending)
                .map(|h| h.local)
                .collect();
            (kills, gone)
        };
        for local in gone {
            log!(
                "session {local}: {} restarted, the session is gone",
                self.host
            );
            self.forget(local);
        }
        for local in kills {
            if let Some(h) = self.st.lock().expect("link").helpers.get_mut(&local) {
                h.kill_pending = false;
            }
            self.kill(local, None);
        }
        self.bump();
    }

    /// An attempt failed with `problem`.
    fn failed(&self, problem: Problem) {
        let mut st = self.st.lock().expect("link");
        let attempt = st.info.attempt.unwrap_or(0) + 1;
        st.info = LinkInfo {
            state: match problem.class {
                ProblemClass::SignIn => LinkState::SignIn,
                ProblemClass::Offline if st.connected_once => LinkState::Reconnecting,
                ProblemClass::Offline => LinkState::Offline,
                ProblemClass::Error => LinkState::Error,
            },
            attempt: Some(attempt),
            next_in_ms: None,
            problem: Some(problem.clone()),
        };
        if problem.fatal {
            st.stopped = true;
            st.next_at = None;
        } else {
            st.next_at = Some(Instant::now() + retry_delay(attempt));
        }
        st.attempts += 1;
        drop(st);
        log!("host link {}: {}", self.host, problem.message);
        self.bump();
    }
}

/// The link's life: dial when wanted, back off, redial while helpers need
/// it, close when idle (data-model.md "HostLink").
async fn run(link: Arc<HostLink>) {
    loop {
        // Wanted at all? Stopped by a fatal problem: only a request retries.
        let (wait_until, now, stopped) = {
            let mut st = link.st.lock().expect("link");
            if !st.wanted() {
                st.running = false;
                if st.live().is_none()
                    && !st.is_self
                    && !st.info.problem.as_ref().is_some_and(|p| p.fatal)
                {
                    st.info = LinkInfo::default();
                }
                drop(st);
                link.bump();
                return;
            }
            let now = std::mem::take(&mut st.now);
            (st.next_at, now, st.stopped)
        };
        if !now && stopped {
            tokio::select! {
                _ = link.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
            continue;
        }
        if !now && let Some(at) = wait_until {
            let at = tokio::time::Instant::from_std(at);
            tokio::select! {
                _ = tokio::time::sleep_until(at) => {
                    link.st.lock().expect("link").next_at = None;
                }
                _ = link.wake.notified() => {}
            }
            continue;
        }
        let Some(daemon) = link.daemon.upgrade() else {
            return;
        };
        let Some(access) = daemon.links.access().cloned() else {
            link.failed(Problem {
                class: ProblemClass::Error,
                kind: None,
                fatal: true,
                message: "this daemon cannot reach other hosts".into(),
                fix: format!("divider connect {}", link.host),
            });
            continue;
        };
        drop(daemon);
        {
            let mut st = link.st.lock().expect("link");
            if st.info.state == LinkState::Idle || !st.connected_once && st.info.problem.is_none() {
                st.info.state = LinkState::Connecting;
            }
        }
        link.bump();
        let dialed = tokio::time::timeout(DIAL_TIMEOUT, (access.dial)(link.host.clone())).await;
        let (rd, wr) = match dialed {
            Ok(Ok(s)) => s,
            Ok(Err(problem)) => {
                link.failed(problem);
                continue;
            }
            Err(_) => {
                link.failed(Problem {
                    class: ProblemClass::Offline,
                    kind: None,
                    fatal: false,
                    message: format!("no answer within {} s", DIAL_TIMEOUT.as_secs()),
                    fix: format!("ssh {}", link.host),
                });
                continue;
            }
        };
        let Some(daemon) = link.daemon.upgrade() else {
            return;
        };
        let hooks: Weak<dyn LinkHooks> = Arc::downgrade(&link) as Weak<dyn LinkHooks>;
        let over = Relay::over(
            &link.host,
            rd,
            wr,
            daemon.status.clone(),
            daemon.next_session.clone(),
            Mode::Link(hooks),
        )
        .await;
        let own_lineage = daemon.lineage.clone();
        drop(daemon);
        let (relay, hello) = match over {
            Ok(r) => r,
            Err(e) => {
                link.failed(Problem {
                    class: ProblemClass::Error,
                    kind: None,
                    fatal: false,
                    message: format!("the Divider daemon on {} did not answer: {e}", link.host),
                    fix: format!("divider connect {}", link.host),
                });
                continue;
            }
        };
        if !hello.lineage.is_empty() && hello.lineage == own_lineage {
            // The alias leads back to this daemon (contracts/rpc.md step 5).
            relay.stop();
            let mut st = link.st.lock().expect("link");
            st.is_self = true;
            st.info = LinkInfo::connected();
            st.attempts += 1;
            st.running = false;
            drop(st);
            log!("host {} is this daemon", link.host);
            link.bump();
            return;
        }
        log!("host link {} up (lineage {})", link.host, hello.lineage);
        link.connected(
            relay.clone(),
            hello.lineage.clone(),
            hello.has(rpc::capability::HOSTS),
        );
        // Up: until the stream ends or the link is idle.
        loop {
            tokio::select! {
                _ = link.wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
            if relay.is_dead() {
                break;
            }
            // Relay state before link state: the relay locks in that order.
            let routes = relay.routes();
            let idle = {
                let st = link.st.lock().expect("link");
                st.helpers.is_empty()
                    && st.waiters == 0
                    && routes == 0
                    && st.last_used.is_none_or(|t| t.elapsed() >= IDLE_CLOSE)
            };
            if idle {
                log!("host link {} closed (idle)", link.host);
                relay.stop();
                break;
            }
        }
        let mut st = link.st.lock().expect("link");
        if st.relay.as_ref().is_some_and(|r| Arc::ptr_eq(r, &relay)) {
            st.relay = None;
        }
        st.info = LinkInfo {
            state: LinkState::Reconnecting,
            attempt: Some(0),
            ..LinkInfo::default()
        };
        st.next_at = Some(Instant::now() + retry_delay(1));
        drop(st);
        link.bump();
    }
}

impl LinkHooks for HostLink {
    fn local_id(&self, far: u64) -> u64 {
        let mut st = self.st.lock().expect("link");
        let key = (st.lineage.clone(), far);
        if let Some(&l) = st.by_far.get(&key) {
            return l;
        }
        let Some(d) = self.daemon.upgrade() else {
            return 0;
        };
        let l = d.next_session.fetch_add(1, Ordering::Relaxed);
        st.by_far.insert(key.clone(), l);
        st.by_local.insert(l, key);
        l
    }

    fn localize(&self, info: &mut SessionInfo) {
        let far = info.id;
        let local = self.local_id(far);
        let parent = info.parent.map(|p| self.local_id(p));
        let st = self.st.lock().expect("link");
        info.id = local;
        info.parent = parent;
        info.instance = None;
        info.remote = Some(RemoteRef {
            host: self.host.clone(),
            id: far,
            lineage: st.lineage.clone(),
            reachable: true,
        });
        if let Some(h) = st.helpers.get(&local) {
            info.parent = Some(h.parent);
            info.outlive = h.outlive;
        }
    }

    fn status(&self, entry: StatusEntry) {
        let mut st = self.st.lock().expect("link");
        let key = (st.lineage.clone(), entry.session);
        let Some(&local) = st.by_far.get(&key) else {
            return;
        };
        let Some(h) = st.helpers.get_mut(&local) else {
            return;
        };
        if let Some(i) = h.info.as_mut() {
            i.status = entry.status.clone();
        }
        if let Some(d) = self.daemon.upgrade() {
            d.status.publish(local, &entry.status);
        }
        let word = state_word(&entry.status);
        let changed = h.seen.as_deref() != Some(word.as_str());
        h.seen = Some(word.clone());
        let exited = h
            .info
            .as_ref()
            .is_some_and(|i| i.state == SessionState::Exited);
        if changed && !h.settling && !exited && reportable(&word) {
            self.report(&mut st, local, word);
        }
    }

    fn shown(&self, far: u64) -> Option<u64> {
        let st = self.st.lock().expect("link");
        st.by_far
            .get(&(st.lineage.clone(), far))
            .copied()
            .filter(|l| st.helpers.contains_key(l))
    }

    fn removed(&self, far: u64) {
        let local = {
            let st = self.st.lock().expect("link");
            st.by_far.get(&(st.lineage.clone(), far)).copied()
        };
        if let Some(local) = local {
            self.forget(local);
        }
    }

    fn listed(&self, list: Vec<SessionInfo>) {
        let mut st = self.st.lock().expect("link");
        let lineage = st.lineage.clone();
        let mine: Vec<(u64, u64)> = st
            .helpers
            .values()
            .filter(|h| h.lineage == lineage)
            .map(|h| (h.local, h.remote))
            .collect();
        let mut gone = Vec::new();
        for (local, far) in mine {
            let Some(mut info) = list.iter().find(|s| s.id == far).cloned() else {
                gone.push(local);
                continue;
            };
            info.id = local;
            let h = st.helpers.get_mut(&local).expect("listed helper");
            let settling = std::mem::take(&mut h.settling);
            let exit = (info.state == SessionState::Exited).then(|| exit_word(&info));
            let seen = h.seen.clone();
            let last = h.last_reported.clone();
            h.info = Some(info);
            let due = match (exit, settling, seen) {
                (Some(word), _, _) => (last.as_deref() != Some(word.as_str())).then_some(word),
                (None, true, Some(word)) => {
                    (reportable(&word) && last.as_deref() != Some(word.as_str())).then_some(word)
                }
                _ => None,
            };
            if let Some(word) = due {
                self.report(&mut st, local, word);
            }
        }
        drop(st);
        for local in gone {
            self.forget(local);
        }
    }

    fn wants_list(&self) -> bool {
        !self.st.lock().expect("link").helpers.is_empty()
    }

    fn unreachable(&self) -> RpcError {
        let info = LinkInfo {
            state: LinkState::Reconnecting,
            ..LinkInfo::default()
        };
        unreachable_error(&self.host, &info)
    }

    fn retry(&self, out: Outbox, id: u64, name: String, params: Value) {
        let Some(d) = self.daemon.upgrade() else {
            return;
        };
        let link = d.links.link(&self.host);
        let old = self.st.lock().expect("link").relay.clone();
        tokio::spawn(async move {
            // The far daemon hands over: its stream ends; wait for the next.
            let end = Instant::now() + Duration::from_secs(30);
            while old.as_ref().is_some_and(|o| !o.is_dead()) && Instant::now() < end {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let far = params["session"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok());
            match (link.get(Duration::from_secs(30)).await, far) {
                (Ok(Got::Relay(r)), Some(far)) => r.forward(&out, id, &name, params, far),
                (Err(e), _) => answer(&out, id, Err(e)),
                _ => answer(
                    &out,
                    id,
                    Err(RpcError::new(code::NO_SUCH_SESSION, "the session is gone")),
                ),
            }
        });
    }

    fn gone(&self) {
        {
            let mut st = self.st.lock().expect("link");
            st.relay = None;
            for h in st.helpers.values_mut() {
                h.settling = true;
            }
        }
        log!("host link {} down", self.host);
        self.bump();
        self.wake.notify_one();
    }
}

#[cfg(test)]
mod tests;
