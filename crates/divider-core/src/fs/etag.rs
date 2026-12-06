//! Version tags (spec 015 research R4): `<dev>-<ino>-<size>-<mtime_ns>-
//! <sha16>[-r]`. Files up to 16 MiB carry the first 16 hex digits of their
//! SHA-256; `-r` marks a racy tag (mtime within 2 s of when it was made),
//! which never matches on the stat part alone (git's racy-clean rule).

use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use divider_proto::fs::HASH_MAX;
use sha2::{Digest, Sha256};

use super::platform::{self, Identity};

/// A later write within this window may keep size and mtime.
const RACY: Duration = Duration::from_secs(2);

/// The stat part of a tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub id: Identity,
    pub size: u64,
    pub mtime_ns: u128,
}

impl Stat {
    /// Stat of `path` (links followed).
    pub fn of(path: &Path) -> std::io::Result<Stat> {
        let m = std::fs::metadata(path)?;
        let (id, _) = platform::identity(path, true)?;
        Ok(Stat {
            id,
            size: m.len(),
            mtime_ns: mtime_ns(&m),
        })
    }

    fn mtime(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_nanos(self.mtime_ns.min(u64::MAX as u128) as u64)
    }
}

pub fn mtime_ns(m: &std::fs::Metadata) -> u128 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

/// The first 16 hex digits of a SHA-256.
pub fn sha16(digest: &[u8]) -> String {
    crate::upload::hex(&digest[..8])
}

/// The tag of a file with stat `s` and content hash `sha16`, made at `now`.
pub fn make(s: &Stat, sha16: Option<&str>, now: SystemTime) -> String {
    let racy = now.duration_since(s.mtime()).map_or(true, |age| age < RACY);
    format!(
        "{}-{}-{}-{}-{}{}",
        s.id.dev,
        s.id.ino,
        s.size,
        s.mtime_ns,
        sha16.unwrap_or("-"),
        if racy { "-r" } else { "" }
    )
}

/// A parsed tag.
#[derive(Debug, PartialEq, Eq)]
struct Parsed<'a> {
    stat: Stat,
    sha16: Option<&'a str>,
    racy: bool,
}

fn parse(tag: &str) -> Option<Parsed<'_>> {
    let mut it = tag.split('-');
    let dev = it.next()?.parse().ok()?;
    let ino = it.next()?.parse().ok()?;
    let size = it.next()?.parse().ok()?;
    let mtime_ns = it.next()?.parse().ok()?;
    // A missing hash is written as "-", which splits into two empty parts.
    let mut rest: Vec<&str> = it.collect();
    let racy = rest.last() == Some(&"r");
    if racy {
        rest.pop();
    }
    let sha16 = match rest.as_slice() {
        [h] if h.len() == 16 => Some(*h),
        ["", ""] => None,
        _ => return None,
    };
    Some(Parsed {
        stat: Stat {
            id: Identity { dev, ino },
            size,
            mtime_ns,
        },
        sha16,
        racy,
    })
}

/// SHA-256 of a file's content.
pub fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(h.finalize().into());
        }
        h.update(&buf[..n]);
    }
}

/// The current tag of `path`: hashed when ≤ 16 MiB (stat before and after
/// must agree, one retry); `None` when it does not exist.
pub fn current(path: &Path) -> std::io::Result<Option<String>> {
    for _ in 0..2 {
        let before = match Stat::of(path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if before.size > HASH_MAX {
            return Ok(Some(make(&before, None, SystemTime::now())));
        }
        let digest = hash_file(path)?;
        if Stat::of(path).ok() == Some(before) {
            return Ok(Some(make(
                &before,
                Some(&sha16(&digest)),
                SystemTime::now(),
            )));
        }
    }
    Err(std::io::Error::other("file changed while reading"))
}

/// Whether `path`'s current content is the version `tag` names (research
/// R4): stat part equal and not racy; else equal content hash; a tag without
/// a hash matches on the stat part only. A missing file never matches.
pub fn matches(tag: &str, path: &Path) -> std::io::Result<bool> {
    let Some(want) = parse(tag) else {
        return Ok(false);
    };
    let now = match Stat::of(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if now == want.stat && !want.racy {
        return Ok(true);
    }
    match want.sha16 {
        Some(h) if now.size == want.stat.size && now.size <= HASH_MAX => {
            Ok(sha16(&hash_file(path)?) == h)
        }
        Some(_) => Ok(false),
        None => Ok(now == want.stat),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_mtime(p: &Path, t: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn parse_round_trip() {
        let s = Stat {
            id: Identity { dev: 1, ino: 2 },
            size: 3,
            mtime_ns: 4,
        };
        let early = UNIX_EPOCH + Duration::from_nanos(3);
        let t = make(&s, Some("0123456789abcdef"), early);
        assert!(t.ends_with("-r"), "{t}"); // mtime after "now"
        let p = parse(&t).unwrap();
        assert_eq!(
            (p.stat, p.sha16, p.racy),
            (s, Some("0123456789abcdef"), true)
        );
        let t = make(&s, None, SystemTime::now());
        assert_eq!(t, "1-2-3-4--");
        let p = parse(&t).unwrap();
        assert_eq!((p.sha16, p.racy), (None, false));
        assert!(parse("garbage").is_none() && parse("1-2-3-4-short").is_none());
    }

    /// SC-008: a rewrite keeping size and mtime (same second) is detected.
    #[test]
    fn same_size_same_second_rewrite_is_a_conflict() {
        let d = crate::fs::test_dir("etag-racy");
        let f = d.join("a.txt");
        std::fs::write(&f, "aaaa").unwrap();
        let t0 = SystemTime::now();
        set_mtime(&f, t0);
        let tag = current(&f).unwrap().unwrap();
        assert!(tag.ends_with("-r"), "fresh mtime is racy: {tag}");
        assert!(matches(&tag, &f).unwrap());
        // In-place rewrite, same size, mtime restored.
        std::fs::write(&f, "bbbb").unwrap();
        set_mtime(&f, t0);
        assert!(!matches(&tag, &f).unwrap());
    }

    #[test]
    fn identical_content_by_rename_matches_and_old_stat_fast_path() {
        let d = crate::fs::test_dir("etag-rename");
        let f = d.join("a.txt");
        std::fs::write(&f, "same").unwrap();
        set_mtime(&f, SystemTime::now() - Duration::from_secs(60));
        let tag = current(&f).unwrap().unwrap();
        assert!(!tag.ends_with("-r"));
        assert!(matches(&tag, &f).unwrap());
        // An agent writes identical bytes through a temp + rename: new inode.
        let tmp = d.join("tmp");
        std::fs::write(&tmp, "same").unwrap();
        std::fs::rename(&tmp, &f).unwrap();
        assert!(matches(&tag, &f).unwrap());
        std::fs::write(&tmp, "diff").unwrap();
        std::fs::rename(&tmp, &f).unwrap();
        assert!(!matches(&tag, &f).unwrap());
        std::fs::remove_file(&f).unwrap();
        assert!(!matches(&tag, &f).unwrap());
        assert_eq!(current(&f).unwrap(), None);
    }

    #[test]
    fn unhashed_tags_match_on_stat_only() {
        let d = crate::fs::test_dir("etag-big");
        let f = d.join("big");
        std::fs::write(&f, "x").unwrap();
        let old = SystemTime::now() - Duration::from_secs(60);
        set_mtime(&f, old);
        let s = Stat::of(&f).unwrap();
        let tag = make(&s, None, SystemTime::now());
        assert!(matches(&tag, &f).unwrap());
        // Same size and mtime, other bytes: invisible without a hash (the
        // documented limit for files above 16 MiB).
        std::fs::write(&f, "y").unwrap();
        set_mtime(&f, old);
        assert!(matches(&tag, &f).unwrap());
        set_mtime(&f, old + Duration::from_secs(1));
        assert!(!matches(&tag, &f).unwrap());
    }
}
