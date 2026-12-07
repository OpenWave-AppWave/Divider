//! `divider update` (spec 013 contracts/cli.md): check the owner's update
//! source, install this machine's host build beside the others, hand the
//! sessions to it, repoint `~/.local/bin`, clean up old builds. Also the
//! check cache the TUI reads.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use divider_client::update::{
    self, Channel, CheckOutcome, CheckRequest, Kind, Release, UpdateError, source_or_github,
};
use divider_client::version;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agent::{self, exit};

#[derive(clap::Args)]
pub struct UpdateArgs {
    /// Only report whether a newer release exists; install nothing
    #[arg(long)]
    pub check: bool,
    /// Release channel (default: `[update] channel` in settings.toml, else this build's)
    #[arg(long, value_name = "stable|preview")]
    pub channel: Option<Channel>,
    /// Release source: github, a folder, file:// or http(s):// address (default: `[update] source`, else github)
    #[arg(long, value_name = "SOURCE")]
    pub from: Option<String>,
    /// JSON output on a terminal too
    #[arg(long)]
    pub json: bool,
}

/// A failed step: exit code and message.
struct Failure(u8, String);

impl Failure {
    fn of(step: &str, e: &UpdateError) -> Failure {
        if e.untrusted() {
            Failure(exit::UNTRUSTED, format!("update rejected: {e}"))
        } else if step.is_empty() {
            Failure(exit::ERROR, e.to_string())
        } else {
            Failure(exit::ERROR, format!("{step}: {e}"))
        }
    }
}

/// What happened, for the output.
#[derive(Debug, Default, PartialEq)]
struct Report {
    current: String,
    latest: String,
    channel: Channel,
    /// Where the release came from (`UpdateSource` display).
    source: String,
    available: bool,
    notes: String,
    installed: Option<Installed>,
}

#[derive(Debug, Default, PartialEq)]
struct Installed {
    install_id: String,
    moved: usize,
    older: usize,
    /// The version the older sessions run on.
    older_version: Option<String>,
    removed: Vec<String>,
    bytes_freed: u64,
    /// `divider` on PATH is not one of Divider's links.
    unmanaged: Option<PathBuf>,
}

pub async fn run(args: &UpdateArgs) -> ExitCode {
    let json = args.json || !std::io::stdout().is_terminal();
    match update(args).await {
        Ok(report) => {
            if json {
                println!("{}", to_json(&report));
            } else {
                print!("{}", human(&report, std::io::stdout().is_terminal()));
            }
            if let Some(Installed {
                unmanaged: Some(path),
                install_id,
                ..
            }) = &report.installed
            {
                crate::term::note(&format!(
                    "divider: {} is not managed by Divider; the new build is ~/.divider/bin/{install_id}/{}",
                    path.display(),
                    exe_name()
                ));
            }
            ExitCode::SUCCESS
        }
        Err(Failure(code, message)) => agent::fail(code, &message),
    }
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "divider.exe"
    } else {
        "divider"
    }
}

async fn update(args: &UpdateArgs) -> Result<Report, Failure> {
    let fail = |m: String| Failure(exit::ERROR, m);
    let exe = std::env::current_exe().map_err(|e| fail(e.to_string()))?;
    if update::managed_root(&exe).is_some() {
        return Err(fail(
            "this divider belongs to the Divider app, which updates itself (Updates… in the app)"
                .into(),
        ));
    }
    let settings = divider_core::settings::load_checked().map_err(fail)?;
    let text = args.from.as_deref().or(settings.update.source.as_deref());
    let source = source_or_github(text).map_err(|e| Failure::of("", &e))?;
    let channel = args.channel.unwrap_or(settings.update.channel);
    let platform = divider_client::bootstrap::local_platform()
        .ok_or_else(|| fail("this platform cannot run a Divider host".into()))?;
    let running = version::running();
    let outcome = {
        let (source, running) = (source.clone(), running.clone());
        tokio::task::spawn_blocking(move || {
            update::check(&CheckRequest {
                source: &source,
                channel,
                kind: Kind::Host,
                platform,
                running: &running,
                skip: &[],
            })
        })
        .await
        .map_err(|e| fail(e.to_string()))?
        .map_err(|e| Failure::of("", &e))?
    };
    let mut report = Report {
        current: running.clone(),
        channel,
        source: source.to_string(),
        ..Report::default()
    };
    let release = match outcome {
        CheckOutcome::UpToDate { latest } | CheckOutcome::Skipped { version: latest } => {
            report.latest = latest;
            write_cache(&report.latest, channel);
            return Ok(report);
        }
        CheckOutcome::Available(r) => *r,
    };
    report.latest = release.version().to_owned();
    report.available = true;
    report.notes = release.manifest.notes_shown();
    write_cache(&report.latest, channel);
    if args.check {
        return Ok(report);
    }
    report.installed = Some(install(release).await?);
    Ok(report)
}

/// Steps 4–7: install, hand over, links, cleanup.
async fn install(release: Release) -> Result<Installed, Failure> {
    let fail = |m: String| Failure(exit::ERROR, m);
    let home = divider_core::paths::home_dir().ok_or_else(|| fail("no home directory".into()))?;
    let root = home.join(".divider");
    let dir = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || update::install_host(&release, &root))
            .await
            .map_err(|e| fail(e.to_string()))?
            .map_err(|e| Failure::of("install", &e))?
    };
    let id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned();
    let exe = dir.join(exe_name());
    // Step 5: the new build's proxy hands over (Unix) or starts and relays.
    let out = tokio::process::Command::new(&exe)
        .args(["connect", "local"])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| fail(format!("handover: {}: {e}", exe.display())))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(fail(format!(
            "handover: {}",
            err.lines()
                .last()
                .unwrap_or("divider connect local failed")
                .trim()
        )));
    }
    let paths = paths_of(&root, &id).map_err(|e| fail(format!("handover: {e}")))?;
    let endpoint = paths.socket.clone();
    let client = divider_client::Client::connect_with(move || {
        let endpoint = endpoint.clone();
        async move { divider_core::ipc::connect(&endpoint).await }
    })
    .await
    .map_err(|e| fail(format!("handover: {e}")))?;
    let list = client
        .list_sessions()
        .await
        .map_err(|e| fail(format!("handover: {e}")))?;
    drop(client);
    let moved = list
        .iter()
        .filter(|s| s.instance.is_none() && s.remote.is_none())
        .count();
    let older: Vec<&str> = list.iter().filter_map(|s| s.instance.as_deref()).collect();
    let older_version = older
        .iter()
        .map(|i| version::of_instance(i).to_owned())
        .min_by(|a, b| version::cmp(a, b).unwrap_or(std::cmp::Ordering::Equal));
    // Step 6.
    #[cfg(unix)]
    relink(&home, &exe);
    let unmanaged = unmanaged_on_path(&home, &exe);
    // Step 7.
    let report = tokio::task::spawn_blocking(move || divider_core::prune::prune(&paths, &id))
        .await
        .map_err(|e| fail(e.to_string()))?
        .unwrap_or_else(|e| {
            divider_core::log!("prune: {e}");
            divider_core::prune::PruneReport::default()
        });
    Ok(Installed {
        install_id: dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned(),
        moved,
        older: older.len(),
        older_version,
        removed: report.removed,
        bytes_freed: report.bytes_freed,
        unmanaged,
    })
}

/// The daemon paths of build `id` on this machine.
fn paths_of(root: &Path, id: &str) -> std::io::Result<divider_core::paths::Paths> {
    let paths = divider_core::paths::Paths::new(root, id);
    #[cfg(windows)]
    let paths = paths.windows(
        &divider_core::ipc::user_sid()?,
        divider_core::ipc::elevated(),
    );
    Ok(paths)
}

/// Repoints `~/.local/bin/{divider,dv}` symlinks into `~/.divider/` at
/// `target` (temp link + rename); other files are left alone.
#[cfg(unix)]
fn relink(home: &Path, target: &Path) {
    let ours = home.join(".divider");
    let local = home.join(".local/bin");
    for name in ["divider", "dv"] {
        let at = local.join(name);
        let Ok(current) = std::fs::read_link(&at) else {
            continue;
        };
        if current == target || !current.starts_with(&ours) {
            continue;
        }
        let tmp = local.join(format!(".divider.tmp.{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        if let Err(e) =
            std::os::unix::fs::symlink(target, &tmp).and_then(|()| std::fs::rename(&tmp, &at))
        {
            let _ = std::fs::remove_file(&tmp);
            crate::term::note(&format!("divider: cannot repoint {}: {e}", at.display()));
        }
    }
}

/// The first `divider` on `PATH`, when it is neither a Divider link nor
/// inside `~/.divider/` (sessions' own `bin`).
fn unmanaged_on_path(home: &Path, new: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let found = std::env::split_paths(&path)
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.join(exe_name()))
        .find(|p| p.is_file())?;
    let ours = home.join(".divider");
    let resolved = found.canonicalize().ok()?;
    let managed = resolved.starts_with(ours.canonicalize().unwrap_or(ours.clone()))
        || found.starts_with(&ours)
        || new.canonicalize().is_ok_and(|n| n == resolved);
    (!managed).then_some(found)
}

fn to_json(r: &Report) -> serde_json::Value {
    let mut v = json!({
        "current": r.current,
        "latest": r.latest,
        "channel": r.channel,
        "source": r.source,
        "available": r.available,
    });
    if let Some(i) = &r.installed {
        v["installed"] = true.into();
        v["install_id"] = i.install_id.clone().into();
        v["moved"] = i.moved.into();
        v["older"] = i.older.into();
        v["removed"] = json!(i.removed);
        v["bytes_freed"] = i.bytes_freed.into();
    }
    v
}

fn human(r: &Report, notes: bool) -> String {
    let mut s = String::new();
    let plural = |n: usize| if n == 1 { "session" } else { "sessions" };
    match &r.installed {
        _ if !r.available => {
            s += &format!("divider {} is up to date ({})\n", r.current, r.channel);
        }
        None => {
            s += &format!(
                "divider {} is available (you have {}, {})\n",
                r.latest, r.current, r.channel
            );
        }
        Some(i) => {
            s += &format!(
                "divider {} installed (was {}, {})\n",
                r.latest, r.current, r.channel
            );
            if i.older == 0 {
                s += &format!(
                    "local: {} {} now run on {}\n",
                    i.moved,
                    plural(i.moved),
                    r.latest
                );
            } else {
                let old = i.older_version.as_deref().unwrap_or("an older build");
                let moved = if i.moved > 0 {
                    format!("{} {} now run on {}; ", i.moved, plural(i.moved), r.latest)
                } else {
                    format!("{} started; ", r.latest)
                };
                s += &format!(
                    "local: {moved}{} {} keep running on {old} until they end\n",
                    i.older,
                    plural(i.older)
                );
            }
            if !i.removed.is_empty() {
                let n = i.removed.len();
                s += &format!(
                    "removed {n} old build{} ({} MB)\n",
                    if n == 1 { "" } else { "s" },
                    i.bytes_freed.div_ceil(1_000_000)
                );
            }
        }
    }
    if let Some(end) = s.find('\n')
        && !r.source.is_empty()
    {
        s.insert_str(end + 1, &format!("from {}\n", r.source));
    }
    if notes && r.available && !r.notes.trim().is_empty() {
        for line in r.notes.lines().take(8) {
            s += &format!("  {line}\n");
        }
    }
    s
}

/// `~/.divider/update/check.json` (data-model.md "CLI check cache").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    pub checked_ms: u64,
    pub channel: Channel,
    pub current: String,
    pub latest: String,
}

fn cache_path() -> Option<PathBuf> {
    divider_core::paths::home_dir().map(|h| h.join(".divider").join("update").join("check.json"))
}

/// The last successful check; unreadable counts as none.
pub fn read_cache() -> Option<Cache> {
    let text = std::fs::read_to_string(cache_path()?).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_cache(latest: &str, channel: Channel) {
    let Some(path) = cache_path() else {
        return;
    };
    let cache = Cache {
        checked_ms: divider_core::now_ms(),
        channel,
        current: version::VERSION.to_owned(),
        latest: latest.to_owned(),
    };
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().expect("has a parent"))?;
        let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
        std::fs::write(&tmp, serde_json::to_vec(&cache)?)?;
        std::fs::rename(&tmp, &path)
    };
    // Best effort: a missing cache only means another check later.
    let _ = write();
}

/// How old a cache may get before the TUI checks again.
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(6 * 3600);

/// The TUI's hint-bar suffix: ` · update <latest>: divider update` when the
/// cache names a newer build than this one.
pub fn notice(cache: Option<&Cache>) -> Option<String> {
    let c = cache?;
    version::newer(&c.latest, version::VERSION)
        .then(|| format!(" · update {}: divider update", c.latest))
}

/// The TUI's background check (`--check` semantics, signature verified, no
/// download) when the cache is missing or older than
/// six hours; failures are silent (the TUI owns the terminal). Returns the
/// fresh cache.
pub fn refresh_cache_if_stale() -> Option<Cache> {
    let settings = divider_core::settings::load_checked().ok()?;
    let source = source_or_github(settings.update.source.as_deref()).ok()?;
    let fresh = read_cache().is_some_and(|c| {
        c.channel == settings.update.channel
            && divider_core::now_ms().saturating_sub(c.checked_ms)
                < CACHE_MAX_AGE.as_millis() as u64
    });
    if fresh {
        return None;
    }
    let running = version::running();
    let latest = match update::check(&CheckRequest {
        source: &source,
        channel: settings.update.channel,
        kind: Kind::Host,
        platform: divider_client::bootstrap::local_platform()?,
        running: &running,
        skip: &[],
    }) {
        Ok(CheckOutcome::Available(r)) => r.manifest.version,
        Ok(CheckOutcome::UpToDate { latest } | CheckOutcome::Skipped { version: latest }) => latest,
        Err(_) => return None,
    };
    write_cache(&latest, settings.update.channel);
    read_cache()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            current: "0.2.1".into(),
            latest: "0.3.0".into(),
            channel: Channel::Stable,
            source: "github.com/OpenWave-AppWave/Divider".into(),
            available: true,
            notes: "feat: a\nfix: b".into(),
            installed: None,
        }
    }

    #[test]
    fn human_output_follows_the_contract() {
        let up = Report {
            current: "0.3.0".into(),
            latest: "0.3.0".into(),
            channel: Channel::Preview,
            ..Report::default()
        };
        assert_eq!(human(&up, true), "divider 0.3.0 is up to date (preview)\n");
        let from = |s: &str| s.replacen('\n', "\nfrom github.com/OpenWave-AppWave/Divider\n", 1);
        assert_eq!(
            human(&report(), false),
            from("divider 0.3.0 is available (you have 0.2.1, stable)\n")
        );
        assert_eq!(
            human(&report(), true),
            from("divider 0.3.0 is available (you have 0.2.1, stable)\n  feat: a\n  fix: b\n")
        );
        let mut done = report();
        done.installed = Some(Installed {
            install_id: "0.3.0-1a2b3c4d5e6f7a8b".into(),
            moved: 5,
            removed: vec!["a".into(), "b".into()],
            bytes_freed: 38_000_000,
            ..Installed::default()
        });
        assert_eq!(
            human(&done, false),
            from(
                "divider 0.3.0 installed (was 0.2.1, stable)\nlocal: 5 sessions now run on 0.3.0\nremoved 2 old builds (38 MB)\n"
            )
        );
        done.installed = Some(Installed {
            older: 2,
            older_version: Some("0.2.1".into()),
            ..Installed::default()
        });
        assert_eq!(
            human(&done, false),
            from(
                "divider 0.3.0 installed (was 0.2.1, stable)\nlocal: 0.3.0 started; 2 sessions keep running on 0.2.1 until they end\n"
            )
        );
    }

    #[test]
    fn json_output_omits_install_fields_unless_installed() {
        let v = to_json(&report());
        assert_eq!(
            v,
            json!({"current": "0.2.1", "latest": "0.3.0", "channel": "stable",
                   "source": "github.com/OpenWave-AppWave/Divider", "available": true})
        );
        let mut done = report();
        done.installed = Some(Installed {
            install_id: "0.3.0-1a2b3c4d5e6f7a8b".into(),
            moved: 5,
            removed: vec!["0.1.0-aaaaaaaaaaaaaaaa".into()],
            bytes_freed: 39_845_888,
            ..Installed::default()
        });
        let v = to_json(&done);
        assert_eq!(v["installed"], true);
        assert_eq!(v["install_id"], "0.3.0-1a2b3c4d5e6f7a8b");
        assert_eq!(
            (v["moved"].as_u64(), v["older"].as_u64()),
            (Some(5), Some(0))
        );
        assert_eq!(v["bytes_freed"], 39_845_888);
    }

    #[test]
    fn notice_only_for_a_newer_build() {
        let cache = |latest: &str| Cache {
            checked_ms: 1,
            channel: Channel::Stable,
            current: "x".into(),
            latest: latest.into(),
        };
        assert_eq!(notice(None), None);
        assert_eq!(notice(Some(&cache(version::VERSION))), None);
        assert_eq!(notice(Some(&cache("0.0.0"))), None);
        assert_eq!(
            notice(Some(&cache("99.0.0"))).as_deref(),
            Some(" · update 99.0.0: divider update")
        );
    }

    #[test]
    fn arguments_parse() {
        use clap::Parser;
        #[derive(Parser)]
        struct T {
            #[command(flatten)]
            a: UpdateArgs,
        }
        let t = T::try_parse_from([
            "x",
            "--check",
            "--channel",
            "preview",
            "--from",
            "/srv/feed",
        ])
        .unwrap();
        assert!(t.a.check && t.a.channel == Some(Channel::Preview));
        assert_eq!(t.a.from.as_deref(), Some("/srv/feed"));
        assert!(T::try_parse_from(["x", "--channel", "nightly"]).is_err());
        let t = T::try_parse_from(["x", "--from", "github"]).unwrap();
        assert_eq!(
            source_or_github(t.a.from.as_deref()).unwrap(),
            update::UpdateSource::GitHub
        );
    }
}
