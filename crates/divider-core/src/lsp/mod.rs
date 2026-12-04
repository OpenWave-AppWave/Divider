//! Language servers on the host (spec 016 contracts/protocol.md,
//! contracts/lsp-stream.md, contracts/servers.md): the `lsp.*` methods and
//! the `lsp` stream kind behind capability `lsp`. One module per concern:
//! `discover` (which server, Windows registry `PATH`), `env` (login
//! environment), `root` (project roots), `server` (process and lifecycle),
//! `mux` (sharing one server between streams), `framing` (`Content-Length`).
//! Servers belong to this process: nothing is handed over (research R9).

pub mod discover;
pub mod env;
pub mod framing;
pub mod mux;
pub mod root;
pub mod server;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

use divider_proto::fs::{HostPlatform, close_message};
use divider_proto::lsp::{
    LINE_TEXT_MAX, LINES_MAX, LSP_MESSAGE_MAX, LSP_STREAMS_PER_CONN, LinesParams, LinesResult,
    ListResult, LspParams, RESOLVE_PATHS_MAX, Reason, ResolveParams, ResolveResult, Resolved,
    StopParams, StopResult, languages,
};
use divider_proto::rpc::{self, RpcError, code, method};
use divider_proto::stream::close;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::fs::path::{self as fspath, Platform};
use crate::settings::LspSettings;
use crate::streams::{Opener, StreamIo};
use crate::{Outbox, log};
use discover::{Discovery, Lookup};
use env::LoginEnv;
use server::{Cmd, Handle, Spec, Timing, ToStream};

/// Files read by one `lsp.lines` call, in all.
const LINES_READ_BUDGET: u64 = 8 * 1024 * 1024;
/// Files larger than this give `null` lines.
const LINES_FILE_MAX: u64 = 16 * 1024 * 1024;
/// The handover commit gives servers this long before their groups are killed.
pub const HANDOVER_GRACE: Duration = Duration::from_millis(1500);

type Key = (String, String);

/// The daemon's language-server manager.
pub struct LspService {
    home: PathBuf,
    log_dir: PathBuf,
    settings_path: Mutex<Option<PathBuf>>,
    servers: Mutex<HashMap<Key, Arc<Handle>>>,
    next_id: AtomicU32,
    next_stream: AtomicU64,
    env: tokio::sync::Mutex<Option<(LoginEnv, Instant)>>,
    discovery: Mutex<Discovery>,
    conn_streams: Mutex<HashMap<u64, usize>>,
    /// Vault grant variable names (never passed to servers).
    grants: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    /// Set at a handover's commit: pending calls answer `HANDOVER`.
    frozen: AtomicBool,
    /// Tests: a fixed environment, shorter lifecycle and idle times.
    test: Mutex<TestOptions>,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, message)
}

fn host_platform() -> HostPlatform {
    match Platform::HOST {
        Platform::Unix => HostPlatform::Unix,
        Platform::Windows => HostPlatform::Windows,
    }
}

/// Drops a per-connection stream slot.
struct Slot<'a> {
    svc: &'a LspService,
    conn: u64,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut m = self.svc.conn_streams.lock().expect("conns");
        if let Some(n) = m.get_mut(&self.conn) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.conn);
            }
        }
    }
}

/// Detaches a stream from its server when the handler ends (any way,
/// including the connection's end aborting it).
struct Attached {
    tx: mpsc::UnboundedSender<Cmd>,
    stream: u64,
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Detach {
            stream: self.stream,
        });
    }
}

/// Options for tests.
#[derive(Default, Clone)]
pub struct TestOptions {
    pub env: Option<LoginEnv>,
    pub timing: Option<Timing>,
    pub idle: Option<Duration>,
}

impl LspService {
    /// `log_dir`: `~/.divider/log/lsp`; `settings_path`: `settings.toml`.
    pub fn new(
        home: PathBuf,
        log_dir: PathBuf,
        settings_path: Option<PathBuf>,
        grants: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    ) -> Arc<LspService> {
        Self::with_options(home, log_dir, settings_path, grants, TestOptions::default())
    }

    pub fn with_options(
        home: PathBuf,
        log_dir: PathBuf,
        settings_path: Option<PathBuf>,
        grants: Box<dyn Fn() -> Vec<String> + Send + Sync>,
        o: TestOptions,
    ) -> Arc<LspService> {
        Arc::new(LspService {
            home,
            log_dir,
            settings_path: Mutex::new(settings_path),
            servers: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            next_stream: AtomicU64::new(1),
            env: tokio::sync::Mutex::new(None),
            discovery: Mutex::new(Discovery::default()),
            conn_streams: Mutex::new(HashMap::new()),
            grants,
            frozen: AtomicBool::new(false),
            test: Mutex::new(o),
        })
    }

    /// Tests of dependent crates: a settings file and test options for the
    /// daemon's service.
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_test_options(&self, settings_path: Option<PathBuf>, o: TestOptions) {
        *self.settings_path.lock().expect("settings") = settings_path;
        *self.test.lock().expect("test") = o;
    }

    fn timing(&self) -> Timing {
        self.test
            .lock()
            .expect("test")
            .timing
            .clone()
            .unwrap_or_default()
    }

    fn settings(&self) -> (LspSettings, Option<SystemTime>) {
        let path = self.settings_path.lock().expect("settings").clone();
        let mtime = path
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        (crate::settings::load_lsp(path.as_deref()), mtime)
    }

    /// The login environment, resolved again when `refresh` and the last
    /// resolution is a minute old.
    async fn login_env(&self, refresh: bool) -> LoginEnv {
        let fixed = self.test.lock().expect("test").env.clone();
        if let Some(e) = fixed {
            return e;
        }
        #[cfg(windows)]
        {
            let _ = refresh;
            env::resolve_windows()
        }
        #[cfg(unix)]
        {
            let mut cached = self.env.lock().await;
            let stale = cached
                .as_ref()
                .is_none_or(|(_, at)| refresh && at.elapsed() >= discover::MISS_RECHECK);
            if stale {
                let e = env::resolve(&env::login_shell(), &self.home, env::SHELL_TIMEOUT).await;
                *cached = Some((e, Instant::now()));
            }
            cached.as_ref().expect("resolved").0.clone()
        }
    }

    fn resolve_path(&self, raw: &str) -> Result<PathBuf, RpcError> {
        fspath::resolve(raw, &self.home, Platform::HOST)
            .map_err(|e| RpcError::new(code::FS_INVALID_PATH, e))
    }

    /// Answers an `lsp.*` request (later, on `out`).
    pub fn request(self: &Arc<Self>, out: &Outbox, id: u64, name: &str, params: Value) {
        let (svc, out, name) = (self.clone(), out.clone(), name.to_owned());
        tokio::spawn(async move {
            let started = Instant::now();
            let r = svc.call(&name, params).await;
            match &r {
                Ok(_) => log!("lsp: {name} ok in {} ms", started.elapsed().as_millis()),
                Err(e) => log!(
                    "lsp: {name} failed in {} ms: code {}",
                    started.elapsed().as_millis(),
                    e.code
                ),
            }
            let r = if svc.frozen.load(Ordering::Acquire) {
                Err(RpcError::new(
                    code::HANDOVER,
                    "the daemon is being replaced; try again",
                ))
            } else {
                r
            };
            crate::server::answer(&out, id, r);
        });
    }

    async fn call(self: &Arc<Self>, name: &str, params: Value) -> Result<Value, RpcError> {
        let params = if params.is_null() { json!({}) } else { params };
        let (settings, mtime) = self.settings();
        let disabled = || {
            Err(RpcError::new(
                code::LSP_DISABLED,
                "Language servers are turned off on this host ([lsp] enabled = false).",
            ))
        };
        match name {
            method::LSP_RESOLVE => {
                if !settings.enabled {
                    return disabled();
                }
                let p: ResolveParams = rpc::params(params)?;
                if p.paths.is_empty() || p.paths.len() > RESOLVE_PATHS_MAX {
                    return Err(invalid(format!("give 1-{RESOLVE_PATHS_MAX} paths")));
                }
                let paths = p
                    .paths
                    .iter()
                    .map(|raw| self.resolve_path(raw))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut items = Vec::with_capacity(paths.len());
                for path in paths {
                    items.push(self.resolve(&path, &settings, mtime).await);
                }
                Ok(json!(ResolveResult { items }))
            }
            method::LSP_LIST => Ok(json!(ListResult {
                servers: self.list()
            })),
            method::LSP_STOP => {
                let p: StopParams = rpc::params(params)?;
                let stopped = match (p.id, p.all) {
                    (_, true) => self.stop_where(|_| true, "stopped by the owner").await,
                    (Some(id), false) => {
                        let n = self
                            .stop_where(|h| h.id == id, "stopped by the owner")
                            .await;
                        if n == 0 {
                            return Err(RpcError::new(
                                code::LSP_NO_SERVER,
                                format!("no language server with id {id}"),
                            ));
                        }
                        n
                    }
                    (None, false) => return Err(invalid("give id or all")),
                };
                Ok(json!(StopResult { stopped }))
            }
            method::LSP_LINES => {
                if !settings.enabled {
                    return disabled();
                }
                let p: LinesParams = rpc::params(params)?;
                if p.locations.is_empty() || p.locations.len() > LINES_MAX {
                    return Err(invalid(format!("give 1-{LINES_MAX} locations")));
                }
                let mut locs = Vec::with_capacity(p.locations.len());
                for l in &p.locations {
                    locs.push((self.resolve_path(&l.path)?, l.line));
                }
                let lines = tokio::task::spawn_blocking(move || read_lines(&locs))
                    .await
                    .map_err(|e| RpcError::new(code::INTERNAL, e.to_string()))?;
                Ok(json!(LinesResult { lines }))
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        }
    }

    /// Discovery for `language`, resolving the login environment again when
    /// a cached miss is due.
    async fn lookup(
        &self,
        language: &str,
        settings: &LspSettings,
        mtime: Option<SystemTime>,
    ) -> Lookup {
        let now = Instant::now();
        let due = self
            .discovery
            .lock()
            .expect("discovery")
            .miss_due(language, now);
        let env = self.login_env(due).await;
        self.discovery
            .lock()
            .expect("discovery")
            .find(language, settings, mtime, env.path(), now)
    }

    async fn resolve(
        &self,
        path: &Path,
        settings: &LspSettings,
        mtime: Option<SystemTime>,
    ) -> Resolved {
        let mut r = Resolved {
            path: fspath::display(path),
            ..Default::default()
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(language) = languages::language_for(&name) else {
            r.reason = Some(Reason::UnknownLanguage);
            return r;
        };
        r.language = Some(language.id.to_owned());
        let markers = |server: &str| {
            discover::candidate(server, settings)
                .map(|c| c.markers)
                .unwrap_or_default()
        };
        let server = match self.lookup(language.id, settings, mtime).await {
            Lookup::Found(f) => {
                r.available = true;
                f.candidate.name
            }
            Lookup::NoServer { first, tried } => {
                r.reason = Some(Reason::NoServer);
                r.tried = tried;
                match first {
                    Some(f) => f,
                    None => return r,
                }
            }
            Lookup::Disabled => {
                r.reason = Some(Reason::Disabled);
                match language.servers.first() {
                    Some(s) => s.to_string(),
                    None => return r,
                }
            }
        };
        r.root = root::root(path, &markers(&server), &self.home).map(|p| fspath::display(&p));
        if r.root.is_none() && r.available {
            r.available = false;
            r.reason = Some(Reason::NoRoot);
        }
        r.server = Some(server);
        r
    }

    pub fn list(&self) -> Vec<divider_proto::lsp::ServerInfo> {
        let handles: Vec<Arc<Handle>> = self
            .servers
            .lock()
            .expect("servers")
            .values()
            .cloned()
            .collect();
        let mut out: Vec<_> = handles.iter().map(|h| h.info()).collect();
        out.sort_by_key(|i| i.id);
        out
    }

    /// Stops (in parallel) and forgets the servers `which` picks.
    async fn stop_where(&self, which: impl Fn(&Handle) -> bool, reason: &'static str) -> u32 {
        let picked: Vec<Arc<Handle>> = {
            let mut m = self.servers.lock().expect("servers");
            let keys: Vec<Key> = m
                .iter()
                .filter(|(_, h)| which(h))
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| m.remove(k)).collect()
        };
        let n = picked.len() as u32;
        let mut set = tokio::task::JoinSet::new();
        for h in picked {
            set.spawn(async move { h.stop(reason, None).await });
        }
        while set.join_next().await.is_some() {}
        n
    }

    /// The handover commit (and daemon exit): every server stops in
    /// parallel; after `HANDOVER_GRACE` the rest are killed and reaped.
    pub async fn stop_all(&self, reason: &'static str) {
        self.frozen.store(true, Ordering::Release);
        let all: Vec<Arc<Handle>> = self
            .servers
            .lock()
            .expect("servers")
            .drain()
            .map(|(_, h)| h)
            .collect();
        let mut set = tokio::task::JoinSet::new();
        for h in all {
            set.spawn(async move { h.stop(reason, Some(HANDOVER_GRACE)).await });
        }
        while set.join_next().await.is_some() {}
    }

    /// The handover did not happen after all (`execv` failed): calls are
    /// answered again; servers start on the next stream.
    pub fn thaw(&self) {
        self.frozen.store(false, Ordering::Release);
    }

    /// The production stream kind `lsp`.
    pub fn opener(self: &Arc<Self>) -> Opener {
        let me = Arc::downgrade(self);
        Arc::new(
            move |params: Value, io: StreamIo| -> crate::streams::Handler {
                match me.upgrade() {
                    Some(svc) => Box::pin(async move { svc.open(params, io).await }),
                    None => Box::pin(async move { io.refuse("the daemon is stopping") }),
                }
            },
        )
    }

    fn log_path(&self, name: &str, root: &str) -> PathBuf {
        let digest = Sha256::digest(root.as_bytes());
        let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        self.log_dir.join(format!("{name}-{hex}.log"))
    }

    /// The server for `(name, root)`: the running one, or a new one.
    fn get_or_start(
        self: &Arc<Self>,
        cand: &discover::Candidate,
        program: PathBuf,
        root: &Path,
        settings: &LspSettings,
        env: &LoginEnv,
    ) -> Result<Arc<Handle>, RpcError> {
        let root_s = fspath::display(root);
        let key = (cand.name.clone(), root_s.clone());
        let mut m = self.servers.lock().expect("servers");
        if let Some(h) = m.get(&key) {
            if h.usable() {
                return Ok(h.clone());
            }
            if let Some(at) = h.failed_at()
                && at.elapsed() < self.timing().failed_retry
            {
                return Err(server::failed_error(h));
            }
            m.remove(&key);
        }
        let max = settings.max_servers.max(1) as usize;
        let running = m.values().filter(|h| h.running()).count();
        if running >= max {
            let evict = m
                .iter()
                .filter(|(_, h)| h.running())
                .filter_map(|(k, h)| h.idle_since().map(|t| (t, k.clone())))
                .min_by_key(|(t, _)| *t)
                .map(|(_, k)| k);
            let Some(k) = evict else {
                return Err(RpcError::new(
                    code::LSP_LIMIT,
                    format!(
                        "{max} language servers are running on this host and all are in use; close some files or raise [lsp] max_servers."
                    ),
                )
                .with_data(json!({"max": max})));
            };
            let old = m.remove(&k).expect("present");
            tokio::spawn(async move { old.stop("evicted for another server", None).await });
        }
        let _ = create_private_dir(&self.log_dir);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let log = Arc::new(server::ServerLog::new(self.log_path(&cand.name, &root_s)));
        let idle = self.test.lock().expect("test").idle;
        let idle = idle.unwrap_or(Duration::from_secs(
            settings.idle_minutes.max(1) as u64 * 60,
        ));
        let spec = Spec {
            id,
            name: cand.name.clone(),
            root: root_s.clone(),
            root_real: mux::real_path(root).unwrap_or_else(|| root_s.clone()),
            program,
            args: cand.command[1..].to_vec(),
            env: env::filter(&env.vars, &(self.grants)()),
            init_options: cand.init_options.clone(),
            settings: cand.settings.clone(),
            languages: discover::languages_of(&cand.name, settings),
            log,
            idle,
            timing: self.timing(),
            platform: host_platform(),
        };
        let weak: Weak<LspService> = Arc::downgrade(self);
        let k = key.clone();
        let on_end = Box::new(move || {
            if let Some(svc) = weak.upgrade() {
                let mut m = svc.servers.lock().expect("servers");
                if m.get(&k)
                    .is_some_and(|h| h.id == id && h.failed_at().is_none())
                {
                    m.remove(&k);
                }
            }
        });
        let h = server::spawn(spec, on_end);
        m.insert(key, h.clone());
        Ok(h)
    }

    /// Checks an `lsp` stream's params in the contract's refusal order and
    /// returns its server.
    async fn admit(
        self: &Arc<Self>,
        params: Value,
        conn: u64,
    ) -> Result<(Arc<Handle>, String, String), RpcError> {
        let p: LspParams =
            serde_json::from_value(params).map_err(|e| invalid(format!("bad lsp params: {e}")))?;
        let (settings, _) = self.settings();
        let cand = discover::candidate(&p.server, &settings)
            .ok_or_else(|| invalid(format!("unknown language server {:?}", p.server)))?;
        let root = self.resolve_path(&p.root)?;
        match std::fs::metadata(&root) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(RpcError::new(
                    code::FS_WRONG_KIND,
                    format!("{} is not a folder", root.display()),
                ));
            }
            Err(e) => return Err(crate::fs::platform::io_error(&e, &root)),
        }
        if !settings.enabled || !cand.enabled {
            return Err(RpcError::new(
                code::LSP_DISABLED,
                format!("{} is turned off on this host.", cand.name),
            )
            .with_data(json!({"server": cand.name})));
        }
        let env = self.login_env(false).await;
        let Some(program) = discover::which_in(&cand.command[0], env.path(), &root) else {
            return Err(RpcError::new(
                code::LSP_NO_SERVER,
                format!(
                    "{} is not installed on this host (looked for {}).",
                    cand.name, cand.command[0]
                ),
            )
            .with_data(json!({"tried": [cand.command[0]]})));
        };
        {
            let mut m = self.conn_streams.lock().expect("conns");
            let n = m.entry(conn).or_default();
            if *n >= LSP_STREAMS_PER_CONN {
                return Err(RpcError::new(
                    code::LSP_LIMIT,
                    format!(
                        "{LSP_STREAMS_PER_CONN} language server streams are open on this connection"
                    ),
                )
                .with_data(json!({"max": LSP_STREAMS_PER_CONN})));
            }
            *n += 1;
        }
        match self.get_or_start(&cand, program, &root, &settings, &env) {
            Ok(h) => Ok((h, cand.name, fspath::display(&root))),
            Err(e) => {
                drop(Slot { svc: self, conn });
                Err(e)
            }
        }
    }

    /// The `lsp` stream handler.
    async fn open(self: Arc<Self>, params: Value, mut io: StreamIo) {
        let conn = io.conn();
        let stream = self.next_stream.fetch_add(1, Ordering::Relaxed);
        let (otx, mut orx) = mpsc::unbounded_channel();
        for attempt in 0..2 {
            let (handle, server, root) = match self.admit(params.clone(), conn).await {
                Ok(x) => x,
                Err(e) => {
                    log!("lsp: stream refused: code {}", e.code);
                    return io.refuse(&close_message(&e));
                }
            };
            let slot = Slot { svc: &self, conn };
            let sent = handle.tx.send(Cmd::Attach {
                stream,
                tx: otx.clone(),
            });
            if sent.is_err() && attempt == 0 {
                // It stopped meanwhile: once more with a new one.
                continue;
            }
            // The server task's sender is the only one left: its end ends `orx`.
            drop(otx);
            io.accept();
            let attached = Attached {
                tx: handle.tx.clone(),
                stream,
            };
            log!("lsp: stream attached to {server} in {root}");
            pump(&handle, stream, &mut orx, &mut io).await;
            drop(attached);
            drop(slot);
            return;
        }
    }
}

/// Moves lines between the client and the server task until either ends.
async fn pump(
    handle: &Handle,
    stream: u64,
    orx: &mut mpsc::UnboundedReceiver<ToStream>,
    io: &mut StreamIo,
) {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        tokio::select! {
            data = io.recv() => match data {
                Some(chunk) => {
                    buf.extend_from_slice(&chunk);
                    let mut start = 0;
                    while let Some(i) = memchr::memchr(b'\n', &buf[start..]) {
                        let line = &buf[start..start + i];
                        start += i + 1;
                        if line.iter().all(u8::is_ascii_whitespace) {
                            continue;
                        }
                        if line.len() > LSP_MESSAGE_MAX {
                            return io.abort(close::ERROR, &close_message(&invalid("message too large")));
                        }
                        let msg: Value = match serde_json::from_slice(line) {
                            Ok(v @ Value::Object(_)) => v,
                            _ => {
                                return io.abort(close::ERROR, &close_message(&invalid("a line is not a JSON object")));
                            }
                        };
                        let _ = handle.tx.send(Cmd::Client { stream, msg, size: line.len() });
                    }
                    buf.drain(..start);
                    if buf.len() > LSP_MESSAGE_MAX {
                        return io.abort(close::ERROR, &close_message(&invalid("message too large")));
                    }
                }
                None => {
                    // The client's END (detach; we answer END) or an abort.
                    if !io.is_aborted() {
                        io.finish();
                    }
                    return;
                }
            },
            out = orx.recv() => match out {
                Some(ToStream::Line(b)) => {
                    if io.send(&b).await.is_err() {
                        return;
                    }
                }
                Some(ToStream::Fail(e)) => {
                    return io.abort(close::ERROR, &close_message(&e));
                }
                Some(ToStream::End) | None => {
                    io.finish();
                    return;
                }
            },
        }
    }
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// One line's text: no line break, ≤ 500 bytes at a UTF-8 boundary + `…`.
fn cut_line(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let s = String::from_utf8_lossy(line);
    if s.len() <= LINE_TEXT_MAX {
        return s.into_owned();
    }
    let mut end = LINE_TEXT_MAX;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// A file's bytes and the start of each line.
struct Indexed {
    bytes: Vec<u8>,
    starts: Vec<usize>,
}

impl Indexed {
    fn new(bytes: Vec<u8>) -> Indexed {
        let mut starts = vec![0];
        starts.extend(memchr::memchr_iter(b'\n', &bytes).map(|i| i + 1));
        // A final newline does not start another line.
        if starts.last() == Some(&bytes.len()) {
            starts.pop();
        }
        Indexed { bytes, starts }
    }

    fn line(&self, n: usize) -> Option<&[u8]> {
        let start = *self.starts.get(n)?;
        let end = self
            .starts
            .get(n + 1)
            .map_or(self.bytes.len(), |next| next - 1);
        let line = &self.bytes[start..end];
        Some(line.strip_suffix(b"\n").unwrap_or(line))
    }
}

/// `lsp.lines`: each file read once, at most 8 MiB in all (later files
/// give `null`).
fn read_lines(locs: &[(PathBuf, u32)]) -> Vec<Option<String>> {
    let mut files: HashMap<&Path, Option<Indexed>> = HashMap::new();
    let mut budget = LINES_READ_BUDGET;
    locs.iter()
        .map(|(path, line)| {
            let content = files.entry(path.as_path()).or_insert_with(|| {
                let size = std::fs::metadata(path).ok().filter(|m| m.is_file())?.len();
                if size > LINES_FILE_MAX {
                    return None;
                }
                if size > budget {
                    budget = 0;
                    return None;
                }
                budget -= size;
                let bytes = std::fs::read(path).ok()?;
                let head = &bytes[..bytes.len().min(8192)];
                (!head.contains(&0)).then(|| Indexed::new(bytes))
            });
            content.as_ref()?.line(*line as usize).map(cut_line)
        })
        .collect()
}

#[cfg(test)]
mod tests;
