//! Usage and subscription limits (spec 014): what the agents themselves
//! expose — Claude Code's status line input, the agents' session files and
//! their own commands — collected per host, published with the status
//! subscription (`status.subscribe {usage}`) and stored in
//! `state/usage.json`. No network of its own, no credential file, no
//! alerts. One worker thread does the file reads and probe bookkeeping.

pub mod account;
pub mod claude;
pub mod codex;
pub mod files;
pub mod gemini;
pub mod omp;
pub mod prices;
pub mod probe;
pub mod store;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use divider_proto::rpc::{
    AccountUsage, AgentState, Billing, ClaudeReport, CostSource, LimitWindow, Message,
    SessionUsage, Tokens, UsageChanged, UsageSnapshot, UsageSource, method,
};

use crate::log;
use crate::status::hub::Hub;
use account::{AccountState, Identity};
use files::{Agent, TrackedFile};
use prices::Prices;
use store::StoredSession;

/// Probes run at most this often per account home, and only for readings
/// older than this.
const PROBE_EVERY_MS: u64 = 5 * 60 * 1000;
const CLAUDE_AUTH_EVERY_MS: u64 = 30 * 60 * 1000;
const BACKOFF_MS: u64 = 3600 * 1000;
/// A tool counts as used on the host when its files are this recent.
const USED_DAYS: u64 = 7;
/// Discovery of a session's log is retried this long after the agent starts.
const DISCOVER_FOR_MS: u64 = 120_000;
const DISCOVER_EVERY_MS: u64 = 5_000;
/// Files are read this often while the agent works.
const READ_EVERY_MS: u64 = 5_000;
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// `usage.get {refresh}` answers by then at the latest.
const GET_WAIT: Duration = Duration::from_secs(5);
const MAX_FILES: usize = 64;
const TICK: Duration = Duration::from_secs(1);

/// Milliseconds of an RFC 3339 UTC time (`2026-12-04T10:00:05.123Z`).
pub fn rfc3339_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = &s[19..];
    let mut ms = 0i64;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        let f = &frac[..digits];
        ms = format!("{f:0<3}")[..3].parse().ok()?;
        rest = &frac[digits..];
    }
    let offset_min = match rest {
        "Z" | "z" => 0,
        o if o.len() == 6 => {
            let sign = if o.starts_with('-') { -1 } else { 1 };
            sign * (o[1..3].parse::<i64>().ok()? * 60 + o[4..6].parse::<i64>().ok()?)
        }
        _ => return None,
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 + sec - offset_min * 60;
    u64::try_from(secs * 1000 + ms).ok()
}

/// What the worker hears about.
pub(crate) enum Event {
    /// An own session started (or was adopted after a handover).
    Started {
        session: u64,
        meta: Meta,
    },
    Status {
        session: u64,
        agent: Option<String>,
        state: AgentState,
    },
    Removed(u64),
    Report {
        session: u64,
        report: ClaudeReport,
    },
    Get {
        refresh: bool,
        reply: tokio::sync::oneshot::Sender<UsageSnapshot>,
    },
    Probe {
        key: ProbeKey,
        result: ProbeResult,
    },
    /// Records of another daemon (spec 009 instances, 011 host links),
    /// session ids already mapped; accounts only from same-host daemons.
    Relayed {
        sessions: Vec<SessionUsage>,
        accounts: Vec<AccountUsage>,
    },
    /// Write the stored file now (a handover), then answer.
    Flush(Sender<()>),
}

/// What the daemon knows of a session when it starts.
#[derive(Debug, Clone, Default)]
pub struct Meta {
    pub cwd: String,
    /// The program's process (its tree holds the agent).
    pub pid: Option<u32>,
    /// Account homes named by the session's environment.
    pub homes: HashMap<Agent, PathBuf>,
    /// Agents whose API-key variables the session has (names only).
    pub api: HashSet<Agent>,
}

impl Meta {
    /// From the session's extra environment over the daemon's own.
    pub fn new(cwd: String, pid: Option<u32>, extra: &[(String, String)]) -> Meta {
        let get = |k: &str| {
            extra
                .iter()
                .rev()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var(k).ok())
                .filter(|v| !v.is_empty())
        };
        let agents = [Agent::Claude, Agent::Codex, Agent::Omp, Agent::Gemini];
        Meta {
            cwd,
            pid,
            homes: agents
                .iter()
                .filter_map(|a| Some((*a, PathBuf::from(get(a.home_var()?)?))))
                .collect(),
            api: agents
                .iter()
                .filter(|a| a.api_vars().iter().any(|v| get(v).is_some()))
                .copied()
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ProbeKey {
    ClaudeAuth(PathBuf),
    Codex(PathBuf),
    Omp(PathBuf),
}

pub(crate) enum ProbeResult {
    Claude(Result<Option<claude::AuthStatus>, String>),
    Codex(Result<codex::AppServer, String>),
    Omp(Result<OmpResult, String>),
}

pub(crate) struct OmpResult {
    providers: BTreeMap<String, usize>,
    live: Vec<omp::Reading>,
    history: Vec<(String, Vec<LimitWindow>)>,
}

/// What subscribers get: the published view and what changed since the
/// last push.
#[derive(Debug, Default)]
struct Shared {
    accounts: BTreeMap<String, AccountUsage>,
    sessions: BTreeMap<u64, SessionUsage>,
    dirty_accounts: BTreeSet<String>,
    dirty_sessions: BTreeSet<u64>,
    /// An account went away: the next push is a full snapshot.
    removed: bool,
}

/// The daemon's usage state (data-model.md UsageHub).
pub struct Usage {
    shared: Mutex<Shared>,
    tx: Sender<Event>,
    worker: Mutex<Option<Worker>>,
    hub: Arc<Hub>,
}

impl Usage {
    /// Loads the stored accounts; the worker starts with [`Usage::start`].
    pub fn new(store: PathBuf, lineage: String, hub: Arc<Hub>) -> Arc<Usage> {
        let (tx, rx) = mpsc::channel();
        let usage = Arc::new(Usage {
            shared: Mutex::new(Shared::default()),
            tx,
            worker: Mutex::new(None),
            hub,
        });
        let worker = Worker::new(Arc::downgrade(&usage), rx, store, lineage);
        {
            let mut sh = usage.lock();
            for a in worker.accounts.values() {
                sh.accounts.insert(a.id.key.clone(), a.usage());
            }
        }
        *usage.worker.lock().expect("usage worker") = Some(worker);
        usage
    }

    pub(crate) fn sender(&self) -> Sender<Event> {
        self.tx.clone()
    }

    /// Starts the worker thread (once).
    pub fn start(&self) {
        if let Some(w) = self.worker.lock().expect("usage worker").take() {
            let _ = std::thread::Builder::new()
                .name("usage".into())
                .spawn(move || w.run())
                .inspect_err(|e| log!("usage counter unavailable: {e}"));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().expect("usage")
    }

    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }

    pub fn snapshot(&self) -> UsageSnapshot {
        let sh = self.lock();
        UsageSnapshot {
            now_ms: crate::now_ms(),
            accounts: sh.accounts.values().cloned().collect(),
            sessions: sh.sessions.values().cloned().collect(),
        }
    }

    /// The push for usage subscribers, clearing what changed (called under
    /// the status hub's lock).
    pub(crate) fn take_changes(&self) -> Option<Message> {
        let mut sh = self.lock();
        if std::mem::take(&mut sh.removed) {
            sh.dirty_accounts.clear();
            sh.dirty_sessions.clear();
            let snap = UsageSnapshot {
                now_ms: crate::now_ms(),
                accounts: sh.accounts.values().cloned().collect(),
                sessions: sh.sessions.values().cloned().collect(),
            };
            return Some(Message::notification(method::USAGE_SNAPSHOT, snap));
        }
        if sh.dirty_accounts.is_empty() && sh.dirty_sessions.is_empty() {
            return None;
        }
        let accounts = std::mem::take(&mut sh.dirty_accounts);
        let sessions = std::mem::take(&mut sh.dirty_sessions);
        let changed = UsageChanged {
            now_ms: crate::now_ms(),
            accounts: accounts
                .iter()
                .filter_map(|k| sh.accounts.get(k).cloned())
                .collect(),
            sessions: sessions
                .iter()
                .filter_map(|s| sh.sessions.get(s).cloned())
                .collect(),
        };
        Some(Message::notification(method::USAGE_CHANGED, changed))
    }

    pub fn session_started(&self, session: u64, meta: Meta) {
        self.send(Event::Started { session, meta });
    }

    /// A checked `usage.report` of a live session.
    pub fn report(&self, session: u64, report: ClaudeReport) {
        self.send(Event::Report { session, report });
    }

    /// The snapshot, after due refreshes when `refresh` (≤ 5 s).
    pub fn get(&self, refresh: bool) -> tokio::sync::oneshot::Receiver<UsageSnapshot> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.send(Event::Get { refresh, reply });
        rx
    }

    /// Writes the stored file now (before a handover), waiting ≤ `wait`.
    pub fn flush(&self, wait: Duration) {
        let (tx, rx) = mpsc::channel();
        self.send(Event::Flush(tx));
        let _ = rx.recv_timeout(wait);
    }
}

/// `usage.report` checks at the trust boundary (contracts/rpc.md).
pub fn validate(r: &ClaudeReport, now_ms: u64) -> Result<(), String> {
    let id = &r.session_id;
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err("claude.session_id has 1-64 characters of [A-Za-z0-9-]".into());
    }
    if r.transcript_path.as_ref().is_some_and(|p| p.len() > 4096) {
        return Err("claude.transcript_path is longer than 4096 bytes".into());
    }
    if r.model
        .as_ref()
        .is_some_and(|m| m.len() > 64 || m.chars().any(char::is_control))
    {
        return Err("claude.model has at most 64 printable characters".into());
    }
    if r.cost_usd
        .is_some_and(|c| !c.is_finite() || !(0.0..=100_000.0).contains(&c))
    {
        return Err("claude.cost_usd is 0-100000".into());
    }
    let year_s = 366 * 86_400;
    let now_s = now_ms / 1000;
    for (name, l) in r
        .rate_limits
        .iter()
        .flat_map(|rl| [("five_hour", rl.five_hour), ("seven_day", rl.seven_day)])
    {
        let Some(l) = l else { continue };
        if !l.used_percentage.is_finite() || !(0.0..=100.0).contains(&l.used_percentage) {
            return Err(format!(
                "claude.rate_limits.{name}.used_percentage is 0-100"
            ));
        }
        if l.resets_at
            .is_some_and(|t| t > now_s + year_s || t + year_s < now_s)
        {
            return Err(format!(
                "claude.rate_limits.{name}.resets_at is not within a year"
            ));
        }
    }
    Ok(())
}

/// One request's figures.
#[derive(Debug, Clone)]
struct Req {
    tokens: Tokens,
    model: Option<String>,
    cost: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Discovery {
    Searching,
    Found,
    /// Two candidates, or none in time: no usage rather than a wrong one.
    Gone,
}

/// One agent session (data-model.md SessionTracker).
struct Tracker {
    agent: Agent,
    home: PathBuf,
    cwd: String,
    /// The agent's process, for the open-file scan (Linux only).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pid: Option<u32>,
    api: bool,
    files: Vec<TrackedFile>,
    requests: HashMap<String, Req>,
    /// Codex: the last cumulative total.
    cumulative: Option<Tokens>,
    /// Claude: agent cost per conversation.
    conversation_cost: BTreeMap<String, f64>,
    model: Option<String>,
    /// omp: the provider of the last message.
    provider: Option<String>,
    discovery: Discovery,
    seen_ms: u64,
    working: bool,
    due: bool,
    last_read_ms: u64,
    last_discover_ms: u64,
    /// The agent reported limit windows: a subscription.
    saw_limits: bool,
    record: Option<SessionUsage>,
}

impl Tracker {
    fn new(agent: Agent, meta: &Meta, user: &Path, now: u64) -> Tracker {
        Tracker {
            agent,
            home: meta
                .homes
                .get(&agent)
                .cloned()
                .unwrap_or_else(|| agent.default_home(user)),
            cwd: meta.cwd.clone(),
            pid: meta.pid,
            api: meta.api.contains(&agent),
            files: Vec::new(),
            requests: HashMap::new(),
            cumulative: None,
            conversation_cost: BTreeMap::new(),
            model: None,
            provider: None,
            discovery: if agent == Agent::Claude {
                Discovery::Found
            } else {
                Discovery::Searching
            },
            seen_ms: now,
            working: false,
            due: true,
            last_read_ms: 0,
            last_discover_ms: 0,
            saw_limits: false,
            record: None,
        }
    }

    fn add_file(&mut self, path: PathBuf) -> bool {
        if self.files.len() >= MAX_FILES || self.files.iter().any(|f| f.path == path) {
            return false;
        }
        self.files.push(TrackedFile::new(path));
        true
    }
}

#[derive(Debug, Default)]
struct ProbeState {
    last_run_ms: u64,
    running: bool,
    backoff_until_ms: u64,
}

struct PendingGet {
    reply: tokio::sync::oneshot::Sender<UsageSnapshot>,
    until: Instant,
}

struct Worker {
    usage: Weak<Usage>,
    rx: Receiver<Event>,
    tx: Sender<Event>,
    store: PathBuf,
    lineage: String,
    host: String,
    user: PathBuf,
    prices: Prices,
    accounts: BTreeMap<String, AccountState>,
    metas: HashMap<u64, Meta>,
    statuses: HashMap<u64, (Option<String>, AgentState)>,
    trackers: BTreeMap<u64, Tracker>,
    stored: HashMap<u64, StoredSession>,
    probes: HashMap<ProbeKey, ProbeState>,
    claude_ids: HashMap<PathBuf, Identity>,
    codex_ids: HashMap<PathBuf, Identity>,
    /// omp provider → its accounts' keys (from the last omp probe).
    omp_accounts: BTreeMap<String, Vec<String>>,
    /// Account home → time of its newest reading.
    home_reading_ms: HashMap<PathBuf, u64>,
    /// Account home → (checked at, used within 7 days).
    used_cache: HashMap<PathBuf, (u64, bool)>,
    claude_bin: Option<PathBuf>,
    codex_bin: Option<PathBuf>,
    omp_bin: Option<PathBuf>,
    gets: Vec<PendingGet>,
    /// Tests: probes are recorded instead of run.
    #[cfg(test)]
    fake_probes: Option<Vec<ProbeKey>>,
    store_dirty: bool,
    last_save: Option<Instant>,
    last_expiry_ms: u64,
    logged_paths: HashSet<String>,
    /// Accounts removed here; the stored file's copies are dropped on save.
    gone: HashSet<String>,
}

impl Worker {
    fn new(usage: Weak<Usage>, rx: Receiver<Event>, store: PathBuf, lineage: String) -> Worker {
        let tx = usage.upgrade().map(|u| u.sender()).expect("usage alive");
        let now = crate::now_ms();
        let (accounts, sessions) = store::load(&store, &lineage, now);
        let mut accounts: BTreeMap<String, AccountState> = accounts
            .into_iter()
            .map(|a| (a.id.key.clone(), a))
            .collect();
        // Email-only copies another daemon stored fold at once.
        let gone = account::fold_email_only(&mut accounts)
            .into_iter()
            .collect();
        Worker {
            usage,
            rx,
            tx,
            store,
            lineage,
            host: host_name(),
            user: crate::paths::home_dir().unwrap_or_default(),
            prices: Prices::load(),
            accounts,
            metas: HashMap::new(),
            statuses: HashMap::new(),
            trackers: BTreeMap::new(),
            stored: sessions.into_iter().map(|s| (s.session, s)).collect(),
            probes: HashMap::new(),
            claude_ids: HashMap::new(),
            codex_ids: HashMap::new(),
            omp_accounts: BTreeMap::new(),
            home_reading_ms: HashMap::new(),
            used_cache: HashMap::new(),
            claude_bin: None,
            codex_bin: None,
            omp_bin: None,
            gets: Vec::new(),
            #[cfg(test)]
            fake_probes: None,
            store_dirty: false,
            last_save: None,
            last_expiry_ms: now,
            logged_paths: HashSet::new(),
            gone,
        }
    }

    fn run(mut self) {
        let mut next = Instant::now() + TICK;
        loop {
            match self
                .rx
                .recv_timeout(next.saturating_duration_since(Instant::now()))
            {
                Ok(e) => self.handle(e),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if Instant::now() >= next {
                let Some(usage) = self.usage.upgrade() else {
                    return;
                };
                self.tick(&usage);
                next = Instant::now() + TICK;
            }
        }
    }

    fn handle(&mut self, e: Event) {
        self.handle_at(e, crate::now_ms());
    }

    fn handle_at(&mut self, e: Event, now: u64) {
        match e {
            Event::Started { session, meta } => {
                self.metas.insert(session, meta);
                if let Some(s) = self.stored.remove(&session) {
                    self.restore(session, s, now);
                }
                if let Some((agent, state)) = self.statuses.get(&session).cloned() {
                    self.status(session, agent, state, now);
                }
            }
            Event::Status {
                session,
                agent,
                state,
            } => {
                self.statuses.insert(session, (agent.clone(), state));
                self.status(session, agent, state, now);
            }
            Event::Removed(session) => {
                self.statuses.remove(&session);
                self.metas.remove(&session);
                if self.trackers.remove(&session).is_some() {
                    self.store_dirty = true;
                }
                if let Some(u) = self.usage.upgrade() {
                    let mut sh = u.lock();
                    sh.sessions.remove(&session);
                    sh.dirty_sessions.remove(&session);
                }
            }
            Event::Report { session, report } => self.report(session, report, now),
            Event::Get { refresh, reply } => {
                if refresh {
                    self.prices = Prices::load();
                    self.schedule_probes(true, now);
                }
                if !refresh || !self.probes.values().any(|p| p.running) {
                    if let Some(u) = self.usage.upgrade() {
                        let _ = reply.send(u.snapshot());
                    }
                } else {
                    self.gets.push(PendingGet {
                        reply,
                        until: Instant::now() + GET_WAIT,
                    });
                }
            }
            Event::Probe { key, result } => {
                if let Some(p) = self.probes.get_mut(&key) {
                    p.running = false;
                }
                self.probe_done(key, result, now);
                self.answer_gets(false);
            }
            Event::Relayed { sessions, accounts } => {
                for a in accounts {
                    if let Some(a) = AccountState::from_usage(a, None) {
                        self.merge_account(a);
                    }
                }
                if let Some(u) = self.usage.upgrade() {
                    let mut sh = u.lock();
                    for s in sessions {
                        sh.dirty_sessions.insert(s.session);
                        sh.sessions.insert(s.session, s);
                    }
                }
            }
            Event::Flush(ack) => {
                self.save(now);
                let _ = ack.send(());
            }
        }
    }

    fn restore(&mut self, session: u64, s: StoredSession, now: u64) {
        let (Some(agent), Some(meta)) = (Agent::parse(&s.agent), self.metas.get(&session)) else {
            return;
        };
        let mut t = Tracker::new(agent, meta, &self.user, now);
        t.home = PathBuf::from(&s.home);
        t.discovery = Discovery::Found;
        for f in s.files {
            t.add_file(PathBuf::from(f));
        }
        t.conversation_cost = s
            .conversation_cost
            .into_iter()
            .filter(|(_, c)| c.is_finite() && *c >= 0.0)
            .collect();
        self.trackers.insert(session, t);
    }

    fn status(&mut self, session: u64, agent: Option<String>, state: AgentState, now: u64) {
        let Some(meta) = self.metas.get(&session) else {
            return;
        };
        if let Some(a) = agent.as_deref().and_then(Agent::parse)
            && self.trackers.get(&session).is_none_or(|t| t.agent != a)
        {
            self.trackers
                .insert(session, Tracker::new(a, meta, &self.user, now));
        }
        if let Some(t) = self.trackers.get_mut(&session) {
            t.working = state == AgentState::Working;
            t.due = true;
        }
    }

    fn report(&mut self, session: u64, r: ClaudeReport, now: u64) {
        let Some(meta) = self.metas.get(&session) else {
            return;
        };
        if self
            .trackers
            .get(&session)
            .is_none_or(|t| t.agent != Agent::Claude)
        {
            self.trackers
                .insert(session, Tracker::new(Agent::Claude, meta, &self.user, now));
        }
        let t = self.trackers.get_mut(&session).expect("tracker");
        if let Some(p) = &r.transcript_path {
            match files::allowed(Path::new(p), Agent::Claude, &t.home) {
                Some(canon) => {
                    if t.add_file(canon.clone()) {
                        self.store_dirty = true;
                    }
                    for s in claude::subagent_files(&canon) {
                        if let Some(s) = files::allowed(&s, Agent::Claude, &t.home) {
                            t.add_file(s);
                        }
                    }
                }
                None => {
                    if self.logged_paths.insert(p.clone()) {
                        log!("usage.report of session {session}: transcript path refused");
                    }
                }
            }
        }
        if let Some(c) = r.cost_usd {
            t.conversation_cost.insert(r.session_id.clone(), c);
            self.store_dirty = true;
        }
        if let Some(m) = r.model.filter(|m| !m.is_empty()) {
            t.model = Some(m);
        }
        t.due = true;
        let Some(rl) = r.rate_limits else {
            return;
        };
        t.saw_limits = true;
        let home = t.home.clone();
        let windows: Vec<LimitWindow> = [(300, rl.five_hour), (10080, rl.seven_day)]
            .into_iter()
            .filter_map(|(minutes, l)| {
                let l = l?;
                account::window(
                    minutes,
                    None,
                    l.used_percentage,
                    l.resets_at.map(|s| s.saturating_mul(1000)),
                    now,
                    UsageSource::ClaudeStatusline,
                )
            })
            .collect();
        let id = self.account_id(Agent::Claude, &home);
        self.upsert(id, windows, now, true);
        self.home_reading_ms.insert(home, now);
    }

    /// The account of `agent` at `home`: its identity, else the
    /// provisional host account.
    fn account_id(&self, agent: Agent, home: &Path) -> Identity {
        let (ids, provider) = match agent {
            Agent::Claude => (&self.claude_ids, "anthropic"),
            _ => (&self.codex_ids, "openai"),
        };
        ids.get(home).cloned().unwrap_or_else(|| {
            let mut id = account::fallback(provider, &self.host, &home.to_string_lossy());
            id.billing = Billing::Subscription;
            id
        })
    }

    /// Adds readings to an account (creating it); `keep_identity` leaves
    /// the descriptive fields of an existing record alone.
    fn upsert(&mut self, id: Identity, windows: Vec<LimitWindow>, now: u64, keep_identity: bool) {
        let key = id.key.clone();
        let mut changed = false;
        let a = self.accounts.entry(key.clone()).or_insert_with(|| {
            changed = true;
            AccountState::new(id.clone(), now)
        });
        if !keep_identity {
            changed |= a.set_identity(id, now);
        }
        for w in windows {
            changed |= a.update(w);
        }
        if changed {
            self.publish_account(&key);
        }
    }

    fn merge_account(&mut self, a: AccountState) {
        let key = a.id.key.clone();
        let changed = match self.accounts.get_mut(&key) {
            Some(mine) => mine.absorb(a),
            None => {
                self.accounts.insert(key.clone(), a);
                true
            }
        };
        if changed {
            self.publish_account(&key);
        }
    }

    fn publish_account(&mut self, key: &str) {
        self.store_dirty = true;
        self.gone.remove(key);
        let Some(a) = self.accounts.get(key) else {
            return;
        };
        if let Some(u) = self.usage.upgrade() {
            let mut sh = u.lock();
            sh.accounts.insert(key.to_owned(), a.usage());
            sh.dirty_accounts.insert(key.to_owned());
        }
    }

    fn remove_account(&mut self, key: &str) -> Option<AccountState> {
        let a = self.accounts.remove(key)?;
        self.store_dirty = true;
        self.gone.insert(key.to_owned());
        if let Some(u) = self.usage.upgrade() {
            let mut sh = u.lock();
            sh.accounts.remove(key);
            sh.removed = true;
        }
        Some(a)
    }

    /// Identity arrived for `home`: the provisional account's readings move
    /// to the real one.
    fn identify(
        &mut self,
        agent: Agent,
        home: &Path,
        id: Identity,
        windows: Vec<LimitWindow>,
        now: u64,
    ) {
        let provider = if agent == Agent::Claude {
            "anthropic"
        } else {
            "openai"
        };
        let provisional = account::fallback(provider, &self.host, &home.to_string_lossy()).key;
        match agent {
            Agent::Claude => self.claude_ids.insert(home.to_path_buf(), id.clone()),
            _ => self.codex_ids.insert(home.to_path_buf(), id.clone()),
        };
        self.upsert(id.clone(), windows, now, false);
        if provisional != id.key
            && let Some(p) = self.remove_account(&provisional)
        {
            if let Some(a) = self.accounts.get_mut(&id.key) {
                a.absorb(p);
            }
            self.publish_account(&id.key);
        }
        self.fold();
        for t in self
            .trackers
            .values_mut()
            .filter(|t| t.agent == agent && t.home == home)
        {
            t.due = true;
        }
    }

    fn fold(&mut self) {
        let removed = account::fold_email_only(&mut self.accounts);
        if removed.is_empty() {
            return;
        }
        self.store_dirty = true;
        self.gone.extend(removed.iter().cloned());
        if let Some(u) = self.usage.upgrade() {
            let mut sh = u.lock();
            for k in &removed {
                sh.accounts.remove(k);
            }
            sh.removed = true;
        }
        let keys: Vec<String> = self.accounts.keys().cloned().collect();
        for k in keys {
            self.publish_account(&k);
        }
    }

    fn tick(&mut self, usage: &Usage) {
        let now = crate::now_ms();
        let ids: Vec<u64> = self.trackers.keys().copied().collect();
        for id in ids {
            self.read_session(id, now);
        }
        self.schedule_probes(usage.hub.usage_watchers(), now);
        self.answer_gets(true);
        if now.saturating_sub(self.last_expiry_ms) >= 60_000 {
            self.last_expiry_ms = now;
            let expired: Vec<String> = self
                .accounts
                .values()
                .filter(|a| a.expired(now))
                .map(|a| a.id.key.clone())
                .collect();
            for k in expired {
                self.remove_account(&k);
            }
        }
        if self.store_dirty && self.last_save.is_none_or(|t| t.elapsed() >= SAVE_EVERY) {
            self.save(now);
        }
        usage.hub.flush_usage(usage);
    }

    fn save(&mut self, now: u64) {
        self.store_dirty = false;
        self.last_save = Some(Instant::now());
        let sessions = self
            .trackers
            .iter()
            .map(|(id, t)| StoredSession {
                lineage: self.lineage.clone(),
                session: *id,
                agent: t.agent.as_str().into(),
                home: t.home.to_string_lossy().into_owned(),
                files: t
                    .files
                    .iter()
                    .map(|f| f.path.to_string_lossy().into_owned())
                    .collect(),
                conversation_cost: t.conversation_cost.clone(),
            })
            .chain(self.stored.values().cloned())
            .collect();
        if let Err(e) = store::save(
            &self.store,
            &self.lineage,
            &self.accounts,
            &self.gone,
            sessions,
            now,
        ) {
            log!("cannot write {}: {e}", self.store.display());
        }
    }

    /// Discovery and file reads of one session when due; publishes its
    /// usage when it changed.
    fn read_session(&mut self, id: u64, now: u64) {
        let Some(t) = self.trackers.get_mut(&id) else {
            return;
        };
        let discover_due = t.discovery == Discovery::Searching
            && now.saturating_sub(t.last_discover_ms) >= DISCOVER_EVERY_MS;
        let read_due = t.due || (t.working && now.saturating_sub(t.last_read_ms) >= READ_EVERY_MS);
        if !discover_due && !read_due {
            return;
        }
        t.due = false;
        if discover_due {
            t.last_discover_ms = now;
            if let Some(exe) = discover(t, now) {
                match t.agent {
                    Agent::Codex => self.codex_bin = Some(exe),
                    Agent::Omp => self.omp_bin = Some(exe),
                    Agent::Claude => self.claude_bin = Some(exe),
                    _ => {}
                }
            }
            if t.discovery == Discovery::Found {
                self.store_dirty = true;
            }
        }
        let t = self.trackers.get_mut(&id).expect("tracker");
        if t.discovery != Discovery::Found {
            return;
        }
        t.last_read_ms = now;
        for l in read_files(t) {
            let t = self.trackers.get_mut(&id).expect("tracker");
            let home = t.home.clone();
            t.saw_limits = true;
            let mut acct = self.account_id(Agent::Codex, &home);
            if acct.merge == divider_proto::rpc::Merge::Host {
                acct.plan = l.plan.clone();
                if let Some(p) = &l.plan {
                    acct.label = format!("{} · {}", acct.label, account::pretty_plan(p))
                        .chars()
                        .take(80)
                        .collect();
                }
            }
            let observed = l.windows.iter().map(|w| w.observed_ms).max().unwrap_or(now);
            let keep = acct.merge == divider_proto::rpc::Merge::Global;
            self.upsert(acct, l.windows, now, keep);
            let r = self.home_reading_ms.entry(home).or_insert(0);
            *r = (*r).max(observed);
        }
        self.publish_session(id, now);
    }

    fn publish_session(&mut self, id: u64, now: u64) {
        let Some(t) = self.trackers.get(&id) else {
            return;
        };
        let record = self.compute(id, t, now);
        let t = self.trackers.get_mut(&id).expect("tracker");
        let same = match (&t.record, &record) {
            (Some(a), Some(b)) => {
                SessionUsage {
                    observed_ms: 0,
                    ..a.clone()
                } == SessionUsage {
                    observed_ms: 0,
                    ..b.clone()
                }
            }
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        t.record.clone_from(&record);
        if let (Some(u), Some(r)) = (self.usage.upgrade(), record) {
            let mut sh = u.lock();
            sh.sessions.insert(id, r);
            sh.dirty_sessions.insert(id);
        }
    }

    /// The session's usage record (data-model.md SessionUsage).
    fn compute(&self, id: u64, t: &Tracker, now: u64) -> Option<SessionUsage> {
        let mut tokens = Tokens::default();
        match t.agent {
            Agent::Codex => tokens = t.cumulative.unwrap_or_default(),
            _ => {
                for r in t.requests.values() {
                    tokens += r.tokens;
                }
            }
        }
        if tokens.total() == 0 && t.conversation_cost.is_empty() {
            return None;
        }
        let mut no_price = None;
        let (cost, source) = if !t.conversation_cost.is_empty() {
            (
                Some(t.conversation_cost.values().sum::<f64>()),
                CostSource::Agent,
            )
        } else if t.agent == Agent::Omp
            && !t.requests.is_empty()
            && t.requests.values().all(|r| r.cost.is_some())
        {
            (
                Some(t.requests.values().filter_map(|r| r.cost).sum()),
                CostSource::Agent,
            )
        } else {
            let price = |model: Option<&str>| {
                let m = model.unwrap_or("unknown");
                self.prices.find(m).ok_or_else(|| m.to_owned())
            };
            let total: Result<f64, String> = match t.agent {
                Agent::Codex => price(t.model.as_deref()).map(|p| p.cost(&tokens)),
                _ => t.requests.values().try_fold(0.0, |sum, r| {
                    price(r.model.as_deref().or(t.model.as_deref()))
                        .map(|p| sum + p.cost(&r.tokens))
                }),
            };
            match total {
                Ok(c) => (Some(c), CostSource::Table),
                Err(m) => {
                    no_price = Some(m);
                    (None, CostSource::None)
                }
            }
        };
        let account = self.session_account(t);
        let billing = if t.api {
            Billing::Api
        } else if t.saw_limits {
            Billing::Subscription
        } else {
            account
                .as_ref()
                .and_then(|k| self.accounts.get(k))
                .map_or(Billing::Unknown, |a| a.id.billing)
        };
        Some(SessionUsage {
            session: id,
            agent: t.agent.as_str().into(),
            account,
            model: t.model.clone(),
            tokens,
            cost_usd: cost,
            cost_source: source,
            no_price_model: no_price,
            billing,
            observed_ms: now,
        })
    }

    fn session_account(&self, t: &Tracker) -> Option<String> {
        let key = match t.agent {
            Agent::Claude | Agent::Codex => self.account_id(t.agent, &t.home).key,
            Agent::Omp => {
                let p = t.provider.as_deref()?;
                let family = if p == "openai-codex" { "openai" } else { p };
                match self.omp_accounts.get(family).map(Vec::as_slice) {
                    Some([only]) => only.clone(),
                    _ => return None,
                }
            }
            Agent::Gemini => return None,
        };
        self.accounts.contains_key(&key).then_some(key)
    }

    /// Starts due probes (data-model.md ProbeState).
    fn schedule_probes(&mut self, watching: bool, now: u64) {
        if !watching {
            return;
        }
        let path = std::env::var_os("PATH");
        // Claude identity: per config folder with Claude sessions.
        let claude_homes: BTreeSet<PathBuf> = self
            .trackers
            .values()
            .filter(|t| t.agent == Agent::Claude)
            .map(|t| t.home.clone())
            .collect();
        let claude_bin = self
            .claude_bin
            .clone()
            .filter(|p| p.is_file())
            .or_else(|| probe::find("claude", path.as_deref(), Some(&self.user)));
        if let Some(bin) = claude_bin {
            for home in claude_homes {
                let key = ProbeKey::ClaudeAuth(home.clone());
                if self.due(&key, CLAUDE_AUTH_EVERY_MS, now) {
                    let set = home != Agent::Claude.default_home(&self.user);
                    let bin = bin.clone();
                    self.spawn_probe(key, now, move || {
                        ProbeResult::Claude(run_claude(&bin, set.then_some(home.as_path())))
                    });
                }
            }
        }
        // Codex: the default home and those of Codex sessions.
        let mut codex_homes: BTreeSet<PathBuf> = self
            .trackers
            .values()
            .filter(|t| t.agent == Agent::Codex)
            .map(|t| t.home.clone())
            .collect();
        codex_homes.insert(Agent::Codex.default_home(&self.user));
        let codex_bin = self
            .codex_bin
            .clone()
            .filter(|p| p.is_file())
            .or_else(|| probe::find("codex", path.as_deref(), Some(&self.user)));
        if let Some(bin) = codex_bin {
            for home in codex_homes {
                let key = ProbeKey::Codex(home.clone());
                if self.reading_old(&home, now)
                    && self.used(&home, now, codex::used_within)
                    && self.due(&key, PROBE_EVERY_MS, now)
                {
                    let bin = bin.clone();
                    self.spawn_probe(key, now, move || {
                        ProbeResult::Codex(run_codex(&bin, &home, probe::LIMIT))
                    });
                }
            }
        }
        // omp: its agent folder.
        let home = Agent::Omp.default_home(&self.user);
        let omp_bin = self
            .omp_bin
            .clone()
            .filter(|p| p.is_file())
            .or_else(|| probe::find("omp", path.as_deref(), Some(&self.user)));
        let key = ProbeKey::Omp(home.clone());
        if let Some(bin) = omp_bin
            && self.reading_old(&home, now)
            && self.used(&home, now, omp::used_within)
            && self.due(&key, PROBE_EVERY_MS, now)
        {
            self.spawn_probe(key, now, move || ProbeResult::Omp(run_omp(&bin)));
        }
    }

    fn reading_old(&self, home: &Path, now: u64) -> bool {
        self.home_reading_ms
            .get(home)
            .is_none_or(|t| now.saturating_sub(*t) >= PROBE_EVERY_MS)
    }

    fn used(&mut self, home: &Path, now: u64, check: fn(&Path, u64, u64) -> bool) -> bool {
        if let Some((at, used)) = self.used_cache.get(home)
            && now.saturating_sub(*at) < 600_000
        {
            return *used;
        }
        let used = check(home, now, USED_DAYS);
        self.used_cache.insert(home.to_path_buf(), (now, used));
        used
    }

    fn due(&self, key: &ProbeKey, every: u64, now: u64) -> bool {
        self.probes.get(key).is_none_or(|p| {
            !p.running
                && now >= p.backoff_until_ms
                && (p.last_run_ms == 0 || now.saturating_sub(p.last_run_ms) >= every)
        })
    }

    fn spawn_probe(
        &mut self,
        key: ProbeKey,
        now: u64,
        f: impl FnOnce() -> ProbeResult + Send + 'static,
    ) {
        let p = self.probes.entry(key.clone()).or_default();
        p.running = true;
        p.last_run_ms = now;
        #[cfg(test)]
        if let Some(fake) = &mut self.fake_probes {
            fake.push(key);
            return;
        }
        let tx = self.tx.clone();
        let spawned = std::thread::Builder::new()
            .name("usage-probe".into())
            .spawn(move || {
                let result = f();
                let _ = tx.send(Event::Probe { key, result });
            });
        if let Err(e) = spawned {
            log!("usage probe not started: {e}");
        }
    }

    fn probe_done(&mut self, key: ProbeKey, result: ProbeResult, now: u64) {
        match (key, result) {
            (ProbeKey::ClaudeAuth(home), ProbeResult::Claude(r)) => match r {
                Ok(Some(a)) => match claude::identity(&a) {
                    Some(id) => self.identify(Agent::Claude, &home, id, Vec::new(), now),
                    None => log!("claude auth status: no account identity"),
                },
                Ok(None) => log!("claude auth status: not logged in"),
                Err(e) => log!("usage probe: {e}"),
            },
            (ProbeKey::Codex(home), ProbeResult::Codex(r)) => match r {
                Ok(a) => {
                    let windows = a.limits.map(|l| l.windows).unwrap_or_default();
                    if !windows.is_empty() {
                        self.home_reading_ms.insert(home.clone(), now);
                    }
                    match a.identity {
                        Some(id) => self.identify(Agent::Codex, &home, id, windows, now),
                        None => {
                            if !windows.is_empty() {
                                let id = self.account_id(Agent::Codex, &home);
                                self.upsert(id, windows, now, true);
                            }
                        }
                    }
                    if a.no_subscription {
                        self.backoff(&ProbeKey::Codex(home), now);
                    }
                }
                Err(e) => {
                    log!("usage probe: {e}");
                    self.backoff(&ProbeKey::Codex(home), now);
                }
            },
            (ProbeKey::Omp(home), ProbeResult::Omp(r)) => match r {
                Ok(o) => {
                    self.home_reading_ms.insert(home, now);
                    self.omp_readings(o, now);
                }
                Err(e) => log!("usage probe: {e}"),
            },
            _ => {}
        }
    }

    fn backoff(&mut self, key: &ProbeKey, now: u64) {
        if let Some(p) = self.probes.get_mut(key) {
            p.backoff_until_ms = now + BACKOFF_MS;
        }
    }

    fn omp_readings(&mut self, o: OmpResult, now: u64) {
        let mut keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for r in o.live {
            keys.entry(r.identity.provider.clone())
                .or_default()
                .push(r.identity.key.clone());
            self.upsert(r.identity, r.windows, now, false);
        }
        for (email, windows) in o.history {
            let email_key = account::anthropic_email_key(&email);
            let owners: Vec<String> = self
                .accounts
                .values()
                .filter(|a| a.id.email_key.as_deref() == Some(email_key.as_str()))
                .map(|a| a.id.key.clone())
                .collect();
            let key = match owners.as_slice() {
                [only] => {
                    let id = self.accounts[only].id.clone();
                    self.upsert(id, windows, now, true);
                    only.clone()
                }
                _ => {
                    let id = account::anthropic_email_only(&email, None);
                    let k = id.key.clone();
                    self.upsert(id, windows, now, true);
                    k
                }
            };
            keys.entry("anthropic".into()).or_default().push(key);
        }
        // A session links to an omp account only when omp has exactly one
        // for the provider.
        self.omp_accounts = keys
            .into_iter()
            .filter(|(p, v)| {
                let omp_name = if p == "openai" {
                    "openai-codex"
                } else {
                    p.as_str()
                };
                o.providers.get(omp_name).copied().unwrap_or(v.len()) == 1 && v.len() == 1
            })
            .collect();
        self.fold();
        for t in self.trackers.values_mut().filter(|t| t.agent == Agent::Omp) {
            t.due = true;
        }
    }

    /// Answers pending `usage.get`s when no probe runs (or on `timeout`
    /// ticks, those past their wait).
    fn answer_gets(&mut self, timeout: bool) {
        if self.gets.is_empty() {
            return;
        }
        let idle = !self.probes.values().any(|p| p.running);
        let now = Instant::now();
        let Some(u) = self.usage.upgrade() else {
            return;
        };
        let (ready, wait): (Vec<PendingGet>, Vec<PendingGet>) = std::mem::take(&mut self.gets)
            .into_iter()
            .partition(|g| idle || (timeout && now >= g.until));
        self.gets = wait;
        if !ready.is_empty() {
            let snap = u.snapshot();
            for g in ready {
                let _ = g.reply.send(snap.clone());
            }
        }
    }
}

/// Finds a session's log (contracts/sources.md discovery); returns the
/// agent's executable when seen (for probes).
fn discover(t: &mut Tracker, now: u64) -> Option<PathBuf> {
    let since = t.seen_ms.saturating_sub(5_000);
    let mut found: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "linux")]
    let exe = t.pid.and_then(|pid| {
        let tree = files::process_tree(pid);
        for p in files::open_files(&tree) {
            if let Some(c) = files::allowed(&p, t.agent, &t.home)
                && !found.contains(&c)
            {
                found.push(c);
            }
        }
        files::exe_named(&tree, t.agent.as_str())
    });
    #[cfg(not(target_os = "linux"))]
    let exe: Option<PathBuf> = None;
    if found.is_empty() {
        found = match t.agent {
            Agent::Codex => codex::recent_rollouts(&t.home)
                .into_iter()
                .filter(|p| files::mtime_ms(p) >= since)
                .filter(|p| {
                    files::first_line(p, Agent::Codex, &t.home)
                        .and_then(|l| codex::parse_line(&l))
                        .is_some_and(|l| matches!(l, codex::Line::Meta { cwd } if cwd == t.cwd))
                })
                .collect(),
            Agent::Omp => omp::candidates(&t.home, &t.cwd, since),
            Agent::Gemini => gemini::candidates(&t.home, &t.cwd, since),
            Agent::Claude => return exe,
        };
    }
    match found.as_slice() {
        [one] => {
            t.discovery = Discovery::Found;
            t.add_file(one.clone());
            if t.agent == Agent::Omp {
                for s in omp::subagent_files(one) {
                    t.add_file(s);
                }
            }
        }
        [] if now.saturating_sub(t.seen_ms) > DISCOVER_FOR_MS => t.discovery = Discovery::Gone,
        [] => {}
        _ => {
            log!(
                "usage: {} candidate {} logs for one session; no usage shown for it",
                found.len(),
                t.agent.as_str()
            );
            t.discovery = Discovery::Gone;
        }
    }
    exe
}

/// Reads what was appended to the session's files; Codex limit snapshots
/// come back in file order.
fn read_files(t: &mut Tracker) -> Vec<codex::Limits> {
    // New subagent files of Claude transcripts and omp logs.
    let extra: Vec<PathBuf> = match t.agent {
        Agent::Claude => t
            .files
            .iter()
            .filter(|f| f.path.parent().and_then(Path::file_name) != Some("subagents".as_ref()))
            .flat_map(|f| claude::subagent_files(&f.path))
            .collect(),
        Agent::Omp => t
            .files
            .first()
            .map(|f| omp::subagent_files(&f.path))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    for p in extra {
        if let Some(c) = files::allowed(&p, t.agent, &t.home) {
            t.add_file(c);
        }
    }
    let (agent, home) = (t.agent, t.home.clone());
    let mut limits = Vec::new();
    let mut files = std::mem::take(&mut t.files);
    for (i, f) in files.iter_mut().enumerate() {
        let r = f.read(agent, &home, |line, at| match agent {
            Agent::Claude => {
                if let Some(r) = claude::parse_line(line) {
                    if r.model.is_some() {
                        t.model.clone_from(&r.model);
                    }
                    t.requests.insert(
                        r.key,
                        Req {
                            tokens: r.tokens,
                            model: r.model,
                            cost: None,
                        },
                    );
                }
            }
            Agent::Omp => {
                if let Some(r) = omp::parse_line(line) {
                    if r.model.is_some() {
                        t.model.clone_from(&r.model);
                    }
                    if r.provider.is_some() {
                        t.provider.clone_from(&r.provider);
                    }
                    let key = r.id.unwrap_or_else(|| format!("{i}#{at}"));
                    t.requests.insert(
                        key,
                        Req {
                            tokens: r.tokens,
                            model: r.model,
                            cost: r.cost,
                        },
                    );
                }
            }
            Agent::Codex => match codex::parse_line(line) {
                Some(codex::Line::Model(m)) => t.model = Some(m),
                Some(codex::Line::Count { tokens, limits: l }) => {
                    if tokens.is_some() {
                        t.cumulative = tokens;
                    }
                    limits.extend(l);
                }
                _ => {}
            },
            Agent::Gemini => {
                for r in gemini::parse_line(line) {
                    if r.model.is_some() {
                        t.model.clone_from(&r.model);
                    }
                    t.requests.insert(
                        r.id,
                        Req {
                            tokens: r.tokens,
                            model: r.model,
                            cost: None,
                        },
                    );
                }
            }
        });
        match r {
            // A replaced file: Codex totals restart; keyed records are
            // idempotent (the same request keeps its key).
            Ok(true) if agent == Agent::Codex => {}
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => log!("usage: {}: {e}", f.path.display()),
        }
    }
    t.files = files;
    limits
}

/// `claude auth status --json`, with `CLAUDE_CONFIG_DIR` when the session
/// set one.
fn run_claude(bin: &Path, home: Option<&Path>) -> Result<Option<claude::AuthStatus>, String> {
    let env: Vec<(&str, &Path)> = home.map(|h| ("CLAUDE_CONFIG_DIR", h)).into_iter().collect();
    probe::run(&probe::Run {
        bin,
        args: &["auth", "status", "--json"],
        env: &env,
        stdin: None,
        done: None,
        limit: probe::LIMIT,
    })
    .map(|o| claude::parse_auth(&o))
}

/// The `codex app-server` exchange (contracts/sources.md).
fn run_codex(bin: &Path, home: &Path, limit: Duration) -> Result<codex::AppServer, String> {
    let req = codex::requests();
    let out = probe::run(&probe::Run {
        bin,
        args: &["app-server"],
        env: &[("CODEX_HOME", home)],
        stdin: Some(&req),
        done: Some(codex::answered),
        limit,
    })?;
    codex::parse_app_server(&out, crate::now_ms())
}

/// The omp probes: accounts, live per non-Anthropic provider, Anthropic
/// from history only (FR-007).
fn run_omp(bin: &Path) -> Result<OmpResult, String> {
    let run = |args: &[&str]| {
        probe::run(&probe::Run {
            bin,
            args,
            env: &[],
            stdin: None,
            done: None,
            limit: probe::LIMIT,
        })
    };
    let providers = omp::parse_accounts(&run(&omp::ACCOUNTS_ARGS)?);
    let mut live = Vec::new();
    for p in providers.keys() {
        if let Some(args) = omp::live_args(p) {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            match run(&args) {
                Ok(out) => live.extend(omp::parse_live(&out, crate::now_ms())),
                Err(e) => log!("usage probe: {e}"),
            }
        }
    }
    let history = if providers.contains_key("anthropic") {
        omp::parse_history(&run(&omp::HISTORY_ARGS)?)
    } else {
        Vec::new()
    };
    Ok(OmpResult {
        providers,
        live,
        history,
    })
}

/// This machine's name (account fallback keys).
fn host_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_owned())
        })
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "this-host".into())
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh directory under the temp dir, removed on drop.
    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new(name: &str) -> TempDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let d = std::env::temp_dir().join(format!(
                "divider-usage-{name}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            TempDir(d)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An executable script, written by `cp` (never through a descriptor of
    /// this process, which a parallel test's fork could inherit: ETXTBSY).
    #[cfg(unix)]
    pub fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        let source = dir.join(format!("{name}.src"));
        std::fs::write(&source, format!("#!/bin/sh\n{body}\n")).unwrap();
        let ok = std::process::Command::new("cp")
            .arg(&source)
            .arg(&path)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

#[cfg(test)]
mod tests;
