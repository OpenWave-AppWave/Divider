//! Remote files on the daemon (spec 015): the `fs.*` methods, the
//! `fs.changed` notification and the stream kinds `fs.read`, `fs.write`
//! and `fs.search`, behind capability `files`. One module per concern;
//! platform differences live in `path` and `platform`. Watches, indexes and
//! searches belong to connections and to this process: nothing is handed
//! over (research R17).

pub mod etag;
pub mod index;
pub mod list;
pub mod ops;
pub mod path;
pub mod platform;
pub mod search;
pub mod transfer;
pub mod watch;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use divider_proto::fs::{
    self as pfs, CreateParams, DeleteParams, DeleteResult, FIND_LIMIT_MAX, FREE_RESERVE,
    FindParams, FsInfo, HostPlatform, ListParams, MoveParams, PATHS_MAX, PathsParams, RenameParams,
    SearchLine, SearchParams, StatResult, close_message,
};
use divider_proto::rpc::{self, RpcError, code, method};
use divider_proto::stream::close;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};

use crate::streams::{Opener, StreamIo};
use crate::{Outbox, log};

/// Whole-file reads (≤ 16 MiB in memory) running at once.
const WHOLE_READS: usize = 4;
/// Sweeps and idle index drops run this often.
const HOUSEKEEPING_EVERY: Duration = Duration::from_secs(60);
const SWEEP_EVERY: Duration = Duration::from_secs(3600);

type Events = (Vec<PathBuf>, bool);

/// The daemon's file service.
pub struct FsService {
    pub home: PathBuf,
    upload_dir: PathBuf,
    pub hub: Arc<watch::WatchHub>,
    indexes: Mutex<index::IndexCache>,
    searches: Arc<search::Limits>,
    /// `upload_id`s of running writes.
    pub(crate) active_uploads: Mutex<HashSet<String>>,
    pub(crate) whole_reads: Semaphore,
    /// Tests: the free space every check sees (`set_free_space`, or
    /// `DIVIDER_TEST_FREE_SPACE` for daemons in other processes).
    free_override: Mutex<Option<u64>>,
    events: Mutex<Option<mpsc::UnboundedReceiver<Events>>>,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, message)
}

impl FsService {
    /// `home` for `~`; `upload_dir` (`~/.divider/upload`) for resumable
    /// parts, created on first use.
    pub fn new(home: PathBuf, upload_dir: PathBuf) -> Arc<FsService> {
        let (tx, rx) = mpsc::unbounded_channel::<Events>();
        let tx = Mutex::new(tx);
        Arc::new(FsService {
            home,
            upload_dir,
            // The OS watcher's callback must not block: events go through
            // a channel to `start`'s task.
            hub: Arc::new(watch::WatchHub::new(move || {
                let tx = tx.lock().expect("events").clone();
                watch::Notify::start(move |paths, rescan| {
                    let _ = tx.send((paths, rescan));
                })
            })),
            indexes: Mutex::new(index::IndexCache::default()),
            searches: Arc::new(search::Limits::default()),
            active_uploads: Mutex::new(HashSet::new()),
            whole_reads: Semaphore::new(WHOLE_READS),
            #[cfg(feature = "testkit")]
            free_override: Mutex::new(
                std::env::var("DIVIDER_TEST_FREE_SPACE")
                    .ok()
                    .and_then(|v| v.parse().ok()),
            ),
            #[cfg(not(feature = "testkit"))]
            free_override: Mutex::new(None),
            events: Mutex::new(Some(rx)),
        })
    }

    /// Starts the watch flush, the event pump and housekeeping (sweeps at
    /// start and hourly, idle index drops every minute).
    pub fn start(self: &Arc<Self>) {
        if let Some(mut rx) = self.events.lock().expect("events").take() {
            let me = Arc::downgrade(self);
            tokio::spawn(async move {
                while let Some((paths, rescan)) = rx.recv().await {
                    let Some(svc) = me.upgrade() else { return };
                    svc.hub.event(&paths, rescan);
                    if !paths.is_empty() {
                        tokio::task::spawn_blocking(move || svc.patch_indexes(&paths));
                    }
                }
            });
        }
        let hub = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(watch::FLUSH_EVERY);
            loop {
                tick.tick().await;
                let Some(svc) = hub.upgrade() else { return };
                for (out, changed) in svc.hub.flush(Instant::now()) {
                    watch::send(&out, changed);
                }
            }
        });
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut last_sweep: Option<Instant> = None;
            loop {
                let Some(svc) = me.upgrade() else { return };
                svc.indexes
                    .lock()
                    .expect("indexes")
                    .drop_idle(Instant::now());
                if last_sweep.is_none_or(|t| t.elapsed() >= SWEEP_EVERY) {
                    last_sweep = Some(Instant::now());
                    let dir = svc.upload_dir.clone();
                    let n = tokio::task::spawn_blocking(move || {
                        transfer::sweep(&dir, SystemTime::now())
                    })
                    .await
                    .unwrap_or(0);
                    if n > 0 {
                        log!("fs: swept {n} old upload parts");
                    }
                }
                drop(svc);
                tokio::time::sleep(HOUSEKEEPING_EVERY).await;
            }
        });
    }

    /// Tests: every free-space check sees `bytes`.
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_free_space(&self, bytes: Option<u64>) {
        *self.free_override.lock().expect("free") = bytes;
    }

    /// Tests: the housekeeping's idle index drop, as if run at `now`.
    #[cfg(any(test, feature = "testkit"))]
    pub fn drop_idle_indexes(&self, now: Instant) {
        self.indexes.lock().expect("indexes").drop_idle(now);
    }

    /// The upload folder, created (0700, owned, no link) when missing.
    pub fn upload_dir(&self) -> Result<PathBuf, String> {
        crate::paste::store::ensure_dir(&self.upload_dir).map_err(|e| e.to_string())?;
        Ok(self.upload_dir.clone())
    }

    /// `NO_SPACE` when writing `size` bytes in `dir` would leave less than
    /// 64 MiB free.
    pub(crate) fn check_space(&self, dir: &Path, size: u64) -> Result<(), RpcError> {
        let free = match *self.free_override.lock().expect("free") {
            Some(f) => f,
            None => match platform::free_space(dir) {
                Ok(f) => f,
                Err(_) => return Ok(()), // unknown: the write itself reports a full disk
            },
        };
        let needed = size.saturating_add(FREE_RESERVE);
        if free < needed {
            return Err(RpcError::new(
                code::FS_NO_SPACE,
                format!(
                    "not enough free space on the host: {} MB needed (with a 64 MB reserve), {} MB free",
                    needed.div_ceil(1 << 20),
                    free >> 20
                ),
            )
            .with_data(json!({"needed": needed, "free": free})));
        }
        Ok(())
    }

    /// A request path as a host path (`INVALID_PATH` naming the rule).
    pub fn resolve(&self, raw: &str) -> Result<PathBuf, RpcError> {
        path::resolve(raw, &self.home, path::Platform::HOST)
            .map_err(|e| RpcError::new(code::FS_INVALID_PATH, e))
    }

    fn resolve_all(&self, paths: &[String]) -> Result<Vec<PathBuf>, RpcError> {
        if paths.is_empty() || paths.len() > PATHS_MAX {
            return Err(invalid(format!("give 1-{PATHS_MAX} paths")));
        }
        paths.iter().map(|p| self.resolve(p)).collect()
    }

    /// Files created or removed in watched folders patch the indexes.
    fn patch_indexes(&self, paths: &[PathBuf]) {
        let indexes = self.indexes.lock().expect("indexes");
        if indexes.is_empty() {
            return;
        }
        let mut ignorer = list::Ignorer::default();
        for p in paths {
            indexes.patch(p, |p| {
                std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()) && !ignorer.ignored(p)
            });
        }
    }

    /// The connection ended: its watches are released.
    pub fn release_conn(&self, conn: u64) {
        self.hub.release_conn(conn);
    }

    /// Answers an `fs.*` request of connection `conn` (later, on `out`).
    pub fn request(self: &Arc<Self>, conn: u64, out: &Outbox, id: u64, name: &str, params: Value) {
        let (svc, out, name) = (self.clone(), out.clone(), name.to_owned());
        tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            let r = svc.call(conn, &out, &name, params);
            match &r {
                Ok(_) => log!("fs: {name} ok in {} ms", started.elapsed().as_millis()),
                Err(e) => log!(
                    "fs: {name} failed in {} ms: {}",
                    started.elapsed().as_millis(),
                    e.message
                ),
            }
            crate::server::answer(&out, id, r);
        });
    }

    fn call(
        self: &Arc<Self>,
        conn: u64,
        out: &Outbox,
        name: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let params = if params.is_null() { json!({}) } else { params };
        match name {
            method::FS_INFO => Ok(json!(FsInfo {
                home: path::display(&self.home),
                platform: match path::Platform::HOST {
                    path::Platform::Unix => HostPlatform::Unix,
                    path::Platform::Windows => HostPlatform::Windows,
                },
            })),
            method::FS_LIST => {
                let p: ListParams = rpc::params(params)?;
                let dir = self.resolve(&p.path)?;
                Ok(json!(list::list(&dir, p.offset, p.limit)?))
            }
            method::FS_STAT => {
                let p: PathsParams = rpc::params(params)?;
                let paths = self.resolve_all(&p.paths)?;
                Ok(json!(StatResult {
                    entries: list::stat(&paths)
                }))
            }
            method::FS_WATCH => {
                let p: PathsParams = rpc::params(params)?;
                let paths = self.resolve_all(&p.paths)?;
                Ok(json!(self.hub.watch(conn, out, paths)))
            }
            method::FS_UNWATCH => {
                let p: PathsParams = rpc::params(params)?;
                let paths: Vec<PathBuf> = p
                    .paths
                    .iter()
                    .filter_map(|p| self.resolve(p).ok())
                    .collect();
                self.hub.unwatch(conn, &paths);
                Ok(json!({}))
            }
            method::FS_CREATE => {
                let p: CreateParams = rpc::params(params)?;
                Ok(json!(ops::create(&self.resolve(&p.dir)?, &p.name, p.kind)?))
            }
            method::FS_RENAME => {
                let p: RenameParams = rpc::params(params)?;
                Ok(json!(ops::rename(&self.resolve(&p.path)?, &p.name)?))
            }
            method::FS_MOVE => {
                let p: MoveParams = rpc::params(params)?;
                Ok(json!(ops::move_into(
                    &self.resolve(&p.path)?,
                    &self.resolve(&p.dir)?
                )?))
            }
            method::FS_DELETE => {
                let p: DeleteParams = rpc::params(params)?;
                let deleted = ops::delete(&self.resolve(&p.path)?, &self.home)?;
                Ok(json!(DeleteResult { deleted }))
            }
            method::FS_FIND => {
                let p: FindParams = rpc::params(params)?;
                self.find(p).map(|r| json!(r))
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        }
    }

    fn find(self: &Arc<Self>, p: FindParams) -> Result<pfs::FindResult, RpcError> {
        if !(1..=FIND_LIMIT_MAX).contains(&p.limit) {
            return Err(invalid(format!("limit is 1-{FIND_LIMIT_MAX}")));
        }
        let root = self.resolve(&p.root)?;
        match std::fs::metadata(&root) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(RpcError::new(
                    code::FS_WRONG_KIND,
                    format!("{} is not a folder", root.display()),
                ));
            }
            Err(e) => return Err(platform::io_error(&e, &root)),
        }
        let (ix, start) = self
            .indexes
            .lock()
            .expect("indexes")
            .get(&root, Instant::now());
        if !matches!(start, index::Start::Nothing) {
            std::thread::spawn(move || index::run(start, &AtomicBool::new(false)));
        }
        let r = ix.lock().expect("index").query(&p.query, p.limit as usize);
        Ok(r)
    }

    /// The production stream kinds.
    pub fn kinds(self: &Arc<Self>) -> Vec<(&'static str, Opener)> {
        let me = Arc::downgrade(self);
        let opener = |f: fn(Arc<FsService>, Value, StreamIo) -> crate::streams::Handler| {
            let me = me.clone();
            Arc::new(
                move |params: Value, io: StreamIo| -> crate::streams::Handler {
                    match me.upgrade() {
                        Some(svc) => f(svc, params, io),
                        None => Box::pin(async move { io.refuse("the daemon is stopping") }),
                    }
                },
            ) as Opener
        };
        vec![
            (
                pfs::STREAM_FS_READ,
                opener(|s, p, io| Box::pin(transfer::read(s, p, io))),
            ),
            (
                pfs::STREAM_FS_WRITE,
                opener(|s, p, io| Box::pin(transfer::write(s, p, io))),
            ),
            (
                pfs::STREAM_FS_SEARCH,
                opener(|s, p, io| Box::pin(search_kind(s, p, io))),
            ),
        ]
    }
}

/// The `fs.search` handler: JSON lines of matches, then the summary.
async fn search_kind(svc: Arc<FsService>, params: Value, io: StreamIo) {
    let refuse = |io: StreamIo, e: RpcError| {
        log!("fs: search refused: {}", e.message);
        io.refuse(&close_message(&e));
    };
    let p: SearchParams = match serde_json::from_value(params) {
        Ok(p) => p,
        Err(e) => return refuse(io, invalid(format!("bad fs.search params: {e}"))),
    };
    let root = match svc.resolve(&p.root) {
        Ok(r) => r,
        Err(e) => return refuse(io, e),
    };
    match std::fs::metadata(&root) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return refuse(
                io,
                RpcError::new(
                    code::FS_WRONG_KIND,
                    format!("{} is not a folder", root.display()),
                ),
            );
        }
        Err(e) => return refuse(io, platform::io_error(&e, &root)),
    }
    let prepared = match search::prepare(&p, &root) {
        Ok(x) => x,
        Err(e) => return refuse(io, e),
    };
    let Some(_slot) = svc.searches.take(io.conn()) else {
        return refuse(
            io,
            RpcError::new(code::FS_BUSY, "too many searches are running; try again"),
        );
    };
    let mut io = io;
    io.accept();
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = mpsc::channel::<pfs::SearchFile>(32);
    let c = cancel.clone();
    let worker = tokio::task::spawn_blocking(move || {
        search::run(prepared, &c, |f| tx.blocking_send(f).is_ok())
    });
    let mut aborted = false;
    loop {
        tokio::select! {
            f = rx.recv() => match f {
                Some(f) => {
                    let mut b = serde_json::to_vec(&SearchLine::File(f)).expect("serializes");
                    b.push(b'\n');
                    if io.send(&b).await.is_err() {
                        aborted = true;
                        break;
                    }
                }
                None => break,
            },
            () = io.closed() => {
                aborted = true;
                break;
            }
        }
    }
    if aborted {
        cancel.store(true, Ordering::Relaxed);
        drop(rx);
        let _ = worker.await;
        log!("fs: search in {} cancelled", root.display());
        return;
    }
    let summary = worker.await.expect("search");
    let mut b = serde_json::to_vec(&SearchLine::Done(summary.clone())).expect("serializes");
    b.push(b'\n');
    if io.send(&b).await.is_ok() {
        io.finish();
    } else {
        io.abort(close::CANCEL, "");
    }
    log!(
        "fs: search in {}: {} matches in {} files of {} in {} ms",
        root.display(),
        summary.matches,
        summary.files,
        summary.searched,
        summary.ms
    );
}

/// A fresh, empty folder for one test.
#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("divider-fs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
