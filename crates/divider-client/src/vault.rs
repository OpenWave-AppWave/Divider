//! The key vault file (spec 010 contracts/vault-file.md): a JSON envelope
//! with the owner's age X25519 identity under an scrypt master password and
//! one age blob per project, encrypted to the project's recipients. Opened
//! only by client programs (desktop, CLI/TUI); daemons never read it.

pub mod audit;
pub mod dotenv;
pub mod grant;
pub mod hints;
pub mod path;

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant};

use age::secrecy::{ExposeSecret, SecretString};
use divider_proto::rpc::{GrantMode, Secret};
pub use divider_proto::vault as rules;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::Zeroize;

pub const FORMAT: &str = "divider-vault";
pub const VERSION: u32 = 1;
/// scrypt work factor of the master password (2^18).
pub const WORK_FACTOR: u8 = 18;
/// Shortest master password.
pub const MIN_PASSWORD: usize = 8;
const OWNER: &str = "owner";
const LOCK_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("this file is not a Divider vault")]
    NotAVault,
    #[error("this vault was made by a newer Divider; update")]
    Newer,
    #[error("wrong password")]
    WrongPassword,
    #[error("project {0} is damaged")]
    Damaged(String),
    #[error("the vault is busy in another Divider window")]
    Busy,
    #[error("a vault already exists at {0}")]
    Exists(PathBuf),
    #[error("no vault at {0}; create one with `divider vault init`")]
    Missing(PathBuf),
    #[error("this recovery key does not match this vault")]
    RecoveryMismatch,
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

type Result<T, E = VaultError> = std::result::Result<T, E>;

fn invalid(m: impl Into<String>) -> VaultError {
    VaultError::Invalid(m.into())
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    generation: u64,
    identities: Vec<IdentityEntry>,
    projects: Vec<ProjectEntry>,
    /// Fields of later v1 writers, kept on rewrite.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Clone, Serialize, Deserialize)]
struct IdentityEntry {
    id: String,
    recipient: String,
    secret: String,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Clone, Serialize, Deserialize)]
struct ProjectEntry {
    id: String,
    blob: String,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// A project (decrypted blob; data-model.md Project).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub locations: Vec<Location>,
    pub recipients: Vec<String>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    /// Divider host address: `local`, `wsl:<distro>` or an SSH host name.
    pub host: String,
    /// The project folder as `vault.resolve` returns it on that host.
    pub path: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Inject {
    pub hosts: Vec<String>,
    pub methods: Option<Vec<String>>,
    pub header: Option<String>,
}

/// A key (data-model.md Item).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub env: String,
    pub value: Secret,
    pub mode: GrantMode,
    pub inject: Inject,
    pub version: u32,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub updated_by: String,
    pub origin: String,
}

impl Item {
    /// A hidden key without domains cannot be granted.
    pub fn needs_domains(&self) -> bool {
        rules::needs_domains(self.mode, &self.inject.hosts)
    }
}

/// A new key.
#[derive(Debug, Clone)]
pub struct NewItem {
    pub name: String,
    pub env: String,
    pub value: Secret,
    pub mode: GrantMode,
    pub inject: Inject,
    pub origin: String,
}

/// Changes to a key; `None` keeps the field.
#[derive(Debug, Clone, Default)]
pub struct ItemEdit {
    pub name: Option<String>,
    pub env: Option<String>,
    pub value: Option<Secret>,
    pub mode: Option<GrantMode>,
    pub hosts: Option<Vec<String>>,
    pub methods: Option<Option<Vec<String>>>,
    pub header: Option<Option<String>>,
}

/// File facts readable without the password.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub path: PathBuf,
    pub exists: bool,
    pub projects: usize,
    pub generation: u64,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The recovery key: the vault identity, shown upper case in groups of 6.
pub struct RecoveryKey(Secret);

impl RecoveryKey {
    /// Groups of 6 characters (the `AGE-SECRET-KEY-1` prefix without its
    /// hyphens comes first).
    pub fn groups(&self) -> Vec<String> {
        let compact: String = self.0.expose().chars().filter(|c| *c != '-').collect();
        compact
            .as_bytes()
            .chunks(6)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect()
    }

    /// Three different group positions for the owner to type back.
    pub fn challenge(&self) -> [usize; 3] {
        let n = self.groups().len();
        let mut picked = [usize::MAX; 3];
        let mut i = 0;
        while i < 3 {
            let mut b = [0u8; 1];
            getrandom::getrandom(&mut b).expect("OS random source");
            let g = b[0] as usize % n;
            if !picked.contains(&g) {
                picked[i] = g;
                i += 1;
            }
        }
        picked.sort();
        picked
    }

    /// Whether `typed` is group `index` (case and spaces ignored).
    pub fn check(&self, index: usize, typed: &str) -> bool {
        let typed: String = typed
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        self.groups().get(index).is_some_and(|g| *g == typed)
    }
}

fn secret(s: &str) -> SecretString {
    SecretString::from(s.to_owned())
}

/// Encrypts the identity string under the master password.
fn seal_identity(identity: &age::x25519::Identity, password: &str, log_n: u8) -> Result<String> {
    let mut r = age::scrypt::Recipient::new(secret(password));
    r.set_work_factor(log_n);
    let text = identity.to_string();
    armor(
        &[&r as &dyn age::Recipient],
        text.expose_secret().as_bytes(),
    )
}

fn open_identity(entry: &IdentityEntry, password: &str) -> Result<age::x25519::Identity> {
    let mut id = age::scrypt::Identity::new(secret(password));
    id.set_max_work_factor(22);
    let mut bytes = match age::decrypt(&id, entry.secret.as_bytes()) {
        Ok(b) => b,
        Err(age::DecryptError::InvalidHeader | age::DecryptError::UnknownFormat) => {
            return Err(VaultError::NotAVault);
        }
        Err(_) => return Err(VaultError::WrongPassword),
    };
    let parsed = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| age::x25519::Identity::from_str(s.trim()).ok());
    bytes.zeroize();
    let identity = parsed.ok_or(VaultError::NotAVault)?;
    if identity.to_public().to_string() != entry.recipient {
        return Err(VaultError::NotAVault);
    }
    Ok(identity)
}

fn armor(recipients: &[&dyn age::Recipient], plaintext: &[u8]) -> Result<String> {
    use age::armor::{ArmoredWriter, Format};
    let enc = age::Encryptor::with_recipients(recipients.iter().copied())
        .map_err(|e| invalid(e.to_string()))?;
    let mut out = Vec::new();
    let mut w = enc.wrap_output(ArmoredWriter::wrap_output(&mut out, Format::AsciiArmor)?)?;
    w.write_all(plaintext)?;
    w.finish()?.finish()?;
    Ok(String::from_utf8(out).expect("armored"))
}

fn seal_project(p: &Project) -> Result<String> {
    let recipients: Vec<age::x25519::Recipient> = p
        .recipients
        .iter()
        .map(|r| age::x25519::Recipient::from_str(r).map_err(|e| invalid(e.to_string())))
        .collect::<Result<_>>()?;
    if recipients.is_empty() {
        return Err(invalid("a project needs at least one recipient"));
    }
    let refs: Vec<&dyn age::Recipient> = recipients.iter().map(|r| r as _).collect();
    let mut json = serde_json::to_vec(p).map_err(io::Error::other)?;
    let blob = armor(&refs, &json);
    json.zeroize();
    blob
}

fn open_project(entry: &ProjectEntry, identity: &age::x25519::Identity) -> Option<Project> {
    let mut bytes = age::decrypt(identity, entry.blob.as_bytes()).ok()?;
    let p: Option<Project> = serde_json::from_slice(&bytes).ok();
    bytes.zeroize();
    p.filter(|p| p.id == entry.id)
}

fn read_envelope(path: &Path) -> Result<Envelope> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(VaultError::Missing(path.to_owned()));
        }
        Err(e) => return Err(e.into()),
    };
    let v: Value = serde_json::from_str(&text).map_err(|_| VaultError::NotAVault)?;
    if v["format"] != FORMAT {
        return Err(VaultError::NotAVault);
    }
    if v["version"].as_u64().is_some_and(|n| n > VERSION as u64) {
        return Err(VaultError::Newer);
    }
    let env: Envelope = serde_json::from_value(v).map_err(|_| VaultError::NotAVault)?;
    if env.identities.len() != 1 {
        return Err(VaultError::NotAVault);
    }
    Ok(env)
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// The exclusive edit lock (`vault.json.lock`), retried for 5 s.
fn lock(path: &Path) -> Result<File> {
    if let Some(dir) = path.parent() {
        path::create_dir(dir)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let f = opts.open(sibling(path, ".lock"))?;
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err(VaultError::Busy),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

/// `.tmp` + fsync, current → `.bak`, `.tmp` → current, fsync the folder.
fn write_atomic(path: &Path, env: &Envelope) -> Result<()> {
    let tmp = sibling(path, ".tmp");
    let mut text = serde_json::to_vec_pretty(env).map_err(io::Error::other)?;
    text.push(b'\n');
    {
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut f = opts.open(&tmp)?;
        f.write_all(&text)?;
        f.sync_all()?;
    }
    if path.exists() {
        std::fs::rename(path, sibling(path, ".bak"))?;
    }
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// What `vault status` shows: no password needed.
pub fn status(path: &Path) -> Result<Status> {
    match read_envelope(path) {
        Ok(env) => Ok(Status {
            path: path.to_owned(),
            exists: true,
            projects: env.projects.len(),
            generation: env.generation,
        }),
        Err(VaultError::Missing(_)) => Ok(Status {
            path: path.to_owned(),
            exists: false,
            projects: 0,
            generation: 0,
        }),
        Err(e) => Err(e),
    }
}

/// An unlocked vault. Dropping it forgets every decrypted value.
pub struct Vault {
    path: PathBuf,
    identity: age::x25519::Identity,
    env: Envelope,
    projects: Vec<Project>,
    /// Ids of projects whose blob could not be opened.
    damaged: Vec<String>,
}

impl Vault {
    /// Creates a vault (password at least 8 characters); returns it unlocked
    /// with the recovery key to show once.
    pub fn create(path: &Path, password: &str) -> Result<(Vault, RecoveryKey)> {
        Self::create_with(path, password, WORK_FACTOR)
    }

    pub(crate) fn create_with(
        path: &Path,
        password: &str,
        log_n: u8,
    ) -> Result<(Vault, RecoveryKey)> {
        if password.chars().count() < MIN_PASSWORD {
            return Err(invalid(format!(
                "the password needs at least {MIN_PASSWORD} characters"
            )));
        }
        let _lock = lock(path)?;
        if path.exists() {
            return Err(VaultError::Exists(path.to_owned()));
        }
        let identity = age::x25519::Identity::generate();
        let env = Envelope {
            format: FORMAT.into(),
            version: VERSION,
            generation: 1,
            identities: vec![IdentityEntry {
                id: OWNER.into(),
                recipient: identity.to_public().to_string(),
                secret: seal_identity(&identity, password, log_n)?,
                extra: Map::new(),
            }],
            projects: Vec::new(),
            extra: Map::new(),
        };
        write_atomic(path, &env)?;
        let key = RecoveryKey(Secret::new(identity.to_string().expose_secret().to_owned()));
        Ok((
            Vault {
                path: path.to_owned(),
                identity,
                env,
                projects: Vec::new(),
                damaged: Vec::new(),
            },
            key,
        ))
    }

    /// Opens the vault with the master password.
    pub fn unlock(path: &Path, password: &str) -> Result<Vault> {
        let env = read_envelope(path)?;
        let identity = open_identity(&env.identities[0], password)?;
        let mut v = Vault {
            path: path.to_owned(),
            identity,
            env,
            projects: Vec::new(),
            damaged: Vec::new(),
        };
        v.decrypt_all();
        Ok(v)
    }

    fn decrypt_all(&mut self) {
        self.projects.clear();
        self.damaged.clear();
        for e in &self.env.projects {
            match open_project(e, &self.identity) {
                Some(p) => self.projects.push(p),
                None => self.damaged.push(e.id.clone()),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    /// Ids of projects that could not be opened (`.bak` may help).
    pub fn damaged(&self) -> &[String] {
        &self.damaged
    }

    pub fn project(&self, name: &str) -> Option<&Project> {
        self.projects
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// The project located at `(host, folder)`.
    pub fn project_at(&self, host: &str, folder: &str) -> Option<&Project> {
        self.projects.iter().find(|p| {
            p.locations
                .iter()
                .any(|l| l.host == host && l.path == folder)
        })
    }

    /// The project of a session folder that `vault.resolve` resolved on
    /// `host`: its own folder first, then a linked worktree's main folder.
    /// Returns the project and the matching folder (the grants' `project`).
    pub fn project_for(
        &self,
        host: &str,
        resolved: &divider_proto::rpc::VaultResolveResult,
    ) -> Option<(&Project, String)> {
        std::iter::once(&resolved.project)
            .chain(resolved.main.as_ref())
            .find_map(|folder| self.project_at(host, folder).map(|p| (p, folder.clone())))
    }

    /// One edit (contracts/vault-file.md): lock, re-read, reload if another
    /// program wrote meanwhile, apply, re-encrypt the changed projects,
    /// generation + 1, atomic write. `f` returns the changed project ids.
    fn modify(
        &mut self,
        f: impl FnOnce(&mut Vec<Project>, &str) -> Result<Vec<String>>,
    ) -> Result<()> {
        let _lock = lock(&self.path)?;
        let current = read_envelope(&self.path)?;
        let reload = current.generation != self.env.generation;
        self.env = current;
        if reload {
            self.decrypt_all();
        }
        let mut projects = self.projects.clone();
        let recipient = self.env.identities[0].recipient.clone();
        let changed = f(&mut projects, &recipient)?;
        validate(&projects)?;
        let mut entries = Vec::new();
        for p in &projects {
            let old = self.env.projects.iter().find(|e| e.id == p.id);
            match old {
                Some(e) if !changed.contains(&p.id) => entries.push(e.clone()),
                _ => entries.push(ProjectEntry {
                    id: p.id.clone(),
                    blob: seal_project(p)?,
                    extra: old.map(|e| e.extra.clone()).unwrap_or_default(),
                }),
            }
        }
        // Damaged projects stay as they are (a `.bak` may still open them).
        for e in &self.env.projects {
            if self.damaged.contains(&e.id) {
                entries.push(e.clone());
            }
        }
        self.env.projects = entries;
        self.env.generation += 1;
        write_atomic(&self.path, &self.env)?;
        self.projects = projects;
        Ok(())
    }

    pub fn add_project(&mut self, name: &str, host: &str, folder: &str) -> Result<()> {
        let (name, host, folder) = (name.to_owned(), host.to_owned(), folder.to_owned());
        self.modify(|ps, recipient| {
            let id = new_id();
            ps.push(Project {
                id: id.clone(),
                name,
                locations: vec![Location { host, path: folder }],
                recipients: vec![recipient.to_owned()],
                items: Vec::new(),
            });
            Ok(vec![id])
        })
    }

    pub fn remove_project(&mut self, name: &str) -> Result<()> {
        self.modify(|ps, _| {
            let before = ps.len();
            ps.retain(|p| !p.name.eq_ignore_ascii_case(name));
            if ps.len() == before {
                return Err(invalid(format!("no project {name:?}")));
            }
            Ok(Vec::new())
        })
    }

    pub fn add_item(&mut self, project: &str, item: NewItem) -> Result<()> {
        check_item_fields(
            &item.name,
            &item.env,
            &item.value,
            item.mode,
            &item.inject,
            true,
        )?;
        self.modify(|ps, _| {
            let p = find_mut(ps, project)?;
            let now = now_ms();
            p.items.push(Item {
                id: new_id(),
                name: item.name,
                env: item.env,
                value: item.value,
                mode: item.mode,
                inject: normalized(item.inject)?,
                version: 1,
                created_ms: now,
                updated_ms: now,
                updated_by: OWNER.into(),
                origin: item.origin,
            });
            Ok(vec![p.id.clone()])
        })
    }

    pub fn edit_item(&mut self, project: &str, name: &str, edit: ItemEdit) -> Result<()> {
        self.modify(|ps, _| {
            let p = find_mut(ps, project)?;
            let pid = p.id.clone();
            let item = p
                .items
                .iter_mut()
                .find(|i| i.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| invalid(format!("no key {name:?} in {project}")))?;
            let mut changed_rules = false;
            if let Some(n) = edit.name {
                item.name = n;
            }
            if let Some(e) = edit.env {
                item.env = e;
            }
            if let Some(v) = edit.value {
                item.value = v;
                changed_rules = true;
            }
            if let Some(m) = edit.mode {
                changed_rules |= item.mode != m;
                item.mode = m;
                if m == GrantMode::Env {
                    item.inject = Inject::default();
                }
            }
            if let Some(h) = edit.hosts {
                item.inject.hosts = h;
                changed_rules = true;
            }
            if let Some(m) = edit.methods {
                item.inject.methods = m;
                changed_rules = true;
            }
            if let Some(h) = edit.header {
                item.inject.header = h;
                changed_rules = true;
            }
            check_item_fields(
                &item.name,
                &item.env,
                &item.value,
                item.mode,
                &item.inject,
                false,
            )?;
            item.inject = normalized(std::mem::take(&mut item.inject))?;
            if changed_rules {
                item.version += 1;
            }
            item.updated_ms = now_ms();
            Ok(vec![pid])
        })
    }

    /// Deletes a key; returns it (its id lets callers revoke live grants).
    pub fn remove_item(&mut self, project: &str, name: &str) -> Result<Item> {
        let mut removed = None;
        self.modify(|ps, _| {
            let p = find_mut(ps, project)?;
            let pos = p
                .items
                .iter()
                .position(|i| i.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| invalid(format!("no key {name:?} in {project}")))?;
            removed = Some(p.items.remove(pos));
            Ok(vec![p.id.clone()])
        })?;
        Ok(removed.expect("removed"))
    }

    /// Moves a key to another project (live grants are unaffected).
    pub fn move_item(&mut self, from: &str, name: &str, to: &str) -> Result<()> {
        self.modify(|ps, _| {
            let src = find_mut(ps, from)?;
            let pos = src
                .items
                .iter()
                .position(|i| i.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| invalid(format!("no key {name:?} in {from}")))?;
            let item = src.items.remove(pos);
            let sid = src.id.clone();
            let dst = find_mut(ps, to)?;
            dst.items.push(item);
            Ok(vec![sid, dst.id.clone()])
        })
    }

    /// Imports the selected `.env` entries as hidden keys (named after the
    /// variable); returns how many.
    pub fn import(&mut self, project: &str, entries: &[dotenv::Entry]) -> Result<usize> {
        let picked: Vec<&dotenv::Entry> =
            entries.iter().filter(|e| e.selected && e.valid).collect();
        for e in &picked {
            rules::check_value(e.value.expose(), GrantMode::Hidden)
                .map_err(|m| invalid(format!("{}: {m}", e.env)))?;
        }
        let n = picked.len();
        self.modify(|ps, _| {
            let p = find_mut(ps, project)?;
            let now = now_ms();
            for e in picked {
                p.items.push(Item {
                    id: new_id(),
                    name: e.env.clone(),
                    env: e.env.clone(),
                    value: e.value.clone(),
                    mode: GrantMode::Hidden,
                    inject: normalized(Inject {
                        hosts: e.suggested_hosts.clone(),
                        methods: None,
                        header: None,
                    })?,
                    version: 1,
                    created_ms: now,
                    updated_ms: now,
                    updated_by: OWNER.into(),
                    origin: "import:.env".into(),
                });
            }
            Ok(vec![p.id.clone()])
        })?;
        Ok(n)
    }

    /// Rewrites only the identity's secret under `new`.
    pub fn change_password(&mut self, new: &str) -> Result<()> {
        self.change_password_with(new, WORK_FACTOR)
    }

    pub(crate) fn change_password_with(&mut self, new: &str, log_n: u8) -> Result<()> {
        if new.chars().count() < MIN_PASSWORD {
            return Err(invalid(format!(
                "the password needs at least {MIN_PASSWORD} characters"
            )));
        }
        let _lock = lock(&self.path)?;
        let mut current = read_envelope(&self.path)?;
        current.identities[0].secret = seal_identity(&self.identity, new, log_n)?;
        current.generation += 1;
        write_atomic(&self.path, &current)?;
        self.env = current;
        self.decrypt_all();
        Ok(())
    }

    /// A new identity: every project re-encrypted to it, one atomic write.
    /// `password` is checked first and protects the new identity.
    pub fn replace_recovery(&mut self, password: &str) -> Result<RecoveryKey> {
        self.replace_recovery_with(password, WORK_FACTOR)
    }

    pub(crate) fn replace_recovery_with(
        &mut self,
        password: &str,
        log_n: u8,
    ) -> Result<RecoveryKey> {
        let _lock = lock(&self.path)?;
        let current = read_envelope(&self.path)?;
        open_identity(&current.identities[0], password)?;
        self.env = current;
        self.decrypt_all();
        if !self.damaged.is_empty() {
            return Err(invalid(
                "a damaged project cannot be re-encrypted; restore the backup first",
            ));
        }
        let old = self.env.identities[0].recipient.clone();
        let identity = age::x25519::Identity::generate();
        let new_recipient = identity.to_public().to_string();
        let mut projects = self.projects.clone();
        let mut entries = Vec::new();
        for p in &mut projects {
            p.recipients.retain(|r| *r != old);
            p.recipients.insert(0, new_recipient.clone());
            let extra = self
                .env
                .projects
                .iter()
                .find(|e| e.id == p.id)
                .map(|e| e.extra.clone())
                .unwrap_or_default();
            entries.push(ProjectEntry {
                id: p.id.clone(),
                blob: seal_project(p)?,
                extra,
            });
        }
        let mut env = Envelope {
            projects: entries,
            generation: self.env.generation + 1,
            identities: vec![IdentityEntry {
                id: OWNER.into(),
                recipient: new_recipient,
                secret: seal_identity(&identity, password, log_n)?,
                extra: self.env.identities[0].extra.clone(),
            }],
            format: FORMAT.into(),
            version: VERSION,
            extra: std::mem::take(&mut self.env.extra),
        };
        write_atomic(&self.path, &env)?;
        std::mem::swap(&mut self.env, &mut env);
        self.identity = identity;
        self.projects = projects;
        Ok(RecoveryKey(Secret::new(
            self.identity.to_string().expose_secret().to_owned(),
        )))
    }
}

fn find_mut<'a>(ps: &'a mut [Project], name: &str) -> Result<&'a mut Project> {
    ps.iter_mut()
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| invalid(format!("no project {name:?}")))
}

fn normalized(mut inject: Inject) -> Result<Inject> {
    inject.hosts = inject
        .hosts
        .iter()
        .map(|h| rules::normalize_host(h).map_err(invalid))
        .collect::<Result<_>>()?;
    Ok(inject)
}

/// Item rules (data-model.md Item); hidden keys may lack domains only while
/// stored ("needs domains").
fn check_item_fields(
    name: &str,
    env: &str,
    value: &Secret,
    mode: GrantMode,
    inject: &Inject,
    _new: bool,
) -> Result<()> {
    rules::check_name(name).map_err(invalid)?;
    rules::check_env(env).map_err(invalid)?;
    rules::check_value(value.expose(), mode).map_err(invalid)?;
    if mode == GrantMode::Hidden && inject.hosts.is_empty() {
        // Allowed: shown as "needs domains", refused at grant time.
        if let Some(m) = &inject.methods {
            rules::check_methods(m).map_err(invalid)?;
        }
        if let Some(h) = &inject.header {
            rules::check_header(h).map_err(invalid)?;
        }
        return Ok(());
    }
    rules::check_rules(
        mode,
        &inject.hosts,
        inject.methods.as_deref(),
        inject.header.as_deref(),
    )
    .map_err(invalid)
}

/// Vault-wide uniqueness rules.
fn validate(ps: &[Project]) -> Result<()> {
    for (i, p) in ps.iter().enumerate() {
        let n = p.name.chars().count();
        if n == 0 || n > 64 {
            return Err(invalid("a project name has 1-64 characters"));
        }
        if ps[..i].iter().any(|o| o.name.eq_ignore_ascii_case(&p.name)) {
            return Err(invalid(format!("a project named {:?} exists", p.name)));
        }
        for l in &p.locations {
            if ps[..i].iter().any(|o| o.locations.contains(l)) {
                return Err(invalid(format!(
                    "{}:{} already belongs to another project",
                    l.host, l.path
                )));
            }
        }
        for (j, it) in p.items.iter().enumerate() {
            if p.items[..j]
                .iter()
                .any(|o| o.name.eq_ignore_ascii_case(&it.name))
            {
                return Err(invalid(format!(
                    "{} already has a key named {:?}",
                    p.name, it.name
                )));
            }
            if p.items[..j].iter().any(|o| o.env == it.env) {
                return Err(invalid(format!(
                    "{} already has a key for {}",
                    p.name, it.env
                )));
            }
        }
    }
    Ok(())
}

/// The recovery key, after the password is typed again.
pub fn recovery_key(path: &Path, password: &str) -> Result<RecoveryKey> {
    let env = read_envelope(path)?;
    let identity = open_identity(&env.identities[0], password)?;
    Ok(RecoveryKey(Secret::new(
        identity.to_string().expose_secret().to_owned(),
    )))
}

/// `AGESEC RETKEY 1QYQ…` or `age-secret-key-1qyq…` → the identity string.
fn normalize_recovery(input: &str) -> Option<String> {
    let compact: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase();
    let rest = compact.strip_prefix("AGESECRETKEY1")?;
    Some(format!("AGE-SECRET-KEY-1{rest}"))
}

/// A forgotten password: the recovery key (checksum valid, matching the
/// vault's recipient) sets `new_password`. Nothing is written on a
/// mismatch.
pub fn recover(path: &Path, key: &str, new_password: &str) -> Result<()> {
    recover_with(path, key, new_password, WORK_FACTOR)
}

pub(crate) fn recover_with(path: &Path, key: &str, new_password: &str, log_n: u8) -> Result<()> {
    if new_password.chars().count() < MIN_PASSWORD {
        return Err(invalid(format!(
            "the password needs at least {MIN_PASSWORD} characters"
        )));
    }
    let mut text = normalize_recovery(key).ok_or(VaultError::RecoveryMismatch)?;
    let identity = age::x25519::Identity::from_str(&text);
    text.zeroize();
    let identity = identity.map_err(|_| VaultError::RecoveryMismatch)?;
    let _lock = lock(path)?;
    let mut env = read_envelope(path)?;
    if identity.to_public().to_string() != env.identities[0].recipient {
        return Err(VaultError::RecoveryMismatch);
    }
    env.identities[0].secret = seal_identity(&identity, new_password, log_n)?;
    env.generation += 1;
    write_atomic(path, &env)
}

/// Copies the encrypted file as it is.
pub fn backup(path: &Path, to: &Path) -> Result<()> {
    read_envelope(path)?;
    let mut data = Vec::new();
    File::open(path)?.read_to_end(&mut data)?;
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(to)?.write_all(&data)?;
    Ok(())
}

/// Puts `from` (a backup or `vault.json.bak`) in place; the current file
/// becomes `.bak`.
pub fn restore(path: &Path, from: &Path) -> Result<()> {
    let env = read_envelope(from)?;
    let _lock = lock(path)?;
    write_atomic(path, &env)
}

/// `vault.json.bak`.
pub fn backup_file(path: &Path) -> PathBuf {
    sibling(path, ".bak")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Fast KDF for tests; SC-003 is measured with the real factor.
    const FAST: u8 = 10;

    pub fn temp(name: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("dvault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hidden(name: &str, env: &str, value: &str, hosts: &[&str]) -> NewItem {
        NewItem {
            name: name.into(),
            env: env.into(),
            value: Secret::new(value.into()),
            mode: GrantMode::Hidden,
            inject: Inject {
                hosts: hosts.iter().map(|h| h.to_string()).collect(),
                methods: None,
                header: None,
            },
            origin: "typed".into(),
        }
    }

    fn setup(name: &str) -> (PathBuf, Vault, RecoveryKey) {
        let path = temp(name).join("vault.json");
        let (mut v, key) = Vault::create_with(&path, "correct horse", FAST).unwrap();
        v.add_project("shop", "vps", "/srv/shop-MARKERFOLDER")
            .unwrap();
        v.add_project("blog", "local", "/home/kc/blog").unwrap();
        v.add_item(
            "shop",
            hidden(
                "OpenAI",
                "OPENAI_API_KEY",
                "sk-MARKERVALUE1",
                &["api.MARKERDOMAIN.com"],
            ),
        )
        .unwrap();
        (path, v, key)
    }

    fn file_bytes(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn round_trip_wrong_password_and_nothing_readable_in_the_file() {
        let (path, _, key) = setup("rt");
        let v = Vault::unlock(&path, "correct horse").unwrap();
        let item = &v.project("shop").unwrap().items[0];
        assert_eq!(item.value.expose(), "sk-MARKERVALUE1");
        assert_eq!(item.inject.hosts, ["api.markerdomain.com"]);
        assert_eq!(
            v.project_at("vps", "/srv/shop-MARKERFOLDER").unwrap().name,
            "shop"
        );
        assert!(matches!(
            Vault::unlock(&path, "wrong horse"),
            Err(VaultError::WrongPassword)
        ));
        let s = status(&path).unwrap();
        assert!(s.exists);
        assert_eq!(s.projects, 2);
        for f in [path.clone(), backup_file(&path)] {
            let text = file_bytes(&f).to_lowercase();
            for needle in [
                "markervalue",
                "markerdomain",
                "markerfolder",
                "openai",
                "shop",
                "blog",
            ] {
                assert!(!text.contains(needle), "{needle} in {}", f.display());
            }
            let compact: String = key.groups().concat().to_lowercase();
            assert!(!text.replace(['-', '\n'], "").contains(&compact[13..]));
        }
        assert!(!sibling(&path, ".tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn edits_move_import_and_validation() {
        let (path, mut v, _) = setup("edit");
        v.edit_item(
            "shop",
            "OpenAI",
            ItemEdit {
                methods: Some(Some(vec!["POST".into()])),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v.project("shop").unwrap().items[0].version, 2);
        v.move_item("shop", "openai", "blog").unwrap();
        assert!(v.project("shop").unwrap().items.is_empty());
        assert_eq!(v.project("blog").unwrap().items[0].name, "OpenAI");
        let entries = dotenv::parse("ANTHROPIC_API_KEY=sk-ant-x\nOTHER=y\n1BAD=z\n");
        assert_eq!(v.import("shop", &entries).unwrap(), 2);
        let shop = v.project("shop").unwrap();
        assert_eq!(shop.items.len(), 2);
        assert!(
            shop.items
                .iter()
                .any(|i| i.env == "OTHER" && i.needs_domains())
        );
        assert!(shop.items.iter().all(|i| i.origin == "import:.env"));
        // Rules.
        assert!(
            v.add_item("shop", hidden("x", "PATH", "v", &["a.example.com"]))
                .is_err()
        );
        assert!(
            v.add_item("shop", hidden("OTHER2", "OTHER", "v", &[]))
                .is_err(),
            "env unique"
        );
        assert!(
            v.add_project("SHOP", "x", "/y").is_err(),
            "names case-insensitive"
        );
        assert!(
            v.add_project("dup", "vps", "/srv/shop-MARKERFOLDER")
                .is_err(),
            "one project per location"
        );
        let mut env_item = hidden("Db", "DATABASE_URL", "postgres://a\nb", &[]);
        env_item.mode = GrantMode::Env;
        v.add_item("shop", env_item).unwrap();
        let removed = v.remove_item("shop", "Db").unwrap();
        assert_eq!(removed.env, "DATABASE_URL");
        v.remove_project("blog").unwrap();
        let again = Vault::unlock(&path, "correct horse").unwrap();
        assert_eq!(again.projects().len(), 1);
    }

    #[test]
    fn two_writers_keep_both_edits() {
        let (path, mut a, _) = setup("writers");
        let mut b = Vault::unlock(&path, "correct horse").unwrap();
        a.add_item("blog", hidden("A", "KEY_A", "a", &["a.example.com"]))
            .unwrap();
        // `b` loaded before `a` wrote: its edit re-reads and keeps A.
        b.add_item("blog", hidden("B", "KEY_B", "b", &["b.example.com"]))
            .unwrap();
        let v = Vault::unlock(&path, "correct horse").unwrap();
        let names: Vec<&str> = v
            .project("blog")
            .unwrap()
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, ["A", "B"]);
    }

    #[test]
    fn damaged_blob_leaves_others_usable_and_bak_restores() {
        let (path, _, _) = setup("damage");
        let good = std::fs::read(&path).unwrap();
        let mut env: Value = serde_json::from_slice(&good).unwrap();
        env["projects"][0]["id"] = "not-the-id".into();
        std::fs::write(&path, serde_json::to_vec(&env).unwrap()).unwrap();
        let v = Vault::unlock(&path, "correct horse").unwrap();
        assert_eq!(v.damaged().len(), 1);
        assert_eq!(v.projects().len(), 1);
        // The previous good file restores.
        std::fs::write(backup_file(&path), &good).unwrap();
        restore(&path, &backup_file(&path)).unwrap();
        let v = Vault::unlock(&path, "correct horse").unwrap();
        assert!(v.damaged().is_empty());
        assert_eq!(v.projects().len(), 2);
        std::fs::write(&path, b"{\"format\":\"other\"}").unwrap();
        assert!(matches!(
            Vault::unlock(&path, "x"),
            Err(VaultError::NotAVault)
        ));
        std::fs::write(&path, b"{\"format\":\"divider-vault\",\"version\":2}").unwrap();
        assert!(matches!(Vault::unlock(&path, "x"), Err(VaultError::Newer)));
    }

    #[test]
    fn unknown_envelope_fields_are_kept() {
        let (path, mut v, _) = setup("extra");
        let mut env: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        env["team"] = serde_json::json!({"server": "x"});
        std::fs::write(&path, serde_json::to_vec(&env).unwrap()).unwrap();
        v.add_project("third", "local", "/third").unwrap();
        let env: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(env["team"]["server"], "x");
    }

    #[test]
    fn password_change_and_recovery() {
        let (path, mut v, key) = setup("recover");
        v.change_password_with("battery staple", FAST).unwrap();
        assert!(Vault::unlock(&path, "correct horse").is_err());
        Vault::unlock(&path, "battery staple").unwrap();
        // Show: needs the password; groups of 6, the confirm check.
        let shown = recovery_key(&path, "battery staple").unwrap();
        assert_eq!(shown.groups(), key.groups());
        assert!(shown.groups().iter().all(|g| g.len() <= 6));
        assert!(recovery_key(&path, "nope nope").is_err());
        let picks = shown.challenge();
        assert!(picks[0] < picks[1] && picks[1] < picks[2]);
        assert!(shown.check(picks[0], &shown.groups()[picks[0]].to_lowercase()));
        assert!(!shown.check(picks[0], "XXXXXX"));
        // A mistyped key and another vault's key are refused, nothing written.
        let before = std::fs::read(&path).unwrap();
        let mut typo = key.groups().join(" ");
        let last = typo.pop().unwrap();
        typo.push(if last == 'Q' { 'P' } else { 'Q' });
        assert!(matches!(
            recover_with(&path, &typo, "new password 1", FAST),
            Err(VaultError::RecoveryMismatch)
        ));
        let other = temp("recover-other").join("vault.json");
        let (_, other_key) = Vault::create_with(&other, "other vault!", FAST).unwrap();
        assert!(matches!(
            recover_with(&path, &other_key.groups().join(" "), "new password 1", FAST),
            Err(VaultError::RecoveryMismatch)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // The right key (typed in groups, any case) sets a new password.
        recover_with(
            &path,
            &key.groups().join(" ").to_lowercase(),
            "new password 1",
            FAST,
        )
        .unwrap();
        let v = Vault::unlock(&path, "new password 1").unwrap();
        assert_eq!(
            v.project("shop").unwrap().items[0].value.expose(),
            "sk-MARKERVALUE1"
        );
        // The key never lands in the files or the audit log.
        let compact = key.groups().concat();
        for f in [path.clone(), backup_file(&path), audit::log_path(&path)] {
            if let Ok(text) = std::fs::read_to_string(&f) {
                assert!(
                    !text
                        .to_uppercase()
                        .replace('-', "")
                        .contains(&compact[13..])
                );
            }
        }
    }

    #[test]
    fn replacing_the_recovery_key() {
        let (path, mut v, old) = setup("replace");
        let backup_path = path.with_file_name("backup.json");
        backup(&path, &backup_path).unwrap();
        assert!(v.replace_recovery_with("wrong pass", FAST).is_err());
        let new = v.replace_recovery_with("correct horse", FAST).unwrap();
        assert_ne!(new.groups(), old.groups());
        let reopened = Vault::unlock(&path, "correct horse").unwrap();
        assert_eq!(reopened.project("shop").unwrap().items.len(), 1);
        assert!(matches!(
            recover_with(&path, &old.groups().join(""), "new password 1", FAST),
            Err(VaultError::RecoveryMismatch)
        ));
        // The backup taken before still opens with the old key.
        recover_with(&backup_path, &old.groups().join(""), "new password 1", FAST).unwrap();
        recover_with(&path, &new.groups().join(""), "new password 2", FAST).unwrap();
        Vault::unlock(&path, "new password 2").unwrap();
    }

    #[test]
    fn short_passwords_and_existing_files_are_refused() {
        let path = temp("short").join("vault.json");
        assert!(Vault::create_with(&path, "short", FAST).is_err());
        Vault::create_with(&path, "long enough", FAST).unwrap();
        assert!(matches!(
            Vault::create_with(&path, "long enough", FAST),
            Err(VaultError::Exists(_))
        ));
    }

    /// SC-003: unlocking with the real work factor takes 0.3–3 s.
    #[test]
    #[ignore = "slow: real scrypt work factor"]
    fn unlock_time_with_the_real_work_factor() {
        let path = temp("kdf").join("vault.json");
        Vault::create(&path, "correct horse").unwrap();
        let t = Instant::now();
        Vault::unlock(&path, "correct horse").unwrap();
        let took = t.elapsed();
        println!("unlock took {took:?}");
        assert!(
            took >= Duration::from_millis(300) && took <= Duration::from_secs(3),
            "{took:?}"
        );
    }
}
