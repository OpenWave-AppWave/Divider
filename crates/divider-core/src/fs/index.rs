//! Quick-open path index (spec 015 research R7): per root, the relative
//! paths of non-ignored regular files in one string arena, built on first
//! use by a parallel walk (queries see what was found so far), re-walked in
//! the background when used 10 s after the last walk, patched from watched
//! changes, at most 4 kept (LRU) and dropped after 10 idle minutes. Queries
//! use `nucleo-matcher` (fzf syntax, smart case, path-aware).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_proto::fs::{FindItem, FindResult, INDEX_MAX_FILES};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

/// A query on an index walked longer ago than this re-walks it.
pub const REFRESH_AFTER: Duration = Duration::from_secs(10);
/// An index unused this long is dropped.
pub const IDLE_DROP: Duration = Duration::from_secs(600);
pub const MAX_INDEXES: usize = 4;
/// Paths handed from the walker to the index at a time.
const BATCH: usize = 1_000;

/// The relative paths of one root.
#[derive(Default)]
pub struct Paths {
    arena: String,
    /// Start of each path; the end is the next start.
    offsets: Vec<u32>,
}

impl Paths {
    pub fn len(&self) -> usize {
        self.offsets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }

    fn get(&self, i: usize) -> &str {
        let start = self.offsets[i] as usize;
        let end = self
            .offsets
            .get(i + 1)
            .map_or(self.arena.len(), |e| *e as usize);
        &self.arena[start..end]
    }

    fn push(&mut self, rel: &str) {
        self.offsets.push(self.arena.len() as u32);
        self.arena.push_str(rel);
    }

    fn iter(&self) -> impl Iterator<Item = &str> {
        (0..self.len()).map(|i| self.get(i))
    }

    fn contains(&self, rel: &str) -> bool {
        self.iter().any(|p| p == rel)
    }

    /// Without `rel` (rebuilds the arena; patches are rare).
    fn without(&self, rel: &str) -> Paths {
        let mut out = Paths::default();
        for p in self.iter().filter(|p| *p != rel) {
            out.push(p);
        }
        out
    }
}

/// One root's index.
pub struct PathIndex {
    pub root: PathBuf,
    paths: Paths,
    complete: bool,
    capped: bool,
    walked_at: Option<Instant>,
    used_at: Instant,
    refreshing: bool,
}

/// Walks `root` (standard filters, dotfiles kept, `.git` skipped, links
/// not followed), handing relative paths to `batch` until `stop` or the
/// cap; whether the cap was hit.
pub fn walk(root: &Path, stop: &AtomicBool, mut batch: impl FnMut(Vec<String>)) -> bool {
    let (tx, rx) = std::sync::mpsc::sync_channel::<String>(4 * BATCH);
    let quit = Arc::new(AtomicBool::new(false));
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .follow_links(false)
        .threads(threads)
        .filter_entry(|e| e.file_name() != ".git")
        .build_parallel();
    let (root_owned, q) = (root.to_path_buf(), quit.clone());
    let walking = std::thread::spawn(move || {
        walker.run(|| {
            let (tx, root, quit) = (tx.clone(), root_owned.clone(), q.clone());
            Box::new(move |entry| {
                use ignore::WalkState;
                if quit.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let Ok(e) = entry else {
                    return WalkState::Continue;
                };
                if e.file_type().is_some_and(|t| t.is_file())
                    && let Ok(rel) = e.path().strip_prefix(&root)
                    && let Some(rel) = rel.to_str()
                    && tx.send(rel.to_owned()).is_err()
                {
                    return WalkState::Quit;
                }
                WalkState::Continue
            })
        });
    });
    let mut found = 0usize;
    let mut capped = false;
    let mut buf = Vec::with_capacity(BATCH);
    for rel in rx {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if found >= INDEX_MAX_FILES {
            capped = true;
            break;
        }
        found += 1;
        buf.push(rel);
        if buf.len() >= BATCH {
            batch(std::mem::take(&mut buf));
        }
    }
    quit.store(true, Ordering::Relaxed);
    let _ = walking.join();
    if !buf.is_empty() {
        batch(buf);
    }
    capped
}

impl PathIndex {
    fn new(root: PathBuf, now: Instant) -> PathIndex {
        PathIndex {
            root,
            paths: Paths::default(),
            complete: false,
            capped: false,
            walked_at: None,
            used_at: now,
            refreshing: false,
        }
    }

    /// Top `limit` matches of `query`.
    pub fn query(&self, query: &str, limit: usize) -> FindResult {
        let mut result = FindResult {
            indexed: self.paths.len() as u32,
            complete: self.complete,
            capped: self.capped,
            ..Default::default()
        };
        if query.trim().is_empty() {
            return result;
        }
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let mut buf = Vec::new();
        // (score, index) of the best `limit`, kept sorted.
        let mut top: Vec<(u32, usize)> = Vec::with_capacity(limit + 1);
        for (i, p) in self.paths.iter().enumerate() {
            let Some(score) = pattern.score(Utf32Str::new(p, &mut buf), &mut matcher) else {
                continue;
            };
            result.matched += 1;
            if top.len() == limit
                && let Some(&(ws, wi)) = top.last()
                && key(&self.paths, score, i) >= key(&self.paths, ws, wi)
            {
                continue;
            }
            let pos = top
                .binary_search_by(|&(s, j)| key(&self.paths, s, j).cmp(&key(&self.paths, score, i)))
                .unwrap_or_else(|e| e);
            top.insert(pos, (score, i));
            top.truncate(limit);
        }
        let mut indices = Vec::new();
        result.items = top
            .into_iter()
            .map(|(score, i)| {
                let rel = self.paths.get(i);
                indices.clear();
                pattern.indices(Utf32Str::new(rel, &mut buf), &mut matcher, &mut indices);
                indices.sort_unstable();
                indices.dedup();
                FindItem {
                    rel: rel.to_owned(),
                    path: super::path::display(&self.root.join(rel)),
                    score,
                    positions: indices.clone(),
                }
            })
            .collect();
        result
    }
}

/// Ordering of matches: score descending, then shorter, then by path.
fn key(paths: &Paths, score: u32, i: usize) -> (std::cmp::Reverse<u32>, usize, &str) {
    let p = paths.get(i);
    (std::cmp::Reverse(score), p.len(), p)
}

/// The indexes of one daemon.
#[derive(Default)]
pub struct IndexCache {
    map: HashMap<PathBuf, Arc<Mutex<PathIndex>>>,
}

/// What a lookup asks the caller to start.
pub enum Start {
    Nothing,
    /// The first walk (fills the index as it goes).
    Build(Arc<Mutex<PathIndex>>),
    /// A background re-walk (swapped in at the end).
    Refresh(Arc<Mutex<PathIndex>>),
}

impl IndexCache {
    /// The index of `root` (made when missing, evicting the least recently
    /// used beyond 4), marked used at `now`, and the walk to start.
    pub fn get(&mut self, root: &Path, now: Instant) -> (Arc<Mutex<PathIndex>>, Start) {
        self.drop_idle(now);
        if let Some(ix) = self.map.get(root) {
            let mut i = ix.lock().expect("index");
            i.used_at = now;
            let stale = i
                .walked_at
                .is_some_and(|t| now.duration_since(t) > REFRESH_AFTER);
            let start = if i.complete && stale && !i.refreshing {
                i.refreshing = true;
                Start::Refresh(ix.clone())
            } else {
                Start::Nothing
            };
            drop(i);
            return (ix.clone(), start);
        }
        if self.map.len() >= MAX_INDEXES
            && let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, ix)| ix.lock().expect("index").used_at)
                .map(|(k, _)| k.clone())
        {
            self.map.remove(&oldest);
        }
        let ix = Arc::new(Mutex::new(PathIndex::new(root.to_path_buf(), now)));
        self.map.insert(root.to_path_buf(), ix.clone());
        (ix.clone(), Start::Build(ix))
    }

    /// Drops indexes unused for 10 minutes.
    pub fn drop_idle(&mut self, now: Instant) {
        self.map
            .retain(|_, ix| now.duration_since(ix.lock().expect("index").used_at) < IDLE_DROP);
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// A watched path changed: files created or removed under a root are
    /// added or removed (`keep(path)`: the file exists and is not ignored).
    pub fn patch(&self, changed: &Path, mut keep: impl FnMut(&Path) -> bool) {
        for (root, ix) in &self.map {
            let Ok(rel) = changed.strip_prefix(root) else {
                continue;
            };
            let Some(rel) = rel.to_str().filter(|r| !r.is_empty()) else {
                continue;
            };
            let mut i = ix.lock().expect("index");
            if !i.complete {
                continue; // the walk will see it
            }
            let present = i.paths.contains(rel);
            match (present, keep(changed)) {
                (false, true) if i.paths.len() < INDEX_MAX_FILES => i.paths.push(rel),
                (true, false) => i.paths = i.paths.without(rel),
                _ => {}
            }
        }
    }
}

/// Runs the walk `start` asks for, on this (blocking) thread.
pub fn run(start: Start, stop: &AtomicBool) {
    match start {
        Start::Nothing => {}
        Start::Build(ix) => {
            let root = ix.lock().expect("index").root.clone();
            let capped = walk(&root, stop, |batch| {
                let mut i = ix.lock().expect("index");
                for p in &batch {
                    i.paths.push(p);
                }
            });
            let mut i = ix.lock().expect("index");
            i.capped = capped;
            i.complete = true;
            i.walked_at = Some(Instant::now());
        }
        Start::Refresh(ix) => {
            let root = ix.lock().expect("index").root.clone();
            let mut fresh = Paths::default();
            let capped = walk(&root, stop, |batch| {
                for p in &batch {
                    fresh.push(p);
                }
            });
            let mut i = ix.lock().expect("index");
            i.paths = fresh;
            i.capped = capped;
            i.refreshing = false;
            i.walked_at = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }

    fn fixture(name: &str) -> PathBuf {
        let r = crate::fs::test_dir(name);
        std::fs::create_dir_all(r.join(".git")).unwrap();
        w(&r.join(".git/HEAD"));
        w(&r.join(".gitignore"));
        std::fs::write(r.join(".gitignore"), "target/\n").unwrap();
        for f in [
            "src/main.rs",
            "docs/domain.md",
            "src/lib.rs",
            "target/x/main.rs",
            ".env",
        ] {
            w(&r.join(f));
        }
        r
    }

    fn build(r: &Path) -> (IndexCache, Arc<Mutex<PathIndex>>) {
        let mut cache = IndexCache::default();
        let (ix, start) = cache.get(r, Instant::now());
        run(start, &AtomicBool::new(false));
        (cache, ix)
    }

    #[test]
    fn ranking_ignored_and_positions() {
        let r = fixture("index-rank");
        let (_, ix) = build(&r);
        let ix = ix.lock().unwrap();
        assert!(ix.complete && !ix.capped);
        let all: Vec<&str> = ix.paths.iter().collect();
        assert!(
            !all.iter()
                .any(|p| p.starts_with("target") || p.starts_with(".git/"))
        );
        assert!(all.contains(&".env") && all.contains(&".gitignore"));
        let res = ix.query("main", 10);
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(res.items[0].rel, format!("src{sep}main.rs"));
        assert_eq!(res.items[0].positions, [4, 5, 6, 7]);
        assert_eq!(
            res.items[0].path,
            r.join("src/main.rs").display().to_string()
        );
        let empty = ix.query("", 10);
        assert!(empty.items.is_empty() && empty.indexed == ix.paths.len() as u32);
        assert!(
            ix.query("!rs", 10)
                .items
                .iter()
                .all(|i| !i.rel.ends_with(".rs"))
        );
        assert_eq!(ix.query("^docs", 10).items.len(), 1);
    }

    #[test]
    fn limit_ties_and_patches() {
        let r = fixture("index-patch");
        let (cache, ix) = build(&r);
        let n = ix.lock().unwrap().paths.len();
        let res = ix.lock().unwrap().query("s", 2);
        assert_eq!(res.items.len(), 2);
        assert!(res.matched as usize >= 2);
        // A new file in a watched folder is patched in; removing it patches out.
        let f = r.join("src/new_thing.rs");
        w(&f);
        cache.patch(&f, |p| p.is_file());
        assert_eq!(ix.lock().unwrap().paths.len(), n + 1);
        cache.patch(&f, |p| p.is_file()); // no duplicate
        assert_eq!(ix.lock().unwrap().paths.len(), n + 1);
        std::fs::remove_file(&f).unwrap();
        cache.patch(&f, |p| p.is_file());
        assert_eq!(ix.lock().unwrap().paths.len(), n);
        cache.patch(Path::new("/elsewhere/x"), |_| true);
        assert_eq!(ix.lock().unwrap().paths.len(), n);
    }

    #[test]
    fn refresh_picks_up_new_files() {
        let r = fixture("index-refresh");
        let (mut cache, ix) = build(&r);
        w(&r.join("late/added.txt"));
        let t = Instant::now();
        let (_, start) = cache.get(&r, t);
        assert!(matches!(start, Start::Nothing), "fresh index");
        let (_, start) = cache.get(&r, t + REFRESH_AFTER + Duration::from_secs(1));
        assert!(matches!(start, Start::Refresh(_)));
        let (_, again) = cache.get(&r, t + REFRESH_AFTER + Duration::from_secs(2));
        assert!(matches!(again, Start::Nothing), "one refresh at a time");
        run(start, &AtomicBool::new(false));
        assert!(ix.lock().unwrap().query("added", 5).items.len() == 1);
    }

    #[test]
    fn lru_and_idle_drop() {
        let r = fixture("index-lru");
        let roots: Vec<PathBuf> = (0..5).map(|i| r.join(format!("root{i}"))).collect();
        for root in &roots {
            std::fs::create_dir_all(root).unwrap();
        }
        let mut cache = IndexCache::default();
        let t = Instant::now();
        for (i, root) in roots.iter().enumerate() {
            cache.get(root, t + Duration::from_secs(i as u64));
        }
        assert_eq!(cache.len(), MAX_INDEXES);
        assert!(
            !cache.map.contains_key(&roots[0]),
            "least recently used evicted"
        );
        cache.drop_idle(t + Duration::from_secs(4) + IDLE_DROP - Duration::from_millis(1));
        assert_eq!(cache.len(), 1, "only the newest survives");
        cache.drop_idle(t + Duration::from_secs(5) + IDLE_DROP);
        assert!(cache.is_empty());
    }

    #[test]
    fn building_snapshot_is_incomplete() {
        let r = fixture("index-building");
        let mut cache = IndexCache::default();
        let (ix, start) = cache.get(&r, Instant::now());
        assert!(matches!(start, Start::Build(_)));
        let res = ix.lock().unwrap().query("main", 5);
        assert!(!res.complete && res.items.is_empty());
        let stop = AtomicBool::new(true);
        run(start, &stop);
        assert!(ix.lock().unwrap().complete);
    }
}
