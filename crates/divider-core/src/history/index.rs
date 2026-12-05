//! The shared index (data-model.md "Index", contracts/storage.md "Index"):
//! SQLite FTS5 trigram, `detail=none`, contentless, rowid = time. One writer
//! (the indexer), any number of read-only searchers.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use divider_proto::history::fold;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

pub const SCHEMA: i64 = 1;
pub const FILE: &str = "index.db";
/// Trigrams in one query.
const MAX_TRIGRAMS: usize = 32;

/// Source kinds stored in `source.kind`.
pub const KIND_JOURNAL: i64 = 0;
pub const KIND_CLAUDE: i64 = 1;
pub const KIND_CODEX: i64 = 2;
pub const KIND_OMP: i64 = 3;

const CREATE: &str = "
CREATE TABLE IF NOT EXISTS source (
  id INTEGER PRIMARY KEY,
  sid TEXT NOT NULL UNIQUE,
  kind INTEGER NOT NULL,
  path TEXT NOT NULL,
  file_id TEXT,
  offset INTEGER NOT NULL DEFAULT 0,
  seg INTEGER,
  next_pos INTEGER NOT NULL DEFAULT 0,
  head_hash BLOB,
  mtime_ms INTEGER NOT NULL,
  last_ms INTEGER NOT NULL,
  meta TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chunk (
  id INTEGER PRIMARY KEY,
  src INTEGER NOT NULL REFERENCES source(id),
  pos INTEGER NOT NULL,
  part INTEGER NOT NULL DEFAULT 0,
  n INTEGER NOT NULL DEFAULT 1,
  seg INTEGER, off INTEGER,
  role INTEGER,
  text TEXT
);
CREATE INDEX IF NOT EXISTS chunk_src ON chunk(src, pos);
CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(text, tokenize='trigram', detail=none,
                                    content='', contentless_delete=1);
CREATE TABLE IF NOT EXISTS home (agent INTEGER NOT NULL, path TEXT NOT NULL,
                                 PRIMARY KEY (agent, path));
CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT);
";

#[derive(Debug)]
pub enum OpenError {
    /// Corrupt or another schema: rename and rebuild.
    Rebuild(String),
    Sql(rusqlite::Error),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Rebuild(r) => write!(f, "index needs a rebuild: {r}"),
            OpenError::Sql(e) => write!(f, "index: {e}"),
        }
    }
}

impl From<rusqlite::Error> for OpenError {
    fn from(e: rusqlite::Error) -> Self {
        OpenError::Sql(e)
    }
}

/// A `source` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceRow {
    pub id: i64,
    pub sid: String,
    pub kind: i64,
    pub path: String,
    pub file_id: Option<String>,
    pub offset: u64,
    pub seg: Option<u64>,
    pub next_pos: u64,
    pub head_hash: Option<Vec<u8>>,
    pub mtime_ms: u64,
    pub last_ms: u64,
    pub meta: String,
}

/// A `chunk` row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChunkRow {
    pub id: i64,
    pub src: i64,
    pub pos: u64,
    pub part: u32,
    pub n: u32,
    pub seg: Option<u64>,
    pub off: Option<u64>,
    pub role: Option<i64>,
    pub text: Option<String>,
}

fn source_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<SourceRow> {
    Ok(SourceRow {
        id: r.get(0)?,
        sid: r.get(1)?,
        kind: r.get(2)?,
        path: r.get(3)?,
        file_id: r.get(4)?,
        offset: r.get::<_, i64>(5)? as u64,
        seg: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
        next_pos: r.get::<_, i64>(7)? as u64,
        head_hash: r.get(8)?,
        mtime_ms: r.get::<_, i64>(9)? as u64,
        last_ms: r.get::<_, i64>(10)? as u64,
        meta: r.get(11)?,
    })
}

const SOURCE_COLS: &str =
    "id, sid, kind, path, file_id, offset, seg, next_pos, head_hash, mtime_ms, last_ms, meta";
const CHUNK_COLS: &str = "id, src, pos, part, n, seg, off, role, text";

fn chunk_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChunkRow> {
    Ok(ChunkRow {
        id: r.get(0)?,
        src: r.get(1)?,
        pos: r.get::<_, i64>(2)? as u64,
        part: r.get::<_, i64>(3)? as u32,
        n: r.get::<_, i64>(4)? as u32,
        seg: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
        off: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
        role: r.get(7)?,
        text: r.get(8)?,
    })
}

/// The indexer's read-write connection.
pub struct Writer {
    pub(super) conn: Connection,
    /// Last rowid time and counter (collision bump).
    last: (u64, u64),
}

impl Writer {
    /// Opens or creates the index; a corrupt file or another schema version
    /// asks for a rebuild.
    pub fn open(path: &Path) -> Result<Writer, OpenError> {
        let existed = path.exists();
        #[cfg(unix)]
        if !existed {
            // 0600 before SQLite opens it.
            crate::history::files::append_file(path).map_err(|e| {
                OpenError::Sql(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                    Some(e.to_string()),
                ))
            })?;
        }
        let conn = Connection::open(path)?;
        if existed {
            let check: String = conn
                .query_row("PRAGMA quick_check", [], |r| r.get(0))
                .unwrap_or_else(|e| e.to_string());
            if check != "ok" {
                return Err(OpenError::Rebuild(format!("quick_check: {check}")));
            }
            let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            if v != SCHEMA {
                return Err(OpenError::Rebuild(format!("schema {v}")));
            }
        } else {
            conn.execute_batch(&format!(
                "PRAGMA page_size=4096; PRAGMA auto_vacuum=INCREMENTAL; \
                 PRAGMA user_version={SCHEMA};"
            ))?;
        }
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-4096; \
             PRAGMA mmap_size=0; PRAGMA temp_store=FILE; PRAGMA busy_timeout=2000;",
        )?;
        conn.execute_batch(CREATE)?;
        Ok(Writer { conn, last: (0, 0) })
    }

    /// A free rowid for a chunk of time `ts_ms`: `(ts_ms << 20) | n`.
    fn rowid(&mut self, ts_ms: u64) -> rusqlite::Result<i64> {
        let ts = ts_ms & ((1 << 42) - 1);
        let mut n = if self.last.0 == ts {
            self.last.1 + 1
        } else {
            0
        };
        loop {
            let id = ((ts << 20) | (n & 0xF_FFFF)) as i64;
            let taken: bool = self
                .conn
                .query_row("SELECT 1 FROM chunk WHERE id = ?1", [id], |_| Ok(true))
                .optional()?
                .unwrap_or(false);
            if !taken || n >= 0xF_FFFF {
                self.last = (ts, n);
                return Ok(id);
            }
            n += 1;
        }
    }

    pub fn begin(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch("BEGIN IMMEDIATE")
    }

    pub fn commit(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch("COMMIT")
    }

    pub fn source(&self, sid: &str) -> rusqlite::Result<Option<SourceRow>> {
        self.conn
            .query_row(
                &format!("SELECT {SOURCE_COLS} FROM source WHERE sid = ?1"),
                [sid],
                source_from,
            )
            .optional()
    }

    pub fn sources(&self) -> rusqlite::Result<Vec<SourceRow>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {SOURCE_COLS} FROM source"))?;
        st.query_map([], source_from)?.collect()
    }

    /// Inserts or updates by `sid`; returns the row id.
    pub fn put_source(&self, s: &SourceRow) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO source (sid, kind, path, file_id, offset, seg, next_pos, head_hash, \
             mtime_ms, last_ms, meta) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT(sid) DO UPDATE SET kind=?2, path=?3, file_id=?4, offset=?5, seg=?6, \
             next_pos=?7, head_hash=?8, mtime_ms=?9, last_ms=?10, meta=?11",
            params![
                s.sid,
                s.kind,
                s.path,
                s.file_id,
                s.offset as i64,
                s.seg.map(|v| v as i64),
                s.next_pos as i64,
                s.head_hash,
                s.mtime_ms as i64,
                s.last_ms as i64,
                s.meta
            ],
        )?;
        self.conn
            .query_row("SELECT id FROM source WHERE sid = ?1", [&s.sid], |r| {
                r.get(0)
            })
    }

    /// Deletes every chunk (and fts row) of source `id`, keeping the row.
    pub fn clear_source(&self, id: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM fts WHERE rowid IN (SELECT id FROM chunk WHERE src = ?1)",
            [id],
        )?;
        self.conn
            .execute("DELETE FROM chunk WHERE src = ?1", [id])?;
        Ok(())
    }

    pub fn delete_source(&self, id: i64) -> rusqlite::Result<()> {
        self.clear_source(id)?;
        self.conn
            .execute("DELETE FROM source WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Inserts a chunk and its fts row (`fts_text` = what is searchable).
    pub fn insert_chunk(
        &mut self,
        c: &ChunkRow,
        ts_ms: u64,
        fts_text: &str,
    ) -> rusqlite::Result<i64> {
        let id = self.rowid(ts_ms)?;
        self.conn.execute(
            &format!("INSERT INTO chunk ({CHUNK_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)"),
            params![
                id,
                c.src,
                c.pos as i64,
                c.part as i64,
                c.n as i64,
                c.seg.map(|v| v as i64),
                c.off.map(|v| v as i64),
                c.role,
                c.text
            ],
        )?;
        self.conn.execute(
            "INSERT INTO fts (rowid, text) VALUES (?1, ?2)",
            params![id, fts_text],
        )?;
        Ok(id)
    }

    pub fn delete_chunk(&self, id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM fts WHERE rowid = ?1", [id])?;
        self.conn.execute("DELETE FROM chunk WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Chunks of a journal starting in segment `seg` (retention cuts).
    pub fn delete_segment_chunks(&self, src: i64, seg: u64) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM fts WHERE rowid IN (SELECT id FROM chunk WHERE src = ?1 AND seg = ?2)",
            params![src, seg as i64],
        )?;
        self.conn.execute(
            "DELETE FROM chunk WHERE src = ?1 AND seg = ?2",
            params![src, seg as i64],
        )?;
        Ok(())
    }

    /// The newest chunk of a source (the open tail of a journal).
    pub fn last_chunk(&self, src: i64) -> rusqlite::Result<Option<ChunkRow>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {CHUNK_COLS} FROM chunk WHERE src = ?1 ORDER BY pos DESC, part DESC \
                     LIMIT 1"
                ),
                [src],
                chunk_from,
            )
            .optional()
    }

    pub fn meta_get(&self, k: &str) -> Option<String> {
        self.conn
            .query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn meta_set(&self, k: &str, v: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO meta (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = ?2",
            [k, v],
        )?;
        Ok(())
    }

    pub fn homes(&self) -> rusqlite::Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare("SELECT agent, path FROM home")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    pub fn add_home(&self, agent: i64, path: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO home (agent, path) VALUES (?1, ?2)",
            params![agent, path],
        )?;
        Ok(())
    }

    pub fn remove_home(&self, agent: i64, path: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM home WHERE agent = ?1 AND path = ?2",
            params![agent, path],
        )?;
        Ok(())
    }

    pub fn optimize(&self) -> rusqlite::Result<()> {
        self.conn
            .execute_batch("INSERT INTO fts(fts) VALUES('optimize');")
    }

    pub fn vacuum(&self) -> rusqlite::Result<()> {
        self.conn
            .execute_batch("PRAGMA incremental_vacuum; PRAGMA wal_checkpoint(TRUNCATE);")
    }

    pub fn count(&self, table: &str) -> i64 {
        // `table` is one of our own names, never input.
        self.conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(-1)
    }
}

/// The FTS5 query for `query`: the AND of its distinct folded trigrams,
/// each quoted, at most 32 spread over the query. Bound as a parameter.
pub fn match_query(query: &str) -> Option<String> {
    let chars: Vec<char> = fold(query).chars().collect();
    if chars.len() < 3 {
        return None;
    }
    let mut grams: Vec<String> = Vec::new();
    for w in chars.windows(3) {
        let g: String = w.iter().collect();
        if !grams.contains(&g) {
            grams.push(g);
        }
    }
    if grams.len() > MAX_TRIGRAMS {
        let n = grams.len();
        grams = (0..MAX_TRIGRAMS)
            .map(|i| grams[i * (n - 1) / (MAX_TRIGRAMS - 1)].clone())
            .collect();
    }
    Some(
        grams
            .iter()
            .map(|g| format!("\"{}\"", g.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" AND "),
    )
}

/// A searcher's read-only connection.
pub struct Reader {
    conn: Connection,
}

/// A candidate chunk with its source.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub chunk: ChunkRow,
    pub source: SourceRow,
}

/// What stopped an index scan early.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    Error(String),
}

impl Reader {
    /// `None` when there is no index yet; `Err` with the note when it is of
    /// another schema.
    pub fn open(dir: &Path) -> Result<Option<Reader>, String> {
        let path = dir.join(FILE);
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("index unavailable: {e}"))?;
        let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
        let _ = conn.execute_batch("PRAGMA cache_size=-4096; PRAGMA mmap_size=0;");
        let v: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| format!("index unavailable: {e}"))?;
        if v != SCHEMA {
            return Err(
                "index unavailable: indexed by another Divider version (live screens only)".into(),
            );
        }
        Ok(Some(Reader { conn }))
    }

    /// Calls `each` for candidates of `query`, newest first, until it
    /// returns `false`; `cancel` (checked every 1,000 VM steps and per row)
    /// stops the scan.
    pub fn scan(
        &mut self,
        query: &str,
        cancel: &Arc<AtomicBool>,
        mut each: impl FnMut(Candidate) -> bool,
    ) -> Result<(), Stop> {
        let Some(m) = match_query(query) else {
            return Ok(());
        };
        let flag = cancel.clone();
        let _ = self
            .conn
            .progress_handler(1000, Some(move || flag.load(Ordering::Relaxed)));
        let r = self.scan_inner(&m, cancel, &mut each);
        let _ = self.conn.progress_handler(0, None::<fn() -> bool>);
        r
    }

    fn scan_inner(
        &self,
        m: &str,
        cancel: &Arc<AtomicBool>,
        each: &mut impl FnMut(Candidate) -> bool,
    ) -> Result<(), Stop> {
        let err = |e: rusqlite::Error| {
            if cancel.load(Ordering::Relaxed) {
                Stop::Cancelled
            } else {
                Stop::Error(e.to_string())
            }
        };
        let mut ids = self
            .conn
            .prepare("SELECT rowid FROM fts WHERE fts MATCH ?1 ORDER BY rowid DESC")
            .map_err(err)?;
        let mut chunk = self
            .conn
            .prepare_cached(&format!("SELECT {CHUNK_COLS} FROM chunk WHERE id = ?1"))
            .map_err(err)?;
        let mut source = self
            .conn
            .prepare_cached(&format!("SELECT {SOURCE_COLS} FROM source WHERE id = ?1"))
            .map_err(err)?;
        let mut cache: Option<SourceRow> = None;
        let mut rows = ids.query([m]).map_err(err)?;
        while let Some(row) = rows.next().map_err(err)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(Stop::Cancelled);
            }
            let id: i64 = row.get(0).map_err(err)?;
            let Some(c) = chunk.query_row([id], chunk_from).optional().map_err(err)? else {
                continue;
            };
            let s = match &cache {
                Some(s) if s.id == c.src => s.clone(),
                _ => {
                    let Some(s) = source
                        .query_row([c.src], source_from)
                        .optional()
                        .map_err(err)?
                    else {
                        continue;
                    };
                    cache = Some(s.clone());
                    s
                }
            };
            if !each(Candidate {
                chunk: c,
                source: s,
            }) {
                break;
            }
        }
        Ok(())
    }

    pub fn source(&self, sid: &str) -> Option<SourceRow> {
        self.conn
            .query_row(
                &format!("SELECT {SOURCE_COLS} FROM source WHERE sid = ?1"),
                [sid],
                source_from,
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Transcript chunks of `src` with `pos` in `[from, to)`.
    pub fn chunks(&self, src: i64, from: u64, to: u64) -> rusqlite::Result<Vec<ChunkRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {CHUNK_COLS} FROM chunk WHERE src = ?1 AND pos >= ?2 AND pos < ?3 \
             ORDER BY pos, part"
        ))?;
        st.query_map(params![src, from as i64, to as i64], chunk_from)?
            .collect()
    }

    pub fn counts(&self) -> (u32, Option<u64>, divider_proto::history::Skipped) {
        let transcripts: i64 = self
            .conn
            .query_row("SELECT count(*) FROM source WHERE kind != 0", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        let oldest: Option<i64> = self
            .conn
            .query_row("SELECT min(id) FROM chunk", [], |r| r.get(0))
            .unwrap_or(None);
        let skipped = self
            .conn
            .query_row("SELECT v FROM meta WHERE k = 'skipped'", [], |r| {
                r.get::<_, String>(0)
            })
            .ok()
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        (
            transcripts as u32,
            oldest.map(|id| (id as u64) >> 20),
            skipped,
        )
    }
}

/// Bytes of `index.db` and its WAL/SHM files.
pub fn index_bytes(dir: &Path) -> u64 {
    ["index.db", "index.db-wal", "index.db-shm"]
        .iter()
        .filter_map(|n| std::fs::metadata(dir.join(n)).ok())
        .map(|m| m.len())
        .sum()
}

/// Moves a bad index aside (`index.db.old`) so a new one is built.
pub fn set_aside(dir: &Path) -> std::io::Result<PathBuf> {
    let old = dir.join("index.db.old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(dir.join(FILE), &old)?;
    for ext in ["index.db-wal", "index.db-shm"] {
        let _ = std::fs::remove_file(dir.join(ext));
    }
    Ok(old)
}
