//! Keys granted to sessions (spec 010): validated grants in memory only,
//! placeholders, the per-session proxies and the CA, revocation, listings,
//! the host audit log, and the `vault` field of a handover.

pub mod audit;
pub mod ca;
pub mod harden;
pub mod project;
pub mod proxy;
pub mod scrub;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use divider_proto::rpc::{
    AuditEntry, AuditEvent, Grant, GrantMode, GrantRow, KeyBadge, KeySource, RevokedRow, RpcError,
    Secret, VaultRevokeResult, code,
};
use divider_proto::vault::{self as rules, Rejected};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::paths::Paths;
use ca::Ca;
use proxy::Proxy;

/// A key held by sessions of this daemon (data-model.md Grant).
pub struct Granted {
    pub id: u64,
    pub item: String,
    pub version: u32,
    pub name: String,
    pub env: String,
    pub mode: GrantMode,
    /// Canonical host patterns.
    pub hosts: Vec<String>,
    pub methods: Option<Vec<String>>,
    pub header: Option<String>,
    pub project: String,
    pub value: Secret,
    /// Hidden keys only.
    pub placeholder: Option<Secret>,
    pub granted_ms: u64,
    pub uses: AtomicU64,
    pub last_use_ms: AtomicU64,
}

impl Granted {
    /// A successful replacement.
    pub fn used(&self) {
        self.uses.fetch_add(1, Ordering::Relaxed);
        self.last_use_ms.store(crate::now_ms(), Ordering::Relaxed);
    }
}

impl Drop for Granted {
    fn drop(&mut self) {
        harden::unlock(self.value.expose().as_bytes());
    }
}

struct Held {
    grant: Arc<Granted>,
    sessions: BTreeMap<u64, KeySource>,
}

#[derive(Default)]
struct State {
    next: u64,
    /// Bumped on every grant added or dropped (spec 019 redaction set).
    generation: u64,
    grants: BTreeMap<u64, Held>,
}

/// What a new session gets from its grants.
pub struct Attached {
    pub env: Vec<(String, String)>,
    pub keys: Vec<KeyBadge>,
}

pub struct Vault {
    host: String,
    /// Ends the CA's subject (stable across handovers).
    lineage: String,
    run_dir: PathBuf,
    audit: audit::Log,
    ca: Mutex<Option<Arc<Ca>>>,
    state: Mutex<State>,
    proxies: Mutex<BTreeMap<u64, Arc<Proxy>>>,
    /// Upstream trust roots (the host's, without Divider CAs), loaded on
    /// first use; tests replace them.
    client_config: Mutex<Option<Arc<rustls::ClientConfig>>>,
    /// Test override of name resolution for CONNECT targets.
    resolve: Mutex<HashMap<String, SocketAddr>>,
    last_limit_audit: AtomicU64,
}

/// A grant refused at `session.create`: names the item and the reason only.
fn rejected(r: Rejected) -> RpcError {
    RpcError {
        code: code::KEY_REJECTED,
        message: format!("a key was refused: {}", r.reason),
        data: Some(json!({ "item": r.item, "reason": r.reason })),
    }
}

impl Vault {
    pub fn new(paths: &Paths, lineage: &str) -> Arc<Vault> {
        Arc::new(Vault {
            host: hostname(),
            lineage: lineage.to_owned(),
            run_dir: paths.root.join("run").join("vault"),
            audit: audit::Log::new(paths.state.join("vault-audit.jsonl")),
            ca: Mutex::new(None),
            state: Mutex::new(State {
                next: 1,
                ..State::default()
            }),
            proxies: Mutex::new(BTreeMap::new()),
            client_config: Mutex::new(None),
            resolve: Mutex::new(HashMap::new()),
            last_limit_audit: AtomicU64::new(0),
        })
    }

    /// Tests: upstream roots and name overrides for the proxy.
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_test_network(
        &self,
        roots: rustls::RootCertStore,
        resolve: HashMap<String, SocketAddr>,
    ) {
        *self.client_config.lock().expect("config") = Some(client_config(roots));
        *self.resolve.lock().expect("resolve") = resolve;
    }

    pub fn audit_log(&self) -> &audit::Log {
        &self.audit
    }

    /// Whether any grant is live.
    pub fn has_live(&self) -> bool {
        !self.state.lock().expect("vault").grants.is_empty()
    }

    /// The env-mode values held by any session, with the key's display name,
    /// and the generation they belong to (spec 019 redaction, contract V1).
    pub fn env_values(&self) -> (u64, Vec<(String, Secret)>) {
        let state = self.state.lock().expect("vault");
        let values = state
            .grants
            .values()
            .filter(|h| h.grant.mode == GrantMode::Env)
            .map(|h| (h.grant.name.clone(), h.grant.value.clone()))
            .collect();
        (state.generation, values)
    }

    /// The current grant generation (cheap check before `env_values`).
    pub fn generation(&self) -> u64 {
        self.state.lock().expect("vault").generation
    }

    /// The hidden grants of `session` (the parent's, for a helper).
    pub fn hidden_for(&self, session: u64) -> Vec<Arc<Granted>> {
        self.state
            .lock()
            .expect("vault")
            .grants
            .values()
            .filter(|h| h.grant.mode == GrantMode::Hidden && h.sessions.contains_key(&session))
            .map(|h| h.grant.clone())
            .collect()
    }

    /// The keys `session` holds, for `SessionInfo.keys`.
    pub fn keys_of(&self, session: u64) -> Vec<KeyBadge> {
        let state = self.state.lock().expect("vault");
        state
            .grants
            .values()
            .filter_map(|h| {
                h.sessions.get(&session).map(|source| KeyBadge {
                    name: h.grant.name.clone(),
                    env: h.grant.env.clone(),
                    mode: h.grant.mode,
                    source: *source,
                })
            })
            .collect()
    }

    /// Steps 2–5 of contracts/rpc.md `session.create` for new session
    /// `session` in `project`: validates `grants`, checks their project,
    /// adds the parent's hidden grants (`parent`, same project), creates
    /// placeholders, the proxy and the CA. On error nothing is retained.
    /// The proxy serves once [`Vault::started`] confirms the spawn.
    pub fn attach(
        self: &Arc<Self>,
        session: u64,
        project: &str,
        grants: Vec<Grant>,
        parent: Option<u64>,
    ) -> Result<Option<Attached>, RpcError> {
        let inherited: Vec<Arc<Granted>> = parent
            .map(|p| self.hidden_for(p))
            .unwrap_or_default()
            .into_iter()
            .filter(|g| project::matches(project, &g.project))
            .collect();
        if grants.is_empty() && inherited.is_empty() {
            return Ok(None);
        }
        let taken: Vec<&str> = inherited.iter().map(|g| g.env.as_str()).collect();
        rules::check_grants(&grants, &taken).map_err(rejected)?;
        for g in &grants {
            if !project::matches(project, &g.project) {
                return Err(RpcError {
                    code: code::KEY_PROJECT_MISMATCH,
                    message: format!(
                        "key {:?} belongs to {}, not to this session's project {project}",
                        g.name, g.project
                    ),
                    data: Some(json!({ "item": g.item })),
                });
            }
        }
        let needs_proxy =
            !inherited.is_empty() || grants.iter().any(|g| g.mode == GrantMode::Hidden);
        let mut env = Vec::new();
        let proxy = if needs_proxy {
            let ca = self.ca().map_err(|e| {
                RpcError::new(
                    code::INTERNAL,
                    format!("cannot create the key proxy CA: {e}"),
                )
            })?;
            let proxy = Proxy::bind(self, session).map_err(|e| {
                RpcError::new(code::INTERNAL, format!("cannot start the key proxy: {e}"))
            })?;
            env.extend(proxy_env(proxy.port, &ca, &self.run_dir));
            Some(proxy)
        } else {
            None
        };
        let now = crate::now_ms();
        let mut state = self.state.lock().expect("vault");
        for g in grants {
            let id = state.next;
            state.next += 1;
            let placeholder = (g.mode == GrantMode::Hidden).then(|| placeholder(g.value.expose()));
            let value_or_ph = placeholder.as_ref().unwrap_or(&g.value).expose().to_owned();
            env.push((g.env.clone(), value_or_ph));
            let hosts = g
                .hosts
                .iter()
                .map(|h| rules::normalize_host(h).expect("validated"))
                .collect();
            let granted = Granted {
                id,
                item: g.item.clone(),
                version: g.version,
                name: g.name.clone(),
                env: g.env.clone(),
                mode: g.mode,
                hosts,
                methods: g.methods.clone(),
                header: g.header.clone(),
                project: g.project.clone(),
                value: g.value.clone(),
                placeholder,
                granted_ms: now,
                uses: AtomicU64::new(0),
                last_use_ms: AtomicU64::new(0),
            };
            harden::lock(granted.value.expose().as_bytes());
            state.generation += 1;
            state.grants.insert(
                id,
                Held {
                    grant: Arc::new(granted),
                    sessions: BTreeMap::from([(session, KeySource::Owner)]),
                },
            );
        }
        for g in &inherited {
            if let Some(h) = state.grants.get_mut(&g.id) {
                h.sessions.insert(session, KeySource::Inherited);
                let ph = g.placeholder.as_ref().expect("hidden").expose().to_owned();
                env.push((g.env.clone(), ph));
            }
        }
        drop(state);
        if let Some(p) = proxy {
            self.proxies.lock().expect("proxies").insert(session, p);
        }
        Ok(Some(Attached {
            env,
            keys: self.keys_of(session),
        }))
    }

    /// The session's program started: serve its proxy, audit the grants.
    pub fn started(&self, session: u64, project: &str) {
        if let Some(p) = self.proxies.lock().expect("proxies").get(&session)
            && let Err(e) = p.start()
        {
            crate::log!("key proxy of session {session}: {e}");
        }
        let state = self.state.lock().expect("vault");
        for h in state.grants.values() {
            if let Some(source) = h.sessions.get(&session) {
                let event = match source {
                    KeySource::Owner => AuditEvent::Grant,
                    KeySource::Inherited => AuditEvent::Inherit,
                };
                let mut e = self.entry(event, session, &h.grant);
                e.project = Some(project.to_owned());
                self.audit.append(&e);
            }
        }
    }

    /// The session ended (or never started): its proxy closes, grants no
    /// other session shares are dropped (values wiped).
    pub fn session_ended(&self, session: u64, audit: bool) {
        if let Some(p) = self.proxies.lock().expect("proxies").remove(&session) {
            p.stop();
        }
        let mut state = self.state.lock().expect("vault");
        let mut gone = Vec::new();
        for (id, h) in state.grants.iter_mut() {
            if h.sessions.remove(&session).is_some() {
                if audit {
                    self.audit
                        .append(&self.entry(AuditEvent::End, session, &h.grant));
                }
                if h.sessions.is_empty() {
                    gone.push(*id);
                }
            }
        }
        for id in gone {
            state.grants.remove(&id);
            state.generation += 1;
        }
    }

    /// `vault.grants`: one row per (session, grant).
    pub fn rows(&self, session: Option<u64>) -> Vec<GrantRow> {
        let state = self.state.lock().expect("vault");
        let mut rows = Vec::new();
        for h in state.grants.values() {
            for (&s, &source) in &h.sessions {
                if session.is_some_and(|only| only != s) {
                    continue;
                }
                let g = &h.grant;
                rows.push(GrantRow {
                    session: s,
                    item: g.item.clone(),
                    version: g.version,
                    name: g.name.clone(),
                    env: g.env.clone(),
                    mode: g.mode,
                    source,
                    hosts: g.hosts.clone(),
                    methods: g.methods.clone(),
                    header: g.header.clone(),
                    project: g.project.clone(),
                    granted_ms: g.granted_ms,
                    uses: g.uses.load(Ordering::Relaxed),
                    last_use_ms: g.last_use_ms.load(Ordering::Relaxed),
                    shared_with: h.sessions.keys().copied().filter(|o| *o != s).collect(),
                    instance: None,
                });
            }
        }
        rows.sort_by_key(|r| (r.session, r.name.clone()));
        rows
    }

    /// `vault.revoke`: the selected grants leave every session sharing
    /// them; returns the result and the sessions whose keys changed.
    pub fn revoke(
        &self,
        session: Option<u64>,
        item: Option<&str>,
    ) -> Result<(VaultRevokeResult, Vec<u64>), RpcError> {
        if session.is_none() && item.is_none() {
            return Err(RpcError::new(code::INVALID_PARAMS, "give session or item"));
        }
        let mut state = self.state.lock().expect("vault");
        let chosen: Vec<u64> = state
            .grants
            .iter()
            .filter(|(_, h)| {
                session.is_none_or(|s| h.sessions.contains_key(&s))
                    && item.is_none_or(|i| h.grant.item == i)
            })
            .map(|(id, _)| *id)
            .collect();
        if chosen.is_empty() {
            return Err(RpcError::new(
                code::NO_SUCH_GRANT,
                "no live grant matches".to_owned(),
            ));
        }
        let mut result = VaultRevokeResult::default();
        let mut touched = Vec::new();
        for id in chosen {
            let h = state.grants.remove(&id).expect("chosen");
            state.generation += 1;
            for &s in h.sessions.keys() {
                self.audit
                    .append(&self.entry(AuditEvent::Revoke, s, &h.grant));
                result.revoked.push(RevokedRow {
                    session: s,
                    name: h.grant.name.clone(),
                    mode: h.grant.mode,
                });
                touched.push(s);
            }
            if h.grant.mode == GrantMode::Env && !result.exposed.contains(&h.grant.name) {
                result.exposed.push(h.grant.name.clone());
            }
        }
        touched.sort();
        touched.dedup();
        Ok((result, touched))
    }

    /// A handover refused because keys are live.
    pub fn audit_veto(&self, reason: String) {
        let mut e = AuditEntry::new(AuditEvent::Veto, &self.host);
        e.reason = Some(reason);
        self.audit.append(&e);
    }

    fn entry(&self, event: AuditEvent, session: u64, g: &Granted) -> AuditEntry {
        let mut e = AuditEntry::new(event, &self.host);
        e.session = Some(session);
        e.project = Some(g.project.clone());
        e.key = Some(g.name.clone());
        e.mode = Some(g.mode);
        e
    }

    /// A proxy `use` or `refuse` entry.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn audit_proxy(
        &self,
        event: AuditEvent,
        session: u64,
        grant: Option<&Arc<Granted>>,
        domain: &str,
        method: &str,
        status: Option<u16>,
        reason: Option<&str>,
        scrub_skipped: bool,
    ) {
        let mut e = match grant {
            Some(g) => self.entry(event, session, g),
            None => {
                let mut e = AuditEntry::new(event, &self.host);
                e.session = Some(session);
                e
            }
        };
        e.domain = Some(domain.to_owned());
        e.method = Some(method.to_owned());
        e.status = status;
        e.reason = reason.map(str::to_owned);
        e.scrub = scrub_skipped.then(|| "skipped".to_owned());
        self.audit.append(&e);
    }

    /// The 257th connection was refused; audited at most once a minute.
    pub(crate) fn refuse_limit(&self, session: u64) {
        let now = crate::now_ms();
        let last = self.last_limit_audit.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 60_000
            && self
                .last_limit_audit
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let mut e = AuditEntry::new(AuditEvent::Refuse, &self.host);
            e.session = Some(session);
            e.reason = Some("limit".into());
            self.audit.append(&e);
        }
    }

    /// The CA, created (with its public files) on first use.
    fn ca(&self) -> io::Result<Arc<Ca>> {
        let mut ca = self.ca.lock().expect("ca");
        if let Some(ca) = &*ca {
            ca.write_files(&self.run_dir)?;
            return Ok(ca.clone());
        }
        let new = Arc::new(Ca::generate(&self.lineage)?);
        new.write_files(&self.run_dir)?;
        *ca = Some(new.clone());
        Ok(new)
    }

    /// The daemon is exiting (not handing over): its CA's public files go;
    /// other daemons' files stay.
    pub fn remove_files(&self) {
        if let Some(ca) = &*self.ca.lock().expect("ca") {
            let _ = std::fs::remove_file(ca.ca_file(&self.run_dir));
            let _ = std::fs::remove_file(ca.bundle_file(&self.run_dir));
        }
    }

    pub(crate) fn server_config(&self, host: &str) -> io::Result<Arc<rustls::ServerConfig>> {
        self.ca()?.server_config(host)
    }

    pub(crate) fn client_config(&self) -> Arc<rustls::ClientConfig> {
        let mut c = self.client_config.lock().expect("config");
        c.get_or_insert_with(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.add_parsable_certificates(ca::host_roots());
            client_config(roots)
        })
        .clone()
    }

    pub(crate) async fn connect_upstream(
        &self,
        host: &str,
        port: u16,
    ) -> io::Result<tokio::net::TcpStream> {
        let overrides = self.resolve.lock().expect("resolve").clone();
        proxy::connect(&overrides, host, port).await
    }
}

/// Upstream TLS settings: verified against `roots` (never a Divider CA),
/// ALPN `http/1.1`.
fn client_config(mut roots: rustls::RootCertStore) -> Arc<rustls::ClientConfig> {
    roots
        .roots
        .retain(|r| !ca::is_divider_ca(r.subject.as_ref()));
    let mut c = rustls::ClientConfig::builder_with_provider(ca::provider())
        .with_safe_default_protocol_versions()
        .expect("ring supports the default versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(c)
}

/// The proxy and trust variables of contracts/proxy.md.
fn proxy_env(port: u16, ca: &Ca, dir: &std::path::Path) -> Vec<(String, String)> {
    let url = format!("http://127.0.0.1:{port}");
    let bundle = ca.bundle_file(dir).to_string_lossy().into_owned();
    let ca_only = ca.ca_file(dir).to_string_lossy().into_owned();
    let mut env = vec![
        ("HTTPS_PROXY".to_owned(), url.clone()),
        ("https_proxy".to_owned(), url),
        ("NO_PROXY".to_owned(), "localhost,127.0.0.1,::1".to_owned()),
        ("no_proxy".to_owned(), "localhost,127.0.0.1,::1".to_owned()),
        ("NODE_USE_ENV_PROXY".to_owned(), "1".to_owned()),
    ];
    for var in [
        "SSL_CERT_FILE",
        "CURL_CA_BUNDLE",
        "REQUESTS_CA_BUNDLE",
        "GIT_SSL_CAINFO",
        "CARGO_HTTP_CAINFO",
        "PIP_CERT",
        "AWS_CA_BUNDLE",
    ] {
        env.push((var.to_owned(), bundle.clone()));
    }
    for var in ["NODE_EXTRA_CA_CERTS", "DENO_CERT"] {
        env.push((var.to_owned(), ca_only.clone()));
    }
    env
}

const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// A placeholder for `value` (research R5): the value's prefix up to its
/// last `-`/`_` within the first 12 characters, then base62 from the OS
/// random source to the value's length, at least 32 random characters.
pub fn placeholder(value: &str) -> Secret {
    let head: String = value.chars().take(12).collect();
    let prefix = match head.rfind(['-', '_']) {
        Some(i) => &head[..=i],
        None => "",
    };
    let random = value.len().saturating_sub(prefix.len()).max(32);
    let mut out = String::with_capacity(prefix.len() + random);
    out.push_str(prefix);
    let mut buf = [0u8; 64];
    while out.len() < prefix.len() + random {
        getrandom::getrandom(&mut buf).expect("OS random source");
        for b in buf {
            // Rejection sampling keeps the distribution uniform.
            if b < 248 && out.len() < prefix.len() + random {
                out.push(BASE62[(b % 62) as usize] as char);
            }
        }
    }
    Secret::new(out)
}

/// This machine's name (`gethostname`, `COMPUTERNAME` on Windows).
pub fn hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            return String::from_utf8_lossy(&buf[..end]).into_owned();
        }
        String::new()
    }
    #[cfg(not(unix))]
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

// ---- Handover (contracts/handover.md, header field `vault` format 1) ----

/// Format of the handover field this build writes and reads.
pub const HANDOVER_FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
pub struct HandedCa {
    pub key_der: Secret,
    pub cert_der: String,
}

impl std::fmt::Debug for HandedCa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HandedCa(***)")
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HandedGrant {
    pub id: u64,
    pub item: String,
    pub version: u32,
    pub name: String,
    pub env: String,
    pub mode: GrantMode,
    pub value: Secret,
    pub placeholder: Option<Secret>,
    pub project: String,
    pub hosts: Vec<String>,
    pub methods: Option<Vec<String>>,
    pub header: Option<String>,
    pub sessions: BTreeMap<String, KeySource>,
    pub uses: u64,
    pub last_use_ms: u64,
    pub granted_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedProxy {
    pub session: u64,
    pub listener_fd: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedTunnel {
    pub session: u64,
    pub client_fd: i64,
    pub upstream_fd: i64,
    #[serde(default)]
    pub client_eof: bool,
    #[serde(default)]
    pub upstream_eof: bool,
}

/// The `vault` field of the handover header.
#[derive(Debug, Serialize, Deserialize)]
pub struct Handed {
    pub format: u32,
    pub ca: Option<HandedCa>,
    pub grants: Vec<HandedGrant>,
    pub proxies: Vec<HandedProxy>,
    pub tunnels: Vec<HandedTunnel>,
}

impl Handed {
    /// Descriptors the new build inherits.
    pub fn fds(&self) -> Vec<i64> {
        let mut fds: Vec<i64> = self.proxies.iter().map(|p| p.listener_fd).collect();
        for t in &self.tunnels {
            fds.extend([t.client_fd, t.upstream_fd]);
        }
        fds
    }

    /// Everything the new build will rely on, except taking the fds
    /// (009's checker does not inherit them): format, CA, grants, fds.
    pub fn check(&self, lineage: &str) -> Result<(), String> {
        if self.format != HANDOVER_FORMAT {
            return Err(format!(
                "vault format {}, this build reads {HANDOVER_FORMAT}",
                self.format
            ));
        }
        if let Some(ca) = &self.ca {
            decode_ca(lineage, ca).map_err(|e| format!("vault CA: {e}"))?;
        }
        for g in &self.grants {
            let grant = Grant {
                item: g.item.clone(),
                version: g.version,
                name: g.name.clone(),
                env: g.env.clone(),
                mode: g.mode,
                value: g.value.clone(),
                project: g.project.clone(),
                hosts: g.hosts.clone(),
                methods: g.methods.clone(),
                header: g.header.clone(),
            };
            rules::check_grant(&grant)
                .map_err(|r| format!("vault grant {}: {}", g.id, r.reason))?;
            if (g.mode == GrantMode::Hidden) != g.placeholder.is_some() || g.sessions.is_empty() {
                return Err(format!("vault grant {}: inconsistent", g.id));
            }
            for s in g.sessions.keys() {
                s.parse::<u64>()
                    .map_err(|_| format!("vault grant {}: session {s:?}", g.id))?;
            }
        }
        let fds = self.fds();
        let mut sorted = fds.clone();
        sorted.sort();
        sorted.dedup();
        if sorted.len() != fds.len() || fds.iter().any(|fd| *fd < 0 || *fd > i32::MAX as i64) {
            return Err("vault descriptors are not distinct".into());
        }
        if !self.grants.is_empty()
            && self.ca.is_none()
            && self.grants.iter().any(|g| g.mode == GrantMode::Hidden)
        {
            return Err("vault hidden grants without a CA".into());
        }
        Ok(())
    }
}

fn decode_ca(lineage: &str, ca: &HandedCa) -> io::Result<Ca> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let key = b64
        .decode(ca.key_der.expose())
        .map_err(|_| io::Error::other("bad key"))?;
    let cert = b64
        .decode(&ca.cert_der)
        .map_err(|_| io::Error::other("bad certificate"))?;
    Ca::from_der(lineage, key, cert)
}

impl Vault {
    /// Handover prepare (009 step 6.1): every proxy drains.
    pub async fn drain(&self) -> Result<(), String> {
        let proxies: Vec<Arc<Proxy>> = self
            .proxies
            .lock()
            .expect("proxies")
            .values()
            .cloned()
            .collect();
        for p in proxies {
            p.drain().await?;
        }
        Ok(())
    }

    /// Handover aborted (or the exec failed): serve again.
    pub fn resume(&self) {
        for p in self.proxies.lock().expect("proxies").values() {
            if let Err(e) = p.start() {
                crate::log!("key proxy of session {}: {e}", p.session);
            }
        }
    }

    /// The header field, after [`Vault::drain`]; `None` without grants or CA.
    pub fn handed(&self) -> Option<Handed> {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        let ca = self.ca.lock().expect("ca").clone();
        let state = self.state.lock().expect("vault");
        if state.grants.is_empty() && ca.is_none() {
            return None;
        }
        let grants = state
            .grants
            .values()
            .map(|h| {
                let g = &h.grant;
                HandedGrant {
                    id: g.id,
                    item: g.item.clone(),
                    version: g.version,
                    name: g.name.clone(),
                    env: g.env.clone(),
                    mode: g.mode,
                    value: g.value.clone(),
                    placeholder: g.placeholder.clone(),
                    project: g.project.clone(),
                    hosts: g.hosts.clone(),
                    methods: g.methods.clone(),
                    header: g.header.clone(),
                    sessions: h
                        .sessions
                        .iter()
                        .map(|(s, src)| (s.to_string(), *src))
                        .collect(),
                    uses: g.uses.load(Ordering::Relaxed),
                    last_use_ms: g.last_use_ms.load(Ordering::Relaxed),
                    granted_ms: g.granted_ms,
                }
            })
            .collect();
        drop(state);
        let mut proxies = Vec::new();
        let mut tunnels = Vec::new();
        for p in self.proxies.lock().expect("proxies").values() {
            let (listener, parked) = p.parked_fds();
            if let Some(fd) = listener {
                proxies.push(HandedProxy {
                    session: p.session,
                    listener_fd: fd,
                });
            }
            for (client_fd, upstream_fd, client_eof, upstream_eof) in parked {
                tunnels.push(HandedTunnel {
                    session: p.session,
                    client_fd,
                    upstream_fd,
                    client_eof,
                    upstream_eof,
                });
            }
        }
        Some(Handed {
            format: HANDOVER_FORMAT,
            ca: ca.map(|ca| HandedCa {
                key_der: Secret::new(b64.encode(ca.key_der())),
                cert_der: b64.encode(ca.cert_der()),
            }),
            grants,
            proxies,
            tunnels,
        })
    }

    /// Handover restore (009 step 8, after the sessions): CA, grants,
    /// counters, proxies and tunnels from inherited descriptors, the public
    /// files; audit `handover`. Must run inside the runtime.
    #[cfg(unix)]
    pub fn restore(self: &Arc<Self>, handed: Handed) -> io::Result<()> {
        use std::os::fd::FromRawFd;
        harden::harden();
        if let Some(ca) = &handed.ca {
            let ca = Arc::new(decode_ca(&self.lineage, ca)?);
            if let Err(e) = ca.write_files(&self.run_dir) {
                crate::log!("vault CA files: {e}");
            }
            *self.ca.lock().expect("ca") = Some(ca);
        }
        let count = handed.grants.len();
        {
            let mut state = self.state.lock().expect("vault");
            for g in handed.grants {
                state.next = state.next.max(g.id + 1);
                let sessions = g
                    .sessions
                    .iter()
                    .filter_map(|(s, src)| Some((s.parse().ok()?, *src)))
                    .collect();
                let granted = Granted {
                    id: g.id,
                    item: g.item,
                    version: g.version,
                    name: g.name,
                    env: g.env,
                    mode: g.mode,
                    hosts: g.hosts,
                    methods: g.methods,
                    header: g.header,
                    project: g.project,
                    value: g.value,
                    placeholder: g.placeholder,
                    granted_ms: g.granted_ms,
                    uses: AtomicU64::new(g.uses),
                    last_use_ms: AtomicU64::new(g.last_use_ms),
                };
                harden::lock(granted.value.expose().as_bytes());
                state.generation += 1;
                state.grants.insert(
                    g.id,
                    Held {
                        grant: Arc::new(granted),
                        sessions,
                    },
                );
            }
        }
        let is_socket = |fd: i64| {
            // SAFETY: fstat on a descriptor number with a valid buffer.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            (unsafe { libc::fstat(fd as i32, &mut st) } == 0)
                && (st.st_mode & libc::S_IFMT) == libc::S_IFSOCK
        };
        let mut proxies = BTreeMap::new();
        for p in &handed.proxies {
            if !is_socket(p.listener_fd) {
                crate::log!(
                    "key proxy of session {}: inherited listener is gone",
                    p.session
                );
                continue;
            }
            // SAFETY: inherited through the handover, owned by nobody else.
            let l = unsafe { std::net::TcpListener::from_raw_fd(p.listener_fd as i32) };
            proxies.insert(p.session, Proxy::with_listener(self, p.session, l));
        }
        for t in &handed.tunnels {
            if !is_socket(t.client_fd) || !is_socket(t.upstream_fd) {
                continue;
            }
            // SAFETY: as above.
            let (client, upstream) = unsafe {
                (
                    std::net::TcpStream::from_raw_fd(t.client_fd as i32),
                    std::net::TcpStream::from_raw_fd(t.upstream_fd as i32),
                )
            };
            let Some(proxy) = proxies.get(&t.session) else {
                continue;
            };
            proxy.resume_tunnel(proxy::Parked {
                client,
                upstream,
                client_eof: t.client_eof,
                upstream_eof: t.upstream_eof,
            })?;
        }
        for p in proxies.values() {
            p.start()?;
        }
        *self.proxies.lock().expect("proxies") = proxies;
        let mut e = AuditEntry::new(AuditEvent::Handover, &self.host);
        e.count = Some(count as u32);
        self.audit.append(&e);
        Ok(())
    }
}
