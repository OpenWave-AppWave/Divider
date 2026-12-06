//! `divider vault …` and `--key` on `new`/`run` (spec 010 contracts/cli.md):
//! the vault of the machine the CLI runs on, opened with a password typed on
//! the terminal (never a flag, variable or pipe); grants, revocation and the
//! host audit log over the connection.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use divider_client::vault::{
    self, Inject, ItemEdit, NewItem, RecoveryKey, Vault, VaultError, audit, dotenv, grant,
};
use divider_client::{
    AuditEntry, AuditEvent, Client, Error, Grant, GrantMode, GrantRow, HostAddress, KeySource,
    Secret, SessionInfo,
};
use serde_json::json;
use zeroize::Zeroize;

use crate::Connector;
use crate::agent::{self, HostArg, json_out};
use crate::term::{self, Input};

/// T-ENV-LABEL (contracts/ui.md).
pub const ENV_LABEL: &str = "agent can read this";
const HIDDEN_HELP: &str = "Hidden: the session sees a placeholder. Divider puts the real key into \
    HTTPS request headers sent to the allowed domains only. The agent can use the service with \
    this key's permissions, but cannot read the key.";
const HIDDEN_LIMITS: &str = "Only keys sent in HTTPS headers can be hidden. Tools that ignore \
    proxy settings, pin certificates, or use gRPC will fail to authenticate (the key does not \
    leak) — use env mode for them.";
const SAME_USER: &str = "Divider cannot protect keys from other programs running under your own \
    account on that host (outside Divider sessions).";
const ENV_CONFIRM: &str = "In env mode every program in the session — including the agent — can \
    read this key. Whatever the agent reads can be sent to its model provider and saved in the \
    agent's transcripts on disk. Use env mode only for secrets that cannot be hidden (database \
    URLs, SSH or signing keys, tools that ignore proxy settings).";
const RECOVERY: &str = "This is your recovery key. With it and your vault file (or a backup \
    copy), you can set a new password if you forget yours. Print it or write it down and keep it \
    away from this computer. Anyone holding it and a copy of your vault file can open your vault. \
    It will not be shown again unless you ask for it with your password.";
const NO_TERMINAL: &str = "the vault password can only be typed on a terminal";
/// Clears the screen and its scrollback (the recovery key leaves the screen).
const CLEAR: &str = "\x1b[2J\x1b[3J\x1b[H";

/// `divider vault --help`: what hidden keys can and cannot do (FR-020–FR-022).
pub fn long_about() -> String {
    format!(
        "The key vault of this computer: projects and their keys, encrypted with your password. \
         Sessions get keys with `divider new|run --key NAME`.\n\n{HIDDEN_HELP}\n\n{HIDDEN_LIMITS}\n\n\
         Env mode ({ENV_LABEL}): the real value is in the session's environment.\n\n{SAME_USER}"
    )
}

#[derive(Subcommand, Debug)]
pub enum Action {
    /// Create the vault: password twice, then the recovery key
    Init,
    /// The vault file and its project count (no password)
    Status,
    /// List projects: name, host, folder, key count
    Projects,
    /// Add or remove a project
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },
    /// List keys (never their values)
    List {
        #[arg(long)]
        project: Option<String>,
    },
    /// Add a key; the value is typed with echo off
    Add(AddArgs),
    /// Change a key
    Edit(EditArgs),
    /// Delete a key, then offer to revoke it in running sessions
    Rm {
        name: String,
        #[arg(long)]
        project: String,
    },
    /// Print a key's value (terminal only)
    Reveal {
        name: String,
        #[arg(long)]
        project: String,
    },
    /// Import a .env file as hidden keys
    Import {
        file: PathBuf,
        #[arg(long)]
        project: String,
        /// Accept the suggested selection without asking
        #[arg(long)]
        yes: bool,
    },
    /// Change the master password
    Passwd,
    /// Copy the encrypted vault file
    Backup { path: PathBuf },
    /// Show the recovery key (password again); --new replaces it
    RecoveryKey {
        #[arg(long)]
        new: bool,
    },
    /// Forgotten password: recovery key, then a new password
    Recover {
        /// Recover this backup copy into place first (the current file is kept as .bak)
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
    },
    /// Keys held by sessions on a host
    Grants {
        #[command(flatten)]
        host: HostArg,
        session: Option<String>,
    },
    /// Take keys back: SESSION [KEY], or --key KEY in every session
    Revoke {
        #[command(flatten)]
        host: HostArg,
        session: Option<String>,
        #[arg(id = "key_pos", value_name = "KEY")]
        key_pos: Option<String>,
        /// This key in every session
        #[arg(long = "key", value_name = "KEY", conflicts_with_all = ["session", "key_pos"])]
        key: Option<String>,
    },
    /// The host's vault audit log, or this computer's with --local
    Audit {
        #[command(flatten)]
        host: HostArg,
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=2000))]
        limit: u32,
        #[arg(long)]
        local: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProjectAction {
    /// Add a project at HOST:PATH (default: local, the current folder)
    Add {
        name: String,
        #[arg(long, value_name = "HOST")]
        host: Option<String>,
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
    },
    /// Remove a project and its keys
    Rm { name: String },
}

#[derive(Args, Debug)]
pub struct AddArgs {
    name: String,
    #[arg(long)]
    project: String,
    /// The variable the session sees
    #[arg(long, value_name = "VAR")]
    env: String,
    /// Domain the hidden key is sent to (repeatable; `*.example.com`, `host:8443`)
    #[arg(long = "domain", value_name = "D")]
    domains: Vec<String>,
    /// Allowed HTTP method (repeatable; default any)
    #[arg(long = "method", value_name = "M")]
    methods: Vec<String>,
    /// The only header the key may be sent in
    #[arg(long, value_name = "H")]
    header: Option<String>,
    /// The real value in the session's environment (agent can read this)
    #[arg(long)]
    env_mode: bool,
}

#[derive(Args, Debug)]
pub struct EditArgs {
    name: String,
    #[arg(long)]
    project: String,
    #[arg(long, value_name = "NAME")]
    rename: Option<String>,
    /// Move the key to another project (live grants are unaffected)
    #[arg(long, value_name = "PROJECT")]
    move_to: Option<String>,
    #[arg(long, value_name = "VAR")]
    env: Option<String>,
    /// Replace the domains (repeatable)
    #[arg(long = "domain", value_name = "D", conflicts_with = "clear_domains")]
    domains: Vec<String>,
    #[arg(long)]
    clear_domains: bool,
    /// Replace the allowed methods (repeatable)
    #[arg(long = "method", value_name = "M")]
    methods: Vec<String>,
    #[arg(long, value_name = "H")]
    header: Option<String>,
    #[arg(long, conflicts_with = "env_mode")]
    hidden: bool,
    #[arg(long)]
    env_mode: bool,
    /// Type a new value
    #[arg(long)]
    value: bool,
}

/// A failure: exit code and message, or a connection error.
pub enum Fail {
    Code(u8, String),
    Client(Error),
}

impl From<VaultError> for Fail {
    fn from(e: VaultError) -> Fail {
        let code = match e {
            VaultError::Busy
            | VaultError::Io(_)
            | VaultError::Damaged(_)
            | VaultError::Newer
            | VaultError::NotAVault => agent::exit::ERROR,
            _ => USAGE,
        };
        Fail::Code(code, e.to_string())
    }
}

impl From<Error> for Fail {
    fn from(e: Error) -> Fail {
        Fail::Client(e)
    }
}

const USAGE: u8 = 2;

fn usage(m: impl Into<String>) -> Fail {
    Fail::Code(USAGE, m.into())
}

pub(crate) type R<T> = Result<T, Fail>;

/// The exit of a failed vault step.
pub fn exit(f: Fail) -> Result<ExitCode, Error> {
    match f {
        Fail::Code(code, m) => Ok(agent::fail(code, &m)),
        Fail::Client(e) => Err(e),
    }
}

pub async fn run(action: &Action, hosts: &Connector, input: &Input) -> Result<ExitCode, Error> {
    match dispatch(action, hosts, input).await {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(f) => exit(f),
    }
}

fn vault_path() -> R<PathBuf> {
    vault::path::vault_file()
        .map_err(|e| Fail::Code(agent::exit::ERROR, format!("cannot place the vault: {e}")))
}

fn need_terminal() -> R<()> {
    if std::io::stdin().is_terminal() {
        Ok(())
    } else {
        Err(usage(NO_TERMINAL))
    }
}

fn need_terminal_out(what: &str) -> R<()> {
    if std::io::stdout().is_terminal() {
        Ok(())
    } else {
        Err(usage(format!("{what} is printed only to a terminal")))
    }
}

async fn ask_secret(input: &Input, text: &str) -> R<Secret> {
    need_terminal()?;
    term::secret(input, text)
        .await
        .ok_or_else(|| usage("cancelled"))
}

/// A new secret typed twice.
async fn ask_twice(input: &Input, what: &str) -> R<Secret> {
    let a = ask_secret(input, &format!("{what}:")).await?;
    let b = ask_secret(input, &format!("{what} again:")).await?;
    if a.expose() != b.expose() {
        return Err(usage("the two entries differ; nothing changed"));
    }
    Ok(a)
}

pub(crate) async fn ask_line(input: &Input, text: &str) -> R<String> {
    need_terminal()?;
    term::line(input, text)
        .await
        .ok_or_else(|| usage("cancelled"))
}

async fn confirm(input: &Input, text: &str) -> R<bool> {
    let a = ask_line(input, &format!("{text} [y/N]")).await?;
    Ok(a.eq_ignore_ascii_case("y") || a.eq_ignore_ascii_case("yes"))
}

fn record(path: &Path, event: AuditEvent, f: impl FnOnce(&mut AuditEntry)) {
    let mut e = audit::entry(event, "local");
    f(&mut e);
    audit::record(path, &e);
}

/// Asks for the password and opens the vault; a wrong password is
/// recorded.
pub(crate) async fn unlock(input: &Input) -> R<Vault> {
    need_terminal()?;
    let path = vault_path()?;
    if !path.exists() {
        return Err(VaultError::Missing(path).into());
    }
    let pw = ask_secret(input, "Vault password:").await?;
    let opened = tokio::task::block_in_place(|| Vault::unlock(&path, pw.expose()));
    drop(pw);
    match opened {
        Err(VaultError::WrongPassword) => {
            record(&path, AuditEvent::UnlockFailed, |_| {});
            Err(VaultError::WrongPassword.into())
        }
        other => {
            let v = other?;
            if !v.damaged().is_empty() {
                term::note(&format!(
                    "divider: {} project(s) could not be opened; `{}` may help",
                    v.damaged().len(),
                    vault::backup_file(&path).display()
                ));
            }
            Ok(v)
        }
    }
}

/// `hidden` or `env — agent can read this`.
pub fn mode_label(mode: GrantMode) -> String {
    match mode {
        GrantMode::Hidden => "hidden".into(),
        GrantMode::Env => format!("env — {ENV_LABEL}"),
    }
}

fn source_label(s: KeySource) -> &'static str {
    match s {
        KeySource::Owner => "owner",
        KeySource::Inherited => "inherited",
    }
}

/// Columns padded to the widest cell.
fn table(head: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (w, c) in widths.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut out = String::new();
        for (i, (c, w)) in cells.iter().zip(&widths).enumerate() {
            if i + 1 == cells.len() {
                out.push_str(c);
            } else {
                out.push_str(c);
                out.push_str(&" ".repeat(w - c.chars().count() + 2));
            }
        }
        println!("{}", out.trim_end());
    };
    line(head.to_vec());
    for r in rows {
        line(r.iter().map(String::as_str).collect());
    }
}

fn host_address(host: &str) -> R<String> {
    HostAddress::parse(host)
        .map(|a| a.to_string())
        .map_err(|e| usage(e.to_string()))
}

fn current_dir() -> R<String> {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .map_err(|e| Fail::Code(agent::exit::ERROR, format!("current folder: {e}")))
}

/// A folder on this computer as an absolute path.
fn absolute(p: &str) -> R<String> {
    let path = Path::new(p);
    if path.is_absolute() || p.starts_with('~') {
        return Ok(p.to_owned());
    }
    Ok(Path::new(&current_dir()?)
        .join(path)
        .to_string_lossy()
        .into_owned())
}

async fn dispatch(action: &Action, hosts: &Connector, input: &Input) -> R<()> {
    match action {
        Action::Init => init(input).await,
        Action::Status => {
            let s = vault::status(&vault_path()?)?;
            if json_out() {
                println!("{}", serde_json::to_string(&s).expect("json"));
            } else {
                println!("vault: {}", s.path.display());
                if s.exists {
                    println!("projects: {}", s.projects);
                } else {
                    println!("no vault yet; create one with `divider vault init`");
                }
            }
            Ok(())
        }
        Action::Projects => {
            let v = unlock(input).await?;
            record(v.path(), AuditEvent::Unlock, |_| {});
            let rows: Vec<Vec<String>> = v
                .projects()
                .iter()
                .flat_map(|p| {
                    p.locations.iter().map(move |l| {
                        vec![
                            p.name.clone(),
                            l.host.clone(),
                            l.path.clone(),
                            p.items.len().to_string(),
                        ]
                    })
                })
                .collect();
            if json_out() {
                let list: Vec<_> = rows
                    .iter()
                    .map(|r| json!({"name": r[0], "host": r[1], "folder": r[2], "keys": r[3].parse::<usize>().unwrap_or(0)}))
                    .collect();
                println!("{}", serde_json::Value::Array(list));
            } else if rows.is_empty() {
                println!("no projects; add one with `divider vault project add NAME`");
            } else {
                table(&["PROJECT", "HOST", "FOLDER", "KEYS"], &rows);
            }
            Ok(())
        }
        Action::Project {
            action: ProjectAction::Add { name, host, path },
        } => {
            let host = host.clone().unwrap_or_else(|| "local".into());
            let addr = host_address(&host)?;
            let dir = match path {
                Some(p) if addr == "local" => absolute(p)?,
                Some(p) => p.clone(),
                None if addr == "local" => current_dir()?,
                None => return Err(usage("--path is required for a host other than local")),
            };
            let client = hosts.connect(Some(host)).await?;
            let r = client.vault_resolve(&dir).await?;
            let folder = r.main.unwrap_or(r.project);
            let mut v = unlock(input).await?;
            tokio::task::block_in_place(|| v.add_project(name, &addr, &folder))?;
            record(v.path(), AuditEvent::Add, |e| {
                e.project = Some(name.clone())
            });
            println!("project {name}: {addr}:{folder}");
            Ok(())
        }
        Action::Project {
            action: ProjectAction::Rm { name },
        } => {
            let mut v = unlock(input).await?;
            let Some(p) = v.project(name) else {
                return Err(usage(format!("no project {name:?}")));
            };
            let n = p.items.len();
            if !confirm(input, &format!("Remove project {name} and its {n} key(s)?")).await? {
                return Err(usage("nothing removed"));
            }
            tokio::task::block_in_place(|| v.remove_project(name))?;
            record(v.path(), AuditEvent::Delete, |e| {
                e.project = Some(name.clone());
                e.count = Some(n as u32);
            });
            println!("project {name} removed");
            Ok(())
        }
        Action::List { project } => {
            let v = unlock(input).await?;
            record(v.path(), AuditEvent::Unlock, |_| {});
            if let Some(p) = project
                && v.project(p).is_none()
            {
                return Err(usage(format!("no project {p:?}")));
            }
            list(&v, project.as_deref());
            Ok(())
        }
        Action::Add(a) => add(a, input).await,
        Action::Edit(a) => edit(a, input).await,
        Action::Rm { name, project } => remove(name, project, hosts, input).await,
        Action::Reveal { name, project } => {
            need_terminal_out("a value")?;
            let v = unlock(input).await?;
            let p = v
                .project(project)
                .ok_or_else(|| usage(format!("no project {project:?}")))?;
            let item = grant::find(p, name)
                .ok_or_else(|| usage(format!("no key {name:?} in {}", p.name)))?;
            record(v.path(), AuditEvent::Reveal, |e| {
                e.project = Some(p.name.clone());
                e.key = Some(item.name.clone());
            });
            println!("{}", item.value.expose());
            Ok(())
        }
        Action::Import { file, project, yes } => import(file, project, *yes, input).await,
        Action::Passwd => {
            let mut v = unlock(input).await?;
            let new = ask_twice(input, "New vault password (at least 8 characters)").await?;
            tokio::task::block_in_place(|| v.change_password(new.expose()))?;
            record(v.path(), AuditEvent::Password, |_| {});
            println!("password changed");
            Ok(())
        }
        Action::Backup { path } => {
            let from = vault_path()?;
            vault::backup(&from, path)?;
            record(&from, AuditEvent::Backup, |_| {});
            println!("backup written to {}", path.display());
            Ok(())
        }
        Action::RecoveryKey { new } => recovery_key(*new, input).await,
        Action::Recover { file } => recover(file.as_deref(), input).await,
        Action::Grants { host, session } => {
            let client = hosts.connect(host.host.clone()).await?;
            let rows = client.vault_grants(session.as_deref()).await?;
            let sessions = client.list_sessions().await?;
            print_grants(&rows, &sessions);
            Ok(())
        }
        Action::Revoke {
            host,
            session,
            key_pos,
            key,
        } => {
            let client = hosts.connect(host.host.clone()).await?;
            revoke(
                &client,
                session.as_deref(),
                key_pos.as_deref().or(key.as_deref()),
            )
            .await
        }
        Action::Audit { host, limit, local } => {
            let entries = if *local {
                audit::read(&vault_path()?, *limit as usize)
            } else {
                let client = hosts.connect(host.host.clone()).await?;
                client.vault_audit(Some(*limit), None).await?
            };
            print_audit(&entries);
            Ok(())
        }
    }
}

fn list(v: &Vault, project: Option<&str>) {
    let mut rows = Vec::new();
    let mut objs = Vec::new();
    for p in v.projects() {
        if project.is_some_and(|n| !p.name.eq_ignore_ascii_case(n)) {
            continue;
        }
        for i in &p.items {
            let needs = i.needs_domains();
            rows.push(vec![
                p.name.clone(),
                i.name.clone(),
                i.env.clone(),
                mode_label(i.mode),
                i.inject.hosts.join(","),
                i.inject
                    .methods
                    .as_ref()
                    .map_or("any".into(), |m| m.join(",")),
                i.inject.header.clone().unwrap_or_default(),
                i.version.to_string(),
                if needs {
                    "needs domains".into()
                } else {
                    String::new()
                },
            ]);
            objs.push(json!({
                "project": p.name, "name": i.name, "env": i.env, "mode": i.mode,
                "label": mode_label(i.mode), "domains": i.inject.hosts,
                "methods": i.inject.methods, "header": i.inject.header,
                "version": i.version, "needs_domains": needs,
            }));
        }
    }
    if json_out() {
        println!("{}", serde_json::Value::Array(objs));
    } else if rows.is_empty() {
        println!("no keys");
    } else {
        table(
            &[
                "PROJECT", "KEY", "ENV", "MODE", "DOMAINS", "METHODS", "HEADER", "VER", "",
            ],
            &rows,
        );
    }
}

fn print_recovery(key: &RecoveryKey) {
    println!("\n{RECOVERY}\n");
    let groups = key.groups();
    for row in groups.chunks(6).enumerate() {
        let (r, cells) = row;
        let line: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, g)| format!("{:>2} {g}", r * 6 + i + 1))
            .collect();
        println!("  {}", line.join("   "));
    }
    println!();
}

/// Shows the key, clears it after Enter, then asks 3 groups back.
async fn show_and_confirm(input: &Input, key: &RecoveryKey) -> R<bool> {
    print_recovery(key);
    ask_line(
        input,
        "Write it down, then press Enter (the screen is cleared).",
    )
    .await?;
    print!("{CLEAR}");
    for idx in key.challenge() {
        let typed = ask_line(input, &format!("Recovery key group {}:", idx + 1)).await?;
        if !key.check(idx, &typed) {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn init(input: &Input) -> R<()> {
    need_terminal()?;
    need_terminal_out("the recovery key")?;
    let path = vault_path()?;
    if path.exists() {
        return Err(VaultError::Exists(path).into());
    }
    let pw = ask_twice(input, "New vault password (at least 8 characters)").await?;
    let (v, key) = tokio::task::block_in_place(|| Vault::create(&path, pw.expose()))?;
    drop((pw, v));
    if !show_and_confirm(input, &key).await? {
        // Not finished: the next `init` starts afresh.
        for p in [
            path.clone(),
            vault::backup_file(&path),
            path.with_file_name("vault.json.lock"),
        ] {
            let _ = std::fs::remove_file(p);
        }
        return Err(usage(
            "that group does not match the recovery key; the vault was not created — run `divider vault init` again",
        ));
    }
    drop(key);
    record(&path, AuditEvent::Create, |_| {});
    println!("vault created: {}", path.display());
    let to = ask_line(
        input,
        "Save a backup copy of the encrypted vault file? Type a path (empty to skip):",
    )
    .await?;
    if !to.is_empty() {
        vault::backup(&path, Path::new(&to))?;
        record(&path, AuditEvent::Backup, |_| {});
        println!("backup written to {to}");
    }
    Ok(())
}

fn inject(domains: &[String], methods: &[String], header: Option<&String>) -> Inject {
    Inject {
        hosts: domains.to_vec(),
        methods: (!methods.is_empty()).then(|| methods.to_vec()),
        header: header.cloned(),
    }
}

async fn env_mode_confirmed(input: &Input) -> R<()> {
    need_terminal()?;
    eprintln!("\n{ENV_CONFIRM}");
    if confirm(input, "Use env mode?").await? {
        Ok(())
    } else {
        Err(usage("kept hidden; nothing changed"))
    }
}

async fn add(a: &AddArgs, input: &Input) -> R<()> {
    if a.env_mode {
        env_mode_confirmed(input).await?;
    }
    let mut v = unlock(input).await?;
    if v.project(&a.project).is_none() {
        return Err(usage(format!("no project {:?}", a.project)));
    }
    let value = ask_twice(input, &format!("Value of {}", a.name)).await?;
    let mode = if a.env_mode {
        GrantMode::Env
    } else {
        GrantMode::Hidden
    };
    let item = NewItem {
        name: a.name.clone(),
        env: a.env.clone(),
        value,
        mode,
        inject: inject(&a.domains, &a.methods, a.header.as_ref()),
        origin: "typed".into(),
    };
    tokio::task::block_in_place(|| v.add_item(&a.project, item))?;
    record(v.path(), AuditEvent::Add, |e| {
        e.project = Some(a.project.clone());
        e.key = Some(a.name.clone());
        e.mode = Some(mode);
    });
    let needs = mode == GrantMode::Hidden && a.domains.is_empty();
    println!(
        "{} added to {} ({}{})",
        a.name,
        a.project,
        mode_label(mode),
        if needs { ", needs domains" } else { "" }
    );
    Ok(())
}

async fn edit(a: &EditArgs, input: &Input) -> R<()> {
    if a.env_mode {
        env_mode_confirmed(input).await?;
    }
    let mut v = unlock(input).await?;
    let mut e = ItemEdit {
        name: a.rename.clone(),
        env: a.env.clone(),
        ..Default::default()
    };
    if a.clear_domains {
        e.hosts = Some(Vec::new());
    } else if !a.domains.is_empty() {
        e.hosts = Some(a.domains.clone());
    }
    if !a.methods.is_empty() {
        e.methods = Some(Some(a.methods.clone()));
    }
    if let Some(h) = &a.header {
        e.header = Some((!h.is_empty()).then(|| h.clone()));
    }
    if a.hidden {
        e.mode = Some(GrantMode::Hidden);
    } else if a.env_mode {
        e.mode = Some(GrantMode::Env);
    }
    if a.value {
        e.value = Some(ask_twice(input, &format!("New value of {}", a.name)).await?);
    }
    let changes = e.name.is_some()
        || e.env.is_some()
        || e.value.is_some()
        || e.mode.is_some()
        || e.hosts.is_some()
        || e.methods.is_some()
        || e.header.is_some();
    if !changes && a.move_to.is_none() {
        return Err(usage("nothing to change"));
    }
    let name = a.rename.clone().unwrap_or_else(|| a.name.clone());
    tokio::task::block_in_place(|| -> R<()> {
        if changes {
            v.edit_item(&a.project, &a.name, e)?;
        }
        if let Some(to) = &a.move_to {
            v.move_item(&a.project, &name, to)?;
        }
        Ok(())
    })?;
    let project = a.move_to.clone().unwrap_or_else(|| a.project.clone());
    record(v.path(), AuditEvent::Edit, |e| {
        e.project = Some(project.clone());
        e.key = Some(name.clone());
    });
    println!("{name} changed ({project})");
    Ok(())
}

async fn remove(name: &str, project: &str, hosts: &Connector, input: &Input) -> R<()> {
    let mut v = unlock(input).await?;
    let p = v
        .project(project)
        .ok_or_else(|| usage(format!("no project {project:?}")))?;
    let locations: Vec<String> = p.locations.iter().map(|l| l.host.clone()).collect();
    let item = tokio::task::block_in_place(|| v.remove_item(project, name))?;
    record(v.path(), AuditEvent::Delete, |e| {
        e.project = Some(project.to_owned());
        e.key = Some(item.name.clone());
        e.mode = Some(item.mode);
    });
    println!("{} deleted from {project}", item.name);
    drop(v);
    for host in locations {
        if !confirm(
            input,
            &format!("Revoke {} in running sessions on {host}?", item.name),
        )
        .await?
        {
            continue;
        }
        let client = hosts.connect(Some(host.clone())).await?;
        match client.vault_revoke(None, Some(&item.id)).await {
            Ok(r) => print_revoked(&r),
            Err(Error::Rpc(r)) if r.code == divider_client::code::NO_SUCH_GRANT => {
                println!("{host}: no running session holds {}", item.name);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

async fn import(file: &Path, project: &str, yes: bool, input: &Input) -> R<()> {
    let mut v = unlock(input).await?;
    if v.project(project).is_none() {
        return Err(usage(format!("no project {project:?}")));
    }
    let mut text = std::fs::read_to_string(file)
        .map_err(|e| Fail::Code(agent::exit::ERROR, format!("{}: {e}", file.display())))?;
    let entries = dotenv::parse(&text);
    text.zeroize();
    let picked = entries.iter().filter(|e| e.selected && e.valid).count();
    if json_out() {
        let list: Vec<_> = entries
            .iter()
            .map(|e| json!({"line": e.line, "env": e.env, "selected": e.selected && e.valid, "domains": e.suggested_hosts, "warnings": e.warnings}))
            .collect();
        eprintln!("{}", serde_json::Value::Array(list));
    } else {
        let rows: Vec<Vec<String>> = entries
            .iter()
            .map(|e| {
                vec![
                    e.line.to_string(),
                    e.env.clone(),
                    if e.selected && e.valid { "yes" } else { "no" }.into(),
                    if e.suggested_hosts.is_empty() {
                        "needs domains".into()
                    } else {
                        e.suggested_hosts.join(",")
                    },
                    e.warnings.join("; "),
                ]
            })
            .collect();
        table(&["LINE", "ENV", "IMPORT", "DOMAINS", "WARNINGS"], &rows);
    }
    if picked == 0 {
        return Err(usage("nothing to import"));
    }
    if !yes && !confirm(input, &format!("Import {picked} keys as hidden?")).await? {
        return Err(usage("nothing imported"));
    }
    let n = tokio::task::block_in_place(|| v.import(project, &entries))?;
    record(v.path(), AuditEvent::Import, |e| {
        e.project = Some(project.to_owned());
        e.count = Some(n as u32);
    });
    println!("{n} keys imported into {project} (hidden)");
    Ok(())
}

async fn recovery_key(new: bool, input: &Input) -> R<()> {
    need_terminal()?;
    need_terminal_out("the recovery key")?;
    let path = vault_path()?;
    if !path.exists() {
        return Err(VaultError::Missing(path).into());
    }
    let pw = ask_secret(input, "Vault password:").await?;
    let failed = |e: VaultError| {
        if matches!(e, VaultError::WrongPassword) {
            record(&path, AuditEvent::UnlockFailed, |_| {});
        }
        Fail::from(e)
    };
    if !new {
        let key = tokio::task::block_in_place(|| vault::recovery_key(&path, pw.expose()))
            .map_err(failed)?;
        record(&path, AuditEvent::RecoveryShown, |_| {});
        print_recovery(&key);
        ask_line(input, "Press Enter to clear the screen.").await?;
        print!("{CLEAR}");
        return Ok(());
    }
    let key = tokio::task::block_in_place(|| {
        let mut v = Vault::unlock(&path, pw.expose())?;
        v.replace_recovery(pw.expose())
    })
    .map_err(failed)?;
    drop(pw);
    record(&path, AuditEvent::RecoveryReplaced, |_| {});
    for _ in 0..3 {
        if show_and_confirm(input, &key).await? {
            println!(
                "recovery key replaced; backups made before today still open with the old key"
            );
            return Ok(());
        }
        eprintln!("that group does not match; here is the new key again");
    }
    Err(usage(
        "the recovery key was replaced but not confirmed; see it with `divider vault recovery-key`",
    ))
}

async fn recover(file: Option<&Path>, input: &Input) -> R<()> {
    need_terminal()?;
    let path = vault_path()?;
    if file.is_none() && !path.exists() {
        return Err(VaultError::Missing(path).into());
    }
    let key = ask_secret(input, "Recovery key:").await?;
    let new = ask_twice(input, "New vault password (at least 8 characters)").await?;
    let done = tokio::task::block_in_place(|| match file {
        None => vault::recover(&path, key.expose(), new.expose()),
        Some(from) => {
            // The backup is recovered beside the vault, then put in place:
            // a wrong key changes nothing.
            if let Some(dir) = path.parent() {
                vault::path::create_dir(dir)?;
            }
            let tmp = path.with_file_name("vault.json.recover");
            let r = vault::backup(from, &tmp)
                .and_then(|()| vault::recover(&tmp, key.expose(), new.expose()))
                .and_then(|()| vault::restore(&path, &tmp));
            for ext in ["", ".bak", ".lock", ".tmp"] {
                let mut p = tmp.as_os_str().to_owned();
                p.push(ext);
                let _ = std::fs::remove_file(PathBuf::from(p));
            }
            r
        }
    });
    drop((key, new));
    match done {
        Ok(()) => {
            record(&path, AuditEvent::Recovered, |_| {});
            println!("new password set");
            Ok(())
        }
        Err(e) => {
            if matches!(e, VaultError::RecoveryMismatch) {
                record(&path, AuditEvent::RecoveryFailed, |_| {});
            }
            Err(e.into())
        }
    }
}

fn session_name(sessions: &[SessionInfo], id: u64) -> String {
    sessions
        .iter()
        .find(|s| s.id == id)
        .map_or_else(|| id.to_string(), |s| s.name.clone())
}

fn print_grants(rows: &[GrantRow], sessions: &[SessionInfo]) {
    if json_out() {
        let list: Vec<_> = rows
            .iter()
            .map(|r| {
                let mut v = serde_json::to_value(r).expect("json");
                v["label"] = json!(mode_label(r.mode));
                v["session_name"] = json!(session_name(sessions, r.session));
                v
            })
            .collect();
        println!("{}", serde_json::Value::Array(list));
        return;
    }
    if rows.is_empty() {
        println!("no session holds a key");
        return;
    }
    let now = vault::now_ms();
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                format!("{} ({})", session_name(sessions, r.session), r.session),
                r.name.clone(),
                mode_label(r.mode),
                source_label(r.source).into(),
                r.uses.to_string(),
                if r.last_use_ms == 0 {
                    "never".into()
                } else {
                    crate::ago(now.saturating_sub(r.last_use_ms))
                },
            ]
        })
        .collect();
    table(
        &["SESSION", "KEY", "MODE", "SOURCE", "USES", "LAST USE"],
        &cells,
    );
}

fn print_revoked(r: &divider_client::VaultRevokeResult) {
    if json_out() {
        println!("{}", serde_json::to_string(r).expect("json"));
    } else {
        for row in &r.revoked {
            println!(
                "revoked {} in session {} ({})",
                row.name,
                row.session,
                mode_label(row.mode)
            );
        }
    }
    for name in &r.exposed {
        term::note(&format!(
            "{name} was in env mode: its value is already inside the session and may have been read. Rotate it at its service."
        ));
    }
}

async fn revoke(client: &Client, session: Option<&str>, key: Option<&str>) -> R<()> {
    if session.is_none() && key.is_none() {
        return Err(usage("revoke needs SESSION [KEY] or --key KEY"));
    }
    let item = match key {
        None => None,
        Some(k) => {
            let rows = client.vault_grants(session).await?;
            let row = rows
                .iter()
                .find(|r| r.name.eq_ignore_ascii_case(k) || r.env == k || r.item == k)
                .ok_or_else(|| usage(format!("no session holds a key {k:?}")))?;
            Some(row.item.clone())
        }
    };
    let r = client.vault_revoke(session, item.as_deref()).await?;
    print_revoked(&r);
    Ok(())
}

fn print_audit(entries: &[AuditEntry]) {
    if json_out() {
        println!("{}", serde_json::to_string(entries).expect("json"));
        return;
    }
    if entries.is_empty() {
        println!("no entries");
        return;
    }
    let now = vault::now_ms();
    let opt = |v: Option<String>| v.unwrap_or_default();
    let rows: Vec<Vec<String>> = entries
        .iter()
        .map(|e| {
            vec![
                crate::ago(now.saturating_sub(e.t)),
                serde_json::to_value(e.event)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                e.host.clone(),
                opt(e.session.map(|s| s.to_string())),
                opt(e.project.clone()),
                opt(e.key.clone()),
                opt(e.mode.map(mode_label)),
                opt(e.domain.clone()),
                opt(e.method.clone()),
                opt(e.status.map(|s| s.to_string())),
                opt(e.reason.clone().or(e.count.map(|c| format!("{c}")))),
            ]
        })
        .collect();
    table(
        &[
            "WHEN", "EVENT", "HOST", "SESSION", "PROJECT", "KEY", "MODE", "DOMAIN", "METHOD",
            "STATUS", "NOTE",
        ],
        &rows,
    );
}

/// `--key` on `new`/`run` (contracts/cli.md): the folder to start the
/// session in and the grants of the named keys of its vault project.
pub async fn session_keys(
    client: &Client,
    host: Option<&str>,
    cwd: Option<&str>,
    names: &[String],
    input: &Input,
) -> R<(String, Vec<Grant>)> {
    let addr = match host {
        Some(h) => host_address(h)?,
        // No host: the session this command runs in, on this computer.
        None => "local".to_owned(),
    };
    if !client.info().has("vault") {
        return Err(Fail::Code(
            agent::exit::ERROR,
            format!(
                "Divider on {addr} is too old for keys. Update it (reconnect installs the current version)."
            ),
        ));
    }
    need_terminal()?;
    let here = addr == "local";
    let dir = match cwd {
        Some(c) if here => absolute(c)?,
        Some(c) => c.to_owned(),
        None if here => current_dir()?,
        None => "~".to_owned(),
    };
    let resolved = client.vault_resolve(&dir).await?;
    let dir = if dir == "~" {
        resolved.project.clone()
    } else {
        dir
    };
    let v = unlock(input).await?;
    let Some((project, folder)) = v.project_for(&addr, &resolved) else {
        return Err(usage(format!(
            "no project in the vault for {addr}:{}",
            resolved.main.as_ref().unwrap_or(&resolved.project)
        )));
    };
    let picked: Vec<&str> = names.iter().map(String::as_str).collect();
    let grants = grant::grants_for(project, &folder, &picked).map_err(usage)?;
    for g in &grants {
        if g.mode == GrantMode::Env {
            term::note(&format!("{}: {ENV_LABEL}", g.name));
        }
        record(v.path(), AuditEvent::GrantSent, |e| {
            e.host = addr.clone();
            e.project = Some(project.name.clone());
            e.key = Some(g.name.clone());
            e.mode = Some(g.mode);
        });
    }
    Ok((dir, grants))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_help_carry_the_fixed_texts() {
        assert_eq!(mode_label(GrantMode::Hidden), "hidden");
        assert_eq!(mode_label(GrantMode::Env), "env — agent can read this");
        let help = long_about();
        for t in [HIDDEN_HELP, HIDDEN_LIMITS, SAME_USER] {
            assert!(help.contains(t));
        }
    }

    #[test]
    fn exit_codes() {
        let code = |e: VaultError| match Fail::from(e) {
            Fail::Code(c, _) => c,
            Fail::Client(_) => 0,
        };
        assert_eq!(code(VaultError::WrongPassword), 2);
        assert_eq!(code(VaultError::Invalid("x".into())), 2);
        assert_eq!(code(VaultError::Busy), 1);
    }
}
