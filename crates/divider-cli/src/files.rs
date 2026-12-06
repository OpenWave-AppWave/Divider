//! `divider files ls|get|put` (spec 015 contracts/cli.md): copy files
//! between this machine and a host over Divider's connection, resumable and
//! checksummed, on the client library's transfer code.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::{Args, Subcommand};
use divider_client::{Client, Conflict, Entry, EntryKind, Error, LinkTarget, Progress, code};
use serde_json::{Value, json};

use crate::agent::{self, HostArg, exit};

pub const LONG_ABOUT: &str = "\
Copy files between this machine and HOST through Divider's connection (resumable, checksummed).
  divider files put --host vps ./build.zip ~/drop
  divider files get --host vps ~/project/out .
Folders are copied whole; existing folders are never overwritten. Use --force to replace files.
Remote paths are absolute, ~/…, or relative to the remote home.";

#[derive(Subcommand, Debug)]
pub enum Action {
    /// List a folder on HOST (default ~)
    Ls {
        #[command(flatten)]
        host: HostArg,
        #[arg(value_name = "PATH")]
        path: Option<String>,
    },
    /// Download files or folders from HOST into LOCAL
    Get(CopyArgs),
    /// Upload files or folders into REMOTE_DIR on HOST
    Put(CopyArgs),
}

#[derive(Args, Debug)]
pub struct CopyArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Replace existing files (folders are never replaced)
    #[arg(long)]
    pub force: bool,
    /// Sources, then the destination
    #[arg(value_name = "SOURCE... DEST", num_args = 2.., required = true)]
    pub paths: Vec<String>,
}

/// A remote path as the daemon takes it: relative ones are under `~`.
pub fn remote_path(p: &str) -> String {
    let absolute = p.starts_with('/')
        || p.starts_with("\\\\")
        || p == "~"
        || p.starts_with("~/")
        || p.starts_with("~\\")
        || (p.len() >= 3
            && p.as_bytes()[0].is_ascii_alphabetic()
            && p.as_bytes()[1] == b':'
            && matches!(p.as_bytes()[2], b'\\' | b'/'));
    if absolute {
        p.to_owned()
    } else {
        format!("~/{}", p.trim_start_matches("./"))
    }
}

/// `4.2K`, `840M`, `1.2G`, bytes below 1024.
pub fn size(n: u64) -> String {
    const UNITS: [&str; 5] = ["K", "M", "G", "T", "P"];
    if n < 1024 {
        return n.to_string();
    }
    let mut v = n as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v < 10.0 {
        format!("{v:.1}{}", UNITS[u])
    } else {
        format!("{v:.0}{}", UNITS[u])
    }
}

/// `YYYY-MM-DD HH:MM` of Unix milliseconds shifted by `offset_min`.
pub fn date(ms: u64, offset_min: i32) -> String {
    let secs = (ms / 1000) as i64 + i64::from(offset_min) * 60;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// One `ls` line: kind, date, size, name (`/` for folders, `-> target`
/// for links), `(ignored)`.
pub fn ls_line(e: &Entry, offset_min: i32) -> String {
    let kind = match e.kind {
        EntryKind::Dir => 'd',
        EntryKind::File => 'f',
        EntryKind::Symlink => 'l',
        EntryKind::Other => 'o',
    };
    let shown_size = match e.kind {
        EntryKind::File => size(e.size),
        _ => "-".into(),
    };
    let name = match (e.kind, e.target) {
        (EntryKind::Dir, _) => format!("{}/", e.name),
        (EntryKind::Symlink, Some(LinkTarget::Dir)) => format!("{} -> dir", e.name),
        (EntryKind::Symlink, Some(LinkTarget::Missing)) => format!("{} -> missing", e.name),
        (EntryKind::Symlink, _) => format!("{} -> file", e.name),
        _ => e.name.clone(),
    };
    let ignored = if e.ignored { "  (ignored)" } else { "" };
    format!(
        "{kind}  {}  {shown_size:>7}  {name}{ignored}",
        date(e.mtime_ms, offset_min)
    )
}

fn clear_progress() {
    if std::io::stderr().is_terminal() {
        eprint!("\r\x1b[K");
    }
}

/// A progress line on stderr after the first second, on terminals.
struct Meter {
    verb: &'static str,
    label: String,
    started: Instant,
    shown: bool,
    tty: bool,
}

impl Meter {
    fn new(verb: &'static str, label: &str) -> Meter {
        Meter {
            verb,
            label: label.to_owned(),
            started: Instant::now(),
            shown: false,
            tty: std::io::stderr().is_terminal(),
        }
    }

    fn tick(&mut self, p: Progress) {
        let secs = self.started.elapsed().as_secs_f64();
        if !self.tty || secs < 1.0 {
            return;
        }
        self.shown = true;
        let rate = (p.done as f64 / secs) as u64;
        let total = p
            .total
            .map(|t| format!(" of {}", size(t)))
            .unwrap_or_default();
        eprint!(
            "\r\x1b[K{} {} · {}{total} · {}/s",
            self.verb,
            self.label,
            size(p.done),
            size(rate)
        );
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        if self.shown {
            clear_progress();
        }
    }
}

fn older(host: &str) -> ExitCode {
    agent::fail(
        exit::ERROR,
        &format!("{host} runs an older Divider without file features"),
    )
}

/// The exit code of a failed file operation (`not_found` for missing
/// remote paths, else the usual mapping).
fn code_of(e: &Error) -> u8 {
    match e {
        Error::Rpc(r) if r.code == code::FS_NOT_FOUND => exit::NOT_FOUND,
        e => agent::error_code(e),
    }
}

/// Fails with the items completed so far in the JSON error object.
fn fail_after(e: &Error, label: &str, done: &[Value]) -> ExitCode {
    let code = code_of(e);
    let message = agent::error_message(e);
    crate::term::note(&format!("divider: {label}: {message}"));
    if agent::json_out() {
        println!(
            "{}",
            json!({"error": {"code": exit::name(code), "message": message}, "items": done})
        );
    }
    ExitCode::from(code)
}

pub async fn run(hosts: &crate::Connector, action: &Action) -> Result<ExitCode, Error> {
    let host_arg = match action {
        Action::Ls { host, .. } => host,
        Action::Get(a) | Action::Put(a) => &a.host,
    };
    let client = hosts.connect(host_arg.host.clone()).await?;
    let host = host_arg.host.as_deref().unwrap_or("this host");
    if !client.has_files() {
        return Ok(older(host));
    }
    let work = async {
        match action {
            Action::Ls { path, .. } => ls(&client, path.as_deref().unwrap_or("~")).await,
            Action::Get(a) => get(&client, a).await,
            Action::Put(a) => put(&client, host, a).await,
        }
    };
    tokio::select! {
        r = work => r,
        _ = tokio::signal::ctrl_c() => {
            // The dropped transfer sent CANCEL; let it reach the host.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            clear_progress();
            eprintln!("divider: cancelled");
            Ok(ExitCode::from(130))
        }
    }
}

async fn ls(client: &Client, path: &str) -> Result<ExitCode, Error> {
    let path = remote_path(path);
    let entry = match client.fs_stat(std::slice::from_ref(&path)).await {
        Ok(v) => v.into_iter().next().flatten(),
        Err(e) => return Ok(fail_after(&e, &path, &[])),
    };
    let Some(entry) = entry else {
        return Ok(agent::fail(
            exit::NOT_FOUND,
            &format!("{path} does not exist"),
        ));
    };
    let offset_min = divider_client::usage_fmt::local_offset_minutes();
    if !entry.is_dir() {
        if agent::json_out() {
            println!("{}", json!(entry));
        } else {
            println!("{}", ls_line(&entry, offset_min));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let mut entries = Vec::new();
    let (total, listed_path) = loop {
        let page = match client
            .fs_list(&path, entries.len() as u32, divider_client::LIST_PAGE_MAX)
            .await
        {
            Ok(p) => p,
            Err(e) => return Ok(fail_after(&e, &path, &[])),
        };
        let n = page.entries.len();
        entries.extend(page.entries);
        if n == 0 || entries.len() as u32 >= page.total {
            break (page.total, page.path);
        }
    };
    if agent::json_out() {
        println!(
            "{}",
            json!({"path": listed_path, "entries": entries, "total": total})
        );
    } else {
        for e in &entries {
            println!("{}", ls_line(e, offset_min));
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn get(client: &Client, a: &CopyArgs) -> Result<ExitCode, Error> {
    let (sources, dest) = a.paths.split_at(a.paths.len() - 1);
    let dest = PathBuf::from(&dest[0]);
    let dest_is_dir = dest.is_dir();
    if !dest_is_dir && sources.len() > 1 {
        return Ok(agent::fail(
            2,
            &format!("{} is not a folder (several sources)", dest.display()),
        ));
    }
    let remotes: Vec<String> = sources.iter().map(|s| remote_path(s)).collect();
    let stats = match client.fs_stat(&remotes).await {
        Ok(s) => s,
        Err(e) => return Ok(fail_after(&e, &remotes[0], &[])),
    };
    let mut done = Vec::new();
    for (remote, entry) in remotes.iter().zip(stats) {
        let Some(entry) = entry else {
            let e = Error::Rpc(divider_client::RpcError::new(
                code::FS_NOT_FOUND,
                format!("{remote} does not exist"),
            ));
            return Ok(fail_after(&e, remote, &done));
        };
        // LOCAL is a folder (items go inside) or, for one file, its path.
        let (dir, name, renamed) = if dest_is_dir {
            let (name, changed) = divider_client::local_name(&entry.name);
            let renamed = if changed {
                vec![(entry.name.clone(), name.clone())]
            } else {
                Vec::new()
            };
            (dest.clone(), name, renamed)
        } else if entry.is_dir() {
            return Ok(agent::fail(
                exit::ERROR,
                &format!("{} exists or is not a folder", dest.display()),
            ));
        } else {
            let dir = dest.parent().filter(|p| !p.as_os_str().is_empty());
            (
                dir.map_or_else(|| PathBuf::from("."), Path::to_path_buf),
                dest.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                Vec::new(),
            )
        };
        let target = dir.join(&name);
        if entry.is_dir() && target.exists() {
            let e = Error::Rpc(divider_client::RpcError::new(
                code::FS_EXISTS,
                format!("{} exists", target.display()),
            ));
            return Ok(fail_after(&e, remote, &done));
        }
        let conflict = if a.force {
            Conflict::Replace
        } else {
            Conflict::Fail
        };
        let mut meter = Meter::new("downloading", &entry.name);
        let r = client
            .download_to(&entry, &dir, &name, conflict, renamed, |p| meter.tick(p))
            .await;
        drop(meter);
        let got = match r {
            Ok(g) => g,
            Err(Error::Rpc(e)) if e.code == code::FS_EXISTS && !a.force => {
                let e = Error::Rpc(divider_client::RpcError::new(
                    code::FS_EXISTS,
                    format!("{} exists; use --force to replace it", target.display()),
                ));
                return Ok(fail_after(&e, remote, &done));
            }
            Err(e) => return Ok(fail_after(&e, remote, &done)),
        };
        for (from, to) in &got.renamed {
            crate::term::note(&format!("divider: renamed {from:?} to {to:?}"));
        }
        if !agent::json_out() {
            let links = if got.skipped_links > 0 {
                format!(", {} links skipped", got.skipped_links)
            } else {
                String::new()
            };
            println!(
                "downloaded {remote} → {} ({}{links})",
                got.path.display(),
                size(got.size)
            );
        }
        done.push(json!({
            "remote": remote,
            "local": got.path,
            "size": got.size,
            "files": got.files,
            "renamed": got.renamed,
            "skipped_links": got.skipped_links,
        }));
    }
    if agent::json_out() {
        println!("{}", json!({ "items": done }));
    }
    Ok(ExitCode::SUCCESS)
}

async fn put(client: &Client, host: &str, a: &CopyArgs) -> Result<ExitCode, Error> {
    let (sources, dest) = a.paths.split_at(a.paths.len() - 1);
    let dest = remote_path(&dest[0]);
    match client.fs_stat(std::slice::from_ref(&dest)).await {
        Ok(v) => match v.into_iter().next().flatten() {
            Some(e) if e.is_dir() => {}
            Some(_) => return Ok(agent::fail(exit::ERROR, &format!("{dest} is not a folder"))),
            None => {
                return Ok(agent::fail(
                    exit::NOT_FOUND,
                    &format!("{dest} does not exist"),
                ));
            }
        },
        Err(e) => return Ok(fail_after(&e, &dest, &[])),
    }
    let mut done = Vec::new();
    for src in sources {
        let local = PathBuf::from(src);
        let meta = match std::fs::metadata(&local) {
            Ok(m) => m,
            Err(e) => return Ok(agent::fail(exit::ERROR, &format!("{src}: {e}"))),
        };
        let conflict = match (a.force, meta.is_dir()) {
            (true, false) => Conflict::Replace,
            _ => Conflict::Fail,
        };
        let label = local
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| src.clone());
        let mut meter = Meter::new("uploading", &label);
        let r = client
            .upload(&local, &dest, conflict, |p| meter.tick(p))
            .await;
        drop(meter);
        let up = match r {
            Ok(u) => u,
            Err(Error::Rpc(e)) if e.code == code::FS_EXISTS => {
                let platform = if dest.contains('\\') {
                    divider_client::HostPlatform::Windows
                } else {
                    divider_client::HostPlatform::Unix
                };
                let what = divider_client::join_remote(&dest, &label, platform);
                let message = if meta.is_dir() {
                    format!("{what} exists on {host}")
                } else {
                    format!("{what} exists on {host}; use --force to replace it")
                };
                let e = Error::Rpc(divider_client::RpcError::new(code::FS_EXISTS, message));
                return Ok(fail_after(&e, src, &done));
            }
            Err(e) => return Ok(fail_after(&e, src, &done)),
        };
        let size = if meta.is_dir() {
            up.result.entry.size
        } else {
            meta.len()
        };
        if !agent::json_out() {
            let resumed = if up.resumed_from > 0 {
                format!(", resumed at {}", self::size(up.resumed_from))
            } else {
                String::new()
            };
            println!(
                "uploaded {src} → {} ({}{resumed})",
                up.result.entry.path,
                self::size(size)
            );
        }
        done.push(json!({
            "local": src,
            "remote": up.result.entry.path,
            "size": size,
            "resumed_from": up.resumed_from,
            "skipped_links": up.result.skipped_links,
        }));
    }
    if agent::json_out() {
        println!("{}", json!({ "items": done }));
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths() {
        assert_eq!(remote_path("/a"), "/a");
        assert_eq!(remote_path("~"), "~");
        assert_eq!(remote_path("~/x"), "~/x");
        assert_eq!(remote_path("foo/bar"), "~/foo/bar");
        assert_eq!(remote_path("./foo"), "~/foo");
        assert_eq!(remote_path("C:\\x"), "C:\\x");
        assert_eq!(remote_path("\\\\srv\\share"), "\\\\srv\\share");
    }

    #[test]
    fn sizes_dates_and_lines() {
        assert_eq!(size(999), "999");
        assert_eq!(size(4300), "4.2K");
        assert_eq!(size(880_803_840), "840M");
        assert_eq!(date(1_764_584_100_000, 0), "2025-12-01 10:15");
        assert_eq!(date(1_764_584_100_000, 60), "2025-12-01 11:15");
        let e = Entry {
            name: "src".into(),
            path: "/p/src".into(),
            kind: EntryKind::Dir,
            target: None,
            size: 0,
            mtime_ms: 1_764_584_100_000,
            ignored: true,
            lossy: false,
            mode: None,
        };
        assert_eq!(
            ls_line(&e, 0),
            "d  2025-12-01 10:15        -  src/  (ignored)"
        );
    }
}
