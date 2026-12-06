//! The desktop's host flows (spec 011 contracts/desktop.md): the startup policy, the Hosts
//! view's sections, rows and actions, owner actions on a host, and the attach picker's groups,
//! "open"/"open elsewhere", "Open all detached" and preselection. Platform-independent, so the
//! Linux build host tests it; `ui::hosts_view` only draws it.

use divider_client::{HostAddress, HostEntry, HostKind, PromptPolicy, SshTarget};

use crate::hostprefs::HostPrefs;
use crate::remote::HostCommand;
use crate::roster::{Group, HostState, Row, RowKey};

/// Hosts the window watches at startup besides `local` (contracts/hosts.md "Startup policy"):
/// pinned hosts in host-list order (pinned hosts missing from the list after them), then the
/// recent set. All of them are watched with `PromptPolicy::Never`.
#[must_use]
pub fn startup_hosts(prefs: &HostPrefs, listed: &[String], now_ms: u64) -> Vec<String> {
    let pinned = prefs.pinned();
    let mut out: Vec<String> = listed
        .iter()
        .filter(|h| pinned.contains(h))
        .cloned()
        .collect();
    out.extend(pinned.into_iter().filter(|h| !listed.contains(h)));
    out.extend(prefs.recent(now_ms));
    out.retain(|h| h != "local");
    let mut seen = std::collections::HashSet::new();
    out.retain(|h| seen.insert(h.clone()));
    out
}

/// The prompt policy of every startup watch.
pub const STARTUP_POLICY: PromptPolicy = PromptPolicy::Never;

/// A section of the Hosts view, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Pinned,
    Recent,
    ThisComputer,
    Wsl,
    SshConfig,
    NotInConfig,
}

impl Section {
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Section::Pinned => "Pinned",
            Section::Recent => "Recent",
            Section::ThisComputer => "This computer",
            Section::Wsl => "WSL",
            Section::SshConfig => "SSH config",
            Section::NotInConfig => "Not in ssh config",
        }
    }
}

/// One row of the Hosts view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRow {
    /// Address text (`local`, `wsl:Ubuntu`, `vps`).
    pub address: String,
    pub label: String,
    pub kind: HostKind,
    pub pinned: bool,
    /// Listed by `hosts()` (not "Not in ssh config").
    pub listed: bool,
}

impl HostRow {
    /// Line 2 without a target: what the host is.
    #[must_use]
    pub fn kind_text(&self) -> &'static str {
        match self.kind {
            HostKind::Local => "This computer",
            HostKind::Wsl => "WSL distro",
            HostKind::Ssh => "SSH",
        }
    }

    /// Line 2: the effective target (or the kind), then the state label.
    #[must_use]
    pub fn second_line(
        &self,
        target: Option<&SshTarget>,
        state: &HostState,
        now_ms: u64,
    ) -> String {
        let first = target.map_or_else(|| self.kind_text().to_owned(), ToString::to_string);
        match state.label(now_ms) {
            Some(label) => format!("{first} · {label}"),
            None => first,
        }
    }

    /// The pin toggle's tooltip.
    #[must_use]
    pub fn pin_tooltip(&self) -> &'static str {
        if self.pinned {
            "Unpin"
        } else {
            "Pin: connect at startup"
        }
    }
}

fn kind_of(address: &str) -> HostKind {
    match HostAddress::parse(address) {
        Ok(HostAddress::Local) => HostKind::Local,
        Ok(HostAddress::Wsl(_)) => HostKind::Wsl,
        _ => HostKind::Ssh,
    }
}

fn matches(filter: &str, row: &HostRow) -> bool {
    let filter = filter.trim().to_lowercase();
    filter.is_empty()
        || row.label.to_lowercase().contains(&filter)
        || row.address.to_lowercase().contains(&filter)
}

/// The Hosts view's non-empty sections for the host list `listed` and `prefs`, rows matching
/// `filter` (label or address, case-insensitive).
#[must_use]
pub fn sections(
    listed: &[HostEntry],
    prefs: &HostPrefs,
    now_ms: u64,
    filter: &str,
) -> Vec<(Section, Vec<HostRow>)> {
    let row = |address: &str, label: &str, listed: bool| HostRow {
        address: address.to_owned(),
        label: label.to_owned(),
        kind: kind_of(address),
        pinned: prefs.is_pinned(address),
        listed,
    };
    let addresses: Vec<String> = listed.iter().map(|e| e.address.to_string()).collect();
    let recent = prefs.recent(now_ms);
    let mut out: Vec<(Section, Vec<HostRow>)> = Vec::new();
    let mut push = |section: Section, rows: Vec<HostRow>| {
        let rows: Vec<HostRow> = rows.into_iter().filter(|r| matches(filter, r)).collect();
        if !rows.is_empty() {
            out.push((section, rows));
        }
    };

    let pinned: Vec<HostRow> = listed
        .iter()
        .zip(&addresses)
        .filter(|(_, a)| prefs.is_pinned(a))
        .map(|(e, a)| row(a, &e.label, true))
        .collect();
    let recent_rows: Vec<HostRow> = recent
        .iter()
        .filter_map(|a| {
            let index = addresses.iter().position(|x| x == a)?;
            Some(row(a, &listed[index].label, true))
        })
        .collect();
    let placed: Vec<String> = pinned
        .iter()
        .chain(&recent_rows)
        .map(|r| r.address.clone())
        .collect();
    push(Section::Pinned, pinned);
    push(Section::Recent, recent_rows);

    for (section, kind) in [
        (Section::ThisComputer, HostKind::Local),
        (Section::Wsl, HostKind::Wsl),
        (Section::SshConfig, HostKind::Ssh),
    ] {
        let rows = listed
            .iter()
            .zip(&addresses)
            .filter(|(e, a)| e.kind() == kind && !placed.contains(a))
            .map(|(e, a)| row(a, &e.label, true))
            .collect();
        push(section, rows);
    }

    let gone = prefs
        .addresses()
        .filter(|a| !addresses.contains(a))
        .filter(|a| prefs.is_pinned(a) || recent.contains(a))
        .map(|a| row(a, &crate::remote::host_label(a), false))
        .collect();
    push(Section::NotInConfig, gone);
    out
}

/// An action of a Hosts view row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostAction {
    SignIn,
    RetryNow,
    CopyFix,
    Attach,
    NewTerminal,
    /// Remove what `hosts.json` remembers (rows not in ssh config).
    Forget,
    /// The host runs a newer Divider than this app (spec 013 FR-023): open the Updates panel.
    Updates,
}

impl HostAction {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            HostAction::SignIn => "Sign in",
            HostAction::RetryNow => "Retry now",
            HostAction::CopyFix => "Copy fix",
            HostAction::Attach => "Attach…",
            HostAction::NewTerminal => "New terminal",
            HostAction::Forget => "Forget",
            HostAction::Updates => "Updates…",
        }
    }
}

/// Buttons shown at most on a row; the rest go into the "…" menu.
pub const VISIBLE_ACTIONS: usize = 3;

/// A row's actions: (visible, overflow). What the state asks of the owner comes first ("Sign
/// in", "Copy fix", "Retry now"), then "Attach…", "New terminal", and "Forget" for rows that are
/// not in ssh config.
#[must_use]
pub fn actions(state: &HostState, listed: bool) -> (Vec<HostAction>, Vec<HostAction>) {
    let mut all = match state {
        HostState::SignIn { .. } => vec![HostAction::SignIn, HostAction::CopyFix],
        HostState::Error { fix, .. } if fix == "divider update" => {
            vec![HostAction::Updates, HostAction::RetryNow]
        }
        HostState::Error { .. } => vec![HostAction::CopyFix, HostAction::RetryNow],
        HostState::Offline { .. } | HostState::Reconnecting { .. } => vec![HostAction::RetryNow],
        HostState::Idle | HostState::Connecting | HostState::Connected => Vec::new(),
    };
    all.extend([HostAction::Attach, HostAction::NewTerminal]);
    if !listed {
        all.push(HostAction::Forget);
    }
    let overflow = all.split_off(all.len().min(VISIBLE_ACTIONS));
    (all, overflow)
}

/// What an owner action on a host (opening its attach picker, opening a cached row) asks of
/// its watcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerStep {
    /// Start watching with this policy.
    Watch(PromptPolicy),
    /// Ask the running watcher for one attempt now.
    Command(HostCommand),
    /// Connected or already connecting.
    Nothing,
}

/// An owner action may prompt once: a new watch uses `Initial`, a watched host that is not
/// connected gets one attempt with `Initial` ("Sign in").
#[must_use]
pub fn owner_step(state: &HostState, watched: bool) -> OwnerStep {
    if !watched {
        return OwnerStep::Watch(PromptPolicy::Initial);
    }
    match state {
        HostState::Connected | HostState::Connecting => OwnerStep::Nothing,
        _ => OwnerStep::Command(HostCommand::SignIn),
    }
}

/// What opening a row does (contracts/desktop.md "Attach picker": `Workspace::open_row`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    /// Focus the pane at this index.
    Focus(usize),
    /// Attach to the session in a new pane.
    Attach { host: String, id: u64 },
    /// A pane row that is not open (nothing to do).
    Nothing,
}

/// The pane already showing `key` is focused, else the session is attached.
#[must_use]
pub fn open_target(open: &[RowKey], key: &RowKey) -> OpenTarget {
    if let Some(index) = open.iter().position(|k| k == key) {
        return OpenTarget::Focus(index);
    }
    match key {
        RowKey::Session { host, id } => OpenTarget::Attach {
            host: host.clone(),
            id: *id,
        },
        RowKey::Pane(_) => OpenTarget::Nothing,
    }
}

/// The attach picker's groups (sidebar order, exited apart).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PickerGroup {
    NeedsYou,
    Working,
    Done,
    Idle,
    Exited,
}

impl PickerGroup {
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            PickerGroup::NeedsYou => "Needs you",
            PickerGroup::Working => "Working",
            PickerGroup::Done => "Done",
            PickerGroup::Idle => "Idle",
            PickerGroup::Exited => "Exited",
        }
    }

    fn of(row: &Row) -> Self {
        if row.exited.is_some() {
            return PickerGroup::Exited;
        }
        match row.group() {
            Group::NeedsYou => PickerGroup::NeedsYou,
            Group::Working => PickerGroup::Working,
            Group::Done => PickerGroup::Done,
            Group::Idle => PickerGroup::Idle,
        }
    }
}

/// Where a session is already shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    /// A pane of this window shows it: "open".
    Here,
    /// Another client is attached and no pane here shows it: "open elsewhere".
    Elsewhere,
}

impl Opened {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Opened::Here => "open",
            Opened::Elsewhere => "open elsewhere",
        }
    }
}

fn opened(row: &Row, open: &[RowKey]) -> Option<Opened> {
    if open.contains(&row.key) {
        Some(Opened::Here)
    } else if row.attached > 0 {
        Some(Opened::Elsewhere)
    } else {
        None
    }
}

/// One picker row.
#[derive(Clone, Debug, PartialEq)]
pub struct PickerRow {
    pub row: Row,
    pub opened: Option<Opened>,
}

impl PickerRow {
    /// Filter words: name, agent, project, cwd.
    #[must_use]
    pub fn keywords(&self) -> Vec<String> {
        vec![
            self.row.name.clone(),
            self.row.agent.clone(),
            self.row.project.clone(),
            self.row.cwd.clone(),
        ]
    }

    /// Line 2: host · message, then "from ORIGIN".
    #[must_use]
    pub fn second_line(&self) -> String {
        self.row.second_line()
    }
}

/// `rows` (one host's, live, palette order) in picker groups, most recent first inside each.
#[must_use]
pub fn picker_groups(rows: &[&Row], open: &[RowKey]) -> Vec<(PickerGroup, Vec<PickerRow>)> {
    let mut sorted: Vec<&Row> = rows.iter().copied().filter(|r| !r.cached).collect();
    sorted.sort_by(|a, b| {
        PickerGroup::of(a)
            .cmp(&PickerGroup::of(b))
            .then(b.changed_ms.cmp(&a.changed_ms))
            .then(a.key.cmp(&b.key))
    });
    let mut out: Vec<(PickerGroup, Vec<PickerRow>)> = Vec::new();
    for row in sorted {
        let item = PickerRow {
            row: row.clone(),
            opened: opened(row, open),
        };
        match out.last_mut() {
            Some((group, items)) if *group == PickerGroup::of(row) => items.push(item),
            _ => out.push((PickerGroup::of(row), vec![item])),
        }
    }
    out
}

/// "Open all detached": every session no client is attached to and no pane here shows, in
/// picker order.
#[must_use]
pub fn open_all_detached(groups: &[(PickerGroup, Vec<PickerRow>)]) -> Vec<RowKey> {
    groups
        .iter()
        .flat_map(|(_, rows)| rows)
        .filter(|r| r.row.attached == 0 && r.opened.is_none())
        .map(|r| r.row.key.clone())
        .collect()
}

/// Preselecting a session the owner opened from a cached row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preselect {
    /// The host has not listed its sessions yet.
    Wait,
    /// Select (group index, row index).
    Select(usize, usize),
    /// The session no longer exists: "<name> on <host> has ended".
    Ended,
}

/// Where session `id` is in `groups`, once the host listed its sessions (`listed`).
#[must_use]
pub fn preselect(listed: bool, groups: &[(PickerGroup, Vec<PickerRow>)], id: u64) -> Preselect {
    if !listed {
        return Preselect::Wait;
    }
    for (g, (_, rows)) in groups.iter().enumerate() {
        if let Some(r) = rows
            .iter()
            .position(|r| matches!(&r.row.key, RowKey::Session { id: i, .. } if *i == id))
        {
            return Preselect::Select(g, r);
        }
    }
    Preselect::Ended
}

/// "<name> on <host> has ended".
#[must_use]
pub fn ended_text(name: &str, host_label: &str) -> String {
    format!("{name} on {host_label} has ended")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use divider_client::{
        AgentState, Error, Prompt, PromptKind, Prompter, SessionInfo, SessionState, SessionStatus,
        SignInKind,
    };
    use tokio::sync::watch;

    /// Spec 013 FR-023: a host too new for this app offers "Updates…" instead of the fix.
    #[test]
    fn a_too_new_host_offers_updates() {
        let state = HostState::Error {
            message: "vps runs a newer Divider (9.0.0) that this version cannot talk to; update this computer".into(),
            fix: "divider update".into(),
            next_at_ms: None,
        };
        let (visible, _) = super::actions(&state, true);
        assert_eq!(visible[0], super::HostAction::Updates);
        assert_eq!(super::HostAction::Updates.label(), "Updates…");
        assert!(!visible.contains(&super::HostAction::CopyFix));
    }

    use super::*;
    use crate::glass::{Glass, Ink, Surface, TEXT_MIN, recency_floor, worst_contrast};
    use crate::hostprefs::CachedSession;
    use crate::palette::Mode;
    use crate::remote::connect_first;
    use crate::roster::{HostMark, Mark, Roster};

    const DAY: u64 = 24 * 3_600_000;

    fn entry(address: &str) -> HostEntry {
        let address = HostAddress::parse(address).unwrap();
        HostEntry {
            label: address.label(),
            address,
        }
    }

    fn fixture() -> Vec<HostEntry> {
        ["local", "wsl:Ubuntu", "vps", "gpu", "bastion", "db"]
            .into_iter()
            .map(entry)
            .collect()
    }

    fn session(id: u64, state: AgentState, changed: u64, attached: u32) -> SessionInfo {
        SessionInfo {
            id,
            name: format!("job{id}"),
            command: vec!["claude".into()],
            cwd: format!("/srv/p{id}"),
            cols: 80,
            rows: 24,
            state: SessionState::Running,
            exit_code: None,
            created_ms: 0,
            last_activity_ms: changed,
            attached,
            seq: 0,
            status: SessionStatus {
                state,
                changed_ms: changed,
                ..SessionStatus::default()
            },
            parent: None,
            outlive: false,
            project: String::new(),
            instance: None,
            keys: Vec::new(),
            remote: None,
            origin: None,
            last_input_ms: 0,
            record: true,
            task: None,
        }
    }

    #[test]
    fn startup_watches_pinned_then_recent_quietly_and_unpin_waits_for_the_next_start() {
        let now = 100 * DAY;
        let listed: Vec<String> = fixture().iter().map(|e| e.address.to_string()).collect();
        let mut prefs = HostPrefs::default();
        prefs.set_pinned("db", true);
        prefs.set_pinned("vps", true);
        prefs.set_pinned("old-alias", true);
        prefs.set_pinned("local", true);
        prefs.touch("gpu", now - DAY);
        prefs.touch("bastion", now - 2 * DAY);
        prefs.touch("forgotten", now - 20 * DAY);
        prefs.touch("vps", now);
        let start = startup_hosts(&prefs, &listed, now);
        assert_eq!(start, ["vps", "db", "old-alias", "gpu", "bastion"]);
        assert_eq!(STARTUP_POLICY, PromptPolicy::Never);

        // Unpinning only changes the file: a running watch keeps going (the roster keeps the
        // host), the next start no longer watches it.
        let mut roster = Roster::default();
        for host in &start {
            roster.watch(host, host);
        }
        prefs.set_pinned("db", false);
        assert!(roster.watches("db"));
        assert_eq!(
            startup_hosts(&prefs, &listed, now),
            ["vps", "old-alias", "gpu", "bastion"]
        );
    }

    #[test]
    fn hosts_view_sections_follow_the_contract_and_filter() {
        let now = 100 * DAY;
        let mut prefs = HostPrefs::default();
        prefs.set_pinned("db", true);
        prefs.set_pinned("gone-pinned", true);
        prefs.touch("gpu", now - DAY);
        prefs.touch("me@typed.example", now - 3 * DAY);
        let got = sections(&fixture(), &prefs, now, "");
        let names: Vec<(Section, Vec<&str>)> = got
            .iter()
            .map(|(s, rows)| (*s, rows.iter().map(|r| r.address.as_str()).collect()))
            .collect();
        assert_eq!(
            names,
            vec![
                (Section::Pinned, vec!["db"]),
                (Section::Recent, vec!["gpu"]),
                (Section::ThisComputer, vec!["local"]),
                (Section::Wsl, vec!["wsl:Ubuntu"]),
                (Section::SshConfig, vec!["vps", "bastion"]),
                (
                    Section::NotInConfig,
                    vec!["gone-pinned", "me@typed.example"]
                ),
            ]
        );
        let gone = &got[5].1[0];
        assert!(gone.pinned && !gone.listed);
        assert_eq!(gone.pin_tooltip(), "Unpin");
        assert_eq!(got[2].1[0].pin_tooltip(), "Pin: connect at startup");
        assert_eq!(got[2].1[0].label, "This computer");
        assert_eq!(Section::NotInConfig.title(), "Not in ssh config");

        let filtered = sections(&fixture(), &prefs, now, "  BAST ");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].1[0].address, "bastion");
        assert!(sections(&fixture(), &prefs, now, "nothing-like-this").is_empty());
    }

    #[test]
    fn hosts_view_rows_show_targets_states_and_at_most_three_actions() {
        let now = 1_000;
        let row = HostRow {
            address: "gpu".into(),
            label: "gpu".into(),
            kind: HostKind::Ssh,
            pinned: false,
            listed: true,
        };
        let target = SshTarget {
            user: Some("ubuntu".into()),
            hostname: "gpu.lan".into(),
            port: 2222,
            proxy_jump: Some("bastion".into()),
            proxy_command: false,
        };
        assert_eq!(
            row.second_line(Some(&target), &HostState::Connected, now),
            "ubuntu@gpu.lan:2222 via bastion"
        );
        assert_eq!(
            row.second_line(None, &HostState::Connecting, now),
            "SSH · Connecting…"
        );
        let sign_in = HostState::SignIn {
            kind: SignInKind::Code,
            fix: "ssh gpu".into(),
        };
        assert_eq!(
            row.second_line(Some(&target), &sign_in, now),
            "ubuntu@gpu.lan:2222 via bastion · Sign in needed (code)"
        );
        use HostAction::*;
        assert_eq!(
            actions(&HostState::Connected, true),
            (vec![Attach, NewTerminal], vec![])
        );
        assert_eq!(
            actions(&sign_in, true),
            (vec![SignIn, CopyFix, Attach], vec![NewTerminal])
        );
        let error = HostState::Error {
            message: "m".into(),
            fix: "f".into(),
            next_at_ms: None,
        };
        assert_eq!(
            actions(&error, false),
            (vec![CopyFix, RetryNow, Attach], vec![NewTerminal, Forget])
        );
        let offline = HostState::Offline {
            attempt: 1,
            next_at_ms: 5,
        };
        assert_eq!(
            actions(&offline, true),
            (vec![RetryNow, Attach, NewTerminal], vec![])
        );
        assert_eq!(Attach.label(), "Attach…");
    }

    #[test]
    fn owner_actions_prompt_at_most_once_and_never_on_a_connected_host() {
        assert_eq!(
            owner_step(&HostState::Idle, false),
            OwnerStep::Watch(PromptPolicy::Initial)
        );
        assert_eq!(owner_step(&HostState::Connected, true), OwnerStep::Nothing);
        assert_eq!(owner_step(&HostState::Connecting, true), OwnerStep::Nothing);
        let sign_in = HostState::SignIn {
            kind: SignInKind::Password,
            fix: "ssh vps".into(),
        };
        assert_eq!(
            owner_step(&sign_in, true),
            OwnerStep::Command(HostCommand::SignIn)
        );
    }

    /// Fake hosts of SC-002: they ask the prompter only when the policy allows a prompt (the
    /// client's contract, tested in `divider-client`), and count every question.
    #[derive(Clone)]
    struct FakeHosts {
        prompts: Arc<Mutex<Vec<(String, PromptKind)>>>,
        prompter: Prompter,
    }

    impl FakeHosts {
        fn new() -> Self {
            let prompts: Arc<Mutex<Vec<(String, PromptKind)>>> = Arc::default();
            let log = prompts.clone();
            let prompter: Prompter = Arc::new(move |prompt: Prompt| {
                log.lock().unwrap().push((prompt.text.clone(), prompt.kind));
                Box::pin(async { Some("answer".to_owned()) })
            });
            Self { prompts, prompter }
        }

        fn count(&self) -> usize {
            self.prompts.lock().unwrap().len()
        }

        async fn connect(&self, host: &str, policy: PromptPolicy) -> Result<&'static str, Error> {
            let may_prompt = matches!(policy, PromptPolicy::Always | PromptPolicy::Initial);
            let ask = |kind, sign_in| async move {
                if !may_prompt {
                    return Err(Error::SignIn(sign_in));
                }
                let prompt = Prompt {
                    kind,
                    text: format!("{host}: answer"),
                };
                match (self.prompter)(prompt).await {
                    Some(_) => Ok("connected"),
                    None => Err(Error::SignIn(sign_in)),
                }
            };
            match host {
                "key-ok" => Ok("connected"),
                "password" => ask(PromptKind::Password, SignInKind::Password).await,
                "two-factor" => ask(PromptKind::Code, SignInKind::Code).await,
                _ => Err(Error::Ssh(format!(
                    "ssh: connect to host {host} port 22: Connection timed out"
                ))),
            }
        }
    }

    struct Watch {
        states: Arc<Mutex<Vec<HostState>>>,
        commands: smol::channel::Sender<HostCommand>,
        done: tokio::task::JoinHandle<Option<&'static str>>,
        _changes: watch::Sender<u64>,
    }

    fn start(fake: &FakeHosts, host: &'static str, policy: PromptPolicy) -> Watch {
        let states: Arc<Mutex<Vec<HostState>>> = Arc::default();
        let (commands, received) = smol::channel::unbounded();
        let (changes_tx, mut changes) = watch::channel(0);
        let (log, fake) = (states.clone(), fake.clone());
        let done = tokio::spawn(async move {
            let address = HostAddress::parse(host).unwrap();
            let mut emit = |s: HostState| {
                log.lock().unwrap().push(s);
                true
            };
            let connect = |p| {
                let fake = fake.clone();
                async move { fake.connect(host, p).await }
            };
            connect_first(
                &address,
                policy,
                false,
                connect,
                &received,
                &mut changes,
                &mut emit,
            )
            .await
        });
        Watch {
            states,
            commands,
            done,
            _changes: changes_tx,
        }
    }

    async fn settled(watch: &Watch) -> HostState {
        for _ in 0..200 {
            let last = watch.states.lock().unwrap().last().cloned();
            if let Some(state) = last
                && state != HostState::Connecting
            {
                return state;
            }
            if watch.done.is_finished() {
                return HostState::Connected;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no state settled: {:?}", watch.states.lock().unwrap());
    }

    #[tokio::test]
    async fn startup_with_four_pinned_hosts_never_prompts_and_sign_in_prompts_once() {
        let fake = FakeHosts::new();
        let mut prefs = HostPrefs::default();
        let hosts = ["key-ok", "password", "two-factor", "unreachable"];
        for host in hosts {
            prefs.set_pinned(host, true);
        }
        let listed: Vec<String> = hosts.iter().map(|h| (*h).to_owned()).collect();
        let mut watches: HashMap<&str, Watch> = HashMap::new();
        for host in startup_hosts(&prefs, &listed, 0) {
            let host = hosts.into_iter().find(|h| *h == host).unwrap();
            watches.insert(host, start(&fake, host, STARTUP_POLICY));
        }
        assert_eq!(watches.len(), 4);
        let mut finals = HashMap::new();
        for host in hosts {
            finals.insert(host, settled(&watches[host]).await);
        }
        assert_eq!(fake.count(), 0, "no prompt before an owner action (SC-002)");
        assert_eq!(finals["key-ok"], HostState::Connected);
        assert_eq!(
            finals["password"],
            HostState::SignIn {
                kind: SignInKind::Password,
                fix: "ssh password".into()
            }
        );
        assert_eq!(
            finals["two-factor"],
            HostState::SignIn {
                kind: SignInKind::Code,
                fix: "ssh two-factor".into()
            }
        );
        assert!(
            matches!(finals["unreachable"], HostState::Offline { attempt: 1, .. }),
            "{:?}",
            finals["unreachable"]
        );
        assert_eq!(finals["unreachable"].mark(), Some(HostMark::DashedRing));
        assert_eq!(finals["password"].mark(), Some(HostMark::SignIn));
        // Sign-in waits for the owner: no automatic retry runs meanwhile.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(fake.count(), 0);
        assert!(!watches["password"].done.is_finished());

        // "Sign in" (retry_now(Initial)): exactly one prompt, then connected.
        let password = watches.remove("password").unwrap();
        password.commands.send(HostCommand::SignIn).await.unwrap();
        let result = tokio::time::timeout(Duration::from_secs(2), password.done)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result, Some("connected"));
        assert_eq!(fake.count(), 1);
        assert_eq!(fake.prompts.lock().unwrap()[0].1, PromptKind::Password);
        assert_eq!(
            password.states.lock().unwrap().last(),
            Some(&HostState::Connecting)
        );

        // "Retry now" on the 2FA host never prompts; the unreachable host keeps retrying
        // quietly on the client backoff.
        let two_factor = &watches["two-factor"];
        two_factor
            .commands
            .send(HostCommand::RetryNow)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(fake.count(), 1);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let unreachable = watches["unreachable"].states.lock().unwrap().clone();
        assert!(
            unreachable
                .iter()
                .any(|s| matches!(s, HostState::Offline { attempt: 2, .. })),
            "{unreachable:?}"
        );
        for watch in watches.values() {
            watch.done.abort();
        }
    }

    #[test]
    fn an_offline_pinned_host_shows_its_cached_rows_dimmed() {
        let now = 100 * DAY;
        let mut prefs = HostPrefs::default();
        prefs.set_pinned("vps", true);
        prefs.record_sessions(
            "vps",
            &[
                session(1, AgentState::Blocked, now - 10, 0),
                session(2, AgentState::Working, now - 5, 0),
            ],
            now,
        );
        let cached: Vec<CachedSession> = prefs.cached("vps").to_vec();
        let mut roster = Roster::default();
        for host in startup_hosts(&prefs, &[], now) {
            roster.watch(&host, &host);
            roster.apply_cached(&host, prefs.cached(&host));
        }
        roster.set_state(
            "vps",
            HostState::Offline {
                attempt: 3,
                next_at_ms: now + 4_000,
            },
        );
        let rows = roster.rows_on("vps");
        assert_eq!(rows.len(), cached.len());
        for row in &rows {
            assert!(row.cached);
            assert_eq!(row.mark(), Mark::DashedRing, "never the last status mark");
            assert_eq!(row.recency(now), 0.0, "dimmed to the recency floor");
            assert!(row.second_line().ends_with("· offline"));
        }
        assert_eq!(roster.counts().needs_you, 0);
        assert_eq!(roster.host_summary(), "1 host · 1 offline");
        // The picker shows the state, not cached rows.
        assert!(picker_groups(&rows, &[]).is_empty());
    }

    #[test]
    fn the_picker_orders_groups_marks_open_rows_and_opens_all_detached() {
        let mut roster = Roster::default();
        roster.watch("vps", "vps");
        roster.set_state("vps", HostState::Connected);
        let mut exited = session(6, AgentState::Idle, 90, 0);
        exited.state = SessionState::Exited;
        roster.apply_sessions(
            "vps",
            &[
                session(1, AgentState::Working, 50, 1),
                session(2, AgentState::Blocked, 40, 0),
                session(3, AgentState::Idle, 80, 0),
                session(4, AgentState::Done, 30, 2),
                session(5, AgentState::Working, 70, 0),
                exited,
            ],
        );
        roster.apply_sessions("gpu", &[session(9, AgentState::Blocked, 99, 0)]);
        let here = vec![RowKey::Session {
            host: "vps".into(),
            id: 5,
        }];
        let groups = picker_groups(&roster.rows_on("vps"), &here);
        type Shape<'a> = Vec<(u64, Option<&'a str>)>;
        let shape: Vec<(PickerGroup, Shape)> = groups
            .iter()
            .map(|(g, rows)| {
                (
                    *g,
                    rows.iter()
                        .map(|r| {
                            let RowKey::Session { id, .. } = r.row.key else {
                                unreachable!()
                            };
                            (id, r.opened.map(Opened::label))
                        })
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (PickerGroup::NeedsYou, vec![(2, None)]),
                (
                    PickerGroup::Working,
                    vec![(5, Some("open")), (1, Some("open elsewhere"))]
                ),
                (PickerGroup::Done, vec![(4, Some("open elsewhere"))]),
                (PickerGroup::Idle, vec![(3, None)]),
                (PickerGroup::Exited, vec![(6, None)]),
            ]
        );
        assert_eq!(groups[0].1[0].keywords()[0], "job2");
        assert_eq!(groups[0].1[0].keywords()[3], "/srv/p2");
        let detached: Vec<u64> = open_all_detached(&groups)
            .into_iter()
            .map(|k| match k {
                RowKey::Session { id, .. } => id,
                RowKey::Pane(_) => unreachable!(),
            })
            .collect();
        assert_eq!(detached, [2, 3, 6]);
    }

    #[test]
    fn opening_a_row_twice_focuses_the_existing_pane() {
        let key = RowKey::Session {
            host: "vps".into(),
            id: 7,
        };
        let mut open: Vec<RowKey> = Vec::new();
        assert_eq!(
            open_target(&open, &key),
            OpenTarget::Attach {
                host: "vps".into(),
                id: 7
            }
        );
        open.push(RowKey::Pane(1));
        open.push(key.clone());
        assert_eq!(open_target(&open, &key), OpenTarget::Focus(1));
        assert_eq!(open_target(&open, &RowKey::Pane(3)), OpenTarget::Nothing);
    }

    #[test]
    fn a_cached_row_preselects_its_session_once_listed_or_says_it_ended() {
        let mut roster = Roster::default();
        roster.watch("vps", "vps");
        roster.apply_cached(
            "vps",
            &[CachedSession {
                id: 2,
                name: "deploy".into(),
                agent: None,
                project: "api".into(),
                cwd: "/srv/api".into(),
                last_activity_ms: 1,
            }],
        );
        let rows = roster.rows_on("vps");
        let groups = picker_groups(&rows, &[]);
        assert_eq!(preselect(roster.listed("vps"), &groups, 2), Preselect::Wait);
        roster.set_state("vps", HostState::Connected);
        roster.apply_sessions(
            "vps",
            &[
                session(1, AgentState::Blocked, 5, 0),
                session(2, AgentState::Idle, 4, 0),
            ],
        );
        let rows = roster.rows_on("vps");
        let groups = picker_groups(&rows, &[]);
        assert_eq!(preselect(true, &groups, 2), Preselect::Select(1, 0));
        assert_eq!(preselect(true, &groups, 3), Preselect::Ended);
        assert_eq!(ended_text("deploy", "vps"), "deploy on vps has ended");
    }

    #[test]
    fn new_host_labels_keep_the_contrast_floor() {
        let now = 0;
        let states = [
            HostState::Connecting,
            HostState::Offline {
                attempt: 1,
                next_at_ms: 9,
            },
            HostState::Reconnecting {
                attempt: 1,
                next_at_ms: 9,
            },
            HostState::SignIn {
                kind: SignInKind::HostKey,
                fix: "ssh h".into(),
            },
            HostState::Error {
                message: "m".into(),
                fix: "f".into(),
                next_at_ms: None,
            },
        ];
        // Where host labels are drawn: Hosts view and picker (overlay), pane header
        // (content), sidebar line 2, status line (title).
        let surfaces = [
            Surface::Overlay,
            Surface::Content,
            Surface::Sidebar,
            Surface::Title,
        ];
        for mode in [Mode::Dark, Mode::Light] {
            let tokens = mode.tokens();
            for glass in [
                Glass::new(0.70, false),
                Glass::default(),
                Glass::new(1.0, false),
                Glass::default().with_solid(true),
            ] {
                for state in &states {
                    assert!(state.label(now).is_some());
                    let ink = if state.label_is_text() {
                        Ink::Text
                    } else {
                        Ink::Muted
                    };
                    for surface in surfaces {
                        let ratio = worst_contrast(mode, glass, surface, ink.color(&tokens));
                        assert!(
                            ratio >= TEXT_MIN,
                            "{mode:?} {state:?} {surface:?} {ratio:.2}"
                        );
                    }
                }
                // Idle host names sit at the recency floor in the Hosts view (overlay).
                let floor = worst_contrast(mode, glass, Surface::Overlay, recency_floor(mode));
                assert!(floor >= TEXT_MIN, "{mode:?} floor on overlay {floor:.2}");
                // The error-coloured × of a host and the pane header's error text.
                let cross = worst_contrast(mode, glass, Surface::Overlay, tokens.error);
                assert!(cross >= crate::glass::GRAPHIC_MIN, "{mode:?} × {cross:.2}");
            }
        }
    }
}
