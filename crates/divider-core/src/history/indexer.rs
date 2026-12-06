//! The indexer (research R6, R7, R13; contracts/storage.md "Indexer"): one
//! low-priority thread in the daemon holding `index.lock`. It ingests every
//! journal under `sessions/` and, read-only, agent transcripts; runs
//! retention, quota and the disk guard; keeps the index small.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use divider_proto::history::{IndexState, Mark, MarkKind, Progress, Skipped, SourceId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::index::{ChunkRow, KIND_JOURNAL, OpenError, SourceRow, Writer};
use super::transcripts::{self, Found, Parsed, Scanner};
use super::{Store, files};
use crate::log;
use crate::usage::files::{Agent, TrackedFile};

const JOURNAL_SCAN: Duration = Duration::from_secs(2);
const TRANSCRIPT_SCAN: Duration = Duration::from_secs(15);
const RETENTION: Duration = Duration::from_secs(60);
const OPTIMIZE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// Journal chunks: whole lines, ≤ 32 lines / 4 KiB.
pub const CHUNK_LINES: u32 = 32;
pub const CHUNK_BYTES: usize = 4096;
/// Text and time per transaction (research R7: ≤ 4 MiB / ≤ 1 s).
const BATCH_BYTES: usize = 4 * 1024 * 1024;
const BATCH_TIME: Duration = Duration::from_secs(1);
/// Back-fill read rate.
const READ_RATE: u64 = 16 * 1024 * 1024;
const HEAD: usize = 4096;
const DAY_MS: u64 = 24 * 3600 * 1000;

pub enum Msg {
    Journal(SourceId),
    Forget(SourceId),
    Home(Agent, PathBuf),
    Stop(Sender<()>),
}

#[derive(Default)]
struct Status {
    state: IndexState,
    progress: Progress,
}

pub struct Handle {
    tx: Sender<Msg>,
    status: Arc<Mutex<Status>>,
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Handle {
    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
    }

    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    pub fn status(&self) -> (IndexState, Progress) {
        let s = self.status.lock().expect("status");
        (s.state, s.progress)
    }

    /// Commits, closes the index and releases the lock.
    pub fn stop(mut self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Msg::Stop(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn start(store: Arc<Store>, lock: File) -> Handle {
    let (tx, rx) = mpsc::channel();
    let status = Arc::new(Mutex::new(Status::default()));
    let done = Arc::new(AtomicBool::new(false));
    let (st, dn, weak) = (status.clone(), done.clone(), Arc::downgrade(&store));
    let thread = std::thread::Builder::new()
        .name("history-indexer".into())
        .spawn(move || {
            super::disk::lower_thread_priority();
            match Indexer::open(weak, st, rx) {
                Some(mut ix) => ix.run(),
                None => log!("history: the indexer could not open the index"),
            }
            drop(lock);
            dn.store(true, Ordering::Release);
        })
        .ok();
    if thread.is_none() {
        done.store(true, Ordering::Release);
    }
    Handle {
        tx,
        status,
        done,
        thread,
    }
}

/// Metadata of a transcript source kept in `source.meta`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptMeta {
    pub agent: String,
    #[serde(default)]
    pub home: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub first_user: Option<String>,
    #[serde(default)]
    pub started_ms: u64,
    #[serde(default)]
    pub last_ts: u64,
    #[serde(default)]
    pub top_level: bool,
    #[serde(default)]
    pub parent: Option<String>,
}

struct Indexer {
    store: Weak<Store>,
    status: Arc<Mutex<Status>>,
    rx: Receiver<Msg>,
    w: Writer,
    /// The previous index while a rebuild runs.
    old: Option<PathBuf>,
    live: VecDeque<SourceId>,
    queue: VecDeque<Found>,
    tracked: HashMap<String, TrackedFile>,
    scanner: Scanner,
    skipped: Skipped,
    journal_at: Instant,
    transcript_at: Instant,
    retention_at: Instant,
    optimize_at: Instant,
    backfilled: bool,
}

impl Indexer {
    fn open(store: Weak<Store>, status: Arc<Mutex<Status>>, rx: Receiver<Msg>) -> Option<Indexer> {
        let s = store.upgrade()?;
        let path = s.dir.join(super::index::FILE);
        let (w, old) = match Writer::open(&path) {
            Ok(w) => (w, None),
            Err(OpenError::Rebuild(why)) => {
                log!("history: rebuilding the index ({why})");
                let old = super::index::set_aside(&s.dir).ok();
                (Writer::open(&path).ok()?, old)
            }
            Err(e) => {
                log!("history: {e}");
                return None;
            }
        };
        let skipped = w
            .meta_get("skipped")
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        for (agent, path) in w.homes().unwrap_or_default() {
            if let Some(a) = transcripts::agent_of(agent) {
                s.seen_home(a, Path::new(&path));
            }
        }
        let now = Instant::now();
        Some(Indexer {
            store,
            status,
            rx,
            w,
            old,
            live: VecDeque::new(),
            queue: VecDeque::new(),
            tracked: HashMap::new(),
            scanner: Scanner::default(),
            skipped,
            journal_at: now,
            transcript_at: now,
            retention_at: now + Duration::from_secs(5),
            optimize_at: now + OPTIMIZE_EVERY,
            backfilled: false,
        })
    }

    fn run(&mut self) {
        loop {
            let wait = [self.journal_at, self.transcript_at, self.retention_at]
                .into_iter()
                .min()
                .map(|t| t.saturating_duration_since(Instant::now()))
                .unwrap_or(JOURNAL_SCAN);
            let wait = if self.queue.is_empty() && self.live.is_empty() {
                wait
            } else {
                Duration::ZERO
            };
            match self.rx.recv_timeout(wait) {
                Ok(m) => {
                    if !self.message(m) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            while let Ok(m) = self.rx.try_recv() {
                if !self.message(m) {
                    return;
                }
            }
            let Some(store) = self.store.upgrade() else {
                return;
            };
            self.step(&store);
        }
    }

    /// `false` ends the thread.
    fn message(&mut self, m: Msg) -> bool {
        match m {
            Msg::Journal(sid) => {
                if !self.live.contains(&sid) {
                    self.live.push_back(sid);
                }
            }
            Msg::Forget(sid) => {
                if let Ok(Some(row)) = self.w.source(sid.as_str()) {
                    self.tx(|w| w.delete_source(row.id));
                }
            }
            Msg::Home(agent, path) => {
                let _ = self
                    .w
                    .add_home(transcripts::kind_of(agent), &path.to_string_lossy());
            }
            Msg::Stop(ack) => {
                self.persist_skipped();
                let _ = self.w.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
                let _ = ack.send(());
                return false;
            }
        }
        true
    }

    fn tx(&mut self, f: impl FnOnce(&mut Writer) -> rusqlite::Result<()>) {
        if let Err(e) = self
            .w
            .begin()
            .and_then(|()| f(&mut self.w))
            .and_then(|()| self.w.commit())
        {
            log!("history: index write: {e}");
            let _ = self.w.conn.execute_batch("ROLLBACK");
        }
    }

    fn set_state(&self, state: IndexState) {
        self.status.lock().expect("status").state = state;
    }

    /// One round of work.
    fn step(&mut self, store: &Arc<Store>) {
        let now = Instant::now();
        let settings = store.settings();
        let paused = store.disk.paused();
        if now >= self.retention_at {
            self.retention_at = now + RETENTION;
            self.retention(store);
        }
        if paused {
            self.set_state(IndexState::Paused);
            return;
        }
        if now >= self.journal_at {
            self.journal_at = now + JOURNAL_SCAN;
            self.scan_journals(store);
        }
        if now >= self.transcript_at {
            self.transcript_at = now + TRANSCRIPT_SCAN;
            if settings.transcripts {
                self.discover(store, settings.days);
            }
        }
        // Live journal text first, one batch per round: messages (a
        // handover's Stop) wait for at most one batch.
        if let Some(sid) = self.live.pop_front() {
            if let Some(dir) = sid.journal_dir() {
                self.ingest_journal(store, dir);
            }
            return;
        }
        // Back-fill: ≤ 4 MiB of one transcript per round, so live text comes
        // first even behind huge files; the rest stays at the queue's front.
        if let Some(found) = self.queue.pop_front() {
            self.set_state(IndexState::Indexing);
            let t0 = Instant::now();
            let (read, more) = self.ingest_transcript(store, &found);
            self.status.lock().expect("status").progress.done_bytes += read;
            // ≤ 16 MiB/s.
            let budget = Duration::from_millis(read * 1000 / READ_RATE);
            if let Some(rest) = budget.checked_sub(t0.elapsed()) {
                std::thread::sleep(rest.min(Duration::from_secs(2)));
            }
            if more {
                self.queue.push_front(found);
            } else if self.queue.is_empty() {
                self.backfill_done();
            }
        } else if self.status.lock().expect("status").state != IndexState::Idle {
            self.backfill_done();
        }
        if now >= self.optimize_at {
            self.optimize_at = now + OPTIMIZE_EVERY;
            let _ = self.w.optimize();
        }
    }

    fn backfill_done(&mut self) {
        self.persist_skipped();
        if !self.backfilled {
            self.backfilled = true;
            let _ = self.w.optimize();
        }
        if let Some(old) = self.old.take() {
            let _ = std::fs::remove_file(old);
        }
        let mut s = self.status.lock().expect("status");
        s.state = IndexState::Idle;
        s.progress = Progress::default();
    }

    fn persist_skipped(&self) {
        let _ = self.w.meta_set(
            "skipped",
            &serde_json::to_string(&self.skipped).expect("json"),
        );
    }

    /// Queues every journal folder (an unchanged one is a quick no-op), and drops
    /// rows of journals whose folder is gone.
    fn scan_journals(&mut self, store: &Arc<Store>) {
        let mut present = HashSet::new();
        if let Ok(rd) = std::fs::read_dir(store.sessions_dir()) {
            for e in rd.flatten() {
                let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                present.insert(format!("s:{name}"));
                if let Ok(sid) = SourceId::parse(&format!("s:{name}"))
                    && !self.live.contains(&sid)
                {
                    self.live.push_back(sid);
                }
            }
        }
        let gone: Vec<i64> = self
            .w
            .sources()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.kind == KIND_JOURNAL && !present.contains(&s.sid))
            .map(|s| s.id)
            .collect();
        if !gone.is_empty() {
            self.tx(|w| gone.iter().try_for_each(|id| w.delete_source(*id)));
        }
    }

    /// Ingests up to one batch of a journal's new lines by segment offset,
    /// re-chunking its open tail chunk; with more left it queues as live.
    fn ingest_journal(&mut self, store: &Arc<Store>, name: &str) {
        let Ok(sid) = SourceId::parse(&format!("s:{name}")) else {
            return;
        };
        let dir = store.sessions_dir().join(name);
        let Some(meta) = files::read_meta(&dir) else {
            return;
        };
        let segs = files::segments(&dir);
        let Some(&(first_seg, _, _)) = segs.first() else {
            return;
        };
        let (last_first, _, last_size) = segs.last().cloned().expect("non-empty");
        let mut row = match self.w.source(sid.as_str()) {
            Ok(Some(r)) => r,
            Ok(None) => SourceRow {
                sid: sid.to_string(),
                kind: KIND_JOURNAL,
                path: dir.to_string_lossy().into_owned(),
                seg: Some(first_seg),
                next_pos: first_seg,
                meta: String::new(),
                ..Default::default()
            },
            Err(e) => {
                log!("history: {e}");
                return;
            }
        };
        let seg = row.seg.unwrap_or(first_seg);
        let meta_json = serde_json::to_string(&meta).expect("json");
        if seg == last_first && row.offset == last_size && row.id != 0 {
            if row.meta != meta_json {
                row.meta = meta_json;
                let r = row.clone();
                self.tx(|w| w.put_source(&r).map(|_| ()));
            }
            return;
        }
        row.meta = meta_json;
        let marks = files::read_marks(&dir);
        let started = meta.started_ms;
        let before = (row.seg, row.offset);
        let result = (|| -> rusqlite::Result<()> {
            self.w.begin()?;
            if row.id == 0 {
                row.id = self.w.put_source(&row)?;
            }
            // Cut segments: their chunks go.
            if seg < first_seg {
                self.w.conn.execute(
                    "DELETE FROM fts WHERE rowid IN (SELECT id FROM chunk WHERE src = ?1 AND seg < ?2)",
                    rusqlite::params![row.id, first_seg as i64],
                )?;
                self.w.conn.execute(
                    "DELETE FROM chunk WHERE src = ?1 AND seg < ?2",
                    rusqlite::params![row.id, first_seg as i64],
                )?;
                row.seg = Some(first_seg);
                row.offset = 0;
                row.next_pos = first_seg;
            }
            // The open tail chunk is re-chunked with the new lines.
            if let Some(last) = self.w.last_chunk(row.id)?
                && last.n < CHUNK_LINES
                && last.seg == row.seg
                && last.off.is_some()
            {
                self.w.delete_chunk(last.id)?;
                row.offset = last.off.unwrap_or(0);
                row.next_pos = last.pos;
            }
            let (t0, mut timed_out) = (Instant::now(), false);
            let mut text_bytes = 0usize;
            loop {
                let cur = row.seg.unwrap_or(first_seg);
                let Some(i) = segs.iter().position(|s| s.0 == cur) else {
                    break;
                };
                let path = &segs[i].1;
                let lines = files::read_lines_at(path, row.offset, usize::MAX, BATCH_BYTES)
                    .unwrap_or_default();
                let mut k = 0;
                while k < lines.len() {
                    if text_bytes > 0 && t0.elapsed() >= BATCH_TIME {
                        timed_out = true;
                        break;
                    }
                    let (off, _) = lines[k];
                    let mut text = String::new();
                    let mut n = 0u32;
                    while k < lines.len()
                        && n < CHUNK_LINES
                        && (n == 0 || text.len() + lines[k].1.len() < CHUNK_BYTES)
                    {
                        if n > 0 {
                            text.push('\n');
                        }
                        text.push_str(&lines[k].1);
                        n += 1;
                        k += 1;
                    }
                    let pos = row.next_pos;
                    let ts = match files::time_of(&marks, pos) {
                        0 => started,
                        t => t,
                    };
                    self.w.insert_chunk(
                        &ChunkRow {
                            src: row.id,
                            pos,
                            n,
                            seg: Some(cur),
                            off: Some(off),
                            ..Default::default()
                        },
                        ts,
                        &text,
                    )?;
                    text_bytes += text.len();
                    row.next_pos += u64::from(n);
                    row.last_ms = row.last_ms.max(ts);
                    row.offset = lines
                        .get(k)
                        .map_or_else(|| off + text.len() as u64 + 1, |l| l.0);
                }
                if timed_out {
                    break;
                }
                if let Some(last) = lines.last() {
                    row.offset = last.0 + last.1.len() as u64 + 1;
                }
                if text_bytes >= BATCH_BYTES {
                    break;
                }
                match segs.get(i + 1) {
                    Some(next) if row.offset >= segs[i].2 => {
                        row.seg = Some(next.0);
                        row.offset = 0;
                        row.next_pos = next.0;
                    }
                    _ => break,
                }
            }
            row.mtime_ms = crate::now_ms();
            if row.last_ms == 0 {
                row.last_ms = started;
            }
            self.w.put_source(&row)?;
            self.w.commit()
        })();
        if let Err(e) = result {
            log!("history: ingest {sid}: {e}");
            let _ = self.w.conn.execute_batch("ROLLBACK");
            return;
        }
        let done = row.seg == Some(last_first) && row.offset >= last_size;
        if !done && (row.seg, row.offset) != before && !self.live.contains(&sid) {
            self.live.push_back(sid);
        }
    }

    /// Lists transcripts (stat only), queues those that grew, newest first.
    fn discover(&mut self, store: &Arc<Store>, days: u32) {
        let since = store.now_ms().saturating_sub(u64::from(days) * DAY_MS);
        let homes = transcripts::homes(store.user_home.as_deref(), &store.seen_homes());
        let mut found = Vec::new();
        for (agent, home) in homes {
            found.extend(self.scanner.scan(agent, &home, since));
        }
        let known: HashMap<String, SourceRow> = self
            .w
            .sources()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.kind != KIND_JOURNAL)
            .map(|s| (s.sid.clone(), s))
            .collect();
        // Gone files: rows go.
        let present: HashSet<String> = found
            .iter()
            .map(|f| format!("t:{}", f.path.display()))
            .collect();
        let gone: Vec<i64> = known
            .values()
            .filter(|s| !present.contains(&s.sid))
            .map(|s| s.id)
            .collect();
        if !gone.is_empty() {
            self.tx(|w| gone.iter().try_for_each(|id| w.delete_source(*id)));
        }
        found.retain(|f| {
            known
                .get(&format!("t:{}", f.path.display()))
                .is_none_or(|row| row.offset != f.size || row.mtime_ms != f.mtime_ms)
        });
        found.sort_by_key(|f| std::cmp::Reverse(f.mtime_ms));
        let mut total = 0;
        for f in &found {
            let done = known
                .get(&format!("t:{}", f.path.display()))
                .map_or(0, |r| r.offset.min(f.size));
            total += f.size - done;
        }
        if !found.is_empty() {
            let mut s = self.status.lock().expect("status");
            s.progress = Progress {
                done_bytes: 0,
                total_bytes: total,
            };
            s.state = IndexState::Indexing;
        }
        self.queue = found.into();
    }

    /// Reads up to [`BATCH_BYTES`] of a transcript's new lines; returns bytes
    /// read and whether more is left.
    fn ingest_transcript(&mut self, store: &Arc<Store>, f: &Found) -> (u64, bool) {
        let Ok(sid) = SourceId::transcript(&f.path.to_string_lossy()) else {
            return (0, false);
        };
        let head = head_hash(f);
        let mut row = match self.w.source(sid.as_str()) {
            Ok(Some(r)) => r,
            Ok(None) => SourceRow {
                sid: sid.to_string(),
                kind: transcripts::kind_of(f.agent),
                path: f.path.to_string_lossy().into_owned(),
                ..Default::default()
            },
            Err(_) => return (0, false),
        };
        let mut meta: TranscriptMeta =
            serde_json::from_str(&row.meta).unwrap_or_else(|_| TranscriptMeta {
                agent: f.agent.as_str().into(),
                home: f.home.to_string_lossy().into_owned(),
                top_level: f.top_level,
                parent: f.parent.as_ref().map(|p| p.to_string_lossy().into_owned()),
                ..Default::default()
            });
        let tracked = self
            .tracked
            .entry(row.sid.clone())
            .or_insert_with(|| TrackedFile::resume(f.path.clone(), row.offset, None));
        let fid = tracked_id(&f.path);
        let rewritten = row.id != 0
            && (row.file_id.as_deref() != fid.as_deref()
                || f.size < row.offset
                || (row.head_hash.is_some() && row.head_hash != head));
        if rewritten {
            *tracked = TrackedFile::resume(f.path.clone(), 0, None);
            row.offset = 0;
            row.next_pos = 0;
            meta = TranscriptMeta {
                agent: meta.agent.clone(),
                home: meta.home.clone(),
                top_level: meta.top_level,
                parent: meta.parent.clone(),
                ..Default::default()
            };
        }
        if f.agent == Agent::Omp
            && let Some(line) = crate::usage::files::first_line(&f.path, f.agent, &f.home)
            && let Parsed::Meta { title: Some(t), .. } = transcripts::parse(f.agent, &line)
        {
            meta.title = Some(t);
        }
        let redact = store.redaction();
        let agent = f.agent;
        let start = row.offset;
        let mtime = f.mtime_ms;
        let mut tracked = self.tracked.remove(&row.sid).expect("inserted");
        let result = (|| -> rusqlite::Result<(u64, bool)> {
            self.w.begin()?;
            if rewritten {
                self.w.clear_source(row.id)?;
            }
            if row.id == 0 {
                row.id = self.w.put_source(&row)?;
            }
            let mut err = None;
            let mut batch = 0usize;
            let skipped = &mut self.skipped;
            let w = &mut self.w;
            let read = tracked.read_some(agent, &f.home, BATCH_BYTES as u64, |line, off| {
                if err.is_some() {
                    return;
                }
                match transcripts::parse(agent, line) {
                    Parsed::Message(m) => {
                        if meta.id.is_none() {
                            meta.id = m.id.clone();
                        }
                        if meta.cwd.is_none() {
                            meta.cwd = m.cwd.clone();
                        }
                        let pos = row.next_pos;
                        row.next_pos += 1;
                        let ts = m.ts_ms.unwrap_or(if meta.last_ts > 0 {
                            meta.last_ts
                        } else {
                            mtime
                        });
                        meta.last_ts = ts;
                        if meta.started_ms == 0 {
                            meta.started_ms = ts;
                        }
                        if meta.first_user.is_none()
                            && m.role == divider_proto::history::Role::User
                            && !m.text.trim().is_empty()
                        {
                            meta.first_user = Some(transcripts::title(&redact.text(&m.text)));
                        }
                        let text = redact.text(&m.text);
                        for (part, piece) in transcripts::chunks(&text).into_iter().enumerate() {
                            let c = ChunkRow {
                                src: row.id,
                                pos,
                                part: part as u32,
                                role: Some(role_num(m.role)),
                                text: Some(piece.to_owned()),
                                ..Default::default()
                            };
                            if let Err(e) = w.insert_chunk(&c, ts, piece) {
                                err = Some(e);
                                return;
                            }
                            batch += piece.len();
                        }
                        row.last_ms = row.last_ms.max(ts);
                    }
                    Parsed::Meta { id, cwd, title } => {
                        meta.id = meta.id.take().or(id);
                        meta.cwd = meta.cwd.take().or(cwd);
                        if title.is_some() {
                            meta.title = title;
                        }
                    }
                    Parsed::Skip => {}
                    Parsed::Bad => match agent {
                        Agent::Claude => skipped.claude += 1,
                        Agent::Codex => skipped.codex += 1,
                        _ => skipped.omp += 1,
                    },
                }
                // Commit at most every 4 MiB of text.
                if batch >= BATCH_BYTES {
                    batch = 0;
                    row.offset = off + line.len() as u64 + 1;
                    row.meta = serde_json::to_string(&meta).expect("json");
                    if let Err(e) = w
                        .put_source(&row)
                        .and_then(|_| w.commit())
                        .and_then(|()| w.begin())
                    {
                        err = Some(e);
                    }
                }
            });
            if let Some(e) = err {
                return Err(e);
            }
            let more = match read {
                Ok((_, more)) => more,
                Err(e) => {
                    log!("history: cannot read {}: {e}", f.path.display());
                    false
                }
            };
            row.offset = tracked.offset();
            row.file_id = fid.clone();
            row.head_hash = head.clone();
            row.mtime_ms = mtime;
            if row.last_ms == 0 {
                row.last_ms = mtime;
            }
            row.meta = serde_json::to_string(&meta).expect("json");
            self.w.put_source(&row)?;
            self.w.commit()?;
            Ok((row.offset.saturating_sub(start), more))
        })();
        match result {
            Ok(r) => {
                self.tracked.insert(row.sid.clone(), tracked);
                r
            }
            Err(e) => {
                log!("history: ingest {}: {e}", f.path.display());
                let _ = self.w.conn.execute_batch("ROLLBACK");
                (0, false)
            }
        }
    }

    /// Retention, quota, per-session cap and the transcripts switch
    /// (research R13).
    fn retention(&mut self, store: &Arc<Store>) {
        let settings = store.settings();
        let now = store.now_ms();
        let cutoff = now.saturating_sub(u64::from(settings.days) * DAY_MS);
        let mut deleted = false;
        let sessions = store.sessions_dir().to_owned();
        let rows: HashMap<String, SourceRow> = self
            .w
            .sources()
            .unwrap_or_default()
            .into_iter()
            .map(|s| (s.sid.clone(), s))
            .collect();
        // Journals: old segments, old ended journals, the per-session cap.
        let cap = settings.session_cap();
        if let Ok(rd) = std::fs::read_dir(&sessions) {
            for e in rd.flatten() {
                let dir = e.path();
                let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let Some(meta) = files::read_meta(&dir) else {
                    continue;
                };
                let src = rows.get(&format!("s:{name}")).map(|r| r.id);
                if meta.ended_ms.is_some_and(|t| t < cutoff) {
                    let _ = std::fs::remove_dir_all(&dir);
                    if let Some(id) = src {
                        self.tx(|w| w.delete_source(id));
                    }
                    deleted = true;
                    continue;
                }
                deleted |= self.cut_journal(&dir, src, |segs, marks| {
                    // Segments whose last line is older than the window.
                    let mut n = 0;
                    while n + 1 < segs.len() {
                        let last_line = segs[n + 1].0.saturating_sub(1);
                        let t = files::time_of(marks, last_line);
                        if t == 0 || t >= cutoff {
                            break;
                        }
                        n += 1;
                    }
                    (n, "retention")
                });
                deleted |= self.cut_journal(&dir, src, |segs, _| {
                    let mut total: u64 = segs.iter().map(|s| s.2).sum();
                    let mut n = 0;
                    while total > cap && n + 1 < segs.len() {
                        total -= segs[n].2;
                        n += 1;
                    }
                    (n, "size")
                });
            }
        }
        // Transcripts: older than the window, or the switch is off.
        let old: Vec<i64> = rows
            .values()
            .filter(|s| s.kind != KIND_JOURNAL && (!settings.transcripts || s.mtime_ms < cutoff))
            .map(|s| s.id)
            .collect();
        if !old.is_empty() {
            self.tx(|w| old.iter().try_for_each(|id| w.delete_source(*id)));
            deleted = true;
        }
        if !settings.transcripts {
            self.queue.clear();
        }
        deleted |= self.quota(store, settings.limit_bytes());
        if deleted {
            let _ = self.w.vacuum();
        }
    }

    /// Deletes the first `n` segments `pick` chooses, with a `cut` mark.
    fn cut_journal(
        &mut self,
        dir: &Path,
        src: Option<i64>,
        pick: impl FnOnce(&[(u64, PathBuf, u64)], &[Mark]) -> (usize, &'static str),
    ) -> bool {
        let segs = files::segments(dir);
        let marks = files::read_marks(dir);
        let (n, why) = pick(&segs, &marks);
        if n == 0 {
            return false;
        }
        for (first, path, _) in &segs[..n] {
            let _ = std::fs::remove_file(path);
            if let Some(id) = src {
                let first = *first;
                self.tx(|w| w.delete_segment_chunks(id, first));
            }
        }
        if let Ok(mut f) = files::append_file(&dir.join(files::MARKS)) {
            use std::io::Write;
            let m = Mark {
                line: segs[n].0,
                kind: MarkKind::Cut,
                value: why.into(),
            };
            let _ = f.write_all(files::mark_line(&m).as_bytes());
        }
        true
    }

    /// While usage > limit: oldest ended journals and transcripts first,
    /// then oldest segments of live journals, until ≤ 90 % of the limit.
    fn quota(&mut self, store: &Arc<Store>, limit: u64) -> bool {
        let usage =
            |s: &Store| super::files_bytes(s.sessions_dir()) + super::index::index_bytes(&s.dir);
        let mut used = usage(store);
        if used <= limit {
            return false;
        }
        let target = limit / 10 * 9;
        let mut candidates: Vec<(u64, SourceRow, bool)> = Vec::new();
        for s in self.w.sources().unwrap_or_default() {
            let ended = if s.kind == KIND_JOURNAL {
                files::read_meta(Path::new(&s.path)).is_none_or(|m| m.ended_ms.is_some())
            } else {
                true
            };
            candidates.push((s.last_ms, s, ended));
        }
        // Ended first (false < true reversed), then oldest.
        candidates.sort_by_key(|(t, _, ended)| (!*ended, *t));
        for (_, s, ended) in candidates {
            if used <= target {
                break;
            }
            if ended {
                if s.kind == KIND_JOURNAL {
                    let _ = std::fs::remove_dir_all(&s.path);
                }
                self.tx(|w| w.delete_source(s.id));
            } else {
                let dir = PathBuf::from(&s.path);
                self.cut_journal(&dir, Some(s.id), |segs, _| {
                    (usize::from(segs.len() > 1), "size")
                });
            }
            let _ = self.w.vacuum();
            used = usage(store);
        }
        true
    }
}

fn role_num(r: divider_proto::history::Role) -> i64 {
    match r {
        divider_proto::history::Role::User => 0,
        divider_proto::history::Role::Agent => 1,
        divider_proto::history::Role::Tool => 2,
    }
}

pub fn role_of(n: Option<i64>) -> Option<divider_proto::history::Role> {
    Some(match n? {
        0 => divider_proto::history::Role::User,
        1 => divider_proto::history::Role::Agent,
        _ => divider_proto::history::Role::Tool,
    })
}

/// SHA-256 of the first 4 KiB (omp: after a leading title line, which omp
/// rewrites in place).
fn head_hash(f: &Found) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut file = crate::usage::files::open(&f.path, f.agent, &f.home).ok()?;
    let mut buf = vec![0u8; HEAD * 2];
    let mut n = 0;
    while n < buf.len() {
        match file.read(&mut buf[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    let mut data = &buf[..n];
    if f.agent == Agent::Omp
        && data.starts_with(b"{\"type\":\"title\"")
        && let Some(nl) = memchr::memchr(b'\n', data)
    {
        data = &data[nl + 1..];
    }
    let data = &data[..data.len().min(HEAD)];
    Some(Sha256::digest(data).to_vec())
}

/// The file's identity as `source.file_id`.
fn tracked_id(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!("{}:{}", m.ino(), m.dev()))
    }
    #[cfg(not(unix))]
    {
        let created = m
            .created()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(created.to_string())
    }
}

/// Tests: one synchronous pass — journals, transcripts (all queued), and
/// retention — on the calling thread.
#[cfg(test)]
pub(crate) fn run_once(store: &Arc<Store>) {
    let (_tx, rx) = mpsc::channel();
    let status = Arc::new(Mutex::new(Status::default()));
    let mut ix = Indexer::open(Arc::downgrade(store), status, rx).expect("index opens");
    ix.scan_journals(store);
    while let Some(sid) = ix.live.pop_front() {
        if let Some(dir) = sid.journal_dir() {
            ix.ingest_journal(store, dir);
        }
    }
    if store.settings().transcripts {
        ix.discover(store, store.settings().days);
        while let Some(f) = ix.queue.pop_front() {
            while ix.ingest_transcript(store, &f).1 {}
        }
        ix.backfill_done();
    }
    ix.retention(store);
}
