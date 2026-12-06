//! A journal's files (data-model.md SessionMeta, Mark file, Segment):
//! `<first line, 12 digits>.txt` segments, `marks.tsv`, `meta.json`.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use divider_proto::history::{EndReason, Mark, MarkKind, SourceId};
use serde::{Deserialize, Serialize};

/// A segment grows to at most this size.
pub const SEGMENT_BYTES: u64 = 8 * 1024 * 1024;
pub const META_VERSION: u32 = 1;
pub const META: &str = "meta.json";
pub const MARKS: &str = "marks.tsv";

/// `sessions/<lineage>-<id>/meta.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub version: u32,
    pub source: SourceId,
    pub lineage: String,
    pub session: u64,
    pub instance: String,
    pub name: String,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SourceId>,
    pub started_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<EndReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
    pub record: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<SourceId>,
}

/// Creates (or opens for append) a file readable by the owner only.
pub fn append_file(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// Writes `bytes` to `path` through a temporary file and a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut o = OpenOptions::new();
    o.create(true).write(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(bytes)?;
    drop(f);
    std::fs::rename(&tmp, path)
}

pub fn write_meta(dir: &Path, meta: &SessionMeta) -> io::Result<()> {
    write_atomic(
        &dir.join(META),
        &serde_json::to_vec(meta).expect("meta serializes"),
    )
}

/// The journal's meta; `None` when missing, unreadable or of another
/// version (a foreign journal).
pub fn read_meta(dir: &Path) -> Option<SessionMeta> {
    let bytes = std::fs::read(dir.join(META)).ok()?;
    let meta: SessionMeta = serde_json::from_slice(&bytes).ok()?;
    (meta.version == META_VERSION).then_some(meta)
}

pub fn segment_name(first: u64) -> String {
    format!("{first:012}.txt")
}

/// `(first line, path, size)` of each segment, oldest first.
pub fn segments(dir: &Path) -> Vec<(u64, PathBuf, u64)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<_> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let first = name.strip_suffix(".txt")?;
            if first.len() != 12 || !first.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let size = e.metadata().ok()?.len();
            Some((first.parse().ok()?, e.path(), size))
        })
        .collect();
    out.sort_unstable_by_key(|s| s.0);
    out
}

/// Bytes of every file in the journal folder.
pub fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

/// Newest modification time of the folder's files, Unix ms.
pub fn newest_mtime_ms(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.metadata().ok()?.modified().ok())
                .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

/// Complete lines of `path` from byte `off`, at most `max_lines` and
/// `max_bytes` of text; a partial trailing line is not returned. Each item
/// is `(byte offset, text)`.
pub fn read_lines_at(
    path: &Path,
    off: u64,
    max_lines: usize,
    max_bytes: usize,
) -> io::Result<Vec<(u64, String)>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(off))?;
    let mut r = BufReader::new(f);
    let mut out = Vec::new();
    let (mut at, mut bytes, mut buf) = (off, 0usize, Vec::new());
    while out.len() < max_lines {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 || buf.last() != Some(&b'\n') {
            break;
        }
        buf.pop();
        bytes += buf.len();
        if bytes > max_bytes && !out.is_empty() {
            break;
        }
        out.push((at, String::from_utf8_lossy(&buf).into_owned()));
        at += n as u64;
    }
    Ok(out)
}

/// The byte offset of line `line` inside segment `path` (first line
/// `first`), or `None` past its end.
pub fn offset_of(path: &Path, first: u64, line: u64) -> io::Result<Option<u64>> {
    if line < first {
        return Ok(None);
    }
    let mut want = line - first;
    if want == 0 {
        return Ok(Some(0));
    }
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut base = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        for nl in memchr::memchr_iter(b'\n', &buf[..n]) {
            want -= 1;
            if want == 0 {
                return Ok(Some(base + nl as u64 + 1));
            }
        }
        base += n as u64;
    }
}

/// Lines `[from, from + count)` of a journal (fewer when `max_bytes` is
/// reached or the journal ends), as `(line, text)`.
pub fn read_range(
    dir: &Path,
    from: u64,
    count: usize,
    max_bytes: usize,
) -> io::Result<Vec<(u64, String)>> {
    let segs = segments(dir);
    if segs.is_empty() {
        return Ok(Vec::new());
    }
    // Before the first stored line: from there.
    let i = segs.iter().rposition(|s| s.0 <= from).unwrap_or(0);
    let mut out: Vec<(u64, String)> = Vec::new();
    let mut bytes = 0usize;
    let mut line = from;
    for (first, path, _) in &segs[i..] {
        if out.len() >= count || bytes >= max_bytes {
            break;
        }
        let Some(off) = offset_of(path, *first, line.max(*first))? else {
            continue;
        };
        line = line.max(*first);
        for (_, text) in read_lines_at(path, off, count - out.len(), max_bytes - bytes)? {
            bytes += text.len();
            out.push((line, text));
            line += 1;
        }
    }
    Ok(out)
}

/// `(first stored line, last line)` of a journal from its segments; `(0,
/// 0)` when empty.
pub fn line_bounds(dir: &Path) -> (u64, u64) {
    let segs = segments(dir);
    let Some(first) = segs.first().map(|s| s.0) else {
        return (0, 0);
    };
    let (last_first, path, _) = segs.last().expect("non-empty");
    let n = count_lines(path).unwrap_or(0);
    (first, (last_first + n).saturating_sub(1))
}

fn count_lines(path: &Path) -> io::Result<u64> {
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u64;
    loop {
        let r = f.read(&mut buf)?;
        if r == 0 {
            return Ok(n);
        }
        n += memchr::memchr_iter(b'\n', &buf[..r]).count() as u64;
    }
}

pub fn mark_line(m: &Mark) -> String {
    let kind = match m.kind {
        MarkKind::Time => "time",
        MarkKind::Gap => "gap",
        MarkKind::Cut => "cut",
    };
    let value: String = m.value.chars().filter(|c| !c.is_control()).collect();
    format!("{}\t{kind}\t{value}\n", m.line)
}

/// Every complete mark of the journal, in file order.
pub fn read_marks(dir: &Path) -> Vec<Mark> {
    let Ok(text) = std::fs::read_to_string(dir.join(MARKS)) else {
        return Vec::new();
    };
    let complete = text.rfind('\n').map_or("", |i| &text[..i]);
    complete
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '\t');
            let line = it.next()?.parse().ok()?;
            let kind = match it.next()? {
                "time" => MarkKind::Time,
                "gap" => MarkKind::Gap,
                "cut" => MarkKind::Cut,
                _ => return None,
            };
            Some(Mark {
                line,
                kind,
                value: it.next()?.to_owned(),
            })
        })
        .collect()
}

/// The time of `line`: the latest time mark at or before it.
pub fn time_of(marks: &[Mark], line: u64) -> u64 {
    marks
        .iter()
        .filter(|m| m.kind == MarkKind::Time && m.line <= line)
        .filter_map(|m| m.value.parse().ok())
        .next_back()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "divider-hfiles-{}-{}",
            std::process::id(),
            crate::now_ms() ^ rand_u64()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rand_u64() -> u64 {
        let mut b = [0u8; 8];
        getrandom::getrandom(&mut b).unwrap();
        u64::from_le_bytes(b)
    }

    #[test]
    fn segments_lookup_and_partial_lines() {
        let d = tmp();
        std::fs::write(d.join(segment_name(1)), "a\nb\nc\n").unwrap();
        std::fs::write(d.join(segment_name(4)), "d\ne\npartial").unwrap();
        std::fs::write(d.join("other.txt"), "x").unwrap();
        assert_eq!(segments(&d).len(), 2);
        let r = read_range(&d, 2, 10, 1 << 20).unwrap();
        let lines: Vec<_> = r.iter().map(|(n, t)| (*n, t.as_str())).collect();
        assert_eq!(lines, [(2, "b"), (3, "c"), (4, "d"), (5, "e")]);
        assert_eq!(line_bounds(&d), (1, 5));
        // Cut segments: the first stored line moves.
        std::fs::remove_file(d.join(segment_name(1))).unwrap();
        assert_eq!(line_bounds(&d).0, 4);
        assert_eq!(read_range(&d, 2, 10, 1 << 20).unwrap()[0].0, 4);
        let r = read_range(&d, 4, 1, 1 << 20).unwrap();
        assert_eq!(r, vec![(4, "d".to_owned())]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn marks_and_meta_round_trip() {
        let d = tmp();
        let mut f = append_file(&d.join(MARKS)).unwrap();
        for m in [
            Mark {
                line: 1,
                kind: MarkKind::Time,
                value: "100".into(),
            },
            Mark {
                line: 5,
                kind: MarkKind::Gap,
                value: "lost".into(),
            },
            Mark {
                line: 9,
                kind: MarkKind::Time,
                value: "900".into(),
            },
        ] {
            f.write_all(mark_line(&m).as_bytes()).unwrap();
        }
        f.write_all(b"12\ttime").unwrap();
        let marks = read_marks(&d);
        assert_eq!(marks.len(), 3);
        assert_eq!(
            (time_of(&marks, 8), time_of(&marks, 9), time_of(&marks, 0)),
            (100, 900, 0)
        );
        let meta = SessionMeta {
            version: META_VERSION,
            source: SourceId::session("0123456789abcdef", 3),
            lineage: "0123456789abcdef".into(),
            session: 3,
            instance: "i".into(),
            name: "n".into(),
            command: vec![],
            cwd: None,
            project: None,
            agent: None,
            parent: None,
            started_ms: 1,
            ended_ms: None,
            end_reason: None,
            exit_code: None,
            record: true,
            transcript: None,
        };
        write_meta(&d, &meta).unwrap();
        assert_eq!(read_meta(&d), Some(meta.clone()));
        write_meta(&d, &SessionMeta { version: 2, ..meta }).unwrap();
        assert_eq!(read_meta(&d), None, "foreign version");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(d.join(META))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
