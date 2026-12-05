//! Scoped watches (spec 015 research R6): non-recursive OS watches shared
//! between connections and reference-counted, a watched file watched
//! through its folder (atomic saves replace its inode), events mapped to
//! the watched paths they affect, batched per connection every 100 ms with
//! at most two reports per path per second, and `rescan` when events were
//! lost or a batch would exceed 1,000 paths.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use divider_proto::fs::{FsChanged, Refused, WATCH_MAX, WatchResult};
use divider_proto::rpc::{self, method};
use divider_proto::{Message, Priority};

use crate::Outbox;

/// Ids of in-daemon subscribers (connection ids stay far below).
const INTERNAL_IDS: u64 = 1 << 62;

/// A batch for an in-daemon subscriber: the watched paths touched, and
/// whether events were lost (rescan).
pub type Batch = (Vec<PathBuf>, bool);

/// Notifications are sent this often per connection.
pub const FLUSH_EVERY: Duration = Duration::from_millis(100);
/// A path is reported at most twice per second.
const PER_PATH: Duration = Duration::from_millis(500);
/// More paths in one notification → `rescan` instead.
const MAX_PATHS: usize = 1_000;

/// The OS side: non-recursive watches of folders.
pub trait Backend: Send {
    fn watch(&mut self, dir: &Path) -> Result<(), String>;
    fn unwatch(&mut self, dir: &Path);
}

struct Watched {
    conns: HashSet<u64>,
    /// The folder the OS watches for it.
    os_dir: PathBuf,
}

/// Where a subscriber's batches go.
enum Sink {
    Client(Outbox),
    Internal(tokio::sync::mpsc::UnboundedSender<Batch>),
}

struct Conn {
    sink: Sink,
    pending: BTreeSet<PathBuf>,
    rescan: bool,
    last_sent: HashMap<PathBuf, Instant>,
}

#[derive(Default)]
struct Inner {
    paths: HashMap<PathBuf, Watched>,
    os: HashMap<PathBuf, u32>,
    conns: HashMap<u64, Conn>,
    backend: Option<Box<dyn Backend>>,
}

/// Every connection's watches on one daemon.
pub struct WatchHub {
    inner: Mutex<Inner>,
    make_backend: Box<dyn Fn() -> Result<Box<dyn Backend>, String> + Send + Sync>,
    next_internal: AtomicU64,
}

impl WatchHub {
    /// `make_backend` runs on the first watch (the OS watcher is lazy).
    pub fn new(
        make_backend: impl Fn() -> Result<Box<dyn Backend>, String> + Send + Sync + 'static,
    ) -> WatchHub {
        WatchHub {
            inner: Mutex::new(Inner::default()),
            make_backend: Box::new(make_backend),
            next_internal: AtomicU64::new(INTERNAL_IDS),
        }
    }

    /// Adds `paths` to connection `conn`'s set.
    pub fn watch(&self, conn: u64, out: &Outbox, paths: Vec<PathBuf>) -> WatchResult {
        self.watch_sink(conn, || Sink::Client(out.clone()), paths)
    }

    /// An in-daemon subscriber (spec 017): shares the OS watches with
    /// connections, gets the same 100 ms batches and rescans, and is
    /// released when the handle drops.
    pub fn subscribe_internal(self: &Arc<Self>, paths: Vec<PathBuf>) -> WatchSubscription {
        let id = self.next_internal.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.inner.lock().expect("watch hub").conns.insert(
            id,
            Conn {
                sink: Sink::Internal(tx),
                pending: BTreeSet::new(),
                rescan: false,
                last_sent: HashMap::new(),
            },
        );
        let sub = WatchSubscription {
            hub: Arc::downgrade(self),
            id,
            rx,
            paths: Mutex::new(Vec::new()),
        };
        sub.set_paths(paths);
        sub
    }

    fn watch_sink(
        &self,
        conn: u64,
        sink: impl FnOnce() -> Sink,
        paths: Vec<PathBuf>,
    ) -> WatchResult {
        let mut inner = self.inner.lock().expect("watch hub");
        let mut result = WatchResult::default();
        for path in paths {
            let shown = super::path::display(&path);
            if let Some(w) = inner.paths.get_mut(&path) {
                w.conns.insert(conn);
                result.watching.push(shown);
                continue;
            }
            let refuse = |reason: &str| Refused {
                path: shown.clone(),
                reason: reason.into(),
            };
            if inner.paths.len() >= WATCH_MAX {
                result.refused.push(refuse("limit"));
                continue;
            }
            let os_dir = match std::fs::metadata(&path) {
                Ok(m) if m.is_dir() => path.clone(),
                Ok(_) => match path.parent() {
                    Some(p) => p.to_path_buf(),
                    None => path.clone(),
                },
                Err(_) => {
                    result.refused.push(refuse("not found"));
                    continue;
                }
            };
            if let Err(reason) = inner.os_watch(&os_dir, &self.make_backend) {
                result.refused.push(refuse(&reason));
                continue;
            }
            inner.paths.insert(
                path,
                Watched {
                    conns: HashSet::from([conn]),
                    os_dir,
                },
            );
            result.watching.push(shown);
        }
        if !result.watching.is_empty() {
            inner.conns.entry(conn).or_insert_with(|| Conn {
                sink: sink(),
                pending: BTreeSet::new(),
                rescan: false,
                last_sent: HashMap::new(),
            });
        }
        result
    }

    /// Removes `paths` from connection `conn`'s set (unknown ones ignored).
    pub fn unwatch(&self, conn: u64, paths: &[PathBuf]) {
        let mut inner = self.inner.lock().expect("watch hub");
        for p in paths {
            inner.release(conn, p);
        }
        inner.drop_conn_if_idle(conn);
    }

    /// The connection ended: every watch of it is released.
    pub fn release_conn(&self, conn: u64) {
        let mut inner = self.inner.lock().expect("watch hub");
        let mine: Vec<PathBuf> = inner
            .paths
            .iter()
            .filter(|(_, w)| w.conns.contains(&conn))
            .map(|(p, _)| p.clone())
            .collect();
        for p in &mine {
            inner.release(conn, p);
        }
        inner.conns.remove(&conn);
    }

    /// Paths an OS event touched; `rescan`: events were lost.
    pub fn event(&self, paths: &[PathBuf], rescan: bool) {
        let mut inner = self.inner.lock().expect("watch hub");
        if rescan {
            for c in inner.conns.values_mut() {
                c.rescan = true;
            }
        }
        for p in paths {
            for candidate in [Some(p.as_path()), p.parent()].into_iter().flatten() {
                let Some(w) = inner.paths.get(candidate) else {
                    continue;
                };
                let conns: Vec<u64> = w.conns.iter().copied().collect();
                for id in conns {
                    if let Some(c) = inner.conns.get_mut(&id) {
                        c.pending.insert(candidate.to_path_buf());
                    }
                }
            }
        }
    }

    /// The notifications due at `now`, per connection (rate-limited paths
    /// wait for a later flush).
    pub fn flush(&self, now: Instant) -> Vec<(Outbox, FsChanged)> {
        let mut inner = self.inner.lock().expect("watch hub");
        let mut out = Vec::new();
        inner.conns.retain(|_, c| match &c.sink {
            Sink::Internal(tx) => !tx.is_closed(),
            Sink::Client(_) => true,
        });
        for c in inner.conns.values_mut() {
            let mut due: Vec<PathBuf> = Vec::new();
            c.pending.retain(|p| {
                let ready = c
                    .last_sent
                    .get(p)
                    .is_none_or(|t| now.duration_since(*t) >= PER_PATH);
                if ready {
                    due.push(p.clone());
                }
                !ready
            });
            c.last_sent.retain(|_, t| now.duration_since(*t) < PER_PATH);
            if due.len() > MAX_PATHS {
                c.rescan = true;
            }
            if !c.rescan && due.is_empty() {
                continue;
            }
            if let Sink::Internal(tx) = &c.sink {
                let batch = if c.rescan {
                    c.pending.clear();
                    (Vec::new(), true)
                } else {
                    for p in &due {
                        c.last_sent.insert(p.clone(), now);
                    }
                    (due, false)
                };
                c.rescan = false;
                let _ = tx.send(batch);
                continue;
            }
            let changed = if c.rescan {
                c.pending.clear();
                FsChanged {
                    paths: Vec::new(),
                    rescan: true,
                }
            } else {
                for p in &due {
                    c.last_sent.insert(p.clone(), now);
                }
                FsChanged {
                    paths: due.iter().map(|p| super::path::display(p)).collect(),
                    rescan: false,
                }
            };
            c.rescan = false;
            if let Sink::Client(o) = &c.sink {
                out.push((o.clone(), changed));
            }
        }
        out
    }

    /// Sends due notifications every 100 ms while the hub lives.
    pub async fn run(hub: std::sync::Weak<WatchHub>) {
        let mut tick = tokio::time::interval(FLUSH_EVERY);
        loop {
            tick.tick().await;
            let Some(hub) = hub.upgrade() else { return };
            for (out, changed) in hub.flush(Instant::now()) {
                send(&out, changed);
            }
        }
    }

    /// Watched paths (all connections).
    pub fn len(&self) -> usize {
        self.inner.lock().expect("watch hub").paths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// OS watches held.
    pub fn os_watches(&self) -> usize {
        self.inner.lock().expect("watch hub").os.len()
    }
}

/// An in-daemon subscription; dropping it releases its watches.
pub struct WatchSubscription {
    hub: Weak<WatchHub>,
    id: u64,
    /// Batches of touched watched paths.
    pub rx: tokio::sync::mpsc::UnboundedReceiver<Batch>,
    paths: Mutex<Vec<PathBuf>>,
}

impl WatchSubscription {
    /// Replaces the watched set; returns how many paths are watched.
    pub fn set_paths(&self, paths: Vec<PathBuf>) -> usize {
        let Some(hub) = self.hub.upgrade() else {
            return 0;
        };
        let mut mine = self.paths.lock().expect("paths");
        let gone: Vec<PathBuf> = mine
            .iter()
            .filter(|p| !paths.contains(p))
            .cloned()
            .collect();
        let new: Vec<PathBuf> = paths
            .iter()
            .filter(|p| !mine.contains(p))
            .cloned()
            .collect();
        {
            let mut inner = hub.inner.lock().expect("watch hub");
            for p in &gone {
                inner.release(self.id, p);
            }
        }
        let r = hub.watch_sink(self.id, || unreachable!("registered at subscribe"), new);
        mine.retain(|p| !gone.contains(p));
        mine.extend(r.watching.iter().map(PathBuf::from));
        mine.len()
    }
}

impl Drop for WatchSubscription {
    fn drop(&mut self) {
        if let Some(hub) = self.hub.upgrade() {
            hub.release_conn(self.id);
        }
    }
}

/// Sends `fs.changed` at Control priority.
pub fn send(out: &Outbox, changed: FsChanged) {
    let msg = Message::Notification {
        method: method::FS_CHANGED.into(),
        params: serde_json::to_value(changed).expect("serializes"),
    };
    if let Ok(frame) = rpc::control_frame(&msg) {
        let _ = out.send((Priority::Control, frame));
    }
}

type MakeBackend = Box<dyn Fn() -> Result<Box<dyn Backend>, String> + Send + Sync>;

impl Inner {
    fn os_watch(&mut self, dir: &Path, make: &MakeBackend) -> Result<(), String> {
        if let Some(n) = self.os.get_mut(dir) {
            *n += 1;
            return Ok(());
        }
        if self.backend.is_none() {
            self.backend = Some(make()?);
        }
        self.backend.as_mut().expect("set above").watch(dir)?;
        self.os.insert(dir.to_path_buf(), 1);
        Ok(())
    }

    fn release(&mut self, conn: u64, path: &Path) {
        let Some(w) = self.paths.get_mut(path) else {
            return;
        };
        if !w.conns.remove(&conn) || !w.conns.is_empty() {
            return;
        }
        let os_dir = self.paths.remove(path).expect("present").os_dir;
        if let Some(n) = self.os.get_mut(&os_dir) {
            *n -= 1;
            if *n == 0 {
                self.os.remove(&os_dir);
                if let Some(b) = self.backend.as_mut() {
                    b.unwatch(&os_dir);
                }
            }
        }
    }

    fn drop_conn_if_idle(&mut self, conn: u64) {
        if !self.paths.values().any(|w| w.conns.contains(&conn)) {
            self.conns.remove(&conn);
        }
    }
}

/// The OS backend through `notify` (inotify, FSEvents, ReadDirectoryChangesW).
pub struct Notify(notify::RecommendedWatcher);

impl Notify {
    /// `on_event(paths, rescan)` runs on notify's thread for every event;
    /// it must not block (the same thread serves watch requests, which the
    /// hub makes while locked): hand the event on through a channel.
    pub fn start(
        on_event: impl Fn(Vec<PathBuf>, bool) + Send + 'static,
    ) -> Result<Box<dyn Backend>, String> {
        let w = notify::recommended_watcher(move |r: notify::Result<notify::Event>| match r {
            Ok(e) => {
                let rescan = e.need_rescan();
                on_event(e.paths, rescan);
            }
            Err(_) => on_event(Vec::new(), true),
        })
        .map_err(|e| e.to_string())?;
        Ok(Box::new(Notify(w)))
    }
}

impl Backend for Notify {
    fn watch(&mut self, dir: &Path) -> Result<(), String> {
        use notify::Watcher;
        self.0
            .watch(dir, notify::RecursiveMode::NonRecursive)
            .map_err(|e| e.to_string())
    }

    fn unwatch(&mut self, dir: &Path) {
        use notify::Watcher;
        let _ = self.0.unwatch(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};

    /// Records OS watches instead of making them.
    #[derive(Clone, Default)]
    struct Fake(Arc<StdMutex<Vec<String>>>);

    impl Backend for Fake {
        fn watch(&mut self, dir: &Path) -> Result<(), String> {
            self.0.lock().unwrap().push(format!("+{}", dir.display()));
            Ok(())
        }
        fn unwatch(&mut self, dir: &Path) {
            self.0.lock().unwrap().push(format!("-{}", dir.display()));
        }
    }

    fn hub() -> (WatchHub, Fake) {
        let fake = Fake::default();
        let f = fake.clone();
        (
            WatchHub::new(move || Ok(Box::new(f.clone()) as Box<dyn Backend>)),
            fake,
        )
    }

    fn outbox() -> Outbox {
        tokio::sync::mpsc::unbounded_channel().0
    }

    fn changed(v: Vec<(Outbox, FsChanged)>) -> Vec<FsChanged> {
        v.into_iter().map(|(_, c)| c).collect()
    }

    fn fixture(name: &str) -> PathBuf {
        let d = crate::fs::test_dir(name);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("f.txt"), "x").unwrap();
        d
    }

    #[test]
    fn events_map_to_watched_paths_and_batch() {
        let d = fixture("watch-map");
        let (hub, fake) = hub();
        let out = outbox();
        let r = hub.watch(1, &out, vec![d.clone(), d.join("f.txt"), d.join("missing")]);
        assert_eq!(r.watching.len(), 2);
        assert_eq!(r.refused[0].reason, "not found");
        // A file is watched through its folder: one OS watch for both.
        assert_eq!(*fake.0.lock().unwrap(), [format!("+{}", d.display())]);
        let t0 = Instant::now();
        hub.event(&[d.join("f.txt")], false);
        hub.event(&[d.join("sub/deep")], false); // not a direct entry
        let c = changed(hub.flush(t0));
        let mut want = vec![
            super::super::path::display(&d),
            d.join("f.txt").display().to_string(),
        ];
        want.sort();
        assert_eq!(c[0].paths, want);
        assert!(hub.flush(t0).is_empty());
    }

    /// Three atomic saves (temp renamed over the file) are each reported.
    #[test]
    fn file_watch_survives_replace_by_rename() {
        let d = fixture("watch-rename");
        let (hub, _) = hub();
        let out = outbox();
        hub.watch(1, &out, vec![d.join("f.txt")]);
        let t0 = Instant::now();
        for i in 0..3u32 {
            let tmp = d.join(format!(".f.{i}.tmp"));
            std::fs::write(&tmp, format!("{i}")).unwrap();
            std::fs::rename(&tmp, d.join("f.txt")).unwrap();
            // What inotify reports for a rename over the file.
            hub.event(&[tmp, d.join("f.txt")], false);
            let c = changed(hub.flush(t0 + PER_PATH * i));
            assert_eq!(c.len(), 1, "save {i}");
            assert_eq!(c[0].paths, [d.join("f.txt").display().to_string()]);
        }
    }

    #[test]
    fn rate_limit_and_overflow() {
        let d = fixture("watch-rate");
        let (hub, _) = hub();
        let out = outbox();
        hub.watch(1, &out, vec![d.clone()]);
        let t0 = Instant::now();
        hub.event(&[d.join("a")], false);
        assert_eq!(changed(hub.flush(t0)).len(), 1);
        hub.event(&[d.join("b")], false);
        assert!(
            hub.flush(t0 + Duration::from_millis(100)).is_empty(),
            "held back"
        );
        assert_eq!(changed(hub.flush(t0 + PER_PATH)).len(), 1);
        // need_rescan → rescan with no paths.
        hub.event(&[], true);
        let c = changed(hub.flush(t0 + PER_PATH * 4));
        assert!(c[0].rescan && c[0].paths.is_empty());
        // More than 1,000 watched paths changed at once → rescan.
        let files: Vec<PathBuf> = (0..1001).map(|i| d.join(format!("w{i}"))).collect();
        for f in &files {
            std::fs::write(f, "").unwrap();
        }
        hub.watch(1, &out, files.clone());
        hub.event(&files, false);
        let c = changed(hub.flush(t0 + PER_PATH * 8));
        assert!(c[0].rescan, "overflow");
    }

    #[test]
    fn ref_counts_across_connections_and_release() {
        let d = fixture("watch-refs");
        let (hub, fake) = hub();
        let (a, b) = (outbox(), outbox());
        hub.watch(1, &a, vec![d.clone()]);
        hub.watch(2, &b, vec![d.clone(), d.join("sub")]);
        assert_eq!((hub.len(), hub.os_watches()), (2, 2));
        hub.event(&[d.join("x")], false);
        assert_eq!(hub.flush(Instant::now()).len(), 2, "both connections told");
        hub.release_conn(2);
        assert_eq!((hub.len(), hub.os_watches()), (1, 1));
        hub.unwatch(1, &[d.clone(), d.join("never")]);
        assert_eq!((hub.len(), hub.os_watches()), (0, 0));
        let log = fake.0.lock().unwrap().clone();
        assert_eq!(log.iter().filter(|l| l.starts_with('-')).count(), 2);
        hub.event(&[d.join("x")], false);
        assert!(hub.flush(Instant::now()).is_empty());
    }

    #[test]
    fn limit_refuses() {
        let d = fixture("watch-limit");
        let (hub, _) = hub();
        let out = outbox();
        let many: Vec<PathBuf> = (0..WATCH_MAX + 1).map(|_| d.clone()).collect();
        // The same path counts once.
        assert!(hub.watch(1, &out, many).refused.is_empty());
        assert_eq!(hub.len(), 1);
    }

    /// One real OS watch: a file created in a watched folder is seen.
    #[test]
    fn real_notify_sees_a_create() {
        let d = fixture("watch-real");
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = StdMutex::new(tx);
        let hub = WatchHub::new(move || {
            let tx = tx.lock().unwrap().clone();
            Notify::start(move |paths, rescan| {
                let _ = tx.send((paths, rescan));
            })
        });
        let out = outbox();
        hub.watch(1, &out, vec![d.clone()]);
        std::fs::write(d.join("new.txt"), "x").unwrap();
        let end = Instant::now() + Duration::from_secs(1);
        loop {
            while let Ok((paths, rescan)) = rx.try_recv() {
                hub.event(&paths, rescan);
            }
            let c = changed(hub.flush(Instant::now()));
            if c.iter().any(|c| c.paths.contains(&d.display().to_string())) {
                break;
            }
            assert!(Instant::now() < end, "no event within 1 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn an_internal_subscriber_shares_watches_and_releases_them_on_drop() {
        let d = fixture("watch-internal");
        let (hub, fake) = hub();
        let hub = Arc::new(hub);
        let out = outbox();
        hub.watch(1, &out, vec![d.clone()]);
        let mut sub = hub.subscribe_internal(vec![d.clone(), d.join("sub")]);
        // `d` is shared with the connection: one OS watch for it.
        assert_eq!(hub.os_watches(), 2);
        let t0 = Instant::now();
        hub.event(&[d.join("f.txt")], false);
        let c = changed(hub.flush(t0));
        assert_eq!(c.len(), 1, "the connection gets its own batch");
        assert_eq!(sub.rx.try_recv().unwrap(), (vec![d.clone()], false));
        hub.event(&[], true);
        hub.flush(t0 + PER_PATH);
        assert_eq!(sub.rx.try_recv().unwrap(), (Vec::new(), true));
        // Narrowing the set releases what is gone.
        assert_eq!(sub.set_paths(vec![d.clone()]), 1);
        assert_eq!(hub.os_watches(), 1);
        sub.set_paths(vec![d.clone(), d.join("sub")]);
        drop(sub);
        assert_eq!(hub.os_watches(), 1, "the connection's watch stays");
        hub.release_conn(1);
        assert_eq!(hub.os_watches(), 0);
        assert!(fake.0.lock().unwrap().iter().any(|e| e.starts_with('-')));
    }
}
