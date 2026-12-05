//! Content search (spec 015 research R8): a parallel walk of the root
//! (ignore rules unless asked, include globs, `.git` skipped, links not
//! followed) searching each file with `grep-searcher` (binary files
//! skipped, UTF-16 with BOM decoded); one JSON line per file with matches,
//! capped at 100 matches per file, 10,000 in total and 500 bytes of text.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use divider_proto::fs::{
    CaseMode, SEARCH_INCLUDE_MAX, SEARCH_LINE_MAX, SEARCH_MAX_MATCHES, SEARCH_MAX_PER_FILE,
    SEARCH_QUERY_MAX, SearchFile, SearchMatch, SearchParams, SearchSummary,
};
use divider_proto::rpc::{RpcError, code};
use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};

/// Searches per connection and per daemon.
pub const PER_CONN: usize = 2;
pub const PER_DAEMON: usize = 4;

/// Running searches.
#[derive(Default)]
pub struct Limits {
    running: Mutex<(usize, HashMap<u64, usize>)>,
}

/// A search slot; released when dropped.
pub struct Slot {
    limits: Arc<Limits>,
    conn: u64,
}

impl Limits {
    /// A slot for connection `conn`, or `None` at a limit.
    pub fn take(self: &Arc<Self>, conn: u64) -> Option<Slot> {
        let mut r = self.running.lock().expect("searches");
        let mine = r.1.get(&conn).copied().unwrap_or(0);
        if r.0 >= PER_DAEMON || mine >= PER_CONN {
            return None;
        }
        r.0 += 1;
        r.1.insert(conn, mine + 1);
        Some(Slot {
            limits: self.clone(),
            conn,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut r = self.limits.running.lock().expect("searches");
        r.0 -= 1;
        if let Some(n) = r.1.get_mut(&self.conn) {
            *n -= 1;
            if *n == 0 {
                r.1.remove(&self.conn);
            }
        }
    }
}

/// A checked search.
pub struct Prepared {
    root: PathBuf,
    matcher: RegexMatcher,
    walker: ignore::WalkBuilder,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, message)
}

/// Validates `p` for folder `root` (contracts/streams.md refusals).
pub fn prepare(p: &SearchParams, root: &Path) -> Result<Prepared, RpcError> {
    if p.query.is_empty() || p.query.len() > SEARCH_QUERY_MAX {
        return Err(invalid(format!("the query has 1-{SEARCH_QUERY_MAX} bytes")));
    }
    if p.include.len() > SEARCH_INCLUDE_MAX {
        return Err(invalid(format!(
            "at most {SEARCH_INCLUDE_MAX} file patterns"
        )));
    }
    let mut b = RegexMatcherBuilder::new();
    b.fixed_strings(!p.regex).word(p.word);
    match p.case {
        CaseMode::Smart => b.case_smart(true),
        CaseMode::Sensitive => b.case_insensitive(false),
        CaseMode::Insensitive => b.case_insensitive(true),
    };
    let matcher = b.build(&p.query).map_err(|e| invalid(e.to_string()))?;
    let mut overrides = ignore::overrides::OverrideBuilder::new(root);
    for g in &p.include {
        overrides
            .add(g)
            .map_err(|e| invalid(format!("invalid file pattern {g}: {e}")))?;
    }
    let overrides = overrides
        .build()
        .map_err(|e| invalid(format!("invalid file patterns: {e}")))?;
    let mut walker = ignore::WalkBuilder::new(root);
    walker
        .standard_filters(!p.ignored)
        .hidden(false)
        .follow_links(false)
        .threads(PER_DAEMON)
        .overrides(overrides)
        .filter_entry(|e| e.file_name() != ".git");
    Ok(Prepared {
        root: root.to_path_buf(),
        matcher,
        walker,
    })
}

/// A file reader that stops when the search is cancelled.
struct CancelRead<'a> {
    file: std::fs::File,
    cancel: &'a AtomicBool,
}

impl Read for CancelRead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled"));
        }
        self.file.read(buf)
    }
}

/// Counters shared by the workers.
struct Totals<'a> {
    cancel: &'a AtomicBool,
    matches: AtomicU32,
    files: AtomicU32,
    searched: AtomicU64,
    truncated: AtomicBool,
}

struct Collect<'a> {
    matcher: &'a RegexMatcher,
    totals: &'a Totals<'a>,
    lines: u32,
    matches: Vec<SearchMatch>,
    more: bool,
}

impl Sink for Collect<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, std::io::Error> {
        self.lines += 1;
        if self.totals.cancel.load(Ordering::Relaxed) {
            return Ok(false);
        }
        if self.matches.len() >= SEARCH_MAX_PER_FILE {
            self.more = true;
            return Ok(false);
        }
        if self.totals.matches.fetch_add(1, Ordering::Relaxed) >= SEARCH_MAX_MATCHES {
            self.totals.matches.fetch_sub(1, Ordering::Relaxed);
            self.totals.truncated.store(true, Ordering::Relaxed);
            return Ok(false);
        }
        let line = String::from_utf8_lossy(mat.bytes());
        let line = line.trim_end_matches(['\n', '\r']);
        let mut ranges = Vec::new();
        let _ = self.matcher.find_iter(line.as_bytes(), |m| {
            if m.end() > m.start() {
                ranges.push((m.start(), m.end()));
            }
            true
        });
        let (text, ranges) = window(line, &ranges);
        self.matches.push(SearchMatch {
            line: mat.line_number().unwrap_or(0) as u32,
            text,
            ranges,
        });
        Ok(true)
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// At most 500 bytes of `line` around its first match, cut at UTF-8
/// boundaries with `…` markers; ranges shifted into the result.
pub fn window(line: &str, ranges: &[(usize, usize)]) -> (String, Vec<[u32; 2]>) {
    if line.len() <= SEARCH_LINE_MAX {
        return (
            line.to_owned(),
            ranges.iter().map(|&(a, b)| [a as u32, b as u32]).collect(),
        );
    }
    const MARK: &str = "…";
    let budget = SEARCH_LINE_MAX - 2 * MARK.len();
    let first = ranges.first().map_or(0, |r| r.0);
    let mut start = floor_boundary(line, first.saturating_sub(budget / 4));
    let mut end = floor_boundary(line, start + budget);
    if end == line.len() {
        start = floor_boundary(line, line.len() - budget);
        end = line.len();
    }
    let prefix = if start > 0 { MARK } else { "" };
    let mut text = String::with_capacity(SEARCH_LINE_MAX);
    text.push_str(prefix);
    text.push_str(&line[start..end]);
    if end < line.len() {
        text.push_str(MARK);
    }
    let shift = |x: usize| (x - start + prefix.len()) as u32;
    let ranges = ranges
        .iter()
        .filter(|&&(a, b)| b > start && a < end)
        .map(|&(a, b)| [shift(a.max(start)), shift(b.min(end))])
        .collect();
    (text, ranges)
}

/// Runs the search, handing each file's matches to `emit` (which returns
/// `false` when nobody listens any more); the summary.
pub fn run(
    p: Prepared,
    cancel: &AtomicBool,
    emit: impl Fn(SearchFile) -> bool + Send + Sync,
) -> SearchSummary {
    let started = Instant::now();
    let totals = Totals {
        cancel,
        matches: AtomicU32::new(0),
        files: AtomicU32::new(0),
        searched: AtomicU64::new(0),
        truncated: AtomicBool::new(false),
    };
    let (root, matcher, emit, totals_ref) = (&p.root, &p.matcher, &emit, &totals);
    p.walker.build_parallel().run(|| {
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build();
        Box::new(move |entry| {
            use ignore::WalkState;
            if totals_ref.cancel.load(Ordering::Relaxed)
                || totals_ref.truncated.load(Ordering::Relaxed)
            {
                return WalkState::Quit;
            }
            let Ok(e) = entry else {
                return WalkState::Continue;
            };
            if !e.file_type().is_some_and(|t| t.is_file()) {
                return WalkState::Continue;
            }
            let Ok(mut file) = std::fs::File::open(e.path()) else {
                return WalkState::Continue;
            };
            // Binary: a NUL in the first 8 KiB (like `fs.read`; UTF-16 with
            // a BOM is text), skipped whole; later NULs stop the file's
            // search (`quit`).
            let mut head = Vec::with_capacity(8192);
            let utf16 = |h: &[u8]| h.starts_with(&[0xff, 0xfe]) || h.starts_with(&[0xfe, 0xff]);
            if (&mut file).take(8192).read_to_end(&mut head).is_err()
                || (head.contains(&0) && !utf16(&head))
            {
                return WalkState::Continue;
            }
            totals_ref.searched.fetch_add(1, Ordering::Relaxed);
            let mut sink = Collect {
                matcher,
                totals: totals_ref,
                lines: 0,
                matches: Vec::new(),
                more: false,
            };
            let reader = std::io::Cursor::new(head).chain(CancelRead {
                file,
                cancel: totals_ref.cancel,
            });
            let _ = searcher.search_reader(matcher, reader, &mut sink);
            if sink.matches.is_empty() || totals_ref.cancel.load(Ordering::Relaxed) {
                return WalkState::Continue;
            }
            totals_ref.files.fetch_add(1, Ordering::Relaxed);
            let rel = e.path().strip_prefix(root).unwrap_or(e.path());
            let line = SearchFile {
                file: super::path::display(rel),
                path: super::path::display(e.path()),
                matches: sink.matches,
                more: sink.more,
            };
            if !emit(line) {
                totals_ref.cancel.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }
            WalkState::Continue
        })
    });
    SearchSummary {
        done: true,
        files: totals.files.load(Ordering::Relaxed),
        matches: totals.matches.load(Ordering::Relaxed),
        searched: totals.searched.load(Ordering::Relaxed),
        truncated: totals.truncated.load(Ordering::Relaxed),
        ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(p: &Path, s: &[u8]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn fixture(name: &str) -> PathBuf {
        let r = crate::fs::test_dir(name);
        std::fs::create_dir_all(r.join(".git")).unwrap();
        w(&r.join(".gitignore"), b"out/\n");
        w(
            &r.join("src/a.rs"),
            b"fn Main() {}\nlet main_x = 1;\nmain\n",
        );
        w(&r.join("src/b.txt"), b"nothing here\n");
        w(&r.join("out/gen.rs"), b"main\n");
        w(&r.join("bin.dat"), b"main\0\0\0binary");
        let mut u16 = vec![0xff, 0xfe];
        for c in "utf16 main line\n".encode_utf16() {
            u16.extend(c.to_le_bytes());
        }
        w(&r.join("wide.txt"), &u16);
        r
    }

    fn search(r: &Path, p: SearchParams) -> (Vec<SearchFile>, SearchSummary) {
        let prepared = prepare(&p, r).unwrap();
        let found = Mutex::new(Vec::new());
        let s = run(prepared, &AtomicBool::new(false), |f| {
            found.lock().unwrap().push(f);
            true
        });
        let mut v = found.into_inner().unwrap();
        v.sort_by(|a, b| a.file.cmp(&b.file));
        (v, s)
    }

    fn q(query: &str) -> SearchParams {
        SearchParams {
            root: String::new(),
            query: query.into(),
            ..Default::default()
        }
    }

    fn files(v: &[SearchFile]) -> Vec<String> {
        v.iter().map(|f| f.file.replace('\\', "/")).collect()
    }

    #[test]
    fn literal_case_word_regex_include_ignored_binary() {
        let r = fixture("search-modes");
        let (v, s) = search(&r, q("main"));
        assert_eq!(
            files(&v),
            ["src/a.rs", "wide.txt"],
            "binary and ignored skipped"
        );
        assert_eq!(
            v[0].matches.len(),
            3,
            "smart case: lower query matches Main"
        );
        assert_eq!(v[0].matches[1].ranges, [[4, 8]]);
        assert_eq!((s.files, s.matches, s.truncated), (2, 4, false));
        let (v, _) = search(
            &r,
            SearchParams {
                case: CaseMode::Sensitive,
                ..q("main")
            },
        );
        assert_eq!(v[0].matches.len(), 2);
        let (v, _) = search(&r, q("Main"));
        assert_eq!(v[0].matches.len(), 1, "smart case: upper query is exact");
        let (v, _) = search(
            &r,
            SearchParams {
                word: true,
                ..q("main")
            },
        );
        let lines: Vec<u32> = v[0].matches.iter().map(|m| m.line).collect();
        assert_eq!(lines, [1, 3]);
        let (v, _) = search(
            &r,
            SearchParams {
                regex: true,
                ..q("main_[a-z]")
            },
        );
        assert_eq!(v[0].matches[0].line, 2);
        let (v, _) = search(
            &r,
            SearchParams {
                include: vec!["*.txt".into()],
                ..q("main")
            },
        );
        assert_eq!(files(&v), ["wide.txt"]);
        let (v, _) = search(
            &r,
            SearchParams {
                ignored: true,
                ..q("main")
            },
        );
        assert_eq!(files(&v), ["out/gen.rs", "src/a.rs", "wide.txt"]);
    }

    #[test]
    fn refusals() {
        let r = fixture("search-refuse");
        for p in [
            q(""),
            q(&"x".repeat(1001)),
            SearchParams {
                regex: true,
                ..q("(")
            },
            SearchParams {
                include: vec!["a".into(); 21],
                ..q("x")
            },
            SearchParams {
                include: vec!["a[".into()],
                ..q("x")
            },
        ] {
            let e = prepare(&p, &r).err().unwrap();
            assert_eq!(e.code, code::INVALID_PARAMS, "{p:?}");
        }
    }

    #[test]
    fn caps_and_truncation() {
        let r = crate::fs::test_dir("search-caps");
        let many: String = (0..150).map(|i| format!("hit {i}\n")).collect();
        for i in 0..120 {
            w(&r.join(format!("f{i}.txt")), many.as_bytes());
        }
        let (v, s) = search(&r, q("hit"));
        assert!(v.iter().all(|f| f.matches.len() <= 100));
        assert!(v.iter().any(|f| f.more));
        assert!(s.truncated && s.matches == SEARCH_MAX_MATCHES, "{s:?}");
    }

    #[test]
    fn cancel_stops_and_emit_false_stops() {
        let r = crate::fs::test_dir("search-cancel");
        for i in 0..200 {
            w(&r.join(format!("f{i}.txt")), b"hit\n");
        }
        let p = prepare(&q("hit"), &r).unwrap();
        let s = run(p, &AtomicBool::new(true), |_| true);
        assert_eq!(s.files, 0);
        let p = prepare(&q("hit"), &r).unwrap();
        let n = AtomicU32::new(0);
        let s = run(p, &AtomicBool::new(false), |_| {
            n.fetch_add(1, Ordering::Relaxed) < 2
        });
        assert!(s.files < 200, "{s:?}");
    }

    #[test]
    fn window_cuts_at_char_boundaries() {
        let line = format!("{}needle{}", "é".repeat(400), "x".repeat(400));
        let start = line.find("needle").unwrap();
        let (text, ranges) = window(&line, &[(start, start + 6)]);
        assert!(text.len() <= SEARCH_LINE_MAX, "{}", text.len());
        assert!(text.starts_with('…') && text.ends_with('…'));
        let [a, b] = ranges[0];
        assert_eq!(&text[a as usize..b as usize], "needle");
        let tail = format!("{}needle", "y".repeat(900));
        let (text, ranges) = window(&tail, &[(900, 906)]);
        assert!(text.starts_with('…') && text.ends_with("needle"));
        let [a, b] = ranges[0];
        assert_eq!(&text[a as usize..b as usize], "needle");
        assert_eq!(window("short", &[(0, 1)]), ("short".into(), vec![[0, 1]]));
    }

    #[test]
    fn slots() {
        let l = Arc::new(Limits::default());
        let a = l.take(1).unwrap();
        let _b = l.take(1).unwrap();
        assert!(l.take(1).is_none(), "two per connection");
        let _c = l.take(2).unwrap();
        let _d = l.take(3).unwrap();
        assert!(l.take(4).is_none(), "four per daemon");
        drop(a);
        assert!(l.take(1).is_some());
    }
}
