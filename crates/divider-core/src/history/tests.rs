//! Spec 019 core tests: SQLite, journals on a real emulator, the index,
//! the indexer (journals, transcripts, retention, quota), read/search.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use divider_proto::history::{EndReason, MarkKind, SourceId};
use divider_proto::rpc::Secret;
use rusqlite::Connection;

use super::files::{self, SessionMeta};
use super::index::{ChunkRow, Reader, SourceRow, Stop, Writer, match_query};
use super::journal::{Erase, Journal, Piece, split};
use super::{Store, indexer};
use crate::settings::HistorySettings;
use crate::vt;

#[test]
fn sqlite_has_fts5_trigram() {
    let db = Connection::open_in_memory().unwrap();
    let opts: Vec<String> = db
        .prepare("PRAGMA compile_options")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(opts.iter().any(|o| o == "ENABLE_FTS5"), "{opts:?}");
    db.execute_batch(
        "CREATE VIRTUAL TABLE fts USING fts5(text, tokenize='trigram', detail=none, \
         content='', contentless_delete=1);
         INSERT INTO fts(rowid, text) VALUES (1, 'Hello Orders_v2 world');
         DELETE FROM fts WHERE rowid = 1;",
    )
    .unwrap();
}

pub(crate) fn tmp(tag: &str) -> PathBuf {
    let mut b = [0u8; 8];
    getrandom::getrandom(&mut b).unwrap();
    let d = std::env::temp_dir().join(format!("dv019-{tag}-{}", u64::from_le_bytes(b)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

const LINEAGE: &str = "0123456789abcdef";

/// A store in a temporary folder: fixed settings, plenty of free space.
pub(crate) fn store(tag: &str) -> (Arc<Store>, PathBuf) {
    store_with(tag, Vec::new())
}

fn store_with(tag: &str, values: Vec<(String, String)>) -> (Arc<Store>, PathBuf) {
    let root = tmp(tag);
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let vals = Arc::new(values);
    let v = vals.clone();
    let s = Store::at(
        root.join("history"),
        LINEAGE,
        "test-instance",
        Box::new(move || {
            (
                1,
                v.iter()
                    .map(|(n, x)| (n.clone(), Secret::new(x.clone())))
                    .collect(),
            )
        }),
        Box::new(|| 1),
        Some(home),
    );
    s.set_settings(HistorySettings::default());
    s.disk.set_free(Some(100 << 30));
    (s, root)
}

fn meta(id: u64, record: bool) -> SessionMeta {
    SessionMeta {
        version: files::META_VERSION,
        source: SourceId::session(LINEAGE, id),
        lineage: LINEAGE.into(),
        session: id,
        instance: "test-instance".into(),
        name: format!("s{id}"),
        command: vec!["sh".into()],
        cwd: Some("/tmp".into()),
        project: None,
        agent: None,
        parent: None,
        started_ms: 1,
        ended_ms: None,
        end_reason: None,
        exit_code: None,
        record,
        transcript: None,
    }
}

struct Rig {
    store: Arc<Store>,
    root: PathBuf,
    term: ghostty_vt::Terminal,
    j: Journal,
}

impl Rig {
    fn new(tag: &str, cols: u16, rows: u16) -> Rig {
        let (store, root) = store(tag);
        Rig::on(store, root, 1, cols, rows)
    }

    fn on(store: Arc<Store>, root: PathBuf, id: u64, cols: u16, rows: u16) -> Rig {
        let term = vt::new_terminal(cols, rows).unwrap();
        let j = Journal::new(store.clone(), &term, meta(id, true));
        Rig {
            store,
            root,
            term,
            j,
        }
    }

    fn feed(&mut self, data: &[u8]) {
        self.j.feed(&mut self.term, data, |t, b| t.vt_write(b));
    }

    fn end(&mut self) {
        self.j.end(&mut self.term, EndReason::Exited, Some(0));
    }

    fn lines(&self) -> Vec<(u64, String)> {
        files::read_range(
            &self.store.journal_dir(&self.j.source),
            1,
            usize::MAX,
            usize::MAX,
        )
        .unwrap()
    }

    fn texts(&self) -> Vec<String> {
        self.lines().into_iter().map(|(_, t)| t).collect()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn split_bounds_pieces_and_isolates_erases() {
    let data = b"a\nb\x1b[2Jc\x1b[3Jd\x1bce";
    let pieces = split(data, 80);
    assert_eq!(
        pieces,
        vec![
            Piece::Bytes(b"a\nb"),
            Piece::Erase(b"\x1b[2J", Erase::Screen),
            Piece::Bytes(b"c"),
            Piece::Erase(b"\x1b[3J", Erase::Scrollback),
            Piece::Bytes(b"d"),
            Piece::Erase(b"\x1bc", Erase::Reset),
            Piece::Bytes(b"e"),
        ]
    );
    let many = "x\n".repeat(1000);
    let pieces = split(many.as_bytes(), 80);
    assert_eq!(pieces.len(), 4);
    let long = vec![b'y'; 100_000];
    assert!(
        split(&long, 10)
            .iter()
            .all(|p| matches!(p, Piece::Bytes(b) if b.len() <= 2560))
    );
}

/// SC-002 in-process: a flood is journaled exactly once, in order.
#[test]
fn flood_of_a_million_lines_is_journaled_exactly() {
    let mut r = Rig::new("flood", 80, 24);
    let mut chunk = String::new();
    for i in 1..=1_000_000u32 {
        chunk.push_str(&i.to_string());
        chunk.push_str("\r\n");
        if chunk.len() >= 64 * 1024 {
            r.feed(chunk.as_bytes());
            chunk.clear();
        }
    }
    r.feed(chunk.as_bytes());
    r.end();
    let lines = r.lines();
    assert_eq!(lines.len(), 1_000_000);
    for (i, (n, t)) in lines.iter().enumerate() {
        assert_eq!(*n, i as u64 + 1);
        assert_eq!(t, &(i + 1).to_string(), "line {n}");
    }
    let marks = files::read_marks(&r.store.journal_dir(&r.j.source));
    assert!(!marks.iter().any(|m| m.kind == MarkKind::Gap), "{marks:?}");
}

#[test]
fn empty_lines_cut_lines_and_wrapped_lines() {
    let mut r = Rig::new("lines", 20, 5);
    r.feed("\r\n".repeat(300).as_bytes());
    r.feed(b"end\r\n");
    let long = "w".repeat(45);
    r.feed(format!("{long}\r\n").as_bytes());
    let huge = "h".repeat(1_000_000);
    r.feed(format!("{huge}\r\nafter\r\n").as_bytes());
    r.end();
    let t = r.texts();
    assert_eq!(&t[..300], vec![String::new(); 300].as_slice());
    assert_eq!(t[300], "end");
    assert_eq!(t[301], long, "a wrapped line is one line");
    assert!(t[302].ends_with(" «cut»") && t[302].len() < 70_000);
    assert_eq!(t[303], "after");
}

#[test]
fn erases_journal_history_and_screen_first() {
    let mut r = Rig::new("erase", 40, 10);
    // Unjournaled lines in history and on screen, then `clear`.
    for i in 0..15 {
        r.feed(format!("pre{i}\r\n").as_bytes());
    }
    r.feed(b"$ clear\r\n\x1b[H\x1b[2J\x1b[3J");
    r.feed(b"post\r\n");
    // RIS split across two reads.
    r.feed(b"ris-before\r\n\x1b");
    r.feed(b"c");
    // ED 3 split across reads.
    for i in 0..12 {
        r.feed(format!("x{i}\r\n").as_bytes());
    }
    r.feed(b"\x1b[3");
    r.feed(b"J");
    r.end();
    let t = r.texts();
    let pre: Vec<String> = (0..15).map(|i| format!("pre{i}")).collect();
    assert_eq!(&t[..15], pre.as_slice());
    assert_eq!(t[15], "$ clear");
    assert_eq!(
        t.iter().filter(|l| l.as_str() == "pre3").count(),
        1,
        "nothing twice"
    );
    assert_eq!(t.iter().filter(|l| l.as_str() == "post").count(), 1);
    assert_eq!(t.iter().filter(|l| l.as_str() == "ris-before").count(), 1);
    for i in 0..12 {
        let x = format!("x{i}");
        assert_eq!(t.iter().filter(|l| **l == x).count(), 1, "{x} in {t:?}");
    }
}

#[test]
fn alternate_screen_leaves_nothing_and_resize_keeps_lines() {
    let mut r = Rig::new("alt", 30, 6);
    r.feed(b"before\r\n");
    r.feed(b"\x1b[?1049h");
    for i in 0..50 {
        r.feed(format!("altline{i}\r\n").as_bytes());
    }
    r.feed(b"\x1b[?1049l");
    for i in 0..20 {
        r.feed(format!("main{i} {}\r\n", "z".repeat(25)).as_bytes());
        if i == 10 {
            r.term.resize(15, 6, 8, 16).unwrap();
        }
    }
    r.end();
    let t = r.texts();
    assert!(!t.iter().any(|l| l.contains("altline")), "{t:?}");
    assert_eq!(t[0], "before");
    for i in 0..20 {
        let want = format!("main{i} {}", "z".repeat(25));
        assert_eq!(t.iter().filter(|l| **l == want).count(), 1, "{want}: {t:?}");
    }
}

#[test]
fn record_toggle_and_forget() {
    let mut r = Rig::new("toggle", 40, 5);
    for i in 0..10 {
        r.feed(format!("a{i}\r\n").as_bytes());
    }
    r.j.set_record(&mut r.term, false);
    for i in 0..10 {
        r.feed(format!("quiet{i}\r\n").as_bytes());
    }
    r.j.set_record(&mut r.term, true);
    for i in 0..10 {
        r.feed(format!("loud{i}\r\n").as_bytes());
    }
    r.end();
    let t = r.texts();
    assert!(!t.iter().any(|l| l.contains("quiet")), "{t:?}");
    assert!(t.iter().any(|l| l == "loud0"));
    let marks = files::read_marks(&r.store.journal_dir(&r.j.source));
    assert!(
        marks
            .iter()
            .any(|m| m.kind == MarkKind::Gap && m.value == "not_recording")
    );
    // Forget: files go, numbering continues.
    let mut r = Rig::new("forget", 40, 5);
    for i in 0..10 {
        r.feed(format!("secret{i}\r\n").as_bytes());
    }
    r.j.flush_history(&mut r.term);
    let before = r.j.next_line;
    assert!(r.j.forget(&mut r.term) > 0);
    assert!(!r.store.journal_dir(&r.j.source).exists());
    for i in 0..10 {
        r.feed(format!("new{i}\r\n").as_bytes());
    }
    r.end();
    let lines = r.lines();
    assert!(!lines.iter().any(|(_, t)| t.contains("secret")));
    assert!(lines.first().unwrap().0 >= before);
}

#[test]
fn journal_redacts_env_values_and_tokens() {
    let value = "s3cr3t-value-0123456789";
    let (store, root) = store_with("redact", vec![("Prod key".into(), value.into())]);
    let mut r = Rig::on(store, root, 1, 200, 5);
    r.feed(format!("export X={value}\r\ntoken ghp_{}\r\n", "A".repeat(36)).as_bytes());
    // A value split across two reads but one logical line.
    r.feed(&value.as_bytes()[..5]);
    r.feed(format!("{}\r\n", &value[5..]).as_bytes());
    r.end();
    let t = r.texts();
    assert_eq!(t[0], "export X=«key:Prod key»");
    assert_eq!(t[1], "token «secret»");
    assert_eq!(t[2], "«key:Prod key»");
    // SC-006: nothing under the folder holds the value.
    for e in walk(&r.store.dir) {
        let bytes = std::fs::read(&e).unwrap_or_default();
        assert!(
            memchr::memmem::find(&bytes, value.as_bytes()).is_none(),
            "{} holds the value",
            e.display()
        );
    }
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn locate_walks_logical_lines_and_live_scan_sees_the_screen() {
    let mut r = Rig::new("locate", 20, 5);
    r.feed(b"first\r\n");
    r.feed(format!("{}\r\n", "L".repeat(30)).as_bytes());
    for i in 0..10 {
        r.feed(format!("n{i}\r\n").as_bytes());
    }
    r.feed(b"on-screen-019");
    r.j.flush_history(&mut r.term);
    // Line 2 is the wrapped one: its first row.
    let rows = r.j.locate(&r.term, 2).unwrap();
    let total = r.term.total_rows().unwrap() as u32;
    let y = total - 1 - rows;
    let text = vt::logical_lines(&r.term, y, y + 1).unwrap();
    assert_eq!(text[0], "L".repeat(30));
    assert!(r.j.locate(&r.term, 999).is_none());
    let hits = r.j.scan(&r.term, "ON-SCREEN");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].on_screen && hits[0].pos >= r.j.next_line);
    // Not recording: nothing.
    r.j.set_record(&mut r.term, false);
    assert!(r.j.scan(&r.term, "on-screen").is_empty());
}

#[test]
fn disk_guard_pauses_with_a_gap() {
    let mut r = Rig::new("guard", 40, 5);
    r.feed(b"one\r\n".repeat(10).as_slice());
    r.j.flush_history(&mut r.term);
    r.store.disk.set_free(Some(super::disk::PAUSE_BYTES - 1));
    r.feed(b"lost-while-full\r\n".repeat(10).as_slice());
    r.j.flush_history(&mut r.term);
    r.store.disk.set_free(Some(super::disk::RESUME_BYTES));
    r.feed(b"back\r\n".repeat(10).as_slice());
    r.end();
    let t = r.texts();
    // Lines still on screen at resume are recorded when they scroll.
    assert!(t.iter().filter(|l| l.contains("lost-while-full")).count() <= 5);
    let marks = files::read_marks(&r.store.journal_dir(&r.j.source));
    assert!(
        marks
            .iter()
            .any(|m| m.kind == MarkKind::Gap && m.value == "disk")
    );
}

#[test]
fn handover_state_keeps_numbering_and_segment() {
    let mut r = Rig::new("handed", 40, 5);
    for i in 0..20 {
        r.feed(format!("h{i}\r\n").as_bytes());
    }
    let h = r.j.handed(&mut r.term);
    let snapshot = vt::vt_snapshot(&r.term).unwrap();
    let json = serde_json::to_string(&h).unwrap();
    let h: super::journal::Handed = serde_json::from_str(&json).unwrap();
    let mut term = vt::new_terminal(40, 5).unwrap();
    term.vt_write(&snapshot);
    let meta = files::read_meta(&r.store.journal_dir(&r.j.source)).unwrap();
    let mut j = Journal::restore(r.store.clone(), &term, meta, h.clone());
    assert_eq!(j.next_line, h.next_line);
    for i in 20..40 {
        j.feed(&mut term, format!("h{i}\r\n").as_bytes(), |t, b| {
            t.vt_write(b)
        });
    }
    j.end(&mut term, EndReason::Exited, None);
    let t = r.texts();
    for i in 0..40 {
        let want = format!("h{i}");
        assert_eq!(t.iter().filter(|l| **l == want).count(), 1, "{want}: {t:?}");
    }
    assert_eq!(files::segments(&r.store.journal_dir(&r.j.source)).len(), 1);
}

#[test]
fn index_orders_by_time_and_deletes_cleanly() {
    let d = tmp("index");
    let path = d.join("index.db");
    let mut w = Writer::open(&path).unwrap();
    let src = w
        .put_source(&SourceRow {
            sid: "t:/x/a.jsonl".into(),
            kind: 1,
            path: "/x/a.jsonl".into(),
            meta: "{}".into(),
            ..Default::default()
        })
        .unwrap();
    for (i, ts) in [(1u64, 3000u64), (2, 1000), (3, 2000), (4, 2000)] {
        let text = format!("needle {i} \"quoted\" żółw");
        w.insert_chunk(
            &ChunkRow {
                src,
                pos: i,
                text: Some(text.clone()),
                ..Default::default()
            },
            ts,
            &text,
        )
        .unwrap();
    }
    let mut r = Reader::open(&d).unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut order = Vec::new();
    r.scan("NEEDLE", &cancel, |c| {
        order.push(c.chunk.pos);
        true
    })
    .unwrap();
    assert_eq!(order[0], 1);
    assert_eq!(*order.last().unwrap(), 2);
    let mut n = 0;
    r.scan("\"quoted\" żół", &cancel, |_| {
        n += 1;
        true
    })
    .unwrap();
    assert_eq!(n, 4);
    assert!(match_query("ab").is_none());
    assert_eq!(match_query("a\"bc").unwrap(), "\"a\"\"b\" AND \"\"\"bc\"");
    // Reader during a writer transaction.
    w.begin().unwrap();
    w.insert_chunk(
        &ChunkRow {
            src,
            pos: 9,
            text: Some("x".into()),
            ..Default::default()
        },
        5000,
        "needle 9",
    )
    .unwrap();
    let mut seen = 0;
    r.scan("needle", &cancel, |_| {
        seen += 1;
        true
    })
    .unwrap();
    assert_eq!(seen, 4, "uncommitted rows are invisible");
    w.commit().unwrap();
    // Cancellation stops the scan.
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(r.scan("needle", &cancel, |_| true), Err(Stop::Cancelled));
    w.delete_source(src).unwrap();
    assert_eq!(w.count("chunk"), 0);
    let fts: i64 = w
        .conn
        .query_row(
            "SELECT count(*) FROM fts WHERE fts MATCH '\"nee\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts, 0);
    drop(r);
    drop(w);
    // Another schema version: rebuild for the writer, a note for readers.
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version = 7")
        .unwrap();
    assert!(matches!(
        Writer::open(&path),
        Err(super::index::OpenError::Rebuild(_))
    ));
    assert!(
        Reader::open(&d)
            .err()
            .unwrap()
            .contains("another Divider version")
    );
    std::fs::remove_dir_all(&d).unwrap();
}

/// A recorded line is found through the indexer and search's read path;
/// retention and the per-session cap remove material.
#[test]
fn indexer_ingests_journals_and_retention_removes_them() {
    let (store, root) = store("ixj");
    let mut r = Rig::on(store.clone(), root.clone(), 7, 80, 24);
    for i in 0..500 {
        r.feed(format!("marker-019 line {i}\r\n").as_bytes());
    }
    r.feed(b"orders_v2 missing\r\n");
    r.end();
    indexer::run_once(&store);
    let mut reader = Reader::open(&store.dir).unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut found = Vec::new();
    reader
        .scan("orders_v2", &cancel, |c| {
            found.push(c);
            true
        })
        .unwrap();
    assert_eq!(found.len(), 1);
    // Re-ingesting a grown journal does not duplicate the tail chunk.
    let mut r2 = Rig::on(store.clone(), root.clone(), 8, 80, 24);
    r2.feed(b"tail-a\r\n");
    r2.j.flush_history(&mut r2.term);
    r2.end();
    indexer::run_once(&store);
    indexer::run_once(&store);
    let mut n = 0;
    reader
        .scan("tail-a", &cancel, |_| {
            n += 1;
            true
        })
        .unwrap();
    assert_eq!(n, 1);
    // history.read around a line.
    let live = std::collections::HashMap::new();
    let res = super::search::read(
        &store,
        &divider_proto::history::ReadParams {
            source: r.j.source.clone(),
            from: 100,
            count: 5,
        },
        &live,
    )
    .unwrap();
    assert_eq!(res.lines[0].text, "marker-019 line 99");
    assert!(res.more_before && res.more_after);
    // Retention: 31 days later the ended journals go, rows included.
    store.set_now(Some(crate::now_ms() + 31 * 24 * 3600 * 1000));
    indexer::run_once(&store);
    assert!(!store.journal_dir(&r.j.source).exists());
    let w = Writer::open(&store.dir.join("index.db")).unwrap();
    assert_eq!(w.count("chunk"), 0);
    drop(r);
    std::mem::forget(r2);
    let _ = std::fs::remove_dir_all(&root);
}

/// A journal larger than one indexer batch (4 MiB) is indexed to its end.
#[test]
fn journal_over_one_batch_is_indexed_to_the_end() {
    let (store, root) = store("ixbig");
    let mut r = Rig::on(store.clone(), root.clone(), 9, 80, 24);
    let mut data = Vec::new();
    for i in 0..400_000 {
        data.extend_from_slice(format!("fill-019 {i}\r\n").as_bytes());
    }
    data.extend_from_slice(b"last-needle-019\r\n");
    for c in data.chunks(64 * 1024) {
        r.feed(c);
    }
    r.end();
    assert!(super::files_bytes(store.sessions_dir()) > 5 << 20);
    indexer::run_once(&store);
    // Journal chunks keep no text: count the index's candidates.
    let mut reader = Reader::open(&store.dir).unwrap().unwrap();
    let mut n = 0;
    reader
        .scan("last-needle-019", &Arc::new(AtomicBool::new(false)), |_| {
            n += 1;
            true
        })
        .unwrap();
    assert_eq!(n, 1);
    drop(r);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn quota_evicts_ended_before_live() {
    let (store, root) = store("quota");
    // Fixed settings skip the 0.1 GB floor: 500 kB.
    let s = HistorySettings {
        max_gb: 0.0005,
        ..Default::default()
    };
    store.set_settings(s.clone());
    let mut ended = Rig::on(store.clone(), root.clone(), 1, 200, 24);
    let line = format!("{}\r\n", "e".repeat(190));
    for _ in 0..3000 {
        ended.feed(line.as_bytes());
    }
    ended.end();
    let mut live = Rig::on(store.clone(), root.clone(), 2, 80, 24);
    live.feed(b"live text\r\n".repeat(100).as_slice());
    live.j.flush_history(&mut live.term);
    live.j.os_flush();
    indexer::run_once(&store);
    let used = super::files_bytes(store.sessions_dir()) + super::index::index_bytes(&store.dir);
    assert!(used <= s.limit_bytes(), "used {used}");
    assert!(
        !store.journal_dir(&ended.j.source).exists(),
        "ended journal evicted"
    );
    assert!(
        store.journal_dir(&live.j.source).exists(),
        "live journal kept"
    );
    std::mem::forget(ended);
    std::mem::forget(live);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn crash_recovery_marks_dead_lineages() {
    let (store, root) = store("recover");
    let dead = SourceId::session("fedcba9876543210", 3);
    let dir = store.journal_dir(&dead);
    std::fs::create_dir_all(&dir).unwrap();
    let mut m = meta(3, true);
    m.source = dead.clone();
    m.lineage = "fedcba9876543210".into();
    files::write_meta(&dir, &m).unwrap();
    let own = store.journal_dir(&SourceId::session(LINEAGE, 4));
    std::fs::create_dir_all(&own).unwrap();
    files::write_meta(&own, &meta(4, true)).unwrap();
    store.recover();
    assert_eq!(
        files::read_meta(&dir).unwrap().end_reason,
        Some(EndReason::DaemonStopped)
    );
    assert!(
        files::read_meta(&own).unwrap().ended_ms.is_none(),
        "own lineage is alive"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn one_indexer_per_folder() {
    let (a, root) = store("elect");
    let b = Store::at(
        a.dir.clone(),
        "1111111111111111",
        "other",
        Box::new(|| (0, Vec::new())),
        Box::new(|| 0),
        None,
    );
    a.elect();
    b.elect();
    assert!(a.is_indexer() && !b.is_indexer());
    a.release();
    // A child forked meanwhile by a parallel test holds the released lock's
    // descriptor until it execs: elect again until it is free.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    b.elect();
    while !b.is_indexer() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
        b.elect();
    }
    assert!(b.is_indexer());
    b.release();
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn symlinked_folder_is_refused() {
    let root = tmp("symlink");
    std::fs::create_dir_all(root.join("real")).unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("history")).unwrap();
    assert!(super::check_dir(&root.join("history")).is_err());
    super::check_dir(&root.join("fresh")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(root.join("fresh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    let _ = std::fs::remove_dir_all(&root);
}

// ---- Transcripts (T025-T029) ----

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/history/testdata");

struct Homes {
    claude: PathBuf,
    claude_sub: PathBuf,
    omp: PathBuf,
    omp_sub: PathBuf,
    codex: PathBuf,
}

fn put(src: &str, dst: &std::path::Path) {
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    std::fs::copy(format!("{FIX}/{src}"), dst).unwrap();
}

fn homes(store: &Store) -> Homes {
    let h = store.user_home.clone().unwrap();
    let claude = h.join(".claude/projects/-tmp/5b1c0e2a.jsonl");
    let claude_sub = h.join(".claude/projects/-tmp/5b1c0e2a/subagents/agent-a1b2.jsonl");
    let omp = h.join(".omp/agent/sessions/--tmp--/2026-12-01_01a2.jsonl");
    let omp_sub = h.join(".omp/agent/sessions/--tmp--/2026-12-01_01a2/sub.jsonl");
    let codex = h.join(".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-0199a1b2.jsonl");
    put("claude/session.jsonl", &claude);
    put("claude/subagent.jsonl", &claude_sub);
    put("omp/session.jsonl", &omp);
    put("omp/subagent.jsonl", &omp_sub);
    put("codex/rollout-sample.jsonl", &codex);
    Homes {
        claude,
        claude_sub,
        omp,
        omp_sub,
        codex,
    }
}

/// `(sid, pos, part, role, text)` of every verified hit of `q`.
fn hits(store: &Store, q: &str) -> Vec<(String, u64, u32, Option<i64>, String)> {
    let Ok(Some(mut r)) = Reader::open(&store.dir) else {
        return Vec::new();
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let mut out = Vec::new();
    let fq = divider_proto::history::fold(q);
    r.scan(q, &cancel, |c| {
        if let Some(t) = &c.chunk.text
            && divider_proto::history::fold(t).contains(&fq)
        {
            out.push((
                c.source.sid.clone(),
                c.chunk.pos,
                c.chunk.part,
                c.chunk.role,
                t.clone(),
            ));
        }
        true
    })
    .unwrap();
    out
}

fn canon(p: &std::path::Path) -> String {
    format!("t:{}", p.canonicalize().unwrap().display())
}

#[test]
fn transcripts_are_extracted_per_agent() {
    let (store, root) = store("tx");
    let h = homes(&store);
    indexer::run_once(&store);
    // Claude: text, tool call, tool result (role tool); thinking not indexed.
    let c = hits(&store, "orders_v2");
    let claude: Vec<_> = c.iter().filter(|x| x.0 == canon(&h.claude)).collect();
    assert_eq!(claude.len(), 2, "{c:?}");
    assert_eq!(
        claude.iter().map(|x| x.3).collect::<Vec<_>>(),
        [Some(2), Some(0)]
    );
    assert!(hits(&store, "hidden-thought").is_empty());
    assert_eq!(hits(&store, "psql -c").len(), 1);
    // Codex: injected context and developer prompt skipped; reasoning too.
    assert!(hits(&store, "environment_context").is_empty());
    assert!(hits(&store, "hidden-reasoning").is_empty());
    let cx: Vec<_> = c.iter().filter(|x| x.0 == canon(&h.codex)).collect();
    assert_eq!(cx.len(), 2, "user message + tool output: {c:?}");
    // omp: thinking excluded, tool call and result indexed.
    assert!(hits(&store, "secret-thinking").is_empty());
    assert_eq!(hits(&store, "lorem_ipsum").len(), 1);
    assert_eq!(hits(&store, "crates/x.rs").len(), 1);
    // Metadata, resume, sub-agent parents.
    let reader = Reader::open(&store.dir).unwrap().unwrap();
    let info = |p: &std::path::Path| {
        let sid = SourceId::parse(&canon(p)).unwrap();
        let row = reader.source(sid.as_str()).unwrap();
        super::search::transcript_info(&sid, row.kind, row.next_pos, &row.meta)
    };
    let ci = info(&h.claude);
    assert_eq!(ci.name, "Lorem ipsum orders_v2 dolor sit amet");
    assert_eq!(
        ci.resume.unwrap().argv,
        ["claude", "--resume", "5b1c0e2a-1111-4c3d-9e8f-000000000001"]
    );
    let oi = info(&h.omp);
    assert_eq!(oi.name, "Lorem title about handover");
    assert_eq!(oi.resume.unwrap().argv[..2], ["omp", "--resume"]);
    assert_eq!(
        info(&h.codex).resume.unwrap().argv[..2],
        ["codex", "resume"]
    );
    let sub = info(&h.claude_sub);
    assert!(sub.resume.is_none());
    assert_eq!(sub.parent.unwrap().as_str(), canon(&h.claude));
    assert!(info(&h.omp_sub).resume.is_none());
    // Skipped: one non-JSON line and one message without content (Claude).
    let st = store.state();
    assert_eq!(
        (st.skipped.claude, st.skipped.omp, st.skipped.codex),
        (2, 0, 0)
    );
    assert_eq!(st.transcripts_indexed, 5);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn transcript_append_partial_truncate_and_rewrite() {
    use std::io::Write;
    let (store, root) = store("txgrow");
    let h = homes(&store);
    indexer::run_once(&store);
    // A partial last line is not ingested until completed.
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&h.omp)
        .unwrap();
    f.write_all(br#"{"type":"message","timestamp":"2026-12-01T10:00:05.000Z","message":{"role":"user","content":"appended-019 x"#).unwrap();
    drop(f);
    indexer::run_once(&store);
    assert!(hits(&store, "appended-019").is_empty());
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&h.omp)
        .unwrap();
    f.write_all(b"\"}}\n").unwrap();
    drop(f);
    indexer::run_once(&store);
    assert_eq!(hits(&store, "appended-019").len(), 1);
    // Rewritten with the same size and new text: re-indexed from 0.
    let text = std::fs::read_to_string(&h.codex).unwrap();
    std::fs::write(
        &h.codex,
        text.replace("Migration applied", "Migration REVERTD"),
    )
    .unwrap();
    indexer::run_once(&store);
    assert!(hits(&store, "Migration applied").is_empty());
    assert_eq!(hits(&store, "Migration REVERTD").len(), 1);
    assert_eq!(
        hits(&store, "orders_v2")
            .iter()
            .filter(|x| x.0 == canon(&h.codex))
            .count(),
        2
    );
    // Truncated: re-read; a gone file: its rows go.
    std::fs::write(&h.claude, "").unwrap();
    indexer::run_once(&store);
    assert!(hits(&store, "psql -c").is_empty());
    std::fs::remove_file(&h.omp).unwrap();
    indexer::run_once(&store);
    assert!(hits(&store, "lorem_ipsum").is_empty());
    // Switch off: transcript rows go at the next pass.
    let s = HistorySettings {
        transcripts: false,
        ..Default::default()
    };
    store.set_settings(s);
    indexer::run_once(&store);
    assert!(hits(&store, "orders_v2").is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_refused_before_open() {
    let (store, root) = store("txlink");
    let outside = root.join("outside.jsonl");
    std::fs::copy(format!("{FIX}/omp/session.jsonl"), &outside).unwrap();
    let dir = store
        .user_home
        .clone()
        .unwrap()
        .join(".omp/agent/sessions/--x--");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("evil.jsonl")).unwrap();
    crate::usage::files::OPENED.lock().unwrap().clear();
    indexer::run_once(&store);
    assert!(hits(&store, "handover flood").is_empty());
    let opened = crate::usage::files::OPENED.lock().unwrap().clone();
    assert!(!opened.iter().any(|p| p == &outside.canonicalize().unwrap()));
    let _ = std::fs::remove_dir_all(&root);
}

/// SC-007: a scan over a 100,000-chunk index stops within 200 ms of its cancel, also while
/// every candidate costs time to verify.
#[test]
fn cancel_stops_a_scan_of_a_large_index_quickly() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    let d = tmp("cancel");
    let mut w = Writer::open(&d.join("index.db")).unwrap();
    let src = w
        .put_source(&SourceRow {
            sid: "t:/x/big.jsonl".into(),
            kind: 1,
            path: "/x/big.jsonl".into(),
            meta: "{}".into(),
            ..Default::default()
        })
        .unwrap();
    w.begin().unwrap();
    for i in 0..100_000u64 {
        let text = format!("needle chunk {i}");
        w.insert_chunk(
            &ChunkRow {
                src,
                pos: i,
                text: Some(text.clone()),
                ..Default::default()
            },
            1_000 + i,
            &text,
        )
        .unwrap();
    }
    w.commit().unwrap();
    let mut r = Reader::open(&d).unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let at = Arc::new(std::sync::Mutex::new(None::<Instant>));
    let stopper = {
        let (cancel, at) = (cancel.clone(), at.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            *at.lock().unwrap() = Some(Instant::now());
            cancel.store(true, Ordering::Relaxed);
        })
    };
    let mut seen = 0u64;
    let result = r.scan("needle", &cancel, |_| {
        seen += 1;
        std::thread::sleep(Duration::from_micros(20));
        true
    });
    let stopped = Instant::now();
    stopper.join().unwrap();
    assert_eq!(result, Err(Stop::Cancelled));
    assert!(seen < 100_000, "the scan finished before its cancel");
    let took = stopped - at.lock().unwrap().unwrap();
    assert!(
        took < Duration::from_millis(200),
        "stopped {took:?} after the cancel"
    );
    drop((r, w));
    let _ = std::fs::remove_dir_all(&d);
}

/// Benchmark size: `DIVIDER_BENCH_MB` MiB (default 32).
fn bench_mb() -> usize {
    std::env::var("DIVIDER_BENCH_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(32)
}

/// Terminal-like output: build lines, test results, warnings with hashes and paths, a log.
fn bench_line(i: usize) -> String {
    match i % 4 {
        0 => format!(
            "   Compiling crate-{} v0.{}.{} (/home/dev/src/project/crates/crate-{})",
            i % 97,
            i % 13,
            i % 7,
            i % 97
        ),
        1 => format!("test history::tests::case_{i} ... ok ({} ms)", i % 500),
        2 => format!(
            "{:016x} src/module_{}/file_{}.rs:{}: warning: unused variable `value_{}`",
            (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            i % 31,
            i % 211,
            i % 900,
            i % 50
        ),
        _ => format!(
            "[{:02}:{:02}:{:02}] GET /api/v1/items/{i} 200 {}b",
            (i / 3600) % 24,
            (i / 60) % 60,
            i % 60,
            100 + i % 9000
        ),
    }
}

/// `mb` MiB of output with a rare marker every 200,000 lines.
fn bench_output(mb: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity((mb << 20) + 256);
    let mut i = 0;
    while data.len() < mb << 20 {
        if i % 200_000 == 1000 {
            data.extend_from_slice(format!("rare-needle-019 {i}").as_bytes());
        } else {
            data.extend_from_slice(bench_line(i).as_bytes());
        }
        data.extend_from_slice(b"\r\n");
        i += 1;
    }
    data
}

/// SC-003: output through the journal vs the bare emulator.
#[test]
#[ignore = "bench: DIVIDER_BENCH_MB (default 32); run in release"]
fn bench_output_overhead() {
    use std::time::Instant;
    let mb = bench_mb();
    let data = bench_output(mb);
    let mut bare = vt::new_terminal(120, 40).unwrap();
    let t = Instant::now();
    for c in data.chunks(64 * 1024) {
        bare.vt_write(c);
    }
    let plain = t.elapsed();
    let mut r = Rig::new("bench-out", 120, 40);
    let t = Instant::now();
    for c in data.chunks(64 * 1024) {
        r.feed(c);
    }
    r.end();
    let recorded = t.elapsed();
    eprintln!(
        "SC-003 {mb} MiB: bare {plain:?}, recorded {recorded:?}, overhead {:.1} %",
        (recorded.as_secs_f64() / plain.as_secs_f64() - 1.0) * 100.0
    );
}

/// T046 / SC-001 / SC-004: index size factor and ingestion rate of journal text, then query
/// latency (first verified hit, and up to 100 verified hits) on that index. The output goes to
/// sessions of at most 256 MiB each (one session keeps at most a quarter of the history limit).
#[test]
#[ignore = "bench: DIVIDER_BENCH_MB (default 32); run in release"]
fn bench_index_size_ingest_and_query() {
    use std::time::Instant;
    let mb = bench_mb();
    let (store, root) = store("bench-ix");
    let mut rigs = Vec::new();
    for (i, part) in (0..mb).step_by(256).map(|s| (mb - s).min(256)).enumerate() {
        let mut r = Rig::on(store.clone(), root.clone(), i as u64 + 1, 160, 40);
        for c in bench_output(part).chunks(64 * 1024) {
            r.feed(c);
        }
        r.end();
        rigs.push(r);
    }
    let journal = super::files_bytes(store.sessions_dir());
    let t = Instant::now();
    indexer::run_once(&store);
    let ingest = t.elapsed();
    let index = super::index::index_bytes(&store.dir);
    eprintln!(
        "journal {:.1} MiB ingested in {ingest:?} ({:.1} MiB/s); index {:.1} MiB = {:.2} × the text",
        journal as f64 / 1048576.0,
        journal as f64 / 1048576.0 / ingest.as_secs_f64(),
        index as f64 / 1048576.0,
        index as f64 / journal as f64
    );
    let mut reader = Reader::open(&store.dir).unwrap().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    for q in [
        "rare-needle-019",
        "warning: unused variable `value_7`",
        "items/99999 200",
    ] {
        let fq = divider_proto::history::fold(q);
        let t = Instant::now();
        let (mut first, mut n) = (None, 0);
        // Journal chunks keep no text: verified against the segment file, as a search does.
        reader
            .scan(q, &cancel, |c| {
                let (Some(seg), Some(off)) = (c.chunk.seg, c.chunk.off) else {
                    return true;
                };
                let path = Path::new(&c.source.path).join(super::files::segment_name(seg));
                for (_, text) in
                    super::files::read_lines_at(&path, off, c.chunk.n as usize, usize::MAX)
                        .unwrap_or_default()
                {
                    if divider_proto::history::fold(&text).contains(&fq) {
                        n += 1;
                        first.get_or_insert_with(|| t.elapsed());
                    }
                }
                n < 100
            })
            .unwrap();
        eprintln!(
            "query {q:?}: first hit {first:?}, {n} hits in {:?}",
            t.elapsed()
        );
    }
    drop(rigs);
    let _ = std::fs::remove_dir_all(&root);
}

/// SC-009: back-fill of a generated Claude transcript tree (rate under the 16 MiB/s throttle).
#[test]
#[ignore = "bench: DIVIDER_BENCH_MB (default 32); run in release"]
fn bench_transcript_backfill() {
    use std::io::Write;
    use std::time::Instant;
    let mb = bench_mb();
    let (store, root) = store("bench-tx");
    let home = store.user_home.clone().unwrap();
    let mut written = 0usize;
    let mut file_n = 0;
    while written < mb << 20 {
        let id = format!("5b1c0e2a-1111-4c3d-9e8f-{file_n:012}");
        let path = home.join(format!(".claude/projects/-tmp/{id}.jsonl"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        for m in 0..2000 {
            let text = format!("{} {}", bench_line(m), bench_line(m + 1));
            let line = serde_json::json!({
                "type": if m % 2 == 0 { "user" } else { "assistant" },
                "message": {"role": if m % 2 == 0 { "user" } else { "assistant" },
                    "content": [{"type": "text", "text": text}]},
                "uuid": format!("u{m}"),
                "timestamp": "2026-12-01T10:00:00.000Z",
                "cwd": "/tmp",
                "sessionId": id,
            });
            let s = format!("{line}\n");
            written += s.len();
            f.write_all(s.as_bytes()).unwrap();
        }
        file_n += 1;
    }
    let t = Instant::now();
    indexer::run_once(&store);
    let took = t.elapsed();
    eprintln!(
        "back-fill {:.1} MiB in {file_n} transcripts: {took:?} ({:.1} MiB/s), index {:.1} MiB",
        written as f64 / 1048576.0,
        written as f64 / 1048576.0 / took.as_secs_f64(),
        super::index::index_bytes(&store.dir) as f64 / 1048576.0
    );
    let _ = std::fs::remove_dir_all(&root);
}
