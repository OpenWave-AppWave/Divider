//! Tracker accounts of this machine (spec 020 contracts/config.md):
//! `trackers.toml` next to the vault file, no secret values; building a
//! [`TrackerAuth`] from an account and the unlocked vault (audited as
//! `tracker_sent`), and re-arming tasks that wait for sign-in.

use std::path::{Path, PathBuf};

use divider_proto::rpc::AuditEvent;
use divider_proto::task::{
    Credential, GITHUB_ACCOUNT, JiraApi, TaskInfo, Tracker, TrackerAuth, VaultKey, WriteBackState,
    check_jira_site, jira_account,
};
use divider_tracker::refs::{RefInput, check_account_name};
use serde::Deserialize;

use crate::vault::Vault;
use crate::{Client, Error};

/// Default write-back settle time.
pub const SETTLE_MINUTES: u32 = 5;
const SETTLE_MAX_MINUTES: u32 = 1440;

/// `[task]`: defaults of new tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDefaults {
    /// Agent command (spec 004 rules); `claude` when unset.
    pub agent: Option<String>,
    pub worktree: bool,
    pub settle_minutes: u32,
}

impl Default for TaskDefaults {
    fn default() -> Self {
        TaskDefaults {
            agent: None,
            worktree: true,
            settle_minutes: SETTLE_MINUTES,
        }
    }
}

impl TaskDefaults {
    pub fn agent(&self) -> &str {
        self.agent.as_deref().unwrap_or("claude")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JiraAccount {
    pub name: String,
    pub site: String,
    pub email: String,
    pub vault_item: String,
    pub api: Option<JiraApi>,
    pub cloud_id: Option<String>,
    pub start_status: Option<String>,
    pub finish_status: Option<String>,
    pub write_back: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubToken {
    /// The GitHub CLI on the task's host.
    Gh,
    /// A vault item id.
    Vault(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubAccount {
    pub name: String,
    pub token: GitHubToken,
    pub write_back: bool,
}

/// One account of either kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account<'a> {
    Jira(&'a JiraAccount),
    GitHub(&'a GitHubAccount),
}

impl Account<'_> {
    pub fn name(&self) -> &str {
        match self {
            Account::Jira(j) => &j.name,
            Account::GitHub(g) => &g.name,
        }
    }

    /// The id sent on the wire: `jira:<site>` / `github.com`.
    pub fn id(&self) -> String {
        match self {
            Account::Jira(j) => jira_account(&j.site),
            Account::GitHub(_) => GITHUB_ACCOUNT.to_owned(),
        }
    }

    pub fn tracker(&self) -> Tracker {
        match self {
            Account::Jira(_) => Tracker::Jira,
            Account::GitHub(_) => Tracker::Github,
        }
    }

    pub fn write_back(&self) -> bool {
        match self {
            Account::Jira(j) => j.write_back,
            Account::GitHub(g) => g.write_back,
        }
    }

    /// The vault item, when the token comes from the vault.
    pub fn vault_item(&self) -> Option<&str> {
        match self {
            Account::Jira(j) => Some(&j.vault_item),
            Account::GitHub(GitHubAccount {
                token: GitHubToken::Vault(item),
                ..
            }) => Some(item),
            Account::GitHub(_) => None,
        }
    }

    /// Where the token comes from, for lists (`token from vault`, `GitHub
    /// CLI on the host`).
    pub fn source_label(&self) -> String {
        match self {
            Account::Jira(j) => j.site.clone(),
            Account::GitHub(GitHubAccount {
                token: GitHubToken::Gh,
                ..
            }) => "GitHub CLI on the host".into(),
            Account::GitHub(_) => "token from vault".into(),
        }
    }

    /// The address a token of this account must be allowed to reach.
    pub fn api_host(&self) -> String {
        match self {
            Account::Jira(j) if j.api == Some(JiraApi::Gateway) => {
                divider_tracker::jira::GATEWAY.to_owned()
            }
            Account::Jira(j) => j.site.clone(),
            Account::GitHub(_) => divider_tracker::github::API.to_owned(),
        }
    }
}

/// `trackers.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trackers {
    pub task: TaskDefaults,
    pub jira: Vec<JiraAccount>,
    pub github: Vec<GitHubAccount>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    task: Option<RawTask>,
    #[serde(default)]
    jira: Vec<RawJira>,
    #[serde(default)]
    github: Vec<RawGitHub>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTask {
    agent: Option<String>,
    worktree: Option<bool>,
    settle_minutes: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawJira {
    name: String,
    site: String,
    email: String,
    vault_item: Option<String>,
    api: Option<String>,
    cloud_id: Option<String>,
    start_status: Option<String>,
    finish_status: Option<String>,
    write_back: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGitHub {
    name: String,
    token: Option<String>,
    vault_item: Option<String>,
    write_back: Option<bool>,
}

fn nonempty(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// The file of this machine: next to the vault file.
pub fn path() -> std::io::Result<PathBuf> {
    Ok(crate::vault::path::vault_dir()?.join("trackers.toml"))
}

impl Trackers {
    /// The file at `path`; empty when it does not exist.
    pub fn load_from(path: &Path) -> Result<Trackers, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Trackers::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// This machine's file.
    pub fn load() -> Result<Trackers, String> {
        Self::load_from(&path().map_err(|e| e.to_string())?)
    }

    /// Parses and validates (contracts/config.md "Validation").
    pub fn parse(text: &str) -> Result<Trackers, String> {
        let raw: RawFile = toml::from_str(text).map_err(|e| e.to_string().trim().to_owned())?;
        let mut out = Trackers::default();
        if let Some(t) = raw.task {
            out.task.agent = nonempty(t.agent);
            out.task.worktree = t.worktree.unwrap_or(true);
            out.task.settle_minutes = t.settle_minutes.unwrap_or(SETTLE_MINUTES);
            if out.task.settle_minutes > SETTLE_MAX_MINUTES {
                return Err(format!("[task] settle_minutes is 0-{SETTLE_MAX_MINUTES}"));
            }
        }
        for j in raw.jira {
            let name = j.name.trim().to_owned();
            let item = nonempty(j.vault_item)
                .ok_or_else(|| format!("[[jira]] {name}: vault_item is required"))?;
            let api = match j.api.as_deref() {
                None | Some("") => None,
                Some("site") => Some(JiraApi::Site),
                Some("gateway") => Some(JiraApi::Gateway),
                Some(other) => {
                    return Err(format!(
                        "[[jira]] {name}: api is \"site\" or \"gateway\", not {other:?}"
                    ));
                }
            };
            check_jira_site(&j.site).map_err(|e| format!("[[jira]] {name}: {e}"))?;
            if !j.email.contains('@') {
                return Err(format!(
                    "[[jira]] {name}: email {:?} is not an address",
                    j.email
                ));
            }
            let cloud_id = nonempty(j.cloud_id);
            if api == Some(JiraApi::Gateway) && cloud_id.is_none() {
                return Err(format!(
                    "[[jira]] {name}: api gateway needs cloud_id (run Test)"
                ));
            }
            out.jira.push(JiraAccount {
                name,
                site: j.site,
                email: j.email,
                vault_item: item,
                api,
                cloud_id,
                start_status: nonempty(j.start_status),
                finish_status: nonempty(j.finish_status),
                write_back: j.write_back.unwrap_or(true),
            });
        }
        for g in raw.github {
            let name = g.name.trim().to_owned();
            let token = match (nonempty(g.token).as_deref(), nonempty(g.vault_item)) {
                (Some("gh"), None) => GitHubToken::Gh,
                (None, Some(item)) => GitHubToken::Vault(item),
                (Some(t), None) if t != "gh" => {
                    return Err(format!(
                        "[[github]] {name}: token is only \"gh\"; keep tokens in the vault (vault_item)"
                    ));
                }
                _ => {
                    return Err(format!(
                        "[[github]] {name}: give exactly one of token = \"gh\" or vault_item"
                    ));
                }
            };
            out.github.push(GitHubAccount {
                name,
                token,
                write_back: g.write_back.unwrap_or(true),
            });
        }
        let mut names: Vec<&str> = out
            .jira
            .iter()
            .map(|j| j.name.as_str())
            .chain(out.github.iter().map(|g| g.name.as_str()))
            .collect();
        for n in &names {
            if !check_account_name(n) {
                return Err(format!("account name {n:?}: use 1-32 of a-z, 0-9, _ and -"));
            }
        }
        names.sort_unstable();
        if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("two accounts are named {:?}", w[0]));
        }
        Ok(out)
    }

    /// The whole file (the desktop rewrites it; comments are not kept).
    pub fn to_toml(&self) -> String {
        fn q(s: &str) -> String {
            let mut out = String::from("\"");
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\t' => out.push_str("\\t"),
                    c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        let mut s = String::from(
            "# Divider tracker accounts (no secrets: tokens stay in the vault).\n\n[task]\n",
        );
        if let Some(a) = &self.task.agent {
            s.push_str(&format!("agent = {}\n", q(a)));
        }
        s.push_str(&format!("worktree = {}\n", self.task.worktree));
        s.push_str(&format!("settle_minutes = {}\n", self.task.settle_minutes));
        for j in &self.jira {
            s.push_str("\n[[jira]]\n");
            s.push_str(&format!(
                "name = {}\nsite = {}\nemail = {}\nvault_item = {}\n",
                q(&j.name),
                q(&j.site),
                q(&j.email),
                q(&j.vault_item)
            ));
            if let Some(api) = j.api {
                s.push_str(&format!(
                    "api = {}\n",
                    q(match api {
                        JiraApi::Site => "site",
                        JiraApi::Gateway => "gateway",
                    })
                ));
            }
            for (k, v) in [
                ("cloud_id", &j.cloud_id),
                ("start_status", &j.start_status),
                ("finish_status", &j.finish_status),
            ] {
                if let Some(v) = v {
                    s.push_str(&format!("{k} = {}\n", q(v)));
                }
            }
            s.push_str(&format!("write_back = {}\n", j.write_back));
        }
        for g in &self.github {
            s.push_str("\n[[github]]\n");
            s.push_str(&format!("name = {}\n", q(&g.name)));
            match &g.token {
                GitHubToken::Gh => s.push_str("token = \"gh\"\n"),
                GitHubToken::Vault(item) => s.push_str(&format!("vault_item = {}\n", q(item))),
            }
            s.push_str(&format!("write_back = {}\n", g.write_back));
        }
        s
    }

    /// Validates and writes the file (0600, via a temporary file).
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let text = self.to_toml();
        Self::parse(&text)?;
        if let Some(dir) = path.parent() {
            crate::vault::path::create_dir(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("toml.tmp");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        use std::io::Write;
        opts.open(&tmp)
            .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&path().map_err(|e| e.to_string())?)
    }

    pub fn accounts(&self) -> Vec<Account<'_>> {
        self.jira
            .iter()
            .map(Account::Jira)
            .chain(self.github.iter().map(Account::GitHub))
            .collect()
    }

    pub fn by_name(&self, name: &str) -> Option<Account<'_>> {
        self.accounts().into_iter().find(|a| a.name() == name)
    }

    /// The account with wire id `id` (the first one).
    pub fn by_id(&self, id: &str) -> Option<Account<'_>> {
        self.accounts().into_iter().find(|a| a.id() == id)
    }

    /// The account a reference names (contracts/tracker.md "References"):
    /// `--account` wins, then `jira@<name>`, the URL's site, the first one.
    pub fn for_ref(&self, r: &RefInput, account: Option<&str>) -> Result<Account<'_>, String> {
        if let Some(name) = account {
            let a = self
                .by_name(name)
                .ok_or_else(|| format!("no tracker account named {name:?} in trackers.toml"))?;
            let want = match r {
                RefInput::Jira { .. } => Tracker::Jira,
                RefInput::GitHub { .. } => Tracker::Github,
            };
            if a.tracker() != want {
                return Err(format!(
                    "account {name:?} is not a {} account",
                    want.label()
                ));
            }
            return Ok(a);
        }
        match r {
            RefInput::Jira {
                account: Some(name),
                ..
            } => match self.by_name(name) {
                Some(a @ Account::Jira(_)) => Ok(a),
                _ => Err(format!("no Jira account named {name:?} in trackers.toml")),
            },
            RefInput::Jira { site: Some(s), .. } => self
                .jira
                .iter()
                .find(|j| &j.site == s)
                .map(Account::Jira)
                .ok_or_else(|| format!("no Jira account for {s} in trackers.toml")),
            RefInput::Jira { .. } => self
                .jira
                .first()
                .map(Account::Jira)
                .ok_or_else(|| "no Jira account in trackers.toml".to_owned()),
            RefInput::GitHub { .. } => self
                .github
                .first()
                .map(Account::GitHub)
                .ok_or_else(|| "no GitHub account in trackers.toml".to_owned()),
        }
    }
}

/// Why a token leaves this machine (the `tracker_sent` audit entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Read,
    WriteBack,
    Arm,
}

impl Purpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Purpose::Read => "read",
            Purpose::WriteBack => "write_back",
            Purpose::Arm => "arm",
        }
    }
}

/// The [`TrackerAuth`] of `account` for host `host`: `gh` needs nothing;
/// a vault item needs the unlocked `vault` of this machine (the send is
/// audited, never the value).
pub fn auth_for(
    account: Account<'_>,
    vault: Option<&Vault>,
    host: &str,
    purpose: Purpose,
) -> Result<TrackerAuth, String> {
    let Some(item_id) = account.vault_item() else {
        return Ok(TrackerAuth::Gh {
            account: GITHUB_ACCOUNT.to_owned(),
        });
    };
    let vault = vault.ok_or_else(|| {
        format!(
            "unlock the vault: account {:?} keeps its token there",
            account.name()
        )
    })?;
    let item = vault
        .projects()
        .iter()
        .flat_map(|p| p.items.iter())
        .find(|i| i.id == item_id)
        .ok_or_else(|| format!("the vault has no item {item_id} (Settings → Trackers)"))?;
    let auth = match account {
        Account::Jira(j) => TrackerAuth::Vault {
            tracker: Tracker::Jira,
            account: account.id(),
            site: Some(j.site.clone()),
            email: Some(j.email.clone()),
            api: j.api,
            cloud_id: j.cloud_id.clone(),
            token: item.value.clone(),
            hosts: item.inject.hosts.clone(),
            key: VaultKey {
                item: item.id.clone(),
                name: item.name.clone(),
            },
        },
        Account::GitHub(_) => TrackerAuth::Vault {
            tracker: Tracker::Github,
            account: account.id(),
            site: None,
            email: None,
            api: None,
            cloud_id: None,
            token: item.value.clone(),
            hosts: item.inject.hosts.clone(),
            key: VaultKey {
                item: item.id.clone(),
                name: item.name.clone(),
            },
        },
    };
    let mut e = crate::vault::audit::entry(AuditEvent::TrackerSent, host);
    e.key = Some(item.name.clone());
    e.account = Some(account.id());
    e.reason = Some(purpose.as_str().to_owned());
    crate::vault::audit::record(vault.path(), &e);
    Ok(auth)
}

/// Whether the vault item's domains let its token reach `account`'s API
/// (the desktop's warning; contracts/desktop.md "Tracker accounts").
pub fn domains_allow(account: Account<'_>, hosts: &[String]) -> bool {
    let host = account.api_host();
    hosts
        .iter()
        .any(|p| divider_proto::vault::host_matches(p, &host, 443))
}

/// The accounts whose tasks (of this daemon) wait for a credential with
/// write-back on, sorted and unique.
pub fn needs_arming(tasks: &[TaskInfo]) -> Vec<String> {
    let mut accounts: Vec<String> = tasks
        .iter()
        .filter(|t| {
            t.instance.is_none()
                && (t.write_back.state == WriteBackState::NeedsCredential
                    || t.write_back.credential == Credential::Needs)
                && t.write_back.settings.enabled
        })
        .map(|t| t.issue.account.clone())
        .collect();
    accounts.sort();
    accounts.dedup();
    accounts
}

/// One `task.arm` credential per account id of this machine with a vault
/// token (accounts without one, or whose item is gone, are left out).
pub fn arm_auths(
    trackers: &Trackers,
    vault: &Vault,
    host: &str,
    accounts: &[String],
) -> Vec<TrackerAuth> {
    accounts
        .iter()
        .filter_map(|id| trackers.by_id(id).filter(|a| a.vault_item().is_some()))
        .filter_map(|a| auth_for(a, Some(vault), host, Purpose::Arm).ok())
        .collect()
}

/// `task.list`, then `task.arm` once per account of this machine with a
/// vault token whose tasks wait for sign-in (desktop: after connecting and
/// after every unlock; CLI: `divider task retry`). Returns the armed ids.
pub async fn arm_pending(
    client: &Client,
    trackers: &Trackers,
    vault: &Vault,
    host: &str,
) -> Result<Vec<String>, Error> {
    if !client.has_tasks() {
        return Ok(Vec::new());
    }
    let tasks = client.task_list(false).await?;
    let auths = arm_auths(trackers, vault, host, &needs_arming(&tasks));
    let mut armed = Vec::new();
    for auth in auths {
        armed.extend(client.task_arm(auth, None).await?);
    }
    Ok(armed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[task]
agent = "claude"
worktree = true
settle_minutes = 5

[[jira]]
name = "acme"
site = "acme.atlassian.net"
email = "kc@example.com"
vault_item = "b2a0c1"
api = "site"
start_status = "In Progress"
finish_status = "In Review"
write_back = true

[[github]]
name = "github"
token = "gh"
write_back = false
"#;

    #[test]
    fn valid_file_round_trips() {
        let t = Trackers::parse(GOOD).unwrap();
        assert_eq!(t.jira[0].finish_status.as_deref(), Some("In Review"));
        assert_eq!(t.github[0].token, GitHubToken::Gh);
        assert!(!t.github[0].write_back);
        assert_eq!(t.by_name("acme").unwrap().id(), "jira:acme.atlassian.net");
        assert_eq!(Trackers::parse(&t.to_toml()).unwrap(), t);
        assert_eq!(Trackers::parse("").unwrap(), Trackers::default());
        assert_eq!(Trackers::default().task.agent(), "claude");
    }

    #[test]
    fn invalid_files_name_the_reason() {
        let cases = [
            (
                GOOD.replace("acme.atlassian.net", "evil.example.com"),
                "not a Jira Cloud site",
            ),
            (
                GOOD.replace("vault_item = \"b2a0c1\"\n", ""),
                "vault_item is required",
            ),
            (
                GOOD.replace("token = \"gh\"", "token = \"ghp_123\""),
                "keep tokens in the vault",
            ),
            (
                GOOD.replace("token = \"gh\"", "token = \"gh\"\nvault_item = \"x\""),
                "exactly one",
            ),
            (
                GOOD.replace("name = \"github\"", "name = \"acme\""),
                "two accounts are named",
            ),
            (
                GOOD.replace("name = \"github\"", "name = \"Git Hub\""),
                "account name",
            ),
            (
                GOOD.replace("settle_minutes = 5", "settle_minutes = 5000"),
                "settle_minutes",
            ),
            (
                GOOD.replace("api = \"site\"", "api = \"gateway\""),
                "needs cloud_id",
            ),
            (
                GOOD.replace("write_back = true", "write_back = true\ncolour = 1"),
                "unknown field",
            ),
            (GOOD.replace("api = \"site\"", "api = \"cloud\""), "api is"),
        ];
        for (text, want) in cases {
            let e = Trackers::parse(&text).unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn accounts_for_references() {
        let t = Trackers::parse(GOOD).unwrap();
        let r = divider_tracker::refs::parse("jira:PROJ-1", false).unwrap();
        assert_eq!(t.for_ref(&r, None).unwrap().name(), "acme");
        let r = divider_tracker::refs::parse("https://other.atlassian.net/browse/PROJ-1", false)
            .unwrap();
        assert!(
            t.for_ref(&r, None)
                .unwrap_err()
                .contains("other.atlassian.net")
        );
        let r = divider_tracker::refs::parse("gh:o/r#1", false).unwrap();
        assert_eq!(t.for_ref(&r, None).unwrap().name(), "github");
        assert!(
            t.for_ref(&r, Some("acme"))
                .unwrap_err()
                .contains("not a GitHub account")
        );
        let r = divider_tracker::refs::parse("jira@nope:PROJ-1", false).unwrap();
        assert!(t.for_ref(&r, None).is_err());
    }

    #[test]
    fn auth_for_gh_and_vault_accounts() {
        let t = Trackers::parse(GOOD).unwrap();
        let gh = auth_for(t.by_name("github").unwrap(), None, "vps", Purpose::Read).unwrap();
        assert_eq!(
            gh,
            TrackerAuth::Gh {
                account: "github.com".into()
            }
        );
        let e = auth_for(t.by_name("acme").unwrap(), None, "vps", Purpose::Read).unwrap_err();
        assert!(e.contains("unlock the vault"));
        // A real (temporary) vault with the item.
        let dir = std::env::temp_dir().join(format!("trackers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.json");
        let (mut v, _) = Vault::create(&path, "password-123").unwrap();
        v.add_project("Trackers", "local", "/home/kc").unwrap();
        v.add_item(
            "Trackers",
            crate::vault::NewItem {
                name: "Jira".into(),
                env: "JIRA_TOKEN".into(),
                value: divider_proto::task::Secret::new("ATATT3xVAULTTOKEN99".into()),
                mode: divider_proto::rpc::GrantMode::Hidden,
                inject: crate::vault::Inject {
                    hosts: vec!["acme.atlassian.net".into()],
                    methods: None,
                    header: None,
                },
                origin: "test".into(),
            },
        )
        .unwrap();
        let item = v.project("Trackers").unwrap().items[0].id.clone();
        let mut t2 = t.clone();
        t2.jira[0].vault_item = item.clone();
        let a = auth_for(
            t2.by_name("acme").unwrap(),
            Some(&v),
            "vps",
            Purpose::WriteBack,
        )
        .unwrap();
        match &a {
            TrackerAuth::Vault {
                token,
                hosts,
                key,
                account,
                ..
            } => {
                assert_eq!(token.expose(), "ATATT3xVAULTTOKEN99");
                assert_eq!(hosts, &["acme.atlassian.net".to_owned()]);
                assert_eq!(
                    (key.item.as_str(), key.name.as_str()),
                    (item.as_str(), "Jira")
                );
                assert_eq!(account, "jira:acme.atlassian.net");
            }
            _ => panic!("vault auth"),
        }
        assert!(a.check().is_ok());
        assert!(domains_allow(
            t2.by_name("acme").unwrap(),
            &["acme.atlassian.net".into()]
        ));
        assert!(!domains_allow(
            t2.by_name("acme").unwrap(),
            &["api.atlassian.com".into()]
        ));
        // Audited without the value; trackers.toml never holds it.
        let log = std::fs::read_to_string(crate::vault::audit::log_path(&path)).unwrap();
        assert!(
            log.contains("tracker_sent")
                && log.contains("write_back")
                && !log.contains("VAULTTOKEN")
        );
        t2.save_to(&dir.join("trackers.toml")).unwrap();
        assert!(
            !std::fs::read_to_string(dir.join("trackers.toml"))
                .unwrap()
                .contains("VAULTTOKEN")
        );
        assert_eq!(Trackers::load_from(&dir.join("trackers.toml")).unwrap(), t2);
        let missing = t2.clone();
        let mut m = missing;
        m.jira[0].vault_item = "gone".into();
        assert!(
            auth_for(m.by_name("acme").unwrap(), Some(&v), "vps", Purpose::Read)
                .unwrap_err()
                .contains("no item gone")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
