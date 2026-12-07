//! Keys from the vault in the TUI (spec 010 contracts/ui.md "TUI"): `S`
//! opens a tab with picked keys (masked password prompt, the space's vault
//! project, a checklist), `V` shows the host's grants with revoke, audit and
//! lock. The unlocked vault lives only in this process: forgotten on exit and
//! after `[vault] idle_lock_minutes` without vault use. No value or
//! placeholder is ever drawn; client audit entries hold key names only.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use divider_client::vault::{self as kv, Project, Vault, VaultError, audit, grant};
use divider_client::{
    AuditEntry, AuditEvent, Client, CreateOptions, CreateParams, Error, Grant, GrantMode, GrantRow,
    Secret, SessionInfo, VaultResolveResult, VaultRevokeResult,
};

use super::app::{App, Mode, Msg, PromptKind, PromptLine, Target};

/// contracts/ui.md T-NO-PROJECT.
pub const NO_PROJECT: &str =
    "Keys belong to projects. Start the session in a project folder that is in your vault.";
/// Unlock events concern the vault file of this machine.
const THIS_MACHINE: &str = "local";
/// Audit entries fetched for the `a` list.
const AUDIT_LIMIT: u32 = 200;
pub const PASSWORD_LABEL: &str = "Vault password";

/// contracts/ui.md T-TOO-OLD.
pub fn too_old(host: &str) -> String {
    format!(
        "Divider on {host} is too old for keys. Update it (reconnect installs the current version)."
    )
}

/// contracts/ui.md T-REVOKE-ENV.
pub fn revoke_env(name: &str) -> String {
    format!(
        "{name} was in env mode: its value is already inside the session and may have been read. Rotate it at its service."
    )
}

/// The unlocked vault and when it was last used.
pub struct Unlocked {
    pub vault: Vault,
    pub used: Instant,
}

/// What the vault tasks send back.
pub enum VaultMsg {
    Resolved(Result<VaultResolveResult, Error>),
    Unlocked(Result<Vault, VaultError>),
    Grants(Result<Vec<GrantRow>, Error>),
    Revoked(Result<VaultRevokeResult, Error>),
    Audit(Result<Vec<AuditEntry>, Error>),
}

/// One key of the checklist: names and mode only.
pub struct KeyRow {
    pub name: String,
    pub env: String,
    pub mode: GrantMode,
    pub needs_domains: bool,
    pub picked: bool,
}

/// The `S` checklist: the space project's keys, none ticked.
pub struct Checklist {
    /// The vault project's name.
    pub project: String,
    /// The matching location folder (the grants' `project`).
    pub folder: String,
    /// The new session's folder.
    pub cwd: String,
    pub rows: Vec<KeyRow>,
    pub cursor: usize,
}

impl Checklist {
    pub fn new(project: &Project, folder: String, cwd: String) -> Checklist {
        Checklist {
            project: project.name.clone(),
            folder,
            cwd,
            rows: project
                .items
                .iter()
                .map(|i| KeyRow {
                    name: i.name.clone(),
                    env: i.env.clone(),
                    mode: i.mode,
                    needs_domains: i.needs_domains(),
                    picked: false,
                })
                .collect(),
            cursor: 0,
        }
    }

    /// Ticks or unticks row `i` (`needs domains` rows cannot be ticked).
    pub fn toggle(&mut self, i: usize) {
        if let Some(r) = self.rows.get_mut(i).filter(|r| !r.needs_domains) {
            r.picked = !r.picked;
        }
    }
}

/// The `V` view: grants on the host, or its audit log.
#[derive(Default)]
pub struct GrantsView {
    pub rows: Vec<GrantRow>,
    pub cursor: usize,
    /// Shown instead of the grants while `Some` (newest first).
    pub audit: Option<Vec<AuditEntry>>,
    pub notice: Option<String>,
    pub loading: bool,
}

/// Keys picked for a new session; the values leave this process only in
/// `session.create`.
pub struct KeyStart {
    grants: Vec<Grant>,
    vault: PathBuf,
    host: String,
    folder: String,
}

impl KeyStart {
    /// Creates the session with the grants; records `grant_sent` per key.
    pub async fn create(self, client: &Client, params: CreateParams) -> Result<SessionInfo, Error> {
        let sent: Vec<(String, GrantMode)> = self
            .grants
            .iter()
            .map(|g| (g.name.clone(), g.mode))
            .collect();
        let mut options = CreateOptions::default();
        options.grants = self.grants;
        let info = client.create_session_with(params, options).await?;
        for (name, mode) in sent {
            let mut e = audit::entry(AuditEvent::GrantSent, &self.host);
            e.session = Some(info.id);
            e.project = Some(self.folder.clone());
            e.key = Some(name);
            e.mode = Some(mode);
            audit::record(&self.vault, &e);
        }
        Ok(info)
    }
}

impl App {
    fn vault_send(&self, f: impl Future<Output = VaultMsg> + Send + 'static) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Msg::Vault(f.await));
        });
    }

    pub(super) fn on_vault(&mut self, msg: VaultMsg) {
        match msg {
            VaultMsg::Resolved(r) => self.resolved(r),
            VaultMsg::Unlocked(r) => self.unlocked(r),
            VaultMsg::Grants(r) => self.grants_listed(r),
            VaultMsg::Revoked(r) => self.revoked(r),
            VaultMsg::Audit(r) => self.audit_listed(r),
        }
    }

    // ----- `S`: a new tab with keys --------------------------------------------

    /// `S`: resolve the space's project folder on the host, unlock if
    /// needed, then the checklist.
    pub(super) fn keys_tab(&mut self) {
        let Some(client) = self.client.clone() else {
            return self.note("not connected yet");
        };
        let path = match kv::path::vault_file() {
            Ok(p) => p,
            Err(e) => return self.note(format!("no vault: {e}")),
        };
        match kv::status(&path) {
            Ok(s) if !s.exists => return self.note(VaultError::Missing(path).to_string()),
            Ok(_) => {}
            Err(e) => return self.note(e.to_string()),
        }
        let folder = self
            .layout
            .space()
            .map(|s| s.project.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "~".into());
        self.vault_send(async move { VaultMsg::Resolved(client.vault_resolve(&folder).await) });
    }

    fn resolved(&mut self, r: Result<VaultResolveResult, Error>) {
        let resolved = match r {
            Ok(r) => r,
            Err(Error::NoVault) => return self.note(too_old(&self.host)),
            Err(e) => return self.note(format!("cannot find the project folder: {e}")),
        };
        if self.vault.is_some() {
            self.pick_keys(&resolved);
        } else {
            self.mode = Mode::Prompt(password_prompt(resolved));
        }
    }

    /// Enter in the password prompt: unlock off the UI thread (scrypt).
    pub(super) fn submit_password(&mut self, mut p: PromptLine) {
        if self.unlocking || p.text.is_empty() {
            self.mode = Mode::Prompt(p);
            return;
        }
        // Zeroized when dropped: after the unlock, or right here on error.
        let password = Secret::new(std::mem::take(&mut p.text));
        let path = match kv::path::vault_file() {
            Ok(path) => path,
            Err(e) => return self.note(format!("no vault: {e}")),
        };
        p.label = "Opening the vault…".into();
        p.error = None;
        self.mode = Mode::Prompt(p);
        self.unlocking = true;
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let r = Vault::unlock(&path, password.expose());
            drop(password);
            let _ = tx.send(Msg::Vault(VaultMsg::Unlocked(r)));
        });
    }

    fn unlocked(&mut self, r: Result<Vault, VaultError>) {
        self.unlocking = false;
        let waiting = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Prompt(p)
                if matches!(
                    p.kind,
                    PromptKind::VaultPassword(_) | PromptKind::TaskVault(_)
                ) =>
            {
                Some(p)
            }
            other => {
                self.mode = other;
                None
            }
        };
        match r {
            Ok(vault) => {
                audit::record(
                    vault.path(),
                    &audit::entry(AuditEvent::Unlock, THIS_MACHINE),
                );
                self.vault = Some(Unlocked {
                    vault,
                    used: Instant::now(),
                });
                match waiting.map(|p| p.kind) {
                    Some(PromptKind::VaultPassword(resolved)) => self.pick_keys(&resolved),
                    Some(PromptKind::TaskVault(r)) => self.resume_task(*r, true),
                    _ => {}
                }
            }
            Err(VaultError::WrongPassword) => {
                if let Ok(path) = kv::path::vault_file() {
                    audit::record(&path, &audit::entry(AuditEvent::UnlockFailed, THIS_MACHINE));
                }
                if let Some(mut p) = waiting {
                    p.label = PASSWORD_LABEL.into();
                    p.error = Some("wrong password".into());
                    self.mode = Mode::Prompt(p);
                }
            }
            Err(e) => {
                if let Some(PromptKind::TaskVault(r)) = waiting.map(|p| p.kind) {
                    self.resume_task(*r, false);
                }
                self.note(e.to_string());
            }
        }
    }

    /// The checklist of the vault project at (this host, folder).
    fn pick_keys(&mut self, resolved: &VaultResolveResult) {
        let Some(u) = self.vault.as_mut() else {
            return;
        };
        u.used = Instant::now();
        match u.vault.project_for(&self.vault_host, resolved) {
            Some((project, folder)) => {
                self.mode = Mode::Keys(Checklist::new(project, folder, resolved.project.clone()));
            }
            None => self.note(NO_PROJECT),
        }
    }

    pub(super) fn checklist_key(&mut self, mut c: Checklist, ev: &KeyEvent) {
        let last = c.rows.len().saturating_sub(1);
        match ev.code {
            KeyCode::Esc => return,
            KeyCode::Up | KeyCode::Char('k') => c.cursor = c.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => c.cursor = (c.cursor + 1).min(last),
            KeyCode::Char(' ') => c.toggle(c.cursor),
            KeyCode::Enter => return self.start_with_keys(c),
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::Keys(c);
    }

    /// Enter: a new tab in the project folder with the ticked keys.
    fn start_with_keys(&mut self, c: Checklist) {
        let picked: Vec<&str> = c
            .rows
            .iter()
            .filter(|r| r.picked)
            .map(|r| r.name.as_str())
            .collect();
        let keys = if picked.is_empty() {
            None
        } else {
            let Some(u) = self.vault.as_mut() else {
                let again = format!("the vault is locked; {} S again", self.prefix.label());
                return self.note(again);
            };
            u.used = Instant::now();
            let grants = u
                .vault
                .project(&c.project)
                .ok_or_else(|| format!("project {} is no longer in the vault", c.project))
                .and_then(|p| grant::grants_for(p, &c.folder, &picked));
            match grants {
                Ok(grants) => Some(KeyStart {
                    grants,
                    vault: u.vault.path().to_owned(),
                    host: self.vault_host.clone(),
                    folder: c.folder.clone(),
                }),
                Err(e) => return self.note(e),
            }
        };
        self.create_with(Target::NewTab, Vec::new(), Some(c.cwd), keys);
    }

    // ----- `V`: grants on the host ----------------------------------------------

    pub(super) fn keys_view(&mut self) {
        if self.client.is_none() {
            return self.note("not connected yet");
        }
        self.mode = Mode::Grants(GrantsView {
            loading: true,
            ..GrantsView::default()
        });
        self.load_grants();
    }

    fn load_grants(&self) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.vault_send(async move { VaultMsg::Grants(client.vault_grants(None).await) });
    }

    fn view(&mut self) -> Option<&mut GrantsView> {
        match &mut self.mode {
            Mode::Grants(g) => Some(g),
            _ => None,
        }
    }

    /// A failed `vault.*` call: too old closes the view, else a notice.
    fn view_failed(&mut self, what: &str, e: Error) {
        if matches!(e, Error::NoVault) {
            if self.view().is_some() {
                self.mode = Mode::Normal;
            }
            return self.note(too_old(&self.host));
        }
        if let Some(g) = self.view() {
            g.loading = false;
            g.notice = Some(format!("{what}: {e}"));
        }
    }

    fn grants_listed(&mut self, r: Result<Vec<GrantRow>, Error>) {
        match r {
            Ok(rows) => {
                if let Some(g) = self.view() {
                    g.cursor = g.cursor.min(rows.len().saturating_sub(1));
                    g.rows = rows;
                    g.loading = false;
                }
            }
            Err(e) => self.view_failed("cannot list keys", e),
        }
    }

    fn audit_listed(&mut self, r: Result<Vec<AuditEntry>, Error>) {
        match r {
            Ok(entries) => {
                if let Some(g) = self.view()
                    && g.audit.is_some()
                {
                    g.audit = Some(entries);
                    g.loading = false;
                }
            }
            Err(e) => self.view_failed("cannot read the audit log", e),
        }
    }

    fn revoke(&mut self, session: u64, item: Option<String>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if let Some(g) = self.view() {
            g.loading = true;
        }
        self.vault_send(async move {
            let s = session.to_string();
            VaultMsg::Revoked(client.vault_revoke(Some(&s), item.as_deref()).await)
        });
    }

    fn revoked(&mut self, r: Result<VaultRevokeResult, Error>) {
        let r = match r {
            Ok(r) => r,
            Err(e) => return self.view_failed("cannot revoke", e),
        };
        if let Ok(path) = kv::path::vault_file() {
            for row in &r.revoked {
                let mut e = audit::entry(AuditEvent::Revoke, &self.vault_host);
                e.session = Some(row.session);
                e.key = Some(row.name.clone());
                e.mode = Some(row.mode);
                audit::record(&path, &e);
            }
        }
        let notice = if r.exposed.is_empty() {
            format!("revoked {} key(s)", r.revoked.len())
        } else {
            r.exposed
                .iter()
                .map(|n| revoke_env(n))
                .collect::<Vec<_>>()
                .join(" ")
        };
        if let Some(g) = self.view() {
            g.notice = Some(notice);
        }
        self.load_grants();
    }

    pub(super) fn grants_key(&mut self, mut g: GrantsView, ev: &KeyEvent) {
        let len = g.audit.as_ref().map_or(g.rows.len(), Vec::len);
        let selected = g
            .rows
            .get(g.cursor)
            .filter(|_| g.audit.is_none())
            .map(|r| (r.session, r.item.clone()));
        match ev.code {
            KeyCode::Esc => return,
            KeyCode::Up | KeyCode::Char('k') => g.cursor = g.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                g.cursor = (g.cursor + 1).min(len.saturating_sub(1));
            }
            KeyCode::Char('a') => {
                g.cursor = 0;
                g.notice = None;
                if g.audit.take().is_none() {
                    g.audit = Some(Vec::new());
                    g.loading = true;
                    if let Some(client) = self.client.clone() {
                        self.vault_send(async move {
                            VaultMsg::Audit(client.vault_audit(Some(AUDIT_LIMIT), None).await)
                        });
                    }
                }
            }
            KeyCode::Char('L') => {
                self.mode = Mode::Grants(g);
                return self.lock_vault();
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                if let Some((session, item)) = selected {
                    self.mode = Mode::Grants(g);
                    let item = (ev.code == KeyCode::Char('r')).then_some(item);
                    return self.revoke(session, item);
                }
            }
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::Grants(g);
    }

    // ----- locking --------------------------------------------------------------

    /// Forgets the unlocked vault (live grants keep working); true if it was
    /// unlocked.
    pub(super) fn forget_vault(&mut self) -> bool {
        match self.vault.take() {
            Some(u) => {
                audit::record(
                    u.vault.path(),
                    &audit::entry(AuditEvent::Lock, THIS_MACHINE),
                );
                true
            }
            None => false,
        }
    }

    /// `L`.
    fn lock_vault(&mut self) {
        if self.forget_vault() {
            self.note("vault locked");
        } else {
            self.note("the vault is not unlocked");
        }
    }

    /// When the idle lock is due (never while the checklist is open).
    pub(super) fn idle_lock_at(&self) -> Option<Instant> {
        let u = self.vault.as_ref()?;
        if matches!(self.mode, Mode::Keys(_)) {
            return None;
        }
        u.used.checked_add(self.idle_lock)
    }

    pub(super) fn idle_lock_check(&mut self, now: Instant) {
        if self.idle_lock_at().is_some_and(|t| now >= t) && self.forget_vault() {
            let minutes = self.idle_lock.as_secs() / 60;
            self.note(format!("vault locked after {minutes} min without use"));
        }
    }
}

/// The masked prompt for the vault password; `resolved` is the space's
/// project folder on the host, picked from once unlocked.
pub fn password_prompt(resolved: VaultResolveResult) -> PromptLine {
    PromptLine {
        label: PASSWORD_LABEL.into(),
        // Room for a long password without reallocating (each reallocation
        // would leave a copy behind).
        text: String::with_capacity(128),
        secret: true,
        kind: PromptKind::VaultPassword(resolved),
        error: None,
    }
}

/// `[vault] idle_lock_minutes` of `settings.toml`.
pub fn idle_lock() -> Duration {
    let minutes = divider_core::settings::load().vault.idle_lock_minutes;
    Duration::from_secs(minutes.saturating_mul(60))
}
