//! The key vault's desktop flows (spec 010 contracts/ui.md "Desktop"): every decision and state
//! machine behind the vault dialogs — unlock, create with the recovery sheet and its 3-group
//! check, recovery, idle lock, the key editor's env-mode confirmation, import review, delete with
//! revoke, the manager's rows with live-grant counts, the new-session key picker, the grants and
//! audit tables and the session key badge. Platform-independent, so the Linux build host tests
//! it; `ui::vault` only draws it.
//!
//! Rows carry names, variables, modes and counts, never values. A value leaves the vault only
//! through `Reveal` (audited) and in the grants of a new session. Every vault action records its
//! client audit event with key names only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use divider_client::vault::{
    self, Inject, Item, ItemEdit, NewItem, Project, RecoveryKey, Vault, VaultError, audit, dotenv,
    grant, rules,
};
use divider_client::{
    AuditEntry, AuditEvent, Grant, GrantMode, GrantRow, KeyBadge, KeySource, Secret,
    VaultRevokeResult,
};

use crate::remote::host_label;
use crate::roster::format_age;

// ----- fixed texts (contracts/ui.md) --------------------------------------------------------

/// T-ENV-LABEL: shown with the open-eye glyph on every env-mode row.
pub const T_ENV_LABEL: &str = "agent can read this";
/// T-ENV-CONFIRM: asked before a key switches to env mode.
pub const T_ENV_CONFIRM: &str = "In env mode every program in the session — including the agent — can read this key. Whatever the agent reads can be sent to its model provider and saved in the agent's transcripts on disk. Use env mode only for secrets that cannot be hidden (database URLs, SSH or signing keys, tools that ignore proxy settings).";
/// The two buttons of T-ENV-CONFIRM.
pub const USE_ENV_MODE: &str = "Use env mode";
pub const KEEP_HIDDEN: &str = "Keep hidden";
pub const T_HIDDEN_HELP: &str = "Hidden: the session sees a placeholder. Divider puts the real key into HTTPS request headers sent to the allowed domains only. The agent can use the service with this key's permissions, but cannot read the key.";
pub const T_HIDDEN_LIMITS: &str = "Only keys sent in HTTPS headers can be hidden. Tools that ignore proxy settings, pin certificates, or use gRPC will fail to authenticate (the key does not leak) — use env mode for them.";
pub const T_SAME_USER: &str = "Divider cannot protect keys from other programs running under your own account on that host (outside Divider sessions).";
pub const T_RECOVERY: &str = "This is your recovery key. With it and your vault file (or a backup copy), you can set a new password if you forget yours. Print it or write it down and keep it away from this computer. Anyone holding it and a copy of your vault file can open your vault. It will not be shown again unless you ask for it with your password.";
pub const T_NO_PROJECT: &str =
    "Keys belong to projects. Start the session in a project folder that is in your vault.";

/// T-REVOKE-ENV for `name`.
#[must_use]
pub fn t_revoke_env(name: &str) -> String {
    format!(
        "{name} was in env mode: its value is already inside the session and may have been read. Rotate it at its service."
    )
}

/// T-TOO-OLD for `host` (as a person calls it).
#[must_use]
pub fn t_too_old(host: &str) -> String {
    format!(
        "Divider on {host} is too old for keys. Update it (reconnect installs the current version)."
    )
}

/// What `Replace recovery key…` says before it runs.
pub const REPLACE_RECOVERY_NOTE: &str = "A new recovery key replaces this one: the current vault file no longer opens with the old key. Older backups of the vault file still open with the old recovery key.";
/// What the print step says (the recovery key is never written to a file).
pub const PRINT_NOTE: &str =
    "Print this sheet or copy the groups by hand. Divider never saves the recovery key to a file.";
/// The marker of a hidden key without domains.
pub const NEEDS_DOMAINS: &str = "needs domains";
/// Why such a key cannot be picked for a session.
pub const NEEDS_DOMAINS_REASON: &str =
    "needs domains: add the domains it may be sent to in Keys… first";
/// Host of client audit entries (this computer).
pub const AUDIT_HOST: &str = "local";
/// Idle lock default, minutes (`vault_idle_lock_minutes` in `desktop.json`).
pub const DEFAULT_IDLE_LOCK_MINUTES: u32 = 15;
/// Methods a key may be restricted to (none ticked = any).
pub const METHODS: [&str; 9] = rules::METHODS;

/// "connect to <host> first": a host must be reachable to resolve a folder or revoke.
#[must_use]
pub fn connect_first(host: &str) -> String {
    format!("connect to {} first", host_label(host))
}

// ----- mode badge ---------------------------------------------------------------------------

/// How a mode is shown: env mode always as the open-eye glyph plus T-ENV-LABEL (never by colour
/// alone, never in the warm red).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeBadge {
    pub eye: bool,
    pub text: &'static str,
}

impl ModeBadge {
    #[must_use]
    pub fn of(mode: GrantMode) -> Self {
        match mode {
            GrantMode::Hidden => Self {
                eye: false,
                text: "hidden",
            },
            GrantMode::Env => Self {
                eye: true,
                text: T_ENV_LABEL,
            },
        }
    }
}

// ----- audit --------------------------------------------------------------------------------

fn record(path: &Path, event: AuditEvent, fill: impl FnOnce(&mut AuditEntry)) {
    let mut entry = audit::entry(event, AUDIT_HOST);
    fill(&mut entry);
    audit::record(path, &entry);
}

/// Records the keys session `session` on `host` received in `project` (names only).
pub fn record_grants_sent(host: &str, session: u64, project: &str, keys: &[KeyBadge]) {
    let Ok(path) = vault::path::vault_file() else {
        return;
    };
    for key in keys {
        let mut entry = audit::entry(AuditEvent::GrantSent, host);
        entry.session = Some(session);
        entry.project = Some(project.to_owned());
        entry.key = Some(key.name.clone());
        entry.mode = Some(key.mode);
        audit::record(&path, &entry);
    }
}

fn text(e: &VaultError) -> String {
    e.to_string()
}

// ----- the unlocked vault and the idle lock --------------------------------------------------

/// The unlocked vault of this window. It is forgotten (dropped, values wiped) after
/// `idle` without a vault action, on `Lock now` and when the window closes; locking never
/// revokes live grants.
pub struct Keeper {
    vault: Option<Vault>,
    used: Instant,
    idle: Duration,
}

impl Keeper {
    #[must_use]
    pub fn new(idle_minutes: u32) -> Self {
        Self {
            vault: None,
            used: Instant::now(),
            idle: Duration::from_secs(u64::from(idle_minutes.max(1)) * 60),
        }
    }

    #[must_use]
    pub fn idle(&self) -> Duration {
        self.idle
    }

    /// Keeps `vault`, last used `now`.
    pub fn put(&mut self, vault: Vault, now: Instant) {
        self.vault = Some(vault);
        self.used = now;
    }

    /// Hands the vault out for a slow operation off the UI thread; `put` it back after.
    pub fn take(&mut self) -> Option<Vault> {
        self.vault.take()
    }

    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.vault.is_some()
    }

    /// The vault for drawing (not a use: looking does not keep it open).
    #[must_use]
    pub fn vault(&self) -> Option<&Vault> {
        self.vault.as_ref()
    }

    /// The vault for an action at `now`, which restarts the idle timer; `None` when locked or
    /// when the idle time ran out (it locks first).
    pub fn use_vault(&mut self, now: Instant) -> Option<&mut Vault> {
        if self.tick(now) {
            return None;
        }
        self.used = now;
        self.vault.as_mut()
    }

    /// Locks when the vault was idle for the idle time; `true` when it locked now.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.vault.is_some() && now.saturating_duration_since(self.used) >= self.idle {
            self.lock();
            return true;
        }
        false
    }

    /// Forgets the vault (`Lock now`).
    pub fn lock(&mut self) {
        if let Some(vault) = self.vault.take() {
            record(vault.path(), AuditEvent::Lock, |_| {});
        }
    }
}

// ----- unlock, create, recover ---------------------------------------------------------------

/// Whether a vault file exists at `path` (a damaged file counts: unlocking reports it).
#[must_use]
pub fn vault_exists(path: &Path) -> bool {
    vault::status(path).map_or_else(|_| path.exists(), |s| s.exists)
}

/// Opens the vault (slow: run it off the UI thread). A wrong password is "wrong password".
pub fn unlock(path: &Path, password: &str) -> Result<Vault, String> {
    match Vault::unlock(path, password) {
        Ok(vault) => {
            record(path, AuditEvent::Unlock, |_| {});
            Ok(vault)
        }
        Err(error) => {
            if matches!(error, VaultError::WrongPassword) {
                record(path, AuditEvent::UnlockFailed, |_| {});
            }
            Err(text(&error))
        }
    }
}

/// A new password typed twice.
pub fn check_new_password(password: &str, again: &str) -> Result<(), String> {
    if password.chars().count() < vault::MIN_PASSWORD {
        return Err(format!(
            "the password needs at least {} characters",
            vault::MIN_PASSWORD
        ));
    }
    if password != again {
        return Err("the two passwords differ".into());
    }
    Ok(())
}

/// Creates the vault file (slow: off the UI thread). The flow does not finish until the owner
/// typed back three groups of the recovery key.
pub fn create(path: &Path, password: &str, again: &str) -> Result<(Vault, RecoveryKey), String> {
    check_new_password(password, again)?;
    Vault::create(path, password).map_err(|e| text(&e))
}

/// Where the create flow stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateStep {
    /// Password twice.
    Password,
    /// The recovery sheet: T-RECOVERY, the key in groups of 6, print, backup copy.
    Sheet,
    /// Three random groups typed back.
    Confirm,
    /// `Create vault` succeeded; the vault was handed over.
    Done,
}

/// First use: password twice → recovery sheet → three groups back → `Create vault`.
pub struct CreateFlow {
    path: PathBuf,
    step: CreateStep,
    made: Option<(Vault, RecoveryKey)>,
    challenge: [usize; 3],
    error: Option<String>,
}

impl CreateFlow {
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            step: CreateStep::Password,
            made: None,
            challenge: [0, 1, 2],
            error: None,
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn step(&self) -> CreateStep {
        self.step
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_error(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
    }

    /// The result of [`create`]: on success the recovery sheet shows.
    pub fn created(&mut self, result: Result<(Vault, RecoveryKey), String>) {
        match result {
            Ok(made) if self.step == CreateStep::Password => {
                self.made = Some(made);
                self.step = CreateStep::Sheet;
                self.error = None;
            }
            Ok(_) => {}
            Err(error) => self.error = Some(error),
        }
    }

    /// The recovery key in groups of 6 (sheet and confirmation only).
    #[must_use]
    pub fn groups(&self) -> Vec<String> {
        match (&self.made, self.step) {
            (Some((_, key)), CreateStep::Sheet) => key.groups(),
            _ => Vec::new(),
        }
    }

    /// Sheet → confirmation, with three new random group positions.
    pub fn to_confirm(&mut self) {
        if self.step == CreateStep::Sheet
            && let Some((_, key)) = &self.made
        {
            self.challenge = key.challenge();
            self.step = CreateStep::Confirm;
            self.error = None;
        }
    }

    /// Confirmation → back to the sheet.
    pub fn back_to_sheet(&mut self) {
        if self.step == CreateStep::Confirm {
            self.step = CreateStep::Sheet;
            self.error = None;
        }
    }

    /// The group positions to type back (0-based; shown as "group N+1").
    #[must_use]
    pub fn challenge(&self) -> [usize; 3] {
        self.challenge
    }

    /// `Create vault`: only with the three right groups; then the vault is handed over and the
    /// recovery key forgotten.
    pub fn finish(&mut self, typed: [&str; 3]) -> Result<Vault, String> {
        if self.step != CreateStep::Confirm {
            return Err("confirm the recovery key first".into());
        }
        let Some((_, key)) = &self.made else {
            return Err("confirm the recovery key first".into());
        };
        let wrong: Vec<String> = self
            .challenge
            .iter()
            .zip(typed)
            .filter(|(index, typed)| !key.check(**index, typed))
            .map(|(index, _)| (index + 1).to_string())
            .collect();
        if !wrong.is_empty() {
            let error = format!("group {} does not match the recovery key", wrong.join(", "));
            self.error = Some(error.clone());
            return Err(error);
        }
        let (vault, _key) = self.made.take().expect("checked above");
        self.step = CreateStep::Done;
        self.error = None;
        record(&self.path, AuditEvent::Create, |_| {});
        Ok(vault)
    }

    /// `Save backup copy…` from the sheet.
    pub fn backup(&self, to: &Path) -> Result<(), String> {
        back_up(&self.path, to)
    }

    /// The dialog closed before `Create vault`: the half-made vault is dropped and its new,
    /// still empty file removed, so the next start offers creation again.
    pub fn abandon(&mut self) {
        if self.made.take().is_none() {
            return;
        }
        if vault::status(&self.path).is_ok_and(|s| s.exists && s.generation == 1 && s.projects == 0)
        {
            let _ = std::fs::remove_file(&self.path);
        }
        self.step = CreateStep::Password;
    }
}

/// `Forgot password?`: the recovery key with the current vault file or a backup copy sets a new
/// password. A mistyped or foreign key changes nothing.
pub fn recover(
    path: &Path,
    key: &str,
    backup: Option<&Path>,
    password: &str,
    again: &str,
) -> Result<(), String> {
    check_new_password(password, again)?;
    let result = match backup {
        // The backup gets the new password first (refused before any write on a mismatch),
        // then replaces the current file (which becomes `.bak`).
        Some(from) => vault::recover(from, key, password).and_then(|()| vault::restore(path, from)),
        None => vault::recover(path, key, password),
    };
    match result {
        Ok(()) => {
            record(path, AuditEvent::Recovered, |_| {});
            Ok(())
        }
        Err(error) => {
            record(path, AuditEvent::RecoveryFailed, |_| {});
            Err(text(&error))
        }
    }
}

/// `Back up…` / `Save backup copy…`: the encrypted file as it is.
pub fn back_up(path: &Path, to: &Path) -> Result<(), String> {
    vault::backup(path, to).map_err(|e| text(&e))?;
    record(path, AuditEvent::Backup, |_| {});
    Ok(())
}

/// `Change password…`: the current password again, the new one twice (slow: off the UI thread).
pub fn change_password(
    vault: &mut Vault,
    current: &str,
    password: &str,
    again: &str,
) -> Result<(), String> {
    check_new_password(password, again)?;
    vault::recovery_key(vault.path(), current).map_err(|e| text(&e))?;
    vault.change_password(password).map_err(|e| text(&e))?;
    record(vault.path(), AuditEvent::Password, |_| {});
    Ok(())
}

// ----- Recovery key… -------------------------------------------------------------------------

/// Where `Recovery key…` stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryStep {
    /// The password again — always, even with the vault unlocked.
    Password,
    /// The key shown.
    Shown,
    /// `Replace recovery key…` asked; the note shows until confirmed.
    ConfirmReplace,
    /// A new key replaced the old one and is shown.
    Replaced,
}

/// `Recovery key…`: password → recovery sheet; `Replace recovery key…` from there.
pub struct RecoverySheet {
    step: RecoveryStep,
    key: Option<RecoveryKey>,
    error: Option<String>,
}

impl Default for RecoverySheet {
    fn default() -> Self {
        Self::new()
    }
}

impl RecoverySheet {
    /// Always starts by asking for the password.
    #[must_use]
    pub fn new() -> Self {
        Self {
            step: RecoveryStep::Password,
            key: None,
            error: None,
        }
    }

    #[must_use]
    pub fn step(&self) -> RecoveryStep {
        self.step
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The key in groups of 6 once the password was right.
    #[must_use]
    pub fn groups(&self) -> Vec<String> {
        match (&self.key, self.step) {
            (Some(key), RecoveryStep::Shown | RecoveryStep::Replaced) => key.groups(),
            _ => Vec::new(),
        }
    }

    /// The result of [`show_recovery_key`].
    pub fn shown(&mut self, result: Result<RecoveryKey, String>) {
        match result {
            Ok(key) => {
                self.key = Some(key);
                self.step = RecoveryStep::Shown;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// `Replace recovery key…`: shows [`REPLACE_RECOVERY_NOTE`] and asks for the password again.
    pub fn ask_replace(&mut self) {
        if self.step == RecoveryStep::Shown {
            self.key = None;
            self.step = RecoveryStep::ConfirmReplace;
            self.error = None;
        }
    }

    /// The result of [`replace_recovery_key`].
    pub fn replaced(&mut self, result: Result<RecoveryKey, String>) {
        match result {
            Ok(key) => {
                self.key = Some(key);
                self.step = RecoveryStep::Replaced;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

/// The recovery key after the password is typed again (slow: off the UI thread).
pub fn show_recovery_key(path: &Path, password: &str) -> Result<RecoveryKey, String> {
    let key = vault::recovery_key(path, password).map_err(|e| text(&e))?;
    record(path, AuditEvent::RecoveryShown, |_| {});
    Ok(key)
}

/// A new recovery key (password required; slow: off the UI thread).
pub fn replace_recovery_key(vault: &mut Vault, password: &str) -> Result<RecoveryKey, String> {
    let key = vault.replace_recovery(password).map_err(|e| text(&e))?;
    record(vault.path(), AuditEvent::RecoveryReplaced, |_| {});
    Ok(key)
}

// ----- the manager ---------------------------------------------------------------------------

/// A live grant and the host whose daemon holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveGrant {
    pub host: String,
    pub row: GrantRow,
}

/// A project in the manager's left column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRow {
    pub name: String,
    /// "host · folder" of each location.
    pub locations: Vec<String>,
    pub keys: usize,
}

#[must_use]
pub fn project_rows(vault: &Vault) -> Vec<ProjectRow> {
    vault
        .projects()
        .iter()
        .map(|p| ProjectRow {
            name: p.name.clone(),
            locations: p
                .locations
                .iter()
                .map(|l| format!("{} · {}", host_label(&l.host), l.path))
                .collect(),
            keys: p.items.len(),
        })
        .collect()
}

/// A key in the manager's right column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRow {
    pub name: String,
    pub env: String,
    pub mode: ModeBadge,
    pub domains: Vec<String>,
    pub needs_domains: bool,
    /// Sessions holding it on connected hosts.
    pub live: usize,
    /// Of those, grants of an older version of the key.
    pub older: usize,
}

impl KeyRow {
    /// "2 live grants".
    #[must_use]
    pub fn live_text(&self) -> Option<String> {
        match self.live {
            0 => None,
            1 => Some("1 live grant".into()),
            n => Some(format!("{n} live grants")),
        }
    }

    /// "N live grants hold an older version".
    #[must_use]
    pub fn older_text(&self) -> Option<String> {
        match self.older {
            0 => None,
            1 => Some("1 live grant holds an older version".into()),
            n => Some(format!("{n} live grants hold an older version")),
        }
    }
}

fn grants_of<'a>(item: &'a Item, live: &'a [LiveGrant]) -> impl Iterator<Item = &'a LiveGrant> {
    live.iter().filter(move |g| g.row.item == item.id)
}

/// The keys of `project` with their live grants (from `vault.grants` of connected hosts).
#[must_use]
pub fn key_rows(project: &Project, live: &[LiveGrant]) -> Vec<KeyRow> {
    project
        .items
        .iter()
        .map(|item| KeyRow {
            name: item.name.clone(),
            env: item.env.clone(),
            mode: ModeBadge::of(item.mode),
            domains: item.inject.hosts.clone(),
            needs_domains: item.needs_domains(),
            live: grants_of(item, live).count(),
            older: grants_of(item, live)
                .filter(|g| g.row.version < item.version)
                .count(),
        })
        .collect()
}

/// `Add project`: the folder as `vault.resolve` normalised it on `host`.
pub fn add_project(vault: &mut Vault, name: &str, host: &str, folder: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("give the project a name".into());
    }
    vault
        .add_project(name, host, folder)
        .map_err(|e| text(&e))?;
    record(vault.path(), AuditEvent::Add, |e| {
        e.project = Some(name.to_owned());
    });
    Ok(())
}

/// One domain as typed, with its problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DomainChip {
    pub text: String,
    pub error: Option<String>,
}

/// The domains field as chips, each validated as typed (spaces or commas separate them).
#[must_use]
pub fn domain_chips(field: &str) -> Vec<DomainChip> {
    field
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| match rules::normalize_host(s) {
            Ok(text) => DomainChip { text, error: None },
            Err(error) => DomainChip {
                text: s.to_owned(),
                error: Some(error),
            },
        })
        .collect()
}

fn domains(field: &str) -> Result<Vec<String>, String> {
    domain_chips(field)
        .into_iter()
        .map(|c| c.error.map_or(Ok(c.text), Err))
        .collect()
}

/// What the key editor's text fields hold when `Save` is pressed.
pub struct KeyFields<'a> {
    pub name: &'a str,
    pub env: &'a str,
    /// Empty keeps the stored value (required for a new key).
    pub value: &'a str,
    pub domains: &'a str,
    /// Empty: the default header.
    pub header: &'a str,
}

/// The key editor: everything but the text fields.
pub struct KeyEditor {
    project: String,
    /// The key's name before editing; `None` for a new key.
    original: Option<String>,
    mode: GrantMode,
    pending_env: bool,
    methods: BTreeSet<String>,
    target: String,
    revealed: bool,
}

impl KeyEditor {
    /// A new key in `project` (hidden, any method).
    #[must_use]
    pub fn new_key(project: &str) -> Self {
        Self {
            project: project.to_owned(),
            original: None,
            mode: GrantMode::Hidden,
            pending_env: false,
            methods: BTreeSet::new(),
            target: project.to_owned(),
            revealed: false,
        }
    }

    /// Editing `item` of `project`.
    #[must_use]
    pub fn edit(project: &Project, item: &Item) -> Self {
        Self {
            project: project.name.clone(),
            original: Some(item.name.clone()),
            mode: item.mode,
            pending_env: false,
            methods: item.inject.methods.iter().flatten().cloned().collect(),
            target: project.name.clone(),
            revealed: false,
        }
    }

    #[must_use]
    pub fn project(&self) -> &str {
        &self.project
    }

    /// The edited key's name before editing; `None` for a new key.
    #[must_use]
    pub fn original(&self) -> Option<&str> {
        self.original.as_deref()
    }

    #[must_use]
    pub fn mode(&self) -> GrantMode {
        self.mode
    }

    /// The mode switch: hidden applies at once; env only after T-ENV-CONFIRM.
    pub fn request_mode(&mut self, mode: GrantMode) {
        match mode {
            GrantMode::Hidden => {
                self.mode = GrantMode::Hidden;
                self.pending_env = false;
            }
            GrantMode::Env => self.pending_env = self.mode != GrantMode::Env,
        }
    }

    /// T-ENV-CONFIRM is showing.
    #[must_use]
    pub fn pending_env(&self) -> bool {
        self.pending_env
    }

    /// `Use env mode`.
    pub fn confirm_env(&mut self) {
        if self.pending_env {
            self.mode = GrantMode::Env;
            self.pending_env = false;
        }
    }

    /// `Keep hidden`.
    pub fn keep_hidden(&mut self) {
        self.pending_env = false;
    }

    /// No method ticked: any method.
    #[must_use]
    pub fn any_method(&self) -> bool {
        self.methods.is_empty()
    }

    #[must_use]
    pub fn method_on(&self, method: &str) -> bool {
        self.methods.contains(method)
    }

    pub fn set_method(&mut self, method: &str, on: bool) {
        if on {
            self.methods.insert(method.to_owned());
        } else {
            self.methods.remove(method);
        }
    }

    /// The project the key will be in after `Save` (moving keeps live grants as they are).
    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn set_target(&mut self, project: &str) {
        self.target = project.to_owned();
    }

    #[must_use]
    pub fn revealed(&self) -> bool {
        self.revealed
    }

    /// `Reveal`: the stored value, recorded in the audit log.
    pub fn reveal<'v>(&mut self, vault: &'v Vault) -> Option<&'v Secret> {
        let name = self.original.as_deref()?;
        let item = grant::find(vault.project(&self.project)?, name)?;
        self.revealed = true;
        record(vault.path(), AuditEvent::Reveal, |e| {
            e.project = Some(self.project.clone());
            e.key = Some(item.name.clone());
        });
        Some(&item.value)
    }

    /// Masks the value again.
    pub fn hide(&mut self) {
        self.revealed = false;
    }

    fn methods(&self) -> Option<Vec<String>> {
        if self.methods.is_empty() {
            return None;
        }
        // In the order the checkboxes show them.
        Some(
            METHODS
                .iter()
                .filter(|m| self.methods.contains(**m))
                .map(|m| (*m).to_owned())
                .collect(),
        )
    }

    /// `Save`: adds or edits the key, then moves it when another project was picked.
    pub fn save(&mut self, vault: &mut Vault, fields: &KeyFields<'_>) -> Result<(), String> {
        if self.pending_env {
            return Err("choose Use env mode or Keep hidden first".into());
        }
        let name = fields.name.trim();
        let env = fields.env.trim();
        let hidden = self.mode == GrantMode::Hidden;
        let hosts = if hidden {
            domains(fields.domains)?
        } else {
            Vec::new()
        };
        let methods = if hidden { self.methods() } else { None };
        let header =
            (hidden && !fields.header.trim().is_empty()).then(|| fields.header.trim().to_owned());
        let event = match self.original.clone() {
            None => {
                if fields.value.is_empty() {
                    return Err("type the key's value".into());
                }
                vault
                    .add_item(
                        &self.project,
                        NewItem {
                            name: name.to_owned(),
                            env: env.to_owned(),
                            value: Secret::new(fields.value.to_owned()),
                            mode: self.mode,
                            inject: Inject {
                                hosts,
                                methods,
                                header,
                            },
                            origin: "typed".into(),
                        },
                    )
                    .map_err(|e| text(&e))?;
                AuditEvent::Add
            }
            Some(original) => {
                let item = vault
                    .project(&self.project)
                    .and_then(|p| grant::find(p, &original))
                    .ok_or_else(|| format!("no key {original:?} in {}", self.project))?;
                let mut edit = ItemEdit::default();
                if item.name != name {
                    edit.name = Some(name.to_owned());
                }
                if item.env != env {
                    edit.env = Some(env.to_owned());
                }
                if !fields.value.is_empty() {
                    edit.value = Some(Secret::new(fields.value.to_owned()));
                }
                if item.mode != self.mode {
                    edit.mode = Some(self.mode);
                }
                // Only real changes: each one counts as a new version of the key.
                if hidden {
                    if item.inject.hosts != hosts {
                        edit.hosts = Some(hosts);
                    }
                    if item.inject.methods != methods {
                        edit.methods = Some(methods);
                    }
                    if item.inject.header != header {
                        edit.header = Some(header);
                    }
                }
                vault
                    .edit_item(&self.project, &original, edit)
                    .map_err(|e| text(&e))?;
                AuditEvent::Edit
            }
        };
        let mode = self.mode;
        record(vault.path(), event, |e| {
            e.project = Some(self.project.clone());
            e.key = Some(name.to_owned());
            e.mode = Some(mode);
        });
        self.original = Some(name.to_owned());
        if !self.target.eq_ignore_ascii_case(&self.project) {
            vault
                .move_item(&self.project, name, &self.target)
                .map_err(|e| text(&e))?;
            record(vault.path(), AuditEvent::Edit, |e| {
                e.project = Some(self.target.clone());
                e.key = Some(name.to_owned());
                e.reason = Some(format!("moved from {}", self.project));
            });
            self.project.clone_from(&self.target);
        }
        Ok(())
    }
}

/// `Import .env…`: the review table.
pub struct ImportReview {
    entries: Vec<dotenv::Entry>,
}

/// One row of the review (the value stays masked).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportRow {
    pub env: String,
    pub selected: bool,
    pub valid: bool,
    pub domains: Vec<String>,
    pub warnings: Vec<String>,
}

impl ImportReview {
    #[must_use]
    pub fn parse(text: &str) -> Self {
        Self {
            entries: dotenv::parse(text),
        }
    }

    #[must_use]
    pub fn rows(&self) -> Vec<ImportRow> {
        self.entries
            .iter()
            .map(|e| ImportRow {
                env: e.env.clone(),
                selected: e.selected && e.valid,
                valid: e.valid,
                domains: e.suggested_hosts.clone(),
                warnings: e.warnings.clone(),
            })
            .collect()
    }

    pub fn set_selected(&mut self, index: usize, on: bool) {
        if let Some(e) = self.entries.get_mut(index)
            && e.valid
        {
            e.selected = on;
        }
    }

    #[must_use]
    pub fn selected(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.selected && e.valid)
            .count()
    }

    /// "Import N keys".
    #[must_use]
    pub fn button(&self) -> String {
        match self.selected() {
            1 => "Import 1 key".into(),
            n => format!("Import {n} keys"),
        }
    }

    /// Imports the selected entries as hidden keys of `project`.
    pub fn apply(&self, vault: &mut Vault, project: &str) -> Result<usize, String> {
        let n = vault.import(project, &self.entries).map_err(|e| text(&e))?;
        record(vault.path(), AuditEvent::Import, |e| {
            e.project = Some(project.to_owned());
            e.count = u32::try_from(n).ok();
        });
        Ok(n)
    }
}

/// Deleting a key, and whether to revoke its live grants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletePlan {
    pub project: String,
    pub name: String,
    pub item: String,
    /// Connected hosts holding live grants of it.
    pub hosts: Vec<String>,
    pub sessions: usize,
    /// "Also revoke it in N running sessions" (default on).
    pub revoke: bool,
}

impl DeletePlan {
    #[must_use]
    pub fn new(project: &Project, name: &str, live: &[LiveGrant]) -> Option<Self> {
        let item = grant::find(project, name)?;
        let mut hosts: Vec<String> = grants_of(item, live).map(|g| g.host.clone()).collect();
        hosts.sort();
        hosts.dedup();
        Some(Self {
            project: project.name.clone(),
            name: item.name.clone(),
            item: item.id.clone(),
            hosts,
            sessions: grants_of(item, live).count(),
            revoke: true,
        })
    }

    /// The checkbox label, when live grants exist.
    #[must_use]
    pub fn revoke_label(&self) -> Option<String> {
        match self.sessions {
            0 => None,
            1 => Some("Also revoke it in 1 running session".into()),
            n => Some(format!("Also revoke it in {n} running sessions")),
        }
    }

    /// Hosts to send `vault.revoke` (item) to after the delete.
    #[must_use]
    pub fn revoke_on(&self) -> &[String] {
        if self.revoke { &self.hosts[..] } else { &[] }
    }

    /// Deletes the key from the vault.
    pub fn delete(&self, vault: &mut Vault) -> Result<(), String> {
        let item = vault
            .remove_item(&self.project, &self.name)
            .map_err(|e| text(&e))?;
        record(vault.path(), AuditEvent::Delete, |e| {
            e.project = Some(self.project.clone());
            e.key = Some(item.name.clone());
            e.mode = Some(item.mode);
        });
        Ok(())
    }
}

// ----- New session in project… ---------------------------------------------------------------

/// A place a session can start: a project location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub project: String,
    pub host: String,
    pub folder: String,
    /// Why it cannot be picked now ("connect to vps first").
    pub offline: Option<String>,
}

/// Every project location of the vault; `offline(host)` marks hosts that are not connected.
#[must_use]
pub fn targets(vault: &Vault, offline: impl Fn(&str) -> bool) -> Vec<Target> {
    let mut out = Vec::new();
    for p in vault.projects() {
        for l in &p.locations {
            out.push(Target {
                project: p.name.clone(),
                host: l.host.clone(),
                folder: l.path.clone(),
                offline: offline(&l.host).then(|| format!("{} is offline", host_label(&l.host))),
            });
        }
    }
    out
}

/// Whether the selected target's host holds keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Support {
    Checking,
    Keys,
    /// No `vault` capability: T-TOO-OLD.
    TooOld,
    Failed(String),
}

/// A key checkbox of the dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickRow {
    pub name: String,
    pub env: String,
    pub mode: ModeBadge,
    pub ticked: bool,
    /// Why the row cannot be ticked.
    pub disabled: Option<String>,
}

/// `New session in project…`: one dialog, no key ticked until the owner ticks it.
pub struct NewSession {
    targets: Vec<Target>,
    selected: Option<usize>,
    support: Support,
    picked: BTreeSet<String>,
}

impl NewSession {
    /// The first online target is selected; no key is ticked.
    #[must_use]
    pub fn new(targets: Vec<Target>) -> Self {
        let selected = targets.iter().position(|t| t.offline.is_none());
        Self {
            targets,
            selected,
            support: Support::Checking,
            picked: BTreeSet::new(),
        }
    }

    #[must_use]
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }

    #[must_use]
    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    #[must_use]
    pub fn selected(&self) -> Option<&Target> {
        self.targets.get(self.selected?)
    }

    /// Picks target `index` (offline ones refuse); ticks are cleared.
    pub fn select(&mut self, index: usize) -> bool {
        if self.selected == Some(index)
            || self.targets.get(index).is_none_or(|t| t.offline.is_some())
        {
            return false;
        }
        self.selected = Some(index);
        self.support = Support::Checking;
        self.picked.clear();
        true
    }

    #[must_use]
    pub fn support(&self) -> &Support {
        &self.support
    }

    /// The capability check's answer for `host`/`folder` (dropped when the selection moved on).
    pub fn set_support(&mut self, host: &str, folder: &str, support: Support) {
        if self
            .selected()
            .is_some_and(|t| t.host == host && t.folder == folder)
        {
            if support != Support::Keys {
                self.picked.clear();
            }
            self.support = support;
        }
    }

    fn project<'v>(&self, vault: &'v Vault) -> Option<&'v Project> {
        vault.project(&self.selected()?.project)
    }

    /// The selected project's keys as checkboxes.
    #[must_use]
    pub fn rows(&self, vault: &Vault) -> Vec<PickRow> {
        let Some((project, target)) = self.project(vault).zip(self.selected()) else {
            return Vec::new();
        };
        let host = host_label(&target.host);
        let blocked = match &self.support {
            Support::Keys => None,
            Support::Checking => Some(format!("checking whether {host} holds keys…")),
            Support::TooOld => Some(t_too_old(&host)),
            Support::Failed(error) => Some(error.clone()),
        };
        project
            .items
            .iter()
            .map(|item| {
                let disabled = blocked.clone().or_else(|| {
                    item.needs_domains()
                        .then(|| NEEDS_DOMAINS_REASON.to_owned())
                });
                PickRow {
                    name: item.name.clone(),
                    env: item.env.clone(),
                    mode: ModeBadge::of(item.mode),
                    ticked: disabled.is_none() && self.picked.contains(&item.name),
                    disabled,
                }
            })
            .collect()
    }

    /// Ticks or unticks key `name`; disabled rows ignore it.
    pub fn set_ticked(&mut self, vault: &Vault, name: &str, on: bool) {
        let enabled = self
            .rows(vault)
            .iter()
            .any(|r| r.name == name && r.disabled.is_none());
        if !enabled {
            return;
        }
        if on {
            self.picked.insert(name.to_owned());
        } else {
            self.picked.remove(name);
        }
    }

    #[must_use]
    pub fn ticked(&self) -> usize {
        self.picked.len()
    }

    /// The grants for the ticked keys (values copied from the vault).
    pub fn grants(&self, vault: &Vault) -> Result<Vec<Grant>, String> {
        if self.picked.is_empty() {
            return Ok(Vec::new());
        }
        let target = self.selected().ok_or_else(|| T_NO_PROJECT.to_owned())?;
        let project = self.project(vault).ok_or_else(|| T_NO_PROJECT.to_owned())?;
        let picked: Vec<&str> = self.picked.iter().map(String::as_str).collect();
        grant::grants_for(project, &target.folder, &picked)
    }
}

/// The command field: empty starts the default shell.
#[must_use]
pub fn command_of(field: &str) -> Vec<String> {
    field.split_whitespace().map(str::to_owned).collect()
}

// ----- Session keys on <host>… ---------------------------------------------------------------

/// One row of the grants table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantLine {
    pub session: u64,
    pub session_name: String,
    pub item: String,
    pub key: String,
    pub env: String,
    pub mode: ModeBadge,
    pub source: &'static str,
    pub uses: u64,
    pub last_use: String,
}

/// The grants table: by session, then key. `name(session)` is what the sidebar calls it.
#[must_use]
pub fn grant_lines(
    rows: &[GrantRow],
    name: impl Fn(u64) -> Option<String>,
    now_ms: u64,
) -> Vec<GrantLine> {
    let mut lines: Vec<GrantLine> = rows
        .iter()
        .map(|r| GrantLine {
            session: r.session,
            session_name: name(r.session).unwrap_or_else(|| format!("session {}", r.session)),
            item: r.item.clone(),
            key: r.name.clone(),
            env: r.env.clone(),
            mode: ModeBadge::of(r.mode),
            source: match r.source {
                KeySource::Owner => "picked",
                KeySource::Inherited => "inherited",
            },
            uses: r.uses,
            last_use: if r.last_use_ms == 0 {
                "never".into()
            } else {
                format_age(now_ms.saturating_sub(r.last_use_ms))
            },
        })
        .collect();
    lines.sort_by(|a, b| (a.session, &a.key).cmp(&(b.session, &b.key)));
    lines
}

/// What a revoke tells the owner: a summary and T-REVOKE-ENV for each env-mode key.
#[must_use]
pub fn revoke_notes(result: &VaultRevokeResult) -> Vec<String> {
    let mut notes = vec![match result.revoked.len() {
        0 => "Nothing was revoked.".to_owned(),
        1 => "Revoked 1 key.".to_owned(),
        n => format!("Revoked {n} keys."),
    }];
    notes.extend(result.exposed.iter().map(|name| t_revoke_env(name)));
    notes
}

/// One row of the audit tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditLine {
    pub when: String,
    pub event: String,
    pub detail: String,
}

fn event_name(event: AuditEvent) -> String {
    serde_json::to_value(event)
        .ok()
        .and_then(|v| v.as_str().map(|s| s.replace('_', " ")))
        .unwrap_or_default()
}

/// The audit tab, newest first.
#[must_use]
pub fn audit_lines(entries: &[AuditEntry], now_ms: u64) -> Vec<AuditLine> {
    let mut sorted: Vec<&AuditEntry> = entries.iter().collect();
    sorted.sort_by_key(|e| std::cmp::Reverse(e.t));
    sorted
        .into_iter()
        .map(|e| {
            let mut parts = Vec::new();
            if let Some(key) = &e.key {
                parts.push(key.clone());
            }
            if let Some(mode) = e.mode {
                parts.push(ModeBadge::of(mode).text.to_owned());
            }
            if let Some(session) = e.session {
                parts.push(format!("session {session}"));
            }
            match (&e.method, &e.domain) {
                (Some(m), Some(d)) => parts.push(format!("{m} {d}")),
                (None, Some(d)) => parts.push(d.clone()),
                _ => {}
            }
            if let Some(status) = e.status {
                parts.push(status.to_string());
            }
            if let Some(count) = e.count {
                parts.push(format!("×{count}"));
            }
            if let Some(reason) = &e.reason {
                parts.push(reason.clone());
            }
            AuditLine {
                when: format_age(now_ms.saturating_sub(e.t)),
                event: event_name(e.event),
                detail: parts.join(" · "),
            }
        })
        .collect()
}

// ----- the session key badge -----------------------------------------------------------------

/// The key glyph with the number of keys on a session card and pane header; `eye` adds the
/// open-eye glyph when any key is in env mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeysBadge {
    pub count: usize,
    pub eye: bool,
    /// Names and modes, one per line.
    pub tooltip: String,
}

#[must_use]
pub fn keys_badge(keys: &[KeyBadge]) -> Option<KeysBadge> {
    if keys.is_empty() {
        return None;
    }
    let lines: Vec<String> = keys
        .iter()
        .map(|k| {
            let inherited = if k.source == KeySource::Inherited {
                " (inherited)"
            } else {
                ""
            };
            format!("{} · {} · {}{inherited}", k.name, k.env, k.mode.label())
        })
        .collect();
    Some(KeysBadge {
        count: keys.len(),
        eye: keys.iter().any(|k| k.mode == GrantMode::Env),
        tooltip: lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use divider_client::RevokedRow;
    use divider_client::vault::Location;

    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "divider-desktop-vault-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("vault.json")
    }

    fn cleanup(path: &Path) {
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    const PASSWORD: &str = "correct horse";

    /// A vault created through the flow, with project `shop` on `vps`.
    fn made(name: &str) -> (PathBuf, Vault) {
        let path = temp(name);
        let mut flow = CreateFlow::new(path.clone());
        flow.created(create(&path, PASSWORD, PASSWORD));
        let groups = flow.groups();
        flow.to_confirm();
        let [a, b, c] = flow.challenge();
        let mut vault = flow
            .finish([&groups[a], &groups[b], &groups[c]])
            .expect("right groups");
        add_project(&mut vault, "shop", "vps", "/srv/shop").unwrap();
        (path, vault)
    }

    fn item(name: &str, env: &str, mode: GrantMode, hosts: &[&str], version: u32) -> Item {
        Item {
            id: format!("id-{name}"),
            name: name.into(),
            env: env.into(),
            value: Secret::new("v".into()),
            mode,
            inject: Inject {
                hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
                methods: None,
                header: None,
            },
            version,
            created_ms: 1,
            updated_ms: 1,
            updated_by: "owner".into(),
            origin: "typed".into(),
        }
    }

    fn project() -> Project {
        Project {
            id: "p".into(),
            name: "shop".into(),
            locations: vec![Location {
                host: "vps".into(),
                path: "/srv/shop".into(),
            }],
            recipients: vec![],
            items: vec![
                item(
                    "OpenAI",
                    "OPENAI_API_KEY",
                    GrantMode::Hidden,
                    &["api.openai.com"],
                    3,
                ),
                item("Db", "DATABASE_URL", GrantMode::Env, &[], 1),
                item("Raw", "RAW", GrantMode::Hidden, &[], 1),
            ],
        }
    }

    fn grant_row(session: u64, item: &str, version: u32, mode: GrantMode) -> GrantRow {
        GrantRow {
            session,
            item: format!("id-{item}"),
            version,
            name: item.into(),
            env: item.to_uppercase(),
            mode,
            source: KeySource::Owner,
            hosts: vec![],
            methods: None,
            header: None,
            project: "/srv/shop".into(),
            granted_ms: 0,
            uses: 2,
            last_use_ms: 0,
            shared_with: vec![],
            instance: None,
        }
    }

    #[test]
    fn env_switch_does_nothing_until_confirmed() {
        let mut editor = KeyEditor::new_key("shop");
        editor.request_mode(GrantMode::Env);
        assert!(editor.pending_env());
        assert_eq!(editor.mode(), GrantMode::Hidden);
        editor.keep_hidden();
        assert!(!editor.pending_env());
        assert_eq!(editor.mode(), GrantMode::Hidden);
        // Confirming without a pending request changes nothing either.
        editor.confirm_env();
        assert_eq!(editor.mode(), GrantMode::Hidden);
        editor.request_mode(GrantMode::Env);
        editor.confirm_env();
        assert_eq!(editor.mode(), GrantMode::Env);
        // Back to hidden needs no confirmation.
        editor.request_mode(GrantMode::Hidden);
        assert_eq!(editor.mode(), GrantMode::Hidden);
    }

    #[test]
    fn saving_with_the_confirmation_open_is_refused() {
        let (path, mut vault) = made("pending");
        let mut editor = KeyEditor::new_key("shop");
        editor.request_mode(GrantMode::Env);
        let fields = KeyFields {
            name: "Db",
            env: "DATABASE_URL",
            value: "postgres://x",
            domains: "",
            header: "",
        };
        assert!(editor.save(&mut vault, &fields).is_err());
        assert!(vault.project("shop").unwrap().items.is_empty());
        editor.confirm_env();
        editor.save(&mut vault, &fields).unwrap();
        assert_eq!(vault.project("shop").unwrap().items[0].mode, GrantMode::Env);
        cleanup(&path);
    }

    #[test]
    fn env_rows_always_show_the_eye_and_the_label() {
        let env = ModeBadge::of(GrantMode::Env);
        assert!(env.eye);
        assert_eq!(env.text, T_ENV_LABEL);
        assert!(!ModeBadge::of(GrantMode::Hidden).eye);
        let p = project();
        // Manager rows.
        for row in key_rows(&p, &[]) {
            assert_eq!(row.mode.eye, row.env == "DATABASE_URL");
            if row.mode.eye {
                assert_eq!(row.mode.text, T_ENV_LABEL);
            }
        }
        // Grants table rows.
        let lines = grant_lines(&[grant_row(1, "Db", 1, GrantMode::Env)], |_| None, 0);
        assert!(lines[0].mode.eye);
        assert_eq!(lines[0].mode.text, T_ENV_LABEL);
        // Session badge.
        let badge = keys_badge(&[KeyBadge {
            name: "Db".into(),
            env: "DATABASE_URL".into(),
            mode: GrantMode::Env,
            source: KeySource::Owner,
        }])
        .unwrap();
        assert!(badge.eye);
        assert!(badge.tooltip.contains(T_ENV_LABEL));
    }

    #[test]
    fn idle_lock_forgets_the_vault() {
        let (path, vault) = made("idle");
        let start = Instant::now();
        let mut keeper = Keeper::new(15);
        keeper.put(vault, start);
        assert!(!keeper.tick(start + Duration::from_secs(14 * 60)));
        assert!(
            keeper
                .use_vault(start + Duration::from_secs(14 * 60))
                .is_some()
        );
        // 14 min of use restarted the timer.
        assert!(!keeper.tick(start + Duration::from_secs(28 * 60)));
        assert!(keeper.tick(start + Duration::from_secs(29 * 60)));
        assert!(!keeper.is_unlocked());
        assert!(keeper.vault().is_none());
        assert!(
            keeper
                .use_vault(start + Duration::from_secs(30 * 60))
                .is_none()
        );
        let log = audit::read(&path, 10);
        assert_eq!(log[0].event, AuditEvent::Lock);
        cleanup(&path);
    }

    #[test]
    fn create_cannot_finish_without_the_right_groups() {
        let path = temp("create");
        let mut flow = CreateFlow::new(path.clone());
        assert!(flow.finish(["a", "b", "c"]).is_err());
        flow.created(create(&path, PASSWORD, "different"));
        assert_eq!(flow.step(), CreateStep::Password);
        assert!(flow.error().unwrap().contains("differ"));
        flow.created(create(&path, PASSWORD, PASSWORD));
        assert_eq!(flow.step(), CreateStep::Sheet);
        let groups = flow.groups();
        assert!(groups.len() > 3 && groups.iter().all(|g| g.len() <= 6));
        // Still on the sheet: no finishing.
        assert!(flow.finish([&groups[0], &groups[1], &groups[2]]).is_err());
        flow.to_confirm();
        let [a, b, c] = flow.challenge();
        assert!(a < b && b < c);
        assert!(flow.finish([&groups[a], &groups[b], "WRONG1"]).is_err());
        assert!(flow.error().unwrap().contains(&(c + 1).to_string()));
        assert_eq!(flow.step(), CreateStep::Confirm);
        let lower = groups[a].to_lowercase();
        let vault = flow.finish([&lower, &groups[b], &groups[c]]).unwrap();
        assert_eq!(flow.step(), CreateStep::Done);
        assert!(vault.projects().is_empty());
        assert_eq!(audit::read(&path, 1)[0].event, AuditEvent::Create);
        cleanup(&path);
    }

    #[test]
    fn an_abandoned_create_leaves_no_vault() {
        let path = temp("abandon");
        let mut flow = CreateFlow::new(path.clone());
        flow.created(create(&path, PASSWORD, PASSWORD));
        assert!(vault_exists(&path));
        flow.abandon();
        assert!(!vault_exists(&path));
        cleanup(&path);
    }

    #[test]
    fn recovery_key_asks_for_the_password_even_when_unlocked() {
        let (path, vault) = made("recovery");
        let mut keeper = Keeper::new(15);
        keeper.put(vault, Instant::now());
        assert!(keeper.is_unlocked());
        let mut sheet = RecoverySheet::new();
        assert_eq!(sheet.step(), RecoveryStep::Password);
        assert!(sheet.groups().is_empty());
        sheet.shown(show_recovery_key(&path, "not the password"));
        assert_eq!(sheet.step(), RecoveryStep::Password);
        assert_eq!(sheet.error(), Some("wrong password"));
        sheet.shown(show_recovery_key(&path, PASSWORD));
        assert_eq!(sheet.step(), RecoveryStep::Shown);
        let old = sheet.groups();
        assert!(!old.is_empty());
        sheet.ask_replace();
        assert!(sheet.groups().is_empty());
        let vault = keeper.use_vault(Instant::now()).unwrap();
        sheet.replaced(replace_recovery_key(vault, PASSWORD));
        assert_eq!(sheet.step(), RecoveryStep::Replaced);
        assert_ne!(sheet.groups(), old);
        cleanup(&path);
    }

    #[test]
    fn forgotten_password_with_the_recovery_key() {
        let (path, _vault) = made("recover");
        let key = vault::recovery_key(&path, PASSWORD)
            .unwrap()
            .groups()
            .join(" ");
        assert_eq!(
            recover(
                &path,
                "AGE SECRET KEY 1QQQ",
                None,
                "new password",
                "new password"
            ),
            Err("this recovery key does not match this vault".into())
        );
        assert!(unlock(&path, PASSWORD).is_ok());
        recover(&path, &key, None, "new password", "new password").unwrap();
        assert_eq!(
            unlock(&path, PASSWORD).err().as_deref(),
            Some("wrong password")
        );
        assert!(unlock(&path, "new password").is_ok());
        cleanup(&path);
    }

    #[test]
    fn a_fresh_new_session_dialog_has_no_key_ticked() {
        let (path, mut vault) = made("pick");
        for (name, env, mode, domains) in [
            (
                "OpenAI",
                "OPENAI_API_KEY",
                GrantMode::Hidden,
                "api.openai.com",
            ),
            ("Db", "DATABASE_URL", GrantMode::Env, ""),
            ("Raw", "RAW", GrantMode::Hidden, ""),
        ] {
            let mut editor = KeyEditor::new_key("shop");
            editor.request_mode(mode);
            editor.confirm_env();
            let fields = KeyFields {
                name,
                env,
                value: "secret-value",
                domains,
                header: "",
            };
            editor.save(&mut vault, &fields).unwrap();
        }
        let mut dialog = NewSession::new(targets(&vault, |_| false));
        assert_eq!(dialog.selected().unwrap().folder, "/srv/shop");
        dialog.set_support("vps", "/srv/shop", Support::Keys);
        let rows = dialog.rows(&vault);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| !r.ticked));
        assert_eq!(dialog.ticked(), 0);
        assert!(dialog.grants(&vault).unwrap().is_empty());
        // Env rows carry the label; needs-domains rows are disabled with the reason.
        let db = rows.iter().find(|r| r.name == "Db").unwrap();
        assert!(db.mode.eye && db.mode.text == T_ENV_LABEL);
        let raw = rows.iter().find(|r| r.name == "Raw").unwrap();
        assert_eq!(raw.disabled.as_deref(), Some(NEEDS_DOMAINS_REASON));
        dialog.set_ticked(&vault, "Raw", true);
        dialog.set_ticked(&vault, "OpenAI", true);
        assert_eq!(dialog.ticked(), 1);
        let grants = dialog.grants(&vault).unwrap();
        assert_eq!(grants[0].env, "OPENAI_API_KEY");
        assert_eq!(grants[0].project, "/srv/shop");
        // A host without keys: T-TOO-OLD, every key disabled, ticks dropped.
        dialog.set_support("vps", "/srv/shop", Support::TooOld);
        assert_eq!(dialog.ticked(), 0);
        assert!(
            dialog
                .rows(&vault)
                .iter()
                .all(|r| r.disabled.as_deref() == Some(t_too_old("vps").as_str()))
        );
        cleanup(&path);
    }

    #[test]
    fn offline_targets_cannot_be_picked() {
        let (path, vault) = made("offline");
        let mut dialog = NewSession::new(targets(&vault, |h| h == "vps"));
        assert_eq!(dialog.selected(), None);
        assert!(!dialog.select(0));
        assert_eq!(
            dialog.targets()[0].offline.as_deref(),
            Some("vps is offline")
        );
        cleanup(&path);
    }

    #[test]
    fn manager_rows_count_live_and_older_grants() {
        let p = project();
        let live = vec![
            LiveGrant {
                host: "vps".into(),
                row: grant_row(1, "OpenAI", 3, GrantMode::Hidden),
            },
            LiveGrant {
                host: "vps".into(),
                row: grant_row(2, "OpenAI", 2, GrantMode::Hidden),
            },
            LiveGrant {
                host: "local".into(),
                row: grant_row(3, "OpenAI", 1, GrantMode::Hidden),
            },
        ];
        let rows = key_rows(&p, &live);
        assert_eq!(rows[0].live, 3);
        assert_eq!(rows[0].older, 2);
        assert_eq!(
            rows[0].older_text().as_deref(),
            Some("2 live grants hold an older version")
        );
        assert_eq!(rows[1].live_text(), None);
        assert!(rows[2].needs_domains);
        let plan = DeletePlan::new(&p, "openai", &live).unwrap();
        assert!(plan.revoke);
        assert_eq!(
            plan.revoke_label().as_deref(),
            Some("Also revoke it in 3 running sessions")
        );
        assert_eq!(plan.revoke_on(), ["local".to_owned(), "vps".to_owned()]);
        assert!(
            DeletePlan::new(&p, "Db", &live)
                .unwrap()
                .revoke_label()
                .is_none()
        );
    }

    #[test]
    fn revoking_env_rows_says_rotate() {
        let result = VaultRevokeResult {
            revoked: vec![
                RevokedRow {
                    session: 1,
                    name: "Db".into(),
                    mode: GrantMode::Env,
                },
                RevokedRow {
                    session: 1,
                    name: "OpenAI".into(),
                    mode: GrantMode::Hidden,
                },
            ],
            exposed: vec!["Db".into()],
        };
        let notes = revoke_notes(&result);
        assert_eq!(notes[0], "Revoked 2 keys.");
        assert_eq!(notes[1], t_revoke_env("Db"));
        assert_eq!(notes.len(), 2);
    }

    #[test]
    fn audit_lines_are_newest_first() {
        let mut old = audit::entry(AuditEvent::Use, "vps");
        old.t = 1_000;
        old.domain = Some("api.openai.com".into());
        old.method = Some("POST".into());
        old.status = Some(200);
        let mut new = audit::entry(AuditEvent::Revoke, "vps");
        new.t = 2_000;
        new.key = Some("OpenAI".into());
        let lines = audit_lines(&[old, new], 2_000);
        assert_eq!(lines[0].event, "revoke");
        assert_eq!(lines[1].detail, "POST api.openai.com · 200");
    }

    #[test]
    fn domains_are_checked_as_typed() {
        let chips = domain_chips("API.openai.com, https://x.com *.example.com");
        assert_eq!(chips[0].text, "api.openai.com");
        assert!(chips[0].error.is_none());
        assert!(chips[1].error.is_some());
        assert_eq!(chips[2].text, "*.example.com");
    }

    #[test]
    fn editing_moves_keys_and_bumps_versions_only_on_changes() {
        let (path, mut vault) = made("edit");
        add_project(&mut vault, "blog", "vps", "/srv/blog").unwrap();
        let mut editor = KeyEditor::new_key("shop");
        let fields = KeyFields {
            name: "OpenAI",
            env: "OPENAI_API_KEY",
            value: "sk-1",
            domains: "api.openai.com",
            header: "",
        };
        editor.save(&mut vault, &fields).unwrap();
        // Saving unchanged fields keeps the version.
        let fields = KeyFields {
            value: "",
            ..fields
        };
        editor.save(&mut vault, &fields).unwrap();
        assert_eq!(vault.project("shop").unwrap().items[0].version, 1);
        editor.set_method("POST", true);
        editor.set_target("blog");
        editor.save(&mut vault, &fields).unwrap();
        assert!(vault.project("shop").unwrap().items.is_empty());
        let moved = &vault.project("blog").unwrap().items[0];
        assert_eq!(moved.version, 2);
        assert_eq!(
            moved.inject.methods.as_deref(),
            Some(&["POST".to_owned()][..])
        );
        assert_eq!(editor.project(), "blog");
        assert_eq!(editor.reveal(&vault).map(Secret::expose), Some("sk-1"));
        assert!(audit::read(&path, 1)[0].event == AuditEvent::Reveal);
        cleanup(&path);
    }

    #[test]
    fn import_review_counts_the_selection() {
        let mut review = ImportReview::parse("OPENAI_API_KEY=sk-1\nOTHER=x\n1BAD=y\n");
        let rows = review.rows();
        assert_eq!(rows.len(), 3);
        assert!(!rows[2].valid);
        assert_eq!(review.button(), "Import 2 keys");
        review.set_selected(1, false);
        review.set_selected(2, true);
        assert_eq!(review.button(), "Import 1 key");
    }

    #[test]
    fn badges_list_names_and_modes() {
        assert!(keys_badge(&[]).is_none());
        let badge = keys_badge(&[KeyBadge {
            name: "OpenAI".into(),
            env: "OPENAI_API_KEY".into(),
            mode: GrantMode::Hidden,
            source: KeySource::Inherited,
        }])
        .unwrap();
        assert_eq!(badge.count, 1);
        assert!(!badge.eye);
        assert_eq!(
            badge.tooltip,
            "OpenAI · OPENAI_API_KEY · hidden (inherited)"
        );
    }
}
