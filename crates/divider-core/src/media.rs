//! Stream kind `media.probe` (spec 022 contracts/media-stream.md): video
//! and audio details from the host's `ffprobe`, a poster frame from its
//! `ffmpeg`, both found on the owner's login PATH (spec 016), run on one
//! regular file with a protocol whitelist, a cleared environment, time and
//! output limits, at most 2 at a time and 8 waiting.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_proto::fs::close_message;
use divider_proto::media::{
    AudioStream, MediaInfo, MediaParams, POSTER_MAX_BYTES, POSTER_MAX_WIDTH, PosterFailed,
    PosterHeader, PosterPlan, VideoStream, cut_text,
};
use divider_proto::rpc::{RpcError, code};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::fs::path::{Platform, resolve};
use crate::fs::platform::io_error;
use crate::log;
use crate::lsp::LspService;
use crate::streams::{Opener, StreamIo};

/// ffprobe may run this long.
pub const PROBE_LIMIT: Duration = Duration::from_secs(10);
/// ffmpeg (poster) may run this long.
pub const POSTER_LIMIT: Duration = Duration::from_secs(15);
const PROBE_OUT: usize = 1024 * 1024;
const STDERR_KEPT: usize = 4 * 1024;
/// Probes running at once per daemon.
pub const SLOTS: usize = 2;
/// Probes waiting for a slot per daemon.
pub const WAITING: u32 = 8;
/// A missing tool is looked up again after this.
const RECHECK: Duration = Duration::from_secs(60);
/// PATH folders named in `MEDIA_NO_TOOL`.
const TRIED_MAX: usize = 32;

fn line(v: &impl serde::Serialize) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).expect("serializes");
    b.push(b'\n');
    b
}

// ------------------------------------------------------------------ parsing

fn num<T: std::str::FromStr>(v: &Value) -> Option<T> {
    match v {
        Value::String(s) => s.trim().parse().ok(),
        Value::Number(n) => n.to_string().parse().ok(),
        _ => None,
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(cut_text)
}

/// `"30000/1001"` → 29970 (frames per second × 1000).
fn fps_milli(v: &Value) -> Option<u32> {
    let s = v.as_str()?;
    let (n, d) = s.split_once('/').unwrap_or((s, "1"));
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    if d <= 0.0 || n <= 0.0 {
        return None;
    }
    let f = (n / d * 1000.0).round();
    (f > 0.0 && f < u32::MAX as f64).then_some(f as u32)
}

fn tag(tags: &Value, key: &str) -> Option<String> {
    tags.as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .and_then(|(_, v)| text(v))
}

fn rotation(stream: &Value) -> i16 {
    let from_side = stream["side_data_list"]
        .as_array()
        .and_then(|l| l.iter().find_map(|s| num::<f64>(&s["rotation"])));
    let r = from_side.or_else(|| num::<f64>(&stream["tags"]["rotate"]));
    r.map(|r| (r.round() as i64).rem_euclid(360) as i16)
        .unwrap_or(0)
}

/// ffprobe's `-print_format json -show_format -show_streams` output as
/// `MediaInfo` (contracts/media-stream.md "Parsing"); numbers that do not
/// parse are omitted. `Err` when the output is not ffprobe JSON.
pub fn parse_ffprobe(json: &[u8], size: u64, mtime_ms: u64) -> Result<MediaInfo, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| format!("not ffprobe output: {e}"))?;
    let format = &v["format"];
    let streams = v["streams"].as_array();
    if !format.is_object() && streams.is_none() {
        return Err("not ffprobe output: no format and no streams".into());
    }
    let mut info = MediaInfo {
        size,
        mtime_ms,
        container: format["format_name"]
            .as_str()
            .and_then(|s| s.split(',').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(cut_text),
        container_long: text(&format["format_long_name"]),
        duration_ms: num::<f64>(&format["duration"])
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| (d * 1000.0).round() as u64),
        bit_rate: num(&format["bit_rate"]),
        title: tag(&format["tags"], "title"),
        artist: tag(&format["tags"], "artist"),
        album: tag(&format["tags"], "album"),
        ..MediaInfo::default()
    };
    for s in streams.into_iter().flatten() {
        let codec = text(&s["codec_name"]).unwrap_or_else(|| "unknown".into());
        match s["codec_type"].as_str() {
            Some("video") if num::<u8>(&s["disposition"]["attached_pic"]) == Some(1) => {
                info.cover = true;
            }
            Some("video") if info.video.is_none() => {
                info.video = Some(VideoStream {
                    codec,
                    profile: text(&s["profile"]),
                    width: num(&s["width"]).unwrap_or(0),
                    height: num(&s["height"]).unwrap_or(0),
                    fps_milli: fps_milli(&s["avg_frame_rate"])
                        .or_else(|| fps_milli(&s["r_frame_rate"])),
                    rotation: rotation(s),
                });
            }
            Some("video") => info.other_video += 1,
            Some("audio") if info.audio.is_none() => {
                info.audio = Some(AudioStream {
                    codec,
                    sample_rate: num(&s["sample_rate"]),
                    channels: num(&s["channels"]),
                    channel_layout: text(&s["channel_layout"]),
                    bit_rate: num(&s["bit_rate"]),
                });
            }
            Some("audio") => info.other_audio += 1,
            Some("subtitle") => info.subtitles += 1,
            _ => {}
        }
    }
    Ok(info)
}

/// Where the poster frame is taken: min(10 % of the duration, 10 s); 0
/// for a cover only or an unknown duration.
pub fn poster_seek(duration_ms: Option<u64>, cover_only: bool) -> Duration {
    match duration_ms {
        Some(d) if !cover_only => Duration::from_millis((d / 10).min(10_000)),
        _ => Duration::ZERO,
    }
}

/// A PNG's size from its IHDR.
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
    Some((w, h))
}

// --------------------------------------------------------------- processes

/// Why a tool run did not produce output.
#[derive(Debug)]
pub enum RunError {
    Timeout,
    /// More output than allowed.
    TooMuch,
    Spawn(std::io::Error),
}

#[derive(Debug)]
pub struct Output {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Kills the child's process group (Unix) when dropped: on the limit, a
/// cancel or the end of the connection.
struct GroupKill {
    #[cfg(unix)]
    pid: Option<u32>,
    #[cfg(windows)]
    _job: Option<crate::session::terminator::job::Job>,
}

impl Drop for GroupKill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: a signal to the group the child leads.
            unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
        }
    }
}

/// Reads at most `max` bytes; `true` when more were available.
async fn read_capped(r: &mut (impl tokio::io::AsyncRead + Unpin), max: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        match r.read(&mut buf).await {
            Ok(0) | Err(_) => return (out, false),
            Ok(n) => {
                if out.len() + n > max {
                    out.extend_from_slice(&buf[..max - out.len()]);
                    return (out, true);
                }
                out.extend_from_slice(&buf[..n]);
            }
        }
    }
}

/// Runs `program args` in `cwd` with only the variables a tool needs,
/// stdin closed, stdout capped at `out_max`, the first 4 KiB of stderr
/// kept, killed (with everything it started) after `limit`.
pub async fn run(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    path: Option<&OsStr>,
    limit: Duration,
    out_max: usize,
) -> Result<Output, RunError> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    for k in ["HOME", "USERPROFILE", "SystemRoot", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().map_err(RunError::Spawn)?;
    let _kill = GroupKill {
        #[cfg(unix)]
        pid: child.id(),
        #[cfg(windows)]
        _job: child.id().and_then(|pid| {
            let job = crate::session::terminator::job::Job::new().ok()?;
            job.assign(pid).ok()?;
            Some(job)
        }),
    };
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let work = async {
        let (out, err) = tokio::join!(read_capped(&mut stdout, out_max), async {
            let (kept, _) = read_capped(&mut stderr, STDERR_KEPT).await;
            // Drained so the tool never blocks on a full pipe.
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            kept
        });
        if out.1 {
            return Err(RunError::TooMuch);
        }
        let status = child.wait().await.map_err(RunError::Spawn)?;
        Ok(Output {
            ok: status.success(),
            stdout: out.0,
            stderr: err,
        })
    };
    match tokio::time::timeout(limit, work).await {
        Ok(r) => r,
        Err(_) => Err(RunError::Timeout),
    }
}

/// The first line of a tool's stderr, at most 300 characters.
fn first_line(stderr: &[u8]) -> String {
    let s = String::from_utf8_lossy(stderr);
    let l = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    l.chars().take(300).collect()
}

// ----------------------------------------------------------------- service

#[derive(Default)]
struct Tools {
    ffprobe: Option<PathBuf>,
    ffmpeg: Option<PathBuf>,
    path: Option<OsString>,
    checked: Option<Instant>,
}

/// Admission: `SLOTS` running, `WAITING` queued, more refused.
pub struct Gate {
    slots: Arc<Semaphore>,
    waiting: AtomicU32,
}

/// A place in the queue; `acquire` waits for a slot.
pub struct Ticket<'a> {
    gate: &'a Gate,
}

impl Gate {
    pub fn new(slots: usize) -> Gate {
        Gate {
            slots: Arc::new(Semaphore::new(slots)),
            waiting: AtomicU32::new(0),
        }
    }

    /// `None` when every slot is taken and `WAITING` requests wait.
    pub fn enter(&self) -> Option<Ticket<'_>> {
        let n = self.waiting.fetch_add(1, Ordering::AcqRel);
        if n >= WAITING && self.slots.available_permits() == 0 {
            self.waiting.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Ticket { gate: self })
    }
}

impl Ticket<'_> {
    pub async fn acquire(self) -> OwnedSemaphorePermit {
        self.gate
            .slots
            .clone()
            .acquire_owned()
            .await
            .expect("never closed")
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.gate.waiting.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What a probe produced after its header.
#[derive(Debug, PartialEq, Eq)]
pub enum PosterOutcome {
    None,
    Png {
        bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
    Failed(String),
}

pub struct MediaService {
    home: PathBuf,
    lsp: Arc<LspService>,
    tools: tokio::sync::Mutex<Tools>,
    gate: Gate,
    /// Tests: this PATH instead of the login environment's.
    test_path: Mutex<Option<OsString>>,
}

fn rpc(code: i64, message: impl Into<String>) -> RpcError {
    RpcError::new(code, message)
}

impl MediaService {
    pub fn new(home: PathBuf, lsp: Arc<LspService>) -> Arc<MediaService> {
        Arc::new(MediaService {
            home,
            lsp,
            tools: tokio::sync::Mutex::new(Tools::default()),
            gate: Gate::new(SLOTS),
            test_path: Mutex::new(None),
        })
    }

    /// Tests: tools are looked up in `path` (looked up again at once).
    pub fn set_test_path(&self, path: Option<OsString>) {
        *self.test_path.lock().expect("path") = path;
        if let Ok(mut t) = self.tools.try_lock() {
            t.checked = None;
        }
    }

    /// ffprobe and ffmpeg, looked up on the login PATH; again after a
    /// minute while one is missing.
    async fn tools(&self) -> (Option<PathBuf>, Option<PathBuf>, Option<OsString>) {
        let mut t = self.tools.lock().await;
        let complete = t.ffprobe.is_some() && t.ffmpeg.is_some();
        let due = t
            .checked
            .is_none_or(|at| !complete && at.elapsed() >= RECHECK);
        if due {
            let test = self.test_path.lock().expect("path").clone();
            let path = match test {
                Some(p) => Some(p),
                None => self
                    .lsp
                    .login_env(t.checked.is_some())
                    .await
                    .path()
                    .map(OsStr::to_os_string),
            };
            let find = |name| crate::lsp::discover::which_in(name, path.as_deref(), &self.home);
            t.ffprobe = find("ffprobe");
            t.ffmpeg = find("ffmpeg");
            t.path = path;
            t.checked = Some(Instant::now());
        }
        (t.ffprobe.clone(), t.ffmpeg.clone(), t.path.clone())
    }

    pub fn opener(self: &Arc<Self>) -> Opener {
        let me = Arc::downgrade(self);
        Arc::new(move |params, io| {
            let me = me.clone();
            Box::pin(async move {
                match me.upgrade() {
                    Some(svc) => svc.serve(params, io).await,
                    None => io.refuse("the daemon is stopping"),
                }
            })
        })
    }

    /// Checks the request (contracts/media-stream.md "Refusals").
    fn check(&self, params: Value) -> Result<(MediaParams, PathBuf, std::fs::Metadata), RpcError> {
        let p: MediaParams = serde_json::from_value(params)
            .map_err(|e| rpc(code::INVALID_PARAMS, format!("bad media.probe params: {e}")))?;
        let path = resolve(&p.path, &self.home, Platform::HOST)
            .map_err(|e| rpc(code::FS_INVALID_PATH, e))?;
        let m = std::fs::metadata(&path).map_err(|e| io_error(&e, &path))?;
        if !m.is_file() {
            return Err(rpc(
                code::FS_WRONG_KIND,
                format!("{} is not a regular file", path.display()),
            ));
        }
        std::fs::File::open(&path).map_err(|e| io_error(&e, &path))?;
        Ok((p, path, m))
    }

    async fn serve(self: Arc<Self>, params: Value, mut io: StreamIo) {
        let started = Instant::now();
        let (p, path, meta) = match self.check(params) {
            Ok(x) => x,
            Err(e) => return refuse(io, &e),
        };
        let hash = path_hash(&path);
        let (ffprobe, ffmpeg, search) = self.tools().await;
        let Some(ffprobe) = ffprobe else {
            let tried: Vec<String> = search
                .as_deref()
                .map(|p| {
                    std::env::split_paths(p)
                        .take(TRIED_MAX)
                        .map(|d| d.to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            log!("media: {hash}: no ffprobe");
            return refuse(
                io,
                &rpc(code::MEDIA_NO_TOOL, "ffprobe is not installed on this host")
                    .with_data(json!({"tool": "ffprobe", "tried": tried})),
            );
        };
        let Some(ticket) = self.gate.enter() else {
            log!("media: {hash}: busy");
            return refuse(io, &rpc(code::MEDIA_BUSY, "too many media probes running"));
        };
        let aborted = io.aborted();
        let _permit = tokio::select! {
            p = ticket.acquire() => p,
            () = aborted => return,
        };
        let size = meta.len();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        let cwd = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let probed = tokio::select! {
            r = probe(&ffprobe, &path, &cwd, search.as_deref(), size, mtime_ms) => r,
            () = io.aborted() => return,
        };
        let mut info = match probed {
            Ok(i) => i,
            Err(e) => {
                log!(
                    "media: {hash}: failed ({}) in {} ms",
                    e.code,
                    started.elapsed().as_millis()
                );
                // Not accepted yet: REFUSED with the error object.
                return refuse(io, &e);
            }
        };
        let picture = info.video.is_some() || info.cover;
        info.poster = match (p.poster && picture, &ffmpeg) {
            (false, _) => PosterPlan::None,
            (true, Some(_)) => PosterPlan::Follows,
            (true, None) => PosterPlan::NoTool,
        };
        if io.send(&line(&info)).await.is_err() {
            return;
        }
        let mut outcome = "ok";
        if let (PosterPlan::Follows, Some(ffmpeg)) = (info.poster, &ffmpeg) {
            let cover_only = info.video.is_none();
            let seek = poster_seek(info.duration_ms, cover_only);
            let shot = tokio::select! {
                r = poster(ffmpeg, &path, &cwd, search.as_deref(), seek) => r,
                () = io.aborted() => return,
            };
            let sent = match shot {
                PosterOutcome::Png {
                    bytes,
                    width,
                    height,
                } => {
                    let head = PosterHeader {
                        format: "png".into(),
                        size: bytes.len() as u64,
                        width,
                        height,
                    };
                    match io.send(&line(&head)).await {
                        Ok(()) => io.send(&bytes).await,
                        Err(e) => Err(e),
                    }
                }
                PosterOutcome::Failed(why) => {
                    outcome = "no poster";
                    io.send(&line(&PosterFailed { poster_error: why })).await
                }
                PosterOutcome::None => Ok(()),
            };
            if sent.is_err() {
                return;
            }
        }
        io.finish();
        log!(
            "media: {hash}: {outcome} in {} ms",
            started.elapsed().as_millis()
        );
    }
}

/// Runs ffprobe on `path` and parses its answer.
pub async fn probe(
    ffprobe: &Path,
    path: &Path,
    cwd: &Path,
    search: Option<&OsStr>,
    size: u64,
    mtime_ms: u64,
) -> Result<MediaInfo, RpcError> {
    let mut input = OsString::from("file:");
    input.push(path.as_os_str());
    let args: Vec<OsString> = [
        "-v",
        "error",
        "-hide_banner",
        "-protocol_whitelist",
        "file",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .chain([input])
    .collect();
    match run(ffprobe, &args, cwd, search, PROBE_LIMIT, PROBE_OUT).await {
        Err(RunError::Timeout) => Err(rpc(
            code::MEDIA_TIMEOUT,
            format!("ffprobe took longer than {} s", PROBE_LIMIT.as_secs()),
        )
        .with_data(json!({"seconds": PROBE_LIMIT.as_secs()}))),
        Err(RunError::TooMuch) => Err(rpc(
            code::MEDIA_PROBE_FAILED,
            "ffprobe printed more than 1 MiB",
        )
        .with_data(json!({"stderr": ""}))),
        Err(RunError::Spawn(e)) => Err(rpc(
            code::MEDIA_PROBE_FAILED,
            format!("ffprobe could not run: {e}"),
        )
        .with_data(json!({"stderr": ""}))),
        Ok(out) if !out.ok => {
            let first = first_line(&out.stderr);
            Err(rpc(
                code::MEDIA_PROBE_FAILED,
                if first.is_empty() {
                    "ffprobe could not read the file".to_owned()
                } else {
                    format!("ffprobe: {first}")
                },
            )
            .with_data(json!({ "stderr": first })))
        }
        Ok(out) => parse_ffprobe(&out.stdout, size, mtime_ms)
            .map_err(|e| rpc(code::MEDIA_PROBE_FAILED, e).with_data(json!({"stderr": ""}))),
    }
}

/// Runs ffmpeg for one PNG frame at `seek`, at most 640 px wide.
pub async fn poster(
    ffmpeg: &Path,
    path: &Path,
    cwd: &Path,
    search: Option<&OsStr>,
    seek: Duration,
) -> PosterOutcome {
    let mut input = OsString::from("file:");
    input.push(path.as_os_str());
    let seek = format!("{:.3}", seek.as_secs_f64());
    let scale = format!("scale='min({POSTER_MAX_WIDTH},iw)':-2");
    let args: Vec<OsString> = [
        "-v",
        "error",
        "-nostdin",
        "-protocol_whitelist",
        "file",
        "-ss",
        &seek,
        "-i",
    ]
    .iter()
    .map(OsString::from)
    .chain([input])
    .chain(
        [
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            &scale,
            "-f",
            "image2pipe",
            "-c:v",
            "png",
            "-",
        ]
        .iter()
        .map(OsString::from),
    )
    .collect();
    match run(
        ffmpeg,
        &args,
        cwd,
        search,
        POSTER_LIMIT,
        POSTER_MAX_BYTES as usize,
    )
    .await
    {
        Err(RunError::Timeout) => PosterOutcome::Failed("timeout".into()),
        Err(RunError::TooMuch) => PosterOutcome::Failed("failed: larger than 2 MiB".into()),
        Err(RunError::Spawn(e)) => PosterOutcome::Failed(format!("failed: {e}")),
        Ok(out) if !out.ok => PosterOutcome::Failed(format!("failed: {}", first_line(&out.stderr))),
        Ok(out) => match png_size(&out.stdout) {
            Some((width, height)) if width <= POSTER_MAX_WIDTH => PosterOutcome::Png {
                bytes: out.stdout,
                width,
                height,
            },
            Some(_) => PosterOutcome::Failed("failed: wider than 640 px".into()),
            None => PosterOutcome::Failed("failed: no picture".into()),
        },
    }
}

fn path_hash(p: &Path) -> String {
    let d = Sha256::digest(p.as_os_str().as_encoded_bytes());
    d[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn refuse(io: StreamIo, e: &RpcError) {
    io.refuse(&close_message(e));
}

#[cfg(test)]
mod tests;
