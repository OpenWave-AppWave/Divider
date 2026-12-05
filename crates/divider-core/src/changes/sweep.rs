//! Retention (spec 017 research R11): 200 newest turns per live session
//! namespace, 7 days after an ended namespace's newest checkpoint, 7 days
//! of revert backups, everything of a vanished working tree at once. One
//! `update-ref --stdin` transaction with old ids per working tree, so a ref
//! recreated meanwhile is never deleted. Never gc.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use divider_proto::changes::{KEEP_DAYS, KEEP_TURNS};

use super::capture::{CHECKPOINTS, REVERTS, RefRow, ScratchMeta, tree_id};
use super::git::{Git, GitError, Kind};

pub const DAY_MS: u64 = 86_400_000;

/// A backup ref: name, commit, `Divider-Time`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub refname: String,
    pub commit: String,
    pub time_ms: u64,
}

/// `<ns>/<turn>/<edge>` of a checkpoint ref.
pub fn parse_ref(refname: &str) -> Option<(&str, u64, &str)> {
    let rest = refname.strip_prefix(CHECKPOINTS)?;
    let mut p = rest.split('/');
    let (ns, turn, edge) = (p.next()?, p.next()?.parse().ok()?, p.next()?);
    p.next().is_none().then_some((ns, turn, edge))
}

/// The refs to delete (name, old id) for one working tree (`rows` already
/// filtered to it).
pub fn expired(
    rows: &[RefRow],
    backups: &[Backup],
    live: &HashSet<String>,
    now_ms: u64,
) -> Vec<(String, String)> {
    let keep_for = KEEP_DAYS * DAY_MS;
    let mut by_ns: BTreeMap<&str, Vec<(&RefRow, u64)>> = BTreeMap::new();
    for r in rows {
        if let Some((ns, turn, _)) = parse_ref(&r.refname) {
            by_ns.entry(ns).or_default().push((r, turn));
        }
    }
    let mut out = Vec::new();
    for (ns, refs) in by_ns {
        if live.contains(ns) {
            let mut turns: Vec<u64> = refs.iter().map(|(_, t)| *t).collect();
            turns.sort_unstable_by(|a, b| b.cmp(a));
            turns.dedup();
            let Some(&oldest_kept) = turns.get(KEEP_TURNS - 1) else {
                continue;
            };
            out.extend(
                refs.iter()
                    .filter(|(_, t)| *t < oldest_kept)
                    .map(|(r, _)| (r.refname.clone(), r.commit.clone())),
            );
        } else {
            let newest = refs.iter().map(|(r, _)| r.meta.time_ms).max().unwrap_or(0);
            if now_ms.saturating_sub(newest) > keep_for {
                out.extend(
                    refs.iter()
                        .map(|(r, _)| (r.refname.clone(), r.commit.clone())),
                );
            }
        }
    }
    out.extend(
        backups
            .iter()
            .filter(|b| now_ms.saturating_sub(b.time_ms) > keep_for)
            .map(|b| (b.refname.clone(), b.commit.clone())),
    );
    out
}

/// Deletes `refs` in one transaction (in `dir`: a working tree or a common
/// git dir); a ref that changed meanwhile fails it and nothing is deleted.
pub fn delete(git: &Git, dir: &Path, refs: &[(String, String)]) -> Result<bool, GitError> {
    if refs.is_empty() {
        return Ok(true);
    }
    let mut input = String::new();
    for (name, old) in refs {
        input.push_str(&format!("delete {name} {old}\n"));
    }
    let out = git
        .cmd(dir)
        .args(["-c", "core.logAllRefUpdates=false", "update-ref", "--stdin"])
        .stdin(input.into_bytes())
        .run(Kind::Capture)?;
    if !out.ok() {
        crate::log!(
            "changes: sweep in {} kept its refs: {}",
            dir.display(),
            super::git::first_lines(&out.stderr)
        );
    }
    Ok(out.ok())
}

/// Backup refs of working tree `root` (`refs/divider/reverts/<id>/<ms>`).
pub fn backups(git: &Git, dir: &Path, root: &Path) -> Result<Vec<Backup>, GitError> {
    let prefix = format!("{REVERTS}{}/", tree_id(root));
    let out = git
        .cmd(dir)
        .args(["for-each-ref", "--format=%(refname) %(objectname)", &prefix])
        .ok(Kind::List)?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (name, commit) = l.split_once(' ')?;
            let ms = name.rsplit('/').next()?.parse().ok()?;
            Some(Backup {
                refname: name.to_owned(),
                commit: commit.to_owned(),
                time_ms: ms,
            })
        })
        .collect())
}

/// Every working tree registered under `state` (`<id>/meta.json`).
pub fn registry(state: &Path) -> Vec<(std::path::PathBuf, ScratchMeta)> {
    let Ok(dir) = std::fs::read_dir(state) else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| {
            let b = std::fs::read(e.path().join("meta.json")).ok()?;
            Some((e.path(), serde_json::from_slice(&b).ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::capture::{self, Edge, Meta, Scratch, read_refs};
    use super::super::paths::resolve;
    use super::super::testkit::{self, Repo};
    use super::*;

    fn row(ns: &str, turn: u64, edge: &str, time_ms: u64) -> RefRow {
        RefRow {
            refname: format!("{CHECKPOINTS}{ns}/{turn}/{edge}"),
            commit: format!("{turn:040}"),
            meta: Meta {
                time_ms,
                ..Meta::default()
            },
        }
    }

    #[test]
    fn live_namespaces_keep_200_turns_ended_ones_7_days() {
        let now = 100 * DAY_MS;
        let mut rows = Vec::new();
        for t in 1..=205 {
            rows.push(row("live-1", t, "start", now));
            rows.push(row("live-1", t, "end", now));
        }
        rows.push(row("old-2", 1, "start", now - 8 * DAY_MS));
        rows.push(row("new-3", 1, "start", now - 6 * DAY_MS));
        let backups = vec![
            Backup {
                refname: "refs/divider/reverts/x/1".into(),
                commit: "c".into(),
                time_ms: now - 8 * DAY_MS,
            },
            Backup {
                refname: "refs/divider/reverts/x/2".into(),
                commit: "d".into(),
                time_ms: now - DAY_MS,
            },
        ];
        let live = HashSet::from(["live-1".to_string()]);
        let gone = expired(&rows, &backups, &live, now);
        let names: HashSet<&str> = gone.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(gone.len(), 5 * 2 + 1 + 1);
        assert!(names.contains(&*format!("{CHECKPOINTS}live-1/5/end")));
        assert!(!names.contains(&*format!("{CHECKPOINTS}live-1/6/start")));
        assert!(names.contains(&*format!("{CHECKPOINTS}old-2/1/start")));
        assert!(!names.contains(&*format!("{CHECKPOINTS}new-3/1/start")));
        assert!(names.contains("refs/divider/reverts/x/1"));
    }

    #[test]
    fn a_ref_recreated_meanwhile_survives_and_owner_refs_are_untouched() {
        let repo = Repo::new("sweep-race");
        let git = testkit::git("sweep-race");
        let root = resolve(&git, &repo.root).unwrap();
        let scratch = Scratch::open(&testkit::scratch("sweep-race-state"), &root).unwrap();
        let m = |turn| Meta {
            ns: "0123456789abcdef-1".into(),
            name: "x".into(),
            turn,
            edge: Some(Edge::Start),
            worktree: root.shown(),
            ..Meta::default()
        };
        capture::checkpoint(&git, &root, &scratch, m(1), None).unwrap();
        capture::checkpoint(&git, &root, &scratch, m(2), None).unwrap();
        let before = repo.snapshot();
        let rows = read_refs(&git, &root, CHECKPOINTS).unwrap();
        let all: Vec<(String, String)> = rows
            .iter()
            .map(|r| (r.refname.clone(), r.commit.clone()))
            .collect();
        // Turn 1's ref is replaced by another commit after the listing.
        let first = &all.iter().find(|(n, _)| n.ends_with("/1/start")).unwrap().0;
        repo.git(&["update-ref", "-d", first]);
        repo.write("a.txt", "again\n");
        capture::checkpoint(&git, &root, &scratch, m(1), None).unwrap();
        assert!(!delete(&git, &root.root, &all).unwrap());
        assert_eq!(read_refs(&git, &root, CHECKPOINTS).unwrap().len(), 2);
        // The fresh listing deletes cleanly.
        let fresh: Vec<(String, String)> = read_refs(&git, &root, CHECKPOINTS)
            .unwrap()
            .iter()
            .map(|r| (r.refname.clone(), r.commit.clone()))
            .collect();
        assert!(delete(&git, &root.root, &fresh).unwrap());
        assert!(read_refs(&git, &root, CHECKPOINTS).unwrap().is_empty());
        assert_eq!(repo.snapshot(), before);
    }
}
