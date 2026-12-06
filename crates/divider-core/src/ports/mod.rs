//! Ports on the daemon's host (spec 018 contracts/detection.md,
//! protocol.md): the listener table built from platform scans and URL
//! hints, eligibility, subscriptions (`ports.*`), polling only while
//! watched, the `port.connect` stream kind and the handover state.

pub mod attribution;
pub mod connect;
pub mod scan;
#[cfg(test)]
mod tests;
pub mod url;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_proto::Priority;
use divider_proto::ports::{
    Attribution, PortInfo, PortState, PortsChanged, PortsRemoved, PortsSnapshot, reason,
};
use divider_proto::rpc::{self, Message, RpcError, code, method};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::{Outbox, log};
use attribution::Ctx;
use scan::{Socket, Source};

/// An announced port without a listener disappears after this.
const ANNOUNCED_FOR_MS: u64 = 60_000;
/// A session's listener is eligible once this old.
const NEW_FOR_MS: u64 = 2_000;
/// URL hints kept per session.
const MAX_HINTS: usize = 16;
/// Ports kept in the table.
const MAX_PORTS: usize = 4_096;
/// New sockets attributed per scan.
const MAX_ATTRIBUTED: usize = 64;
/// A scan slower than this doubles the interval.
const SLOW_SCAN: Duration = Duration::from_millis(50);
const MAX_INTERVAL: Duration = Duration::from_secs(5);
/// At most one extra scan per this, on new hints.
const HINT_SCAN_GAP: Duration = Duration::from_millis(250);

/// Who owns a listening socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// Not attributed yet (more than 64 new sockets in one scan).
    Pending,
    Session(u64),
    /// The owner's process outside Divider sessions.
    Outside,
    /// Another user's, or not inspectable.
    Foreign,
    /// The daemon itself (spec 010 key proxies): never listed.
    Daemon,
}

/// One listening socket in the table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listener {
    pub id: u64,
    pub address: IpAddr,
    pub port: u16,
    pub uid: Option<u32>,
    pub pid: Option<u32>,
    pub process: Option<String>,
    pub owner: Owner,
    pub first_seen_ms: u64,
}

impl Listener {
    fn from_socket(s: Socket, now: u64) -> Listener {
        Listener {
            id: s.id,
            address: s.address,
            port: s.port,
            uid: s.uid,
            pid: s.pid,
            process: s.process,
            owner: Owner::Pending,
            first_seen_ms: now,
        }
    }
}

/// A URL a session printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UrlHint {
    pub port: u16,
    pub url: String,
    pub at_ms: u64,
}

/// The table in the handover state (`Header.ports`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handed {
    #[serde(default)]
    pub listeners: Vec<Listener>,
    #[serde(default)]
    pub hints: Vec<HandedHint>,
    #[serde(default)]
    pub announced: Vec<HandedAnnounced>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedHint {
    pub session: u64,
    pub hint: UrlHint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedAnnounced {
    pub port: u16,
    pub announced_at: u64,
    pub last_ms: u64,
}

#[derive(Default)]
struct Inner {
    listeners: HashMap<u64, Listener>,
    hints: BTreeMap<u64, Vec<UrlHint>>,
    /// Port → (first hint, latest hint) while nothing listens.
    announced: HashMap<u16, (u64, u64)>,
    /// What subscribers were last told.
    published: BTreeMap<u16, PortInfo>,
    published_error: Option<String>,
    subs: Vec<(u64, Outbox)>,
    polling: bool,
    interval: Duration,
    last_error: Option<String>,
    logged_error: Option<String>,
    scanned_at: Option<Instant>,
    cap_logged: bool,
}

/// The host's ports, one per daemon.
pub struct Ports {
    inner: Mutex<Inner>,
    source: Mutex<Box<dyn Source>>,
    ctx: Box<dyn Fn() -> Ctx + Send + Sync>,
    names: url::HostNames,
    base: Duration,
    ephemeral: (u16, u16),
    /// A new hint: scan soon.
    wake: Notify,
    /// Open `port.connect` streams per connection.
    streams: Mutex<HashMap<u64, usize>>,
    /// Ports of the daemon's own static servers (spec 022 research R17):
    /// dialled at 127.0.0.1 although Divider listens on them.
    served: Mutex<std::collections::HashSet<u16>>,
}

/// Milliseconds since the epoch (the table's clock).
fn now() -> u64 {
    crate::now_ms()
}

impl Ports {
    pub fn new(
        source: Box<dyn Source>,
        ctx: Box<dyn Fn() -> Ctx + Send + Sync>,
        hostname: &str,
    ) -> Arc<Ports> {
        let base = source.interval();
        let ephemeral = source.ephemeral();
        Arc::new(Ports {
            inner: Mutex::new(Inner {
                interval: base,
                ..Inner::default()
            }),
            source: Mutex::new(source),
            ctx,
            names: url::HostNames::new(hostname),
            base,
            ephemeral,
            wake: Notify::new(),
            streams: Mutex::new(HashMap::new()),
            served: Mutex::new(std::collections::HashSet::new()),
        })
    }

    pub fn names(&self) -> &url::HostNames {
        &self.names
    }

    /// `port.connect` may dial `port` (a static server of this daemon)
    /// while `on`.
    pub fn set_served(&self, port: u16, on: bool) {
        let mut s = self.served.lock().expect("served");
        if on {
            s.insert(port);
        } else {
            s.remove(&port);
        }
    }

    pub(crate) fn is_served(&self, port: u16) -> bool {
        self.served.lock().expect("served").contains(&port)
    }

    /// Replaces the source (tests); the next scan uses it.
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_source(&self, source: Box<dyn Source>) {
        *self.source.lock().expect("source") = source;
        self.inner.lock().expect("ports").scanned_at = None;
    }

    /// A URL printed by `session` (the session's owner thread).
    pub fn hint(&self, session: u64, port: u16, url: String) {
        let at = now();
        let mut g = self.inner.lock().expect("ports");
        let list = g.hints.entry(session).or_default();
        list.retain(|h| h.port != port);
        if list.len() >= MAX_HINTS {
            list.remove(0);
        }
        list.push(UrlHint {
            port,
            url,
            at_ms: at,
        });
        let listening = g
            .listeners
            .values()
            .any(|l| l.port == port && l.owner != Owner::Daemon);
        if !listening {
            g.announced
                .entry(port)
                .and_modify(|a| a.1 = at)
                .or_insert((at, at));
        }
        drop(g);
        self.wake.notify_one();
    }

    /// A session was removed: its hints go.
    pub fn session_removed(&self, session: u64) {
        self.inner.lock().expect("ports").hints.remove(&session);
    }

    /// One scan: new sockets attributed, the table updated, changes
    /// published. Blocking (file system, process table).
    pub fn tick(&self, now_ms: u64) {
        let ctx = (self.ctx)();
        let mut source = self.source.lock().expect("source");
        let started = Instant::now();
        let scanned = source.scan();
        let mut batch: Vec<Listener> = Vec::new();
        let mut g = self.inner.lock().expect("ports");
        match scanned {
            Ok(sockets) => {
                let seen: HashSet<u64> = sockets.iter().map(|s| s.id).collect();
                g.listeners.retain(|id, _| seen.contains(id));
                let mut ports: HashSet<u16> = g.listeners.values().map(|l| l.port).collect();
                for s in sockets {
                    match g.listeners.get(&s.id) {
                        Some(l) if l.owner != Owner::Pending => {}
                        Some(l) => batch.push(l.clone()),
                        None => {
                            if ports.len() >= MAX_PORTS && !ports.contains(&s.port) {
                                if !std::mem::replace(&mut g.cap_logged, true) {
                                    log!(
                                        "more than {MAX_PORTS} listening ports; the rest are ignored"
                                    );
                                }
                                continue;
                            }
                            ports.insert(s.port);
                            batch.push(Listener::from_socket(s, now_ms));
                        }
                    }
                }
                g.last_error = None;
                g.logged_error = None;
            }
            Err(e) => {
                let e = e.to_string();
                if g.logged_error.as_deref() != Some(&e) {
                    log!("ports cannot be listed: {e}");
                    g.logged_error = Some(e.clone());
                }
                g.last_error = Some(e);
            }
        }
        if !batch.is_empty() {
            // Attribution reads other processes: not under the table's lock.
            drop(g);
            let n = batch.len().min(MAX_ATTRIBUTED);
            source.attribute(&mut batch[..n], &ctx);
            g = self.inner.lock().expect("ports");
            for l in batch {
                g.listeners.insert(l.id, l);
            }
        }
        drop(source);
        let elapsed = started.elapsed();
        g.interval = if elapsed > SLOW_SCAN {
            (g.interval * 2).min(MAX_INTERVAL)
        } else if g.interval > self.base {
            (g.interval / 2).max(self.base)
        } else {
            self.base
        };
        g.scanned_at = Some(Instant::now());
        let listening: HashSet<u16> = g
            .listeners
            .values()
            .filter(|l| l.owner != Owner::Daemon)
            .map(|l| l.port)
            .collect();
        g.announced.retain(|p, _| !listening.contains(p));
        self.publish(&mut g, &ctx, now_ms);
    }

    /// Sends what changed since the last publication.
    fn publish(&self, g: &mut Inner, ctx: &Ctx, now_ms: u64) {
        g.announced
            .retain(|_, (_, last)| now_ms.saturating_sub(*last) < ANNOUNCED_FOR_MS);
        let fresh = derive(g, ctx, now_ms, self.ephemeral);
        let mut frames = Vec::new();
        if g.last_error != g.published_error {
            g.published_error = g.last_error.clone();
            frames.extend(snapshot_frame(&fresh, &g.last_error));
        } else {
            for (port, info) in &fresh {
                if g.published.get(port) != Some(info) {
                    frames.extend(notification(
                        method::PORTS_CHANGED,
                        &PortsChanged { port: info.clone() },
                    ));
                }
            }
            for port in g.published.keys().filter(|p| !fresh.contains_key(p)) {
                frames.extend(notification(
                    method::PORTS_REMOVED,
                    &PortsRemoved { port: *port },
                ));
            }
        }
        g.published = fresh;
        if !frames.is_empty() {
            g.subs.retain(|(_, out)| {
                frames
                    .iter()
                    .all(|f| out.send((Priority::Control, f.clone())).is_ok())
            });
        }
    }

    fn stale(&self, max: Duration) -> bool {
        self.inner
            .lock()
            .expect("ports")
            .scanned_at
            .is_none_or(|t| t.elapsed() >= max)
    }

    /// Scans now (on a blocking thread) when the last scan is older than `max`.
    async fn refresh(self: &Arc<Self>, max: Duration) {
        if self.stale(max) {
            let me = self.clone();
            let _ = tokio::task::spawn_blocking(move || me.tick(now())).await;
        }
    }

    /// `ports.list`.
    pub async fn list(self: &Arc<Self>, all: bool) -> Result<Vec<PortInfo>, RpcError> {
        let polling = self.inner.lock().expect("ports").polling;
        self.refresh(if polling { MAX_INTERVAL } else { self.base / 2 })
            .await;
        let g = self.inner.lock().expect("ports");
        if let Some(e) = &g.last_error
            && g.published.is_empty()
        {
            return Err(RpcError::new(code::PORT_SCAN_FAILED, e.clone()));
        }
        Ok(g.published
            .values()
            .filter(|p| all || p.session.is_some())
            .cloned()
            .collect())
    }

    /// `ports.subscribe`: a snapshot from a fresh scan is queued, then the
    /// connection gets the changes; the poller runs while anyone watches.
    pub async fn subscribe(self: &Arc<Self>, conn: u64, out: &Outbox) {
        self.refresh(self.base).await;
        let ctx = (self.ctx)();
        let mut g = self.inner.lock().expect("ports");
        self.publish(&mut g, &ctx, now());
        if let Some(f) = snapshot_frame(&g.published, &g.last_error) {
            let _ = out.send((Priority::Control, f));
        }
        g.subs.retain(|(c, _)| *c != conn);
        g.subs.push((conn, out.clone()));
        if !std::mem::replace(&mut g.polling, true) {
            tokio::spawn(self.clone().poll());
        }
    }

    /// `ports.unsubscribe`, or the connection ended.
    pub fn unsubscribe(&self, conn: u64) {
        self.inner
            .lock()
            .expect("ports")
            .subs
            .retain(|(c, _)| *c != conn);
    }

    async fn poll(self: Arc<Self>) {
        loop {
            let interval = {
                let mut g = self.inner.lock().expect("ports");
                g.subs.retain(|(_, out)| !out.is_closed());
                if g.subs.is_empty() {
                    g.polling = false;
                    return;
                }
                g.interval
            };
            let last = Instant::now();
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = self.wake.notified() => {
                    tokio::time::sleep_until((last + HINT_SCAN_GAP).into()).await;
                }
            }
            let me = self.clone();
            let _ = tokio::task::spawn_blocking(move || me.tick(now())).await;
        }
    }

    /// Whether a poller runs (tests).
    #[cfg(test)]
    fn polling(&self) -> bool {
        self.inner.lock().expect("ports").polling
    }

    /// Listeners of `port`: (others', the daemon's).
    fn listeners_of(&self, port: u16) -> (Vec<IpAddr>, Vec<IpAddr>) {
        let g = self.inner.lock().expect("ports");
        let (mut others, mut own) = (Vec::new(), Vec::new());
        for l in g.listeners.values().filter(|l| l.port == port) {
            if l.owner == Owner::Daemon {
                own.push(l.address);
            } else {
                others.push(l.address);
            }
        }
        (others, own)
    }

    /// The table for the handover state.
    pub fn handed(&self) -> Handed {
        let g = self.inner.lock().expect("ports");
        let mut listeners: Vec<Listener> = g.listeners.values().cloned().collect();
        listeners.sort_by_key(|l| l.id);
        Handed {
            listeners,
            hints: g
                .hints
                .iter()
                .flat_map(|(s, hs)| {
                    hs.iter().map(|h| HandedHint {
                        session: *s,
                        hint: h.clone(),
                    })
                })
                .collect(),
            announced: g
                .announced
                .iter()
                .map(|(p, (first, last))| HandedAnnounced {
                    port: *p,
                    announced_at: *first,
                    last_ms: *last,
                })
                .collect(),
        }
    }

    /// Takes the table of the build that handed over: known sockets keep
    /// their identity, first-seen time and owner.
    pub fn restore(&self, h: Handed) {
        let mut g = self.inner.lock().expect("ports");
        for l in h.listeners {
            g.listeners.insert(l.id, l);
        }
        for HandedHint { session, hint } in h.hints {
            g.hints.entry(session).or_default().push(hint);
        }
        for a in h.announced {
            g.announced.insert(a.port, (a.announced_at, a.last_ms));
        }
    }

    /// The table as `PortInfo`s now (tests).
    #[cfg(test)]
    fn infos(&self, now_ms: u64) -> BTreeMap<u16, PortInfo> {
        let ctx = (self.ctx)();
        derive(&self.inner.lock().unwrap(), &ctx, now_ms, self.ephemeral)
    }
}

fn notification(name: &str, params: &impl Serialize) -> Option<Vec<u8>> {
    let msg = Message::Notification {
        method: name.into(),
        params: serde_json::to_value(params).ok()?,
    };
    rpc::control_frame(&msg)
        .inspect_err(|e| log!("ports notification dropped: {e}"))
        .ok()
}

fn snapshot_frame(ports: &BTreeMap<u16, PortInfo>, error: &Option<String>) -> Option<Vec<u8>> {
    notification(
        method::PORTS_SNAPSHOT,
        &PortsSnapshot {
            ports: ports.values().cloned().collect(),
            error: error.clone(),
        },
    )
}

/// Every port's `PortInfo` (contracts/detection.md "Entries and eligibility").
fn derive(g: &Inner, ctx: &Ctx, now_ms: u64, ephemeral: (u16, u16)) -> BTreeMap<u16, PortInfo> {
    let alive = |s: u64| ctx.sessions.contains_key(&s);
    let mut by_port: BTreeMap<u16, Vec<&Listener>> = BTreeMap::new();
    for l in g.listeners.values().filter(|l| l.owner != Owner::Daemon) {
        by_port.entry(l.port).or_default().push(l);
    }
    for p in g.announced.keys() {
        by_port.entry(*p).or_default();
    }
    // Newest hint for a port: (session, hint).
    let newest = |port: u16, session: Option<u64>| {
        g.hints
            .iter()
            .filter(|(s, _)| session.is_none_or(|x| x == **s) && alive(**s))
            .flat_map(|(s, hs)| hs.iter().filter(|h| h.port == port).map(move |h| (*s, h)))
            .max_by_key(|(_, h)| h.at_ms)
    };
    let mut out = BTreeMap::new();
    for (port, mut ls) in by_port {
        ls.sort_by_key(|l| (l.first_seen_ms, l.id));
        let by_process = ls
            .iter()
            .find(|l| matches!(l.owner, Owner::Session(s) if alive(s)));
        let (session, attribution) = match by_process {
            Some(l) => match l.owner {
                Owner::Session(s) => (Some(s), Attribution::Process),
                _ => unreachable!(),
            },
            None => match newest(port, None) {
                Some((s, _)) => (Some(s), Attribution::Url),
                None => (None, Attribution::None),
            },
        };
        let url = session
            .and_then(|s| newest(port, Some(s)))
            .or_else(|| newest(port, None))
            .map(|(_, h)| h.url.clone());
        let shown = by_process.or_else(|| ls.iter().find(|l| l.pid.is_some()));
        let mut addresses: Vec<String> = ls.iter().map(|l| l.address.to_string()).collect();
        addresses.sort();
        addresses.dedup();
        let state = if ls.is_empty() {
            PortState::Announced
        } else {
            PortState::Listening
        };
        let since_ms = match ls.first() {
            Some(l) => l.first_seen_ms,
            None => g.announced.get(&port).map_or(now_ms, |a| a.0),
        };
        let (auto, why) = if attribution == Attribution::Url || state == PortState::Announced {
            (true, None)
        } else if attribution == Attribution::Process {
            if (ephemeral.0..=ephemeral.1).contains(&port) {
                (false, Some(reason::EPHEMERAL))
            } else if url.is_none() && now_ms.saturating_sub(since_ms) < NEW_FOR_MS {
                // A printed URL is the server saying it is ready: no 2 s wait.
                (false, Some(reason::NEW))
            } else {
                (true, None)
            }
        } else if ls.iter().any(|l| l.owner == Owner::Pending) {
            (false, Some(reason::NEW))
        } else if ls
            .iter()
            .any(|l| matches!(l.owner, Owner::Outside | Owner::Session(_)))
        {
            (false, Some(reason::OUTSIDE))
        } else {
            (false, Some(reason::FOREIGN))
        };
        out.insert(
            port,
            PortInfo {
                port,
                addresses,
                state,
                session,
                attribution,
                pid: shown.and_then(|l| l.pid),
                process: shown.and_then(|l| l.process.clone()),
                url,
                auto,
                reason: why.map(str::to_owned),
                since_ms,
            },
        );
    }
    out
}
