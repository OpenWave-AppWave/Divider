//! Replay byte source: a recorded workload fed to a pane deterministically (FR-007b).
//!
//! Two formats (contracts/workloads.md): raw `.vt` bytes streamed as fast as the engine's
//! backpressure allows, and asciicast v2 `.cast` files whose output events are written at
//! their recorded times. Input from the user is dropped and resizes are ignored: a recording
//! cannot react to either. The source exits with code 0 after the last byte, which makes the
//! engine publish a final forced frame.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::terminal::{ByteHandle, ByteSink, ByteSource, ExitStatus, Viewport};

/// Read size for raw files.
const CHUNK: usize = 64 * 1024;
/// Longest sleep between checks for `close` while waiting for a timed event.
const STOP_POLL: Duration = Duration::from_millis(50);

/// What a replay plays.
#[derive(Clone, Debug)]
pub enum Recording {
    /// A raw byte file, read in chunks while it plays.
    Raw(PathBuf),
    /// Timed output events (offset from the start, bytes).
    Timed(Arc<[(Duration, Vec<u8>)]>),
}

impl Recording {
    /// Opens `path`: `.cast` files are parsed as asciicast v2, everything else is raw.
    pub fn open(path: &Path) -> io::Result<Self> {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cast"))
        {
            let text = std::fs::read_to_string(path)?;
            Ok(Self::Timed(parse_cast(&text)?.events.into()))
        } else {
            // Fail now, not on the replay thread, when the file is missing.
            File::open(path)?;
            Ok(Self::Raw(path.to_owned()))
        }
    }
}

/// A parsed asciicast v2 recording.
#[derive(Debug, PartialEq, Eq)]
pub struct Cast {
    /// Terminal size from the header.
    pub width: u16,
    pub height: u16,
    /// Output events, in order.
    pub events: Vec<(Duration, Vec<u8>)>,
}

/// Parses asciicast v2: a JSON header line with `version: 2`, `width` and `height`, then one
/// `[seconds, type, data]` array per line. Only `"o"` (output) events are kept; times must be
/// finite, non-negative and non-decreasing. Blank lines are skipped.
pub fn parse_cast(text: &str) -> io::Result<Cast> {
    let invalid = |line: usize, why: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("asciicast line {line}: {why}"),
        )
    };
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let (_, header) = lines.next().ok_or_else(|| invalid(1, "missing header"))?;
    let header: serde_json::Value =
        serde_json::from_str(header).map_err(|e| invalid(1, &e.to_string()))?;
    if header.get("version").and_then(serde_json::Value::as_u64) != Some(2) {
        return Err(invalid(1, "only asciicast version 2 is supported"));
    }
    let dimension = |key: &str| {
        header
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| *v > 0)
            .ok_or_else(|| invalid(1, &format!("header needs a positive `{key}`")))
    };
    let (width, height) = (dimension("width")?, dimension("height")?);
    let mut events = Vec::new();
    let mut last = 0.0_f64;
    for (index, line) in lines {
        let number = index + 1;
        let (time, kind, data): (f64, String, String) =
            serde_json::from_str(line).map_err(|e| invalid(number, &e.to_string()))?;
        if !time.is_finite() || time < 0.0 {
            return Err(invalid(number, "time must be a non-negative number"));
        }
        if time < last {
            return Err(invalid(number, "time went backwards"));
        }
        last = time;
        if kind == "o" {
            events.push((Duration::from_secs_f64(time), data.into_bytes()));
        }
    }
    Ok(Cast {
        width,
        height,
        events,
    })
}

/// A [`ByteSource`] playing a [`Recording`], once or in a loop until a deadline.
#[derive(Debug)]
pub struct ReplaySource {
    recording: Recording,
    repeat_for: Option<Duration>,
}

impl ReplaySource {
    #[must_use]
    pub fn new(recording: Recording) -> Self {
        Self {
            recording,
            repeat_for: None,
        }
    }

    /// Plays the recording again and again until `duration` has passed (finishing the
    /// current pass), for streaming panes in the benchmark.
    #[must_use]
    pub fn repeat_for(mut self, duration: Duration) -> Self {
        self.repeat_for = Some(duration);
        self
    }
}

struct Shared {
    stop: AtomicBool,
    done: AtomicBool,
}

struct ReplayHandle {
    shared: Arc<Shared>,
}

impl ByteSource for ReplaySource {
    fn start(
        self: Box<Self>,
        sink: ByteSink,
        _viewport: Viewport,
    ) -> io::Result<Box<dyn ByteHandle>> {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            done: AtomicBool::new(false),
        });
        let thread = shared.clone();
        let Self {
            recording,
            repeat_for,
        } = *self;
        std::thread::Builder::new()
            .name("divider-replay".to_owned())
            .spawn(move || {
                let deadline = repeat_for.map(|d| Instant::now() + d);
                loop {
                    let finished = match &recording {
                        Recording::Raw(path) => play_raw(path, &sink, &thread.stop),
                        Recording::Timed(events) => play_timed(events, &sink, &thread.stop),
                    };
                    // An I/O error mid-file ends the replay like the end of the file; the
                    // screen shows what arrived (the benchmark's digest check catches it).
                    if !finished.unwrap_or(false)
                        || deadline.is_none_or(|deadline| Instant::now() >= deadline)
                    {
                        break;
                    }
                }
                thread.done.store(true, Ordering::Release);
                sink.finished();
            })?;
        Ok(Box::new(ReplayHandle { shared }))
    }
}

/// Streams a raw file. Returns `Ok(true)` at end of file, `Ok(false)` when stopped.
fn play_raw(path: &Path, sink: &ByteSink, stop: &AtomicBool) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0; CHUNK];
    loop {
        if stop.load(Ordering::Acquire) || !sink.wait_for_room() {
            return Ok(false);
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(true);
        }
        if !sink.write(&buffer[..read]) {
            return Ok(false);
        }
    }
}

/// Writes each event at its time. Returns `Ok(true)` after the last event, `Ok(false)` when
/// stopped.
fn play_timed(
    events: &[(Duration, Vec<u8>)],
    sink: &ByteSink,
    stop: &AtomicBool,
) -> io::Result<bool> {
    let start = Instant::now();
    for (at, bytes) in events {
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(false);
            }
            let now = start.elapsed();
            if now >= *at {
                break;
            }
            std::thread::sleep((*at - now).min(STOP_POLL));
        }
        if !sink.wait_for_room() || !sink.write(bytes) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl ByteHandle for ReplayHandle {
    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        // A recording takes no input; accept and drop it so the engine never waits.
        Ok(bytes.len())
    }

    fn resize(&self, _viewport: Viewport) -> io::Result<()> {
        Ok(())
    }

    fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        Ok(self
            .shared
            .done
            .load(Ordering::Acquire)
            .then(|| ExitStatus::new(Some(0), None::<String>)))
    }

    fn close(&self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cast_keeps_output_events_in_order() {
        let cast = parse_cast(
            "{\"version\": 2, \"width\": 80, \"height\": 24}\n\
             [0.5, \"o\", \"hello\"]\n\
             \n\
             [0.75, \"i\", \"typed\"]\n\
             [1.0, \"o\", \"\\u001b[1mworld\"]\n",
        )
        .unwrap();
        assert_eq!((cast.width, cast.height), (80, 24));
        assert_eq!(
            cast.events,
            vec![
                (Duration::from_millis(500), b"hello".to_vec()),
                (Duration::from_secs(1), b"\x1b[1mworld".to_vec()),
            ]
        );
    }

    #[test]
    fn invalid_casts_are_rejected_with_the_line() {
        let cases = [
            ("", "missing header"),
            (
                "{\"version\": 1, \"width\": 80, \"height\": 24}",
                "version 2",
            ),
            ("{\"version\": 2, \"height\": 24}", "`width`"),
            ("{\"version\": 2, \"width\": 0, \"height\": 24}", "`width`"),
            (
                "{\"version\": 2, \"width\": 80, \"height\": 24}\n[1.0, \"o\", \"a\"]\n[0.5, \"o\", \"b\"]",
                "line 3: time went backwards",
            ),
            (
                "{\"version\": 2, \"width\": 80, \"height\": 24}\n[-1, \"o\", \"a\"]",
                "non-negative",
            ),
            (
                "{\"version\": 2, \"width\": 80, \"height\": 24}\nnot json",
                "line 2",
            ),
        ];
        for (text, expected) in cases {
            let error = parse_cast(text).unwrap_err().to_string();
            assert!(error.contains(expected), "{text:?}: {error}");
        }
    }

    #[test]
    fn a_missing_raw_file_fails_on_open() {
        assert!(Recording::open(Path::new("/nonexistent/divider/file.vt")).is_err());
    }
}
