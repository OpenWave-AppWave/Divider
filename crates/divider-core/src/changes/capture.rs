//! Checkpoints (spec 017 research R4, R5; contracts/git.md "Scratch index",
//! "Capture", "Checkpoint commit message"): a persistent scratch index per
//! working tree, `add -A` with large-file exclusions, `write-tree`,
//! `commit-tree --no-gpg-sign` with Divider's identity and trailers, and
//! create-only refs. The owner's index, HEAD, branches and config are never
//! written.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use divider_proto::changes::{MAX_CAPTURE_FILE, MAX_NEW_FILES, MAX_SKIPPED};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::git::{Git, GitError, Kind};
use super::list::raw_path;
use super::paths::Root;

pub const CHECKPOINTS: &str = "refs/divider/checkpoints/";
pub const REVERTS: &str = "refs/divider/reverts/";

/// 16 hex digits of SHA-256 of the root path: the scratch folder's name
/// and the backup ref component.
pub fn tree_id(root: &Path) -> String {
    let d = Sha256::digest(root.as_os_str().as_encoded_bytes());
    d[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// `meta.json` beside a scratch index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScratchMeta {
    pub root: String,
    pub common_dir: String,
    pub created_ms: u64,
    pub last_used_ms: u64,
}

/// A working tree's scratch folder.
#[derive(Debug, Clone)]
pub struct Scratch {
    pub dir: PathBuf,
    pub index: PathBuf,
}

impl Scratch {
    /// `<state>/<id>/` (0700, owned, not a link) with `meta.json` updated.
    pub fn open(state: &Path, root: &Root) -> Result<Scratch, GitError> {
        let dir = state.join(tree_id(&root.root));
        crate::paste::store::ensure_dir(&dir).map_err(|e| GitError::Io(e.to_string()))?;
        let meta_path = dir.join("meta.json");
        let now = crate::now_ms();
        let created = std::fs::read(&meta_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<ScratchMeta>(&b).ok())
            .map_or(now, |m| m.created_ms);
        let meta = ScratchMeta {
            root: root.shown(),
            common_dir: crate::fs::path::display(&root.common_dir),
            created_ms: created,
            last_used_ms: now,
        };
        let tmp = dir.join("meta.json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec(&meta).expect("serializes")).is_ok() {
            let _ = std::fs::rename(&tmp, &meta_path);
        }
        Ok(Scratch {
            index: dir.join("index"),
            dir,
        })
    }

    /// A killed capture's lock (handover, crash): removed before any
    /// capture of this daemon runs.
    pub fn remove_stale_lock(&self) {
        let _ = std::fs::remove_file(self.dir.join("index.lock"));
    }
}

/// Seeds the scratch index when missing or unreadable: a copy of the
/// owner's index (plain read), or `read-tree HEAD` with a split index.
pub fn seed(git: &Git, root: &Root, scratch: &Scratch) -> Result<(), GitError> {
    if scratch.index.exists() {
        let probe = git
            .cmd(&root.root)
            .index(&scratch.index)
            .args(["ls-files", "-z", "--", ":(literal,top).divider-probe-none"])
            .run(Kind::Capture)?;
        if probe.ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&scratch.index);
    }
    let split = git
        .cmd(&root.root)
        .args(["config", "--type=bool", "--get", "core.splitIndex"])
        .run(Kind::Capture)?
        .line()
        == "true"
        || std::fs::read_dir(&root.git_dir).is_ok_and(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("sharedindex."))
        });
    let owner = root.git_dir.join("index");
    if !split && owner.exists() {
        let tmp = scratch.dir.join("index.seed");
        if std::fs::copy(&owner, &tmp).is_ok() && std::fs::rename(&tmp, &scratch.index).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
    }
    let head = git
        .cmd(&root.root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .run(Kind::Capture)?;
    let c = git.cmd(&root.root).index(&scratch.index).arg("read-tree");
    let c = if head.ok() {
        c.arg(head.line())
    } else {
        c.arg("--empty")
    };
    c.ok(Kind::Capture).map(drop)
}

/// The result of `add -A` + `write-tree` against the scratch index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub tree: String,
    /// Paths not captured (larger than 16 MiB, or a newline in the name).
    pub skipped: Vec<String>,
}

/// Why a capture was skipped (too much new data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Snap {
    Taken(Snapshot),
    Skipped(String),
}

/// The working files now as a tree (the live tree of R4).
pub fn snapshot(git: &Git, root: &Root, scratch: &Scratch) -> Result<Snap, GitError> {
    seed(git, root, scratch)?;
    let cands = git
        .cmd(&root.root)
        .index(&scratch.index)
        .args([
            "ls-files",
            "-z",
            "-t",
            "--others",
            "--modified",
            "--exclude-standard",
        ])
        .ok(Kind::Capture)?;
    let mut others = 0usize;
    let mut excluded: Vec<Vec<u8>> = Vec::new();
    for t in cands.stdout.split(|&b| b == 0) {
        if t.len() < 3 {
            continue;
        }
        let (tag, path) = (t[0], &t[2..]);
        if tag == b'?' {
            others += 1;
        }
        let big = std::fs::symlink_metadata(raw_path(&root.root, path))
            .is_ok_and(|m| m.is_file() && m.len() > MAX_CAPTURE_FILE);
        if (big || path.contains(&b'\n')) && !excluded.iter().any(|e| e == path) {
            excluded.push(path.to_vec());
        }
    }
    if others > MAX_NEW_FILES {
        return Ok(Snap::Skipped(format!(
            "{others} new files (more than {MAX_NEW_FILES})"
        )));
    }
    if excluded.len() > MAX_SKIPPED {
        return Ok(Snap::Skipped(format!(
            "{} files larger than 16 MB (more than {MAX_SKIPPED})",
            excluded.len()
        )));
    }
    let mut add =
        git.cmd(&root.root)
            .index(&scratch.index)
            .args(["add", "-A", "--ignore-errors", "--", "."]);
    for p in &excluded {
        let mut spec = std::ffi::OsString::from(":(exclude,literal,top)");
        spec.push(os(p));
        add = add.arg(spec);
    }
    let out = add.run(Kind::Capture)?;
    if !out.ok() {
        // Unreadable files are left out (`--ignore-errors`); a broken
        // repository fails `write-tree` below.
        crate::log!(
            "changes: git add in {} reported: {}",
            root.root.display(),
            super::git::first_lines(&out.stderr)
        );
    }
    if !excluded.is_empty() {
        let mut list = Vec::new();
        for p in &excluded {
            list.extend_from_slice(p);
            list.push(0);
        }
        git.cmd(&root.root)
            .index(&scratch.index)
            .args(["update-index", "-z", "--force-remove", "--stdin"])
            .stdin(list)
            .ok(Kind::Capture)?;
    }
    let tree = git
        .cmd(&root.root)
        .index(&scratch.index)
        .arg("write-tree")
        .ok(Kind::Capture)?
        .line();
    Ok(Snap::Taken(Snapshot {
        tree,
        skipped: excluded
            .iter()
            .map(|p| String::from_utf8_lossy(p).replace('\n', "\\n"))
            .collect(),
    }))
}

fn os(p: &[u8]) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(p).to_os_string()
    }
    #[cfg(not(unix))]
    {
        String::from_utf8_lossy(p).into_owned().into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Edge {
    Start,
    End,
}

impl Edge {
    pub fn as_str(self) -> &'static str {
        match self {
            Edge::Start => "start",
            Edge::End => "end",
        }
    }
}

/// A checkpoint's trailers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Meta {
    pub ns: String,
    pub name: String,
    pub agent: Option<String>,
    pub turn: u64,
    pub edge: Option<Edge>,
    pub time_ms: u64,
    pub worktree: String,
    pub head: Option<String>,
    pub late: bool,
    pub stats: Option<(u32, u32, u32)>,
    pub overlap: Vec<(String, String)>,
    pub skipped: Vec<String>,
    pub error: Option<String>,
}

/// One line, no control characters.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

impl Meta {
    pub fn refname(&self) -> String {
        format!(
            "{CHECKPOINTS}{}/{}/{}",
            self.ns,
            self.turn,
            self.edge.unwrap_or(Edge::Start).as_str()
        )
    }

    /// The commit message (contracts/git.md).
    pub fn message(&self) -> String {
        let edge = self.edge.unwrap_or(Edge::Start).as_str();
        let name: String = clean(&self.name).chars().take(80).collect();
        let mut m = format!("Divider checkpoint: {name} turn {} {edge}\n\n", self.turn);
        let mut t = |k: &str, v: &str| m.push_str(&format!("Divider-{k}: {}\n", clean(v)));
        t("Session", &self.ns);
        t("Name", &self.name);
        if let Some(a) = &self.agent {
            t("Agent", a);
        }
        t("Turn", &self.turn.to_string());
        t("Edge", edge);
        t("Time", &self.time_ms.to_string());
        t("Worktree", &self.worktree);
        t("Head", self.head.as_deref().unwrap_or("unborn"));
        if self.late {
            t("Late", "true");
        }
        if let Some((f, a, d)) = self.stats {
            t("Stats", &format!("{f} {a} {d}"));
        }
        for (ns, name) in &self.overlap {
            t("Overlap", &format!("{ns} {name}"));
        }
        for p in &self.skipped {
            t("Skipped", p);
        }
        if let Some(e) = &self.error {
            t("Error", e);
        }
        m
    }

    /// Reads `Key: value` trailer lines back.
    pub fn parse(trailers: &str) -> Meta {
        let mut m = Meta::default();
        for line in trailers.lines() {
            let Some((k, v)) = line.split_once(": ") else {
                continue;
            };
            let v = v.trim();
            match k {
                "Divider-Session" => m.ns = v.to_owned(),
                "Divider-Name" => m.name = v.to_owned(),
                "Divider-Agent" => m.agent = Some(v.to_owned()),
                "Divider-Turn" => m.turn = v.parse().unwrap_or(0),
                "Divider-Edge" => {
                    m.edge = match v {
                        "start" => Some(Edge::Start),
                        "end" => Some(Edge::End),
                        _ => None,
                    }
                }
                "Divider-Time" => m.time_ms = v.parse().unwrap_or(0),
                "Divider-Worktree" => m.worktree = v.to_owned(),
                "Divider-Head" => m.head = Some(v.to_owned()).filter(|h| h != "unborn"),
                "Divider-Late" => m.late = v == "true",
                "Divider-Stats" => {
                    let n: Vec<u32> = v.split(' ').filter_map(|x| x.parse().ok()).collect();
                    if let [f, a, d] = n[..] {
                        m.stats = Some((f, a, d));
                    }
                }
                "Divider-Overlap" => {
                    if let Some((ns, name)) = v.split_once(' ') {
                        m.overlap.push((ns.to_owned(), name.to_owned()));
                    }
                }
                "Divider-Skipped" => m.skipped.push(v.to_owned()),
                "Divider-Error" => m.error = Some(v.to_owned()),
                _ => {}
            }
        }
        m
    }
}

/// `commit-tree --no-gpg-sign` with Divider's identity.
pub fn commit(
    git: &Git,
    root: &Root,
    tree: &str,
    parent: Option<&str>,
    message: &str,
) -> Result<String, GitError> {
    let mut c = git
        .cmd(&root.root)
        .env("GIT_AUTHOR_NAME", "Divider")
        .env("GIT_AUTHOR_EMAIL", "divider@localhost")
        .env("GIT_COMMITTER_NAME", "Divider")
        .env("GIT_COMMITTER_EMAIL", "divider@localhost")
        .args(["commit-tree", "--no-gpg-sign"]);
    if let Some(p) = parent {
        c = c.args(["-p", p]);
    }
    Ok(c.args(["-F", "-", tree])
        .stdin(message.as_bytes().to_vec())
        .ok(Kind::Capture)?
        .line())
}

/// Creates `refname` → `commit` only if it does not exist; `false` when it
/// already did (another daemon wrote it).
pub fn create_ref(
    git: &Git,
    root: &Root,
    refname: &str,
    commit: &str,
    why: &str,
) -> Result<bool, GitError> {
    let out = git
        .cmd(&root.root)
        .args(["-c", "core.logAllRefUpdates=false", "update-ref", "-m", why])
        .args([refname, commit, ""])
        .run(Kind::Capture)?;
    if out.ok() {
        return Ok(true);
    }
    if out.stderr.contains("already exists") || out.stderr.contains("reference already") {
        return Ok(false);
    }
    Err(GitError::Failed {
        code: out.code,
        stderr: out.stderr,
    })
}

/// `diff-tree --numstat` start..tree: (files, adds, dels); binary files
/// count as files only.
pub fn stats(git: &Git, root: &Root, from: &str, to: &str) -> Result<(u32, u32, u32), GitError> {
    let out = git
        .cmd(&root.root)
        .args([
            "diff-tree",
            "-r",
            "-M",
            "--numstat",
            "-z",
            "--no-ext-diff",
            from,
            to,
            "--",
        ])
        .ok(Kind::Capture)?;
    let mut tokens = out.stdout.split(|&b| b == 0);
    let (mut f, mut a, mut d) = (0u32, 0u32, 0u32);
    while let Some(t) = tokens.next() {
        if t.is_empty() {
            continue;
        }
        let parts: Vec<&[u8]> = t.splitn(3, |&b| b == b'\t').collect();
        if parts.len() < 3 {
            continue;
        }
        if parts[2].is_empty() {
            tokens.next();
            tokens.next();
        }
        f += 1;
        let num = |b: &[u8]| {
            std::str::from_utf8(b)
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
        };
        a = a.saturating_add(num(parts[0]).unwrap_or(0));
        d = d.saturating_add(num(parts[1]).unwrap_or(0));
    }
    Ok((f, a, d))
}

/// What one checkpoint capture produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub commit: String,
    pub tree: String,
    /// The ref was created now (not already there).
    pub created: bool,
}

/// Captures one edge: snapshot (or HEAD's tree with `Divider-Error` when
/// skipped), stats against `start` for end edges, commit, create-only ref.
pub fn checkpoint(
    git: &Git,
    root: &Root,
    scratch: &Scratch,
    mut meta: Meta,
    start: Option<&str>,
) -> Result<Checkpoint, GitError> {
    let head = git
        .cmd(&root.root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .run(Kind::Capture)?;
    let head = head.ok().then(|| head.line());
    meta.head = head.clone();
    let tree = match snapshot(git, root, scratch)? {
        Snap::Taken(s) => {
            meta.skipped = s.skipped;
            s.tree
        }
        Snap::Skipped(reason) => {
            meta.error = Some(reason);
            meta.skipped.clear();
            match &head {
                Some(h) => git
                    .cmd(&root.root)
                    .args(["rev-parse", &format!("{h}^{{tree}}")])
                    .ok(Kind::Capture)?
                    .line(),
                None => super::list::empty_tree(git, root)?,
            }
        }
    };
    if meta.edge == Some(Edge::End)
        && meta.error.is_none()
        && let Some(s) = start
    {
        meta.stats = Some(stats(git, root, s, &tree)?);
    }
    let commit = commit(git, root, &tree, head.as_deref(), &meta.message())?;
    let created = create_ref(git, root, &meta.refname(), &commit, "divider checkpoint")?;
    Ok(Checkpoint {
        commit,
        tree,
        created,
    })
}

/// One checkpoint ref as `for-each-ref` reads it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRow {
    pub refname: String,
    pub commit: String,
    pub meta: Meta,
}

/// Every checkpoint ref of the repository (one `for-each-ref`).
pub fn read_refs(git: &Git, root: &Root, prefix: &str) -> Result<Vec<RefRow>, GitError> {
    read_refs_in(git, &root.root, prefix)
}

/// [`read_refs`] in `dir` (a working tree, or a common git dir whose
/// working tree is gone).
pub fn read_refs_in(git: &Git, dir: &Path, prefix: &str) -> Result<Vec<RefRow>, GitError> {
    let out = git
        .cmd(dir)
        .args([
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(trailers:unfold,only)%00",
            prefix,
        ])
        .ok(Kind::List)?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::new();
    let mut parts = text.split('\0');
    loop {
        let Some(refname) = parts.next() else { break };
        let refname = refname.trim_start_matches('\n');
        if refname.is_empty() {
            break;
        }
        let (Some(commit), Some(trailers)) = (parts.next(), parts.next()) else {
            break;
        };
        rows.push(RefRow {
            refname: refname.to_owned(),
            commit: commit.to_owned(),
            meta: Meta::parse(trailers),
        });
    }
    Ok(rows)
}

/// Paths of `Divider-Skipped` trailers of two checkpoints.
pub fn skipped_of(a: &Meta, b: Option<&Meta>) -> BTreeSet<String> {
    a.skipped
        .iter()
        .chain(b.into_iter().flat_map(|m| m.skipped.iter()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::paths::resolve;
    use super::super::testkit::{self, OwnerLoop, Repo};
    use super::*;

    fn setup(name: &str) -> (Repo, std::sync::Arc<Git>, Root, Scratch) {
        let repo = Repo::new(name);
        let git = testkit::git(name);
        let root = resolve(&git, &repo.root).unwrap();
        let state = testkit::scratch(&format!("{name}-state"));
        let scratch = Scratch::open(&state, &root).unwrap();
        (repo, git, root, scratch)
    }

    fn meta(root: &Root, turn: u64, edge: Edge) -> Meta {
        Meta {
            ns: "0123456789abcdef-1".into(),
            name: "claude-1".into(),
            agent: Some("claude".into()),
            turn,
            edge: Some(edge),
            time_ms: 1_700_000_000_000 + turn,
            worktree: root.shown(),
            ..Meta::default()
        }
    }

    fn files_of(repo: &Repo, commit: &str) -> String {
        repo.git(&["ls-tree", "-r", "--name-only", commit])
    }

    #[test]
    fn trailers_round_trip_through_for_each_ref() {
        let (repo, git, root, scratch) = setup("cap-trailers");
        let mut m = meta(&root, 3, Edge::End);
        m.late = true;
        m.overlap = vec![("0123456789abcdef-2".into(), "reviewer".into())];
        let start = checkpoint(&git, &root, &scratch, meta(&root, 3, Edge::Start), None).unwrap();
        repo.write("a.txt", "one\nchanged\n");
        let end = checkpoint(&git, &root, &scratch, m.clone(), Some(&start.commit)).unwrap();
        assert!(end.created);
        let rows = read_refs(&git, &root, CHECKPOINTS).unwrap();
        assert_eq!(rows.len(), 2);
        let back = rows.iter().find(|r| r.refname.ends_with("/3/end")).unwrap();
        assert_eq!(back.commit, end.commit);
        let mut want = m;
        want.head = back.meta.head.clone();
        want.stats = Some((1, 1, 2));
        assert_eq!(back.meta, want);
        assert!(
            repo.git(&["log", "-1", "--format=%an %ae", &end.commit])
                .contains("Divider divider@localhost")
        );
    }

    #[test]
    fn captures_never_touch_the_owner_state_under_a_parallel_commit_loop() {
        let (repo, git, root, scratch) = setup("cap-invariants");
        let owner = OwnerLoop::start(&repo.root);
        for turn in 1..=200u64 {
            repo.write(&format!("agent/{}.txt", turn % 7), format!("{turn}\n"));
            checkpoint(&git, &root, &scratch, meta(&root, turn, Edge::Start), None).unwrap();
        }
        let commits = owner.stop();
        assert!(commits > 0);
        // And with the owner idle: byte-identical before/after.
        let before = repo.snapshot();
        repo.write("x.txt", "x\n");
        let snap_before = repo.snapshot();
        assert_eq!(before, snap_before);
        checkpoint(&git, &root, &scratch, meta(&root, 500, Edge::Start), None).unwrap();
        assert_eq!(repo.snapshot(), snap_before);
        assert!(repo.git(&["status", "--porcelain"]).contains("?? x.txt"));
    }

    #[test]
    fn signing_config_and_owner_hooks_never_run() {
        let (repo, git, root, scratch) = setup("cap-hooks");
        let marker = repo.root.parent().unwrap().join("hook-ran");
        repo.git(&["config", "commit.gpgSign", "true"]);
        repo.git(&["config", "gpg.program", "/bin/false"]);
        let hooks = repo.git_dir().join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        for h in [
            "reference-transaction",
            "post-index-change",
            "pre-commit",
            "post-commit",
        ] {
            let p = hooks.join(h);
            std::fs::write(&p, format!("#!/bin/sh\necho {h} >> {}\n", marker.display())).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        repo.write("a.txt", "signed?\n");
        let c = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        assert!(c.created);
        assert!(!marker.exists(), "{:?}", std::fs::read_to_string(&marker));
        // And core.hooksPath set by the owner is overridden too.
        repo.git(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        checkpoint(&git, &root, &scratch, meta(&root, 2, Edge::Start), None).unwrap();
        assert!(!marker.exists());
    }

    #[test]
    fn an_existing_ref_is_never_overwritten() {
        let (repo, git, root, scratch) = setup("cap-create-only");
        let first = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        repo.write("a.txt", "other\n");
        let second = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        assert!(first.created && !second.created);
        let now = repo.git(&["rev-parse", &meta(&root, 1, Edge::Start).refname()]);
        assert_eq!(now.trim(), first.commit);
    }

    #[test]
    fn large_untracked_files_are_left_out_and_listed() {
        let (repo, git, root, scratch) = setup("cap-large");
        let big = vec![b'x'; (MAX_CAPTURE_FILE + 1) as usize];
        repo.write("big.bin", &big);
        repo.write("small.txt", "s\n");
        let c = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        let files = files_of(&repo, &c.commit);
        assert!(files.contains("small.txt") && !files.contains("big.bin"));
        let rows = read_refs(&git, &root, CHECKPOINTS).unwrap();
        assert_eq!(rows[0].meta.skipped, vec!["big.bin".to_string()]);
        // A tracked file growing past the cap is removed from the scratch
        // index, never captured stale.
        repo.write("a.txt", "small\n");
        checkpoint(&git, &root, &scratch, meta(&root, 2, Edge::Start), None).unwrap();
        repo.write("a.txt", &big);
        let c3 = checkpoint(&git, &root, &scratch, meta(&root, 3, Edge::Start), None).unwrap();
        assert!(!files_of(&repo, &c3.commit).contains("a.txt"));
    }

    #[test]
    fn too_many_new_files_skip_the_capture_with_a_reason() {
        let (repo, git, root, scratch) = setup("cap-many");
        std::fs::create_dir_all(repo.root.join("gen")).unwrap();
        for i in 0..=MAX_NEW_FILES {
            std::fs::write(repo.root.join(format!("gen/{i}")), "").unwrap();
        }
        let c = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        let rows = read_refs(&git, &root, CHECKPOINTS).unwrap();
        assert!(rows[0].meta.error.as_deref().unwrap().contains("new files"));
        assert_eq!(
            repo.git(&["rev-parse", &format!("{}^{{tree}}", c.commit)]),
            repo.git(&["rev-parse", "HEAD^{tree}"])
        );
    }

    #[test]
    fn a_split_index_repository_seeds_by_read_tree() {
        let (repo, git, root, scratch) = setup("cap-split");
        repo.git(&["config", "core.splitIndex", "true"]);
        repo.git(&["update-index", "--split-index"]);
        repo.write("n.txt", "new\n");
        let before = repo.snapshot();
        let c = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        assert!(files_of(&repo, &c.commit).contains("n.txt"));
        assert!(files_of(&repo, &c.commit).contains("a.txt"));
        assert_eq!(repo.snapshot(), before);
    }

    #[test]
    fn an_unborn_repository_is_captured() {
        let repo = Repo::unborn("cap-unborn");
        let git = testkit::git("cap-unborn");
        let root = resolve(&git, &repo.root).unwrap();
        let scratch = Scratch::open(&testkit::scratch("cap-unborn-state"), &root).unwrap();
        repo.write("first.txt", "1\n");
        let c = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        assert!(files_of(&repo, &c.commit).contains("first.txt"));
        let rows = read_refs(&git, &root, CHECKPOINTS).unwrap();
        assert_eq!(rows[0].meta.head, None);
        assert!(!repo.root.join(".git/index").exists());
    }

    #[test]
    fn equal_content_reuses_the_tree() {
        let (_repo, git, root, scratch) = setup("cap-equal");
        let a = checkpoint(&git, &root, &scratch, meta(&root, 1, Edge::Start), None).unwrap();
        let b = checkpoint(
            &git,
            &root,
            &scratch,
            meta(&root, 1, Edge::End),
            Some(&a.commit),
        )
        .unwrap();
        assert_eq!(a.tree, b.tree);
        assert_ne!(a.commit, b.commit);
    }
}
