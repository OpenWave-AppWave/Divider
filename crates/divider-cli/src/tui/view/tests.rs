//! The whole screen, drawn into ratatui's `TestBackend`: `insta` snapshots
//! of the text, plus checks of the colour rules and of clicks and keys.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use divider_client::vault::{Inject, Item, Project};
use divider_client::{
    AttachEvent, AuditEntry, AuditEvent, ConnectionState, Error, GrantMode, GrantRow, HostInfo,
    KeySource, LinkInfo, RpcError, Secret, SessionInfo, SignInKind, VaultResolveResult, code,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;
use serde_json::json;
use tokio::sync::mpsc;

use crate::tui::app::{App, AttachPicker, Click, Mode, Msg, Target};
use crate::tui::keys::{Action, Chord};
use crate::tui::layout::Axis;
use crate::tui::pane::{Effects, PaneCmd};
use crate::tui::theme::{Depth, NIGHT, Theme};
use crate::tui::vault::{Checklist, GrantsView, password_prompt, revoke_env};

const NOW: u64 = 1_800_000_000_000;

fn session(id: u64, name: &str, project: &str, extra: serde_json::Value) -> SessionInfo {
    let mut v = json!({"id": id, "name": name, "command": [], "cwd": project,
        "project": project, "cols": 80, "rows": 24, "state": "running", "exit_code": null,
        "created_ms": NOW - 3_600_000, "last_activity_ms": NOW, "attached": 0, "seq": 0});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    serde_json::from_value(v).unwrap()
}

fn status(state: &str, agent: &str, ago_s: u64) -> serde_json::Value {
    json!({"status": {"state": state, "agent": agent, "changed_ms": NOW - ago_s * 1000}})
}

/// Two spaces: an agent waiting, one working with a finished helper, a
/// shell and an exited program.
fn sessions() -> Vec<SessionInfo> {
    let mut blocked = status("blocked", "claude", 120);
    blocked["status"]["message"] = json!("Allow Bash(ls)?");
    let mut helper = status("done", "claude", 60);
    helper["parent"] = json!(2);
    vec![
        session(1, "api", "/src/divider", blocked),
        session(2, "web", "/src/divider", status("working", "codex", 240)),
        session(3, "tests", "/src/divider", helper),
        session(4, "4", "/home/ana", json!({})),
        session(
            5,
            "old",
            "/home/ana",
            json!({"state": "exited", "exit_code": 0}),
        ),
    ]
}

fn app(depth: Depth) -> (App, mpsc::UnboundedReceiver<Msg>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let theme = Theme {
        tokens: NIGHT,
        depth,
    };
    let mut app = App::new("vps".into(), theme, Chord::DEFAULT, tx);
    app.now_ms = NOW;
    (app, rx)
}

fn draw(app: &mut App, term: &mut Terminal<TestBackend>) {
    term.draw(|f| app.draw(f)).unwrap();
}

/// The workspace of `sessions()` with `web` split to the right of `api`.
fn workspace(w: u16, h: u16, depth: Depth) -> (App, Terminal<TestBackend>) {
    let (mut app, _rx) = app(depth);
    app.load(None, sessions());
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    draw(&mut app, &mut term);
    let pane = app.focus().unwrap();
    let web = app.sessions[&2].clone();
    // `web` is shown elsewhere: put it in a split, as a new session would be.
    app.handle(Msg::Created {
        target: Target::Split {
            pane,
            axis: Axis::Right,
        },
        result: Ok(web),
    });
    draw(&mut app, &mut term);
    let screens: [(u64, &[u8]); 2] = [
        (1, b"\x1b[1mclaude\x1b[0m\r\nAllow Bash(ls)? [y/n] "),
        (2, b"$ npm run dev\r\n\x1b[32mready\x1b[0m on :3000\r\n$ "),
    ];
    for (session, bytes) in screens {
        // Collapsed screens draw (and attach) only the focused pane.
        let Some(p) = app.panes.values_mut().find(|p| p.session == session) else {
            continue;
        };
        p.feed(
            &AttachEvent::Output {
                seq: 0,
                bytes: bytes.to_vec(),
            },
            &mut Effects::default(),
        );
    }
    draw(&mut app, &mut term);
    (app, term)
}

fn line(term: &Terminal<TestBackend>, y: u16) -> String {
    let b = term.backend().buffer();
    (0..b.area.width).map(|x| b[(x, y)].symbol()).collect()
}

fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

fn click(app: &mut App, x: u16, y: u16) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.on_mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        });
    }
}

/// Where a click does `want`.
fn spot(app: &App, want: &Click) -> (u16, u16) {
    let r = app
        .hits
        .iter()
        .find(|(_, c)| c == want)
        .unwrap_or_else(|| panic!("no {want:?} on screen"))
        .0;
    (r.x, r.y)
}

#[test]
fn wide_workspace() {
    let (_, term) = workspace(120, 24, Depth::TrueColor);
    insta::assert_snapshot!(term.backend());
}

#[test]
fn narrow_workspace_collapses() {
    let (mut app, mut term) = workspace(80, 24, Depth::TrueColor);
    assert!(app.geo.sidebar.is_none(), "no sidebar under 100 columns");
    assert_eq!(
        app.geo.panes.len(),
        1,
        "splits collapse to the focused pane"
    );
    insta::assert_snapshot!("narrow", term.backend());
    // The pane chip switches panes; ≡ opens the sidebar over the panes.
    let focus = app.focus();
    let (x, y) = spot(&app, &Click::Action(Action::NextPane));
    click(&mut app, x, y);
    draw(&mut app, &mut term);
    assert_ne!(app.focus(), focus);
    let (x, y) = spot(&app, &Click::Action(Action::Sidebar));
    click(&mut app, x, y);
    draw(&mut app, &mut term);
    assert!(app.geo.sidebar.is_some());
    insta::assert_snapshot!("narrow_sidebar", term.backend());
}

#[test]
fn hint_bar_per_mode() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    let last = |t: &Terminal<TestBackend>| line(t, 23);
    let normal = last(&term);
    assert!(normal.starts_with(" ^B prefix"), "{normal}");
    assert!(normal.trim_end().ends_with("^B q quit"), "{normal}");
    app.on_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    draw(&mut app, &mut term);
    let prefix = last(&term);
    assert!(prefix.starts_with(" PREFIX   v split →"), "{prefix}");
    assert!(prefix.trim_end().ends_with("q quit"), "{prefix}");
    app.on_key(key(KeyCode::Char('?'), KeyModifiers::NONE));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("help", term.backend());
    app.on_key(key(KeyCode::Esc, KeyModifiers::NONE));
    // Quit stays visible however narrow the terminal is.
    let mut small = Terminal::new(TestBackend::new(40, 10)).unwrap();
    draw(&mut app, &mut small);
    let hint = line(&small, 9);
    assert!(hint.trim_end().ends_with("^B q quit"), "{hint}");
    assert!(hint.starts_with(" ^B prefix"), "{hint}");
}

#[test]
fn inbox_and_goto() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.act(Action::Inbox);
    draw(&mut app, &mut term);
    insta::assert_snapshot!("inbox", term.backend());
    // Typing filters; Tab cycles the filter; Enter opens.
    app.on_key(key(KeyCode::Tab, KeyModifiers::NONE));
    for c in "old".chars() {
        app.on_key(key(KeyCode::Char(c), KeyModifiers::NONE));
    }
    draw(&mut app, &mut term);
    let Mode::Picker(p) = &app.mode else { panic!() };
    assert_eq!(app.picker_rows(p.filter, &p.query).len(), 1);
    app.on_key(key(KeyCode::Enter, KeyModifiers::NONE));
    draw(&mut app, &mut term);
    let tab = app.layout.tab().unwrap();
    assert_eq!(tab.focused().session, 5, "opened in its own space");
    assert_eq!(app.layout.space().unwrap().project, "/home/ana");
}

#[test]
fn empty_states() {
    let (mut app, _rx) = app(Depth::TrueColor);
    let mut term = Terminal::new(TestBackend::new(100, 12)).unwrap();
    draw(&mut app, &mut term);
    insta::assert_snapshot!("connecting", term.backend());
    app.load(None, Vec::new());
    draw(&mut app, &mut term);
    insta::assert_snapshot!("no_sessions", term.backend());
}

#[test]
fn chrome_never_paints_a_background() {
    for depth in [Depth::TrueColor, Depth::Ansi256] {
        let (mut app, mut term) = workspace(120, 24, depth);
        app.act(Action::Inbox);
        draw(&mut app, &mut term);
        let b = term.backend().buffer();
        for c in b.content() {
            assert_eq!(c.bg, Color::Reset, "{depth:?}: background at {c:?}");
            if depth == Depth::Ansi256 {
                assert!(
                    matches!(c.fg, Color::Reset | Color::Indexed(_)),
                    "truecolor in 256-colour mode: {c:?}"
                );
            }
        }
    }
}

#[test]
fn only_the_focused_pane_has_the_catch_light() {
    let (app, term) = workspace(120, 24, Depth::TrueColor);
    let b = term.backend().buffer();
    let focus = app.focus().unwrap();
    for (id, outer, _) in &app.geo.panes {
        let colours: std::collections::HashSet<Color> = (outer.x..outer.right())
            .map(|x| &b[(x, outer.y)])
            .filter(|c| c.symbol() == "─")
            .map(|c| c.fg)
            .collect();
        if *id == focus {
            assert!(colours.len() > 3, "a gradient: {colours:?}");
        } else {
            let faint = Color::Rgb(NIGHT.faint.0, NIGHT.faint.1, NIGHT.faint.2);
            assert_eq!(colours, [faint].into(), "plain faint border");
        }
    }
}

#[test]
fn prefix_twice_reaches_the_program() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    let id = app.focus().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.panes.get_mut(&id).unwrap().cmd = Some(tx);
    let ctrl_b = key(KeyCode::Char('b'), KeyModifiers::CONTROL);
    app.on_key(ctrl_b);
    assert!(matches!(app.mode, Mode::Prefix));
    app.on_key(ctrl_b);
    assert!(matches!(app.mode, Mode::Normal));
    app.on_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
    draw(&mut app, &mut term);
    let mut input = Vec::new();
    while let Ok(cmd) = rx.try_recv() {
        if let PaneCmd::Input(b) = cmd {
            input.extend(b);
        }
    }
    assert!(input.ends_with(b"\x02x"), "{input:?}");
}

#[test]
fn mouse_drives_tabs_rows_hints_and_dividers() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    // A hint-bar item does its action.
    let (x, y) = spot(&app, &Click::Action(Action::Inbox));
    click(&mut app, x, y);
    assert!(matches!(app.mode, Mode::Picker(_)));
    click(&mut app, 60, 10);
    assert!(matches!(app.mode, Mode::Normal));
    draw(&mut app, &mut term);
    // Clicking the other pane focuses it.
    let other = app
        .geo
        .panes
        .iter()
        .find(|(id, _, _)| Some(*id) != app.focus())
        .map(|(id, _, inner)| (*id, *inner))
        .unwrap();
    click(&mut app, other.1.x + 2, other.1.y + 2);
    assert_eq!(app.focus(), Some(other.0));
    // Dragging the border between them resizes the split.
    let d = app.geo.dividers[0].clone();
    let y = d.area.y + 3;
    for (kind, x) in [
        (MouseEventKind::Down(MouseButton::Left), d.at),
        (
            MouseEventKind::Drag(MouseButton::Left),
            d.area.x + d.area.width / 4,
        ),
        (
            MouseEventKind::Up(MouseButton::Left),
            d.area.x + d.area.width / 4,
        ),
    ] {
        app.on_mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        });
    }
    draw(&mut app, &mut term);
    assert!(
        app.geo.dividers[0].at < d.at,
        "{} < {}",
        app.geo.dividers[0].at,
        d.at
    );
    // A sidebar row opens its session; a space header switches space.
    let (x, y) = spot(&app, &Click::Session(4));
    click(&mut app, x, y);
    draw(&mut app, &mut term);
    assert_eq!(app.layout.tab().unwrap().focused().session, 4);
    let (x, y) = spot(&app, &Click::Space(0));
    click(&mut app, x, y);
    draw(&mut app, &mut term);
    assert_eq!(app.layout.active, 0);
    // Tabs: a second tab in this space, then back to the first by click.
    let leaf = app.layout.leaf(3, app.sessions[&3].created_ms);
    let space = app.layout.space_mut().unwrap();
    space.tabs.push(crate::tui::layout::Tab::new(leaf));
    space.active = 1;
    draw(&mut app, &mut term);
    assert_eq!(
        app.panes.len(),
        1,
        "only the visible tab's pane is attached"
    );
    let (x, y) = spot(&app, &Click::Tab(0));
    click(&mut app, x, y);
    draw(&mut app, &mut term);
    assert_eq!(app.layout.space().unwrap().active, 0);
    assert_eq!(app.panes.len(), 2);
}

#[test]
fn selection_and_copy_mode_copy_with_osc52() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    let (id, inner) = app
        .geo
        .panes
        .iter()
        .find(|(id, _, _)| Some(*id) == app.focus())
        .map(|(id, _, inner)| (*id, *inner))
        .unwrap();
    assert_eq!(app.panes[&id].session, 2);
    // Drag over "ready" on the second row.
    for (kind, x) in [
        (MouseEventKind::Down(MouseButton::Left), inner.x),
        (MouseEventKind::Drag(MouseButton::Left), inner.x + 4),
        (MouseEventKind::Up(MouseButton::Left), inner.x + 4),
    ] {
        app.on_mouse(MouseEvent {
            kind,
            column: x,
            row: inner.y + 1,
            modifiers: KeyModifiers::NONE,
        });
    }
    assert_eq!(app.out, crate::tui::pane::osc52(b"ready"));
    app.out.clear();
    draw(&mut app, &mut term);
    // Keyboard: prefix [, up to the first row, select it, copy.
    app.on_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    app.on_key(key(KeyCode::Char('['), KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Copy));
    for k in [
        KeyCode::Up,
        KeyCode::Up,
        KeyCode::Home,
        KeyCode::Char('v'),
        KeyCode::End,
    ] {
        app.on_key(key(k, KeyModifiers::NONE));
    }
    app.on_key(key(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.out, crate::tui::pane::osc52(b"$ npm run dev"));
}

// ----- keys from the vault (spec 010) ------------------------------------------

/// Never on screen: the test keys' value.
const VALUE: &str = "sk-test-0123456789";

fn screen(term: &Terminal<TestBackend>) -> String {
    let b = term.backend().buffer();
    (0..b.area.height)
        .map(|y| line(term, y))
        .collect::<Vec<_>>()
        .join("\n")
}

fn item(name: &str, env: &str, mode: GrantMode, hosts: &[&str]) -> Item {
    Item {
        id: format!("id-{name}"),
        name: name.into(),
        env: env.into(),
        value: Secret::new(VALUE.into()),
        mode,
        inject: Inject {
            hosts: hosts.iter().map(|h| h.to_string()).collect(),
            methods: None,
            header: None,
        },
        version: 1,
        created_ms: NOW,
        updated_ms: NOW,
        updated_by: "test".into(),
        origin: "manual".into(),
    }
}

fn project() -> Project {
    Project {
        id: "p1".into(),
        name: "divider".into(),
        locations: Vec::new(),
        recipients: Vec::new(),
        items: vec![
            item(
                "OpenAI",
                "OPENAI_API_KEY",
                GrantMode::Hidden,
                &["api.openai.com"],
            ),
            item("Database", "DATABASE_URL", GrantMode::Env, &[]),
            item("Stripe", "STRIPE_KEY", GrantMode::Hidden, &[]),
        ],
    }
}

#[test]
fn vault_password_prompt_is_masked() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.mode = Mode::Prompt(password_prompt(VaultResolveResult {
        project: "/src/divider".into(),
        main: None,
    }));
    for c in "hunter22".chars() {
        app.on_key(key(KeyCode::Char(c), KeyModifiers::NONE));
    }
    draw(&mut app, &mut term);
    insta::assert_snapshot!("vault_password", term.backend());
    let hint = line(&term, 23);
    assert!(hint.starts_with(" Vault password: ••••••••"), "{hint}");
    assert!(!screen(&term).contains("hunter22"));
    // A wrong password keeps the prompt open with the reason.
    if let Mode::Prompt(p) = &mut app.mode {
        p.text.clear();
        p.error = Some("wrong password".into());
    }
    draw(&mut app, &mut term);
    let hint = line(&term, 23);
    assert!(
        hint.starts_with(" Vault password:   wrong password"),
        "{hint}"
    );
    app.on_key(key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn vault_checklist_rows() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    let p = project();
    app.mode = Mode::Keys(Checklist::new(
        &p,
        "/src/divider".into(),
        "/src/divider".into(),
    ));
    draw(&mut app, &mut term);
    let text = screen(&term);
    // None ticked by default.
    assert!(!text.contains("[x]"), "{text}");
    // Space ticks; `needs domains` rows cannot be ticked.
    let space = key(KeyCode::Char(' '), KeyModifiers::NONE);
    app.on_key(space);
    app.on_key(key(KeyCode::Down, KeyModifiers::NONE));
    app.on_key(key(KeyCode::Down, KeyModifiers::NONE));
    app.on_key(space);
    let Mode::Keys(c) = &app.mode else { panic!() };
    let picked: Vec<bool> = c.rows.iter().map(|r| r.picked).collect();
    assert_eq!(picked, [true, false, false]);
    draw(&mut app, &mut term);
    insta::assert_snapshot!("vault_checklist", term.backend());
    let text = screen(&term);
    assert!(
        text.contains("[x] OpenAI  OPENAI_API_KEY  hidden"),
        "{text}"
    );
    assert!(
        text.contains("[ ] Database  DATABASE_URL  ◉ env — agent can read this"),
        "{text}"
    );
    assert!(
        text.contains("[ ] Stripe  STRIPE_KEY  needs domains"),
        "{text}"
    );
    assert!(!text.contains(VALUE));
    // A click toggles a row; Esc closes without starting anything.
    let (x, y) = spot(&app, &Click::KeyRow(1));
    click(&mut app, x, y);
    let Mode::Keys(c) = &app.mode else { panic!() };
    assert!(c.rows[1].picked);
    app.on_key(key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
}

fn grant_row(session: u64, name: &str, env: &str, mode: GrantMode, uses: u64) -> GrantRow {
    GrantRow {
        session,
        item: format!("id-{name}"),
        version: 1,
        name: name.into(),
        env: env.into(),
        mode,
        source: KeySource::Owner,
        hosts: Vec::new(),
        methods: None,
        header: None,
        project: "/src/divider".into(),
        granted_ms: NOW - 600_000,
        uses,
        last_use_ms: if uses > 0 { NOW - 300_000 } else { 0 },
        shared_with: Vec::new(),
        instance: None,
    }
}

#[test]
fn vault_grants_view_and_audit() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.mode = Mode::Grants(GrantsView {
        rows: vec![
            grant_row(1, "OpenAI", "OPENAI_API_KEY", GrantMode::Hidden, 3),
            grant_row(2, "Database", "DATABASE_URL", GrantMode::Env, 0),
        ],
        notice: Some(revoke_env("Database")),
        ..GrantsView::default()
    });
    draw(&mut app, &mut term);
    insta::assert_snapshot!("vault_grants", term.backend());
    let text = screen(&term);
    assert!(text.contains("env — agent can read this"), "{text}");
    assert!(text.contains("Database was in env mode"), "{text}");
    app.on_key(key(KeyCode::Down, KeyModifiers::NONE));
    let Mode::Grants(g) = &app.mode else { panic!() };
    assert_eq!(g.cursor, 1);
    // `a` switches to the audit list (newest first, as the host sends it).
    app.on_key(key(KeyCode::Char('a'), KeyModifiers::NONE));
    let Mode::Grants(g) = &mut app.mode else {
        panic!()
    };
    let mut used = AuditEntry::new(AuditEvent::Use, "vps");
    used.t = NOW - 120_000;
    used.session = Some(1);
    used.key = Some("OpenAI".into());
    used.mode = Some(GrantMode::Hidden);
    used.domain = Some("api.openai.com".into());
    used.method = Some("POST".into());
    used.status = Some(200);
    g.audit = Some(vec![used]);
    g.loading = false;
    draw(&mut app, &mut term);
    let text = screen(&term);
    assert!(text.contains(" Audit · vps "), "{text}");
    let row = text
        .lines()
        .find(|l| l.contains("api.openai.com POST 200"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(row.contains(" use ") && row.contains(" api ") && row.contains(" OpenAI "));
    app.on_key(key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
}

#[test]
fn sidebar_key_badges() {
    let keyed = |mode: &str| {
        json!({"keys": [
            {"name": "OpenAI", "env": "OPENAI_API_KEY", "mode": "hidden", "source": "owner"},
            {"name": "Database", "env": "DATABASE_URL", "mode": mode, "source": "owner"},
        ]})
    };
    let list = vec![
        session(1, "api", "/src/divider", keyed("env")),
        session(2, "web", "/src/divider", keyed("hidden")),
        session(4, "4", "/home/ana", json!({})),
    ];
    for (depth, name, api, web) in [
        (Depth::TrueColor, "sidebar_keys", "api ⚿2 env", "web ⚿2"),
        (
            Depth::Ansi256,
            "sidebar_keys_fallback",
            "api k:2 env",
            "web k:2",
        ),
    ] {
        let (mut app, _rx) = app(depth);
        app.load(None, list.clone());
        let mut term = Terminal::new(TestBackend::new(100, 12)).unwrap();
        draw(&mut app, &mut term);
        let text = screen(&term);
        assert!(text.contains(api), "{text}");
        assert!(text.contains(&format!("{web} ")), "{text}");
        assert!(!text.contains(&format!("{web} env")), "{text}");
        insta::assert_snapshot!(name, term.backend());
    }
}

// ----- spec 011: hosts, attach, cross-host helpers ---------------------------

fn host(host: &str, kind: &str, link: serde_json::Value) -> HostInfo {
    let mut v = json!({"host": host, "label": host, "kind": kind, "link": link});
    if kind == "ssh" {
        v["target"] = json!({"user": "ana", "hostname": format!("{host}.example.net"), "port": 22});
    }
    serde_json::from_value(v).unwrap()
}

/// One host in every link state, the daemon's own host listed last (the
/// picker puts it first).
fn hosts() -> Vec<HostInfo> {
    let problem = |class: &str, kind: Option<&str>, message: &str, fix: &str| json!({"class": class, "kind": kind, "fatal": true, "message": message, "fix": fix});
    vec![
        host("build", "ssh", json!({"state": "connected"})),
        host("ci", "ssh", json!({"state": "connecting"})),
        host(
            "gpu",
            "ssh",
            json!({"state": "reconnecting", "attempt": 3, "next_in_ms": 40_000}),
        ),
        host(
            "laptop",
            "ssh",
            json!({"state": "offline", "next_in_ms": 80_000,
                "problem": problem("offline", None, "no route to host", "ping laptop")}),
        ),
        host(
            "nas",
            "ssh",
            json!({"state": "sign_in",
                "problem": problem("sign_in", Some("password"), "a password is needed", "ssh nas")}),
        ),
        host(
            "old",
            "ssh",
            json!({"state": "error",
                "problem": problem("error", None, "divider not installed", "ssh old divider --version")}),
        ),
        host("spare", "ssh", json!({"state": "idle"})),
        host("local", "local", json!({"state": "connected"})),
    ]
}

/// Sessions of host `build` as `session.list {host}` returns them.
fn build_sessions() -> Vec<SessionInfo> {
    let remote = |id: u64| json!({"host": "build", "id": id, "lineage": "b1", "reachable": true});
    let mut agent = status("working", "claude", 30);
    agent["remote"] = remote(3);
    let mut shell = json!({"remote": remote(7)});
    shell["origin"] = json!("vps/1 api");
    vec![
        session(101, "deploy", "/srv/app", agent),
        session(102, "logs", "/srv/app", shell),
    ]
}

fn attach_mode(app: &App) -> &AttachPicker {
    let Mode::Attach(p) = &app.mode else {
        panic!("not in the attach picker")
    };
    p
}

#[test]
fn attach_picker_hosts_and_sign_in() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.on_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    app.on_key(key(KeyCode::Char('a'), KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Attach(_)));
    app.handle(Msg::Hosts(Ok(hosts())));
    draw(&mut app, &mut term);
    assert_eq!(attach_mode(&app).hosts[0].host, "local", "own host first");
    let hint = line(&term, 23);
    assert!(
        hint.starts_with(" ↑↓ move   enter open   ⌫ back   tab filter"),
        "{hint}"
    );
    assert!(hint.trim_end().ends_with("esc close"), "{hint}");
    insta::assert_snapshot!("attach_hosts", term.backend());

    // Sign-in needed: the row shows where to sign in, and stays.
    for c in "nas".chars() {
        app.on_key(key(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.on_key(key(KeyCode::Enter, KeyModifiers::NONE));
    draw(&mut app, &mut term);
    assert_eq!(attach_mode(&app).expanded.as_deref(), Some("nas"));
    assert!(screen(&term).contains("on vps run: ssh nas"));
    insta::assert_snapshot!("attach_sign_in", term.backend());

    // An older daemon: one line instead of the hosts.
    app.handle(Msg::Hosts(Err(Error::Rpc(RpcError::new(
        code::HOSTS_UNSUPPORTED,
        "older",
    )))));
    draw(&mut app, &mut term);
    let text = screen(&term);
    assert!(
        text.contains("the Divider daemon on vps is older than this client"),
        "{text}"
    );
}

#[test]
fn attach_picker_sessions_of_another_host() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.act(Action::Attach);
    app.handle(Msg::Hosts(Ok(hosts())));
    // `host.connect` running for the idle host: its row says so.
    if let Mode::Attach(p) = &mut app.mode {
        p.connecting = Some("spare".into());
        p.cursor = 7;
    }
    draw(&mut app, &mut term);
    let text = screen(&term);
    let row = text.lines().find(|l| l.contains(" spare ")).unwrap();
    assert!(row.contains("◔ spare   connecting…"), "{text}");
    app.handle(Msg::HostLink {
        host: "spare".into(),
        result: Ok(LinkInfo::connected()),
    });
    assert_eq!(attach_mode(&app).on.as_ref().unwrap().host, "spare");
    draw(&mut app, &mut term);
    assert!(screen(&term).contains("loading…"));
    // Back to the hosts, then the connected `build`.
    app.on_key(key(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(attach_mode(&app).on.is_none());
    for c in "build".chars() {
        app.on_key(key(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.on_key(key(KeyCode::Enter, KeyModifiers::NONE));
    app.handle(Msg::HostSessions {
        host: "build".into(),
        result: Ok(build_sessions()),
    });
    draw(&mut app, &mut term);
    insta::assert_snapshot!("attach_sessions", term.backend());

    // Enter opens it in a space of that host; the pane says where it runs.
    app.on_key(key(KeyCode::Down, KeyModifiers::NONE));
    app.on_key(key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.layout.tab().unwrap().focused().session, 102);
    assert_eq!(app.layout.space().unwrap().project, "build:/srv/app");
    assert_eq!(app.layout.space().unwrap().label(), "build:app");
    // The daemon's own list does not have it: it stays while shown.
    app.handle(Msg::Sessions(sessions()));
    assert!(app.sessions.contains_key(&102));
    draw(&mut app, &mut term);
    let title = line(&term, 1);
    assert!(title.contains("logs ← vps/1 api · on build"), "{title}");

    // The link drops: the pane says so and keeps where to resume.
    let id = app.focus().unwrap();
    let generation = app.panes[&id].generation;
    app.handle(Msg::Unreachable {
        pane: id,
        generation,
        position: Some(42),
    });
    draw(&mut app, &mut term);
    assert_eq!(app.panes[&id].resume, Some(42));
    let title = line(&term, 1);
    assert!(
        title.contains("host unreachable — click to reattach"),
        "{title}"
    );
    insta::assert_snapshot!("pane_unreachable", term.backend());
}

#[test]
fn attach_picker_own_host_lists_own_sessions() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.act(Action::Attach);
    app.handle(Msg::Hosts(Ok(hosts())));
    app.on_key(key(KeyCode::Enter, KeyModifiers::NONE));
    let p = attach_mode(&app);
    let step = p.on.as_ref().unwrap();
    assert!(step.own);
    assert_eq!(app.host_session_rows(step, &p.query).len(), 5);
    draw(&mut app, &mut term);
    assert!(screen(&term).contains("Attach · local"));
}

#[test]
fn sidebar_remote_helpers_and_origin() {
    let remote = |id: u64, reachable: bool| json!({"host": "gpu", "id": id, "lineage": "g1", "reachable": reachable});
    let mut train = status("working", "claude", 30);
    train["parent"] = json!(1);
    train["remote"] = remote(5, true);
    train["project"] = json!("/data/train");
    let mut eval = json!({"parent": 1, "remote": remote(6, false), "project": "/data/eval"});
    eval["name"] = json!("eval");
    let mut fix = status("idle", "codex", 600);
    fix["origin"] = json!("laptop/4 review");
    let list = vec![
        session(1, "api", "/src/divider", status("working", "claude", 60)),
        session(8, "train", "/data/train", train),
        session(9, "eval", "/data/eval", eval),
        session(10, "fix", "/src/divider", fix),
    ];
    let (mut app, _rx) = app(Depth::TrueColor);
    app.load(None, list);
    let mut term = Terminal::new(TestBackend::new(110, 12)).unwrap();
    draw(&mut app, &mut term);
    let text = screen(&term);
    assert!(text.contains("└ ◔ train claude @gpu"), "{text}");
    assert!(text.contains("└ ◌ eval @gpu unreachable"), "{text}");
    assert!(text.contains("fix ← laptop/4 review"), "{text}");
    assert_eq!(
        app.layout.spaces.len(),
        1,
        "helpers live in their parent's space"
    );
    insta::assert_snapshot!("sidebar_remote", term.backend());
}

#[test]
fn connection_chip_texts() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.handle(Msg::Conn(ConnectionState::SignIn {
        kind: SignInKind::Password,
        problem: serde_json::from_value(json!({"class": "sign_in", "kind": "password",
            "fatal": true, "message": "a password is needed", "fix": "ssh vps"}))
        .unwrap(),
    }));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("chip_sign_in", line(&term, 0));
    app.handle(Msg::Conn(ConnectionState::Reconnecting {
        attempt: 3,
        error: "connection reset".into(),
        next_in: std::time::Duration::from_secs(40),
    }));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("chip_reconnecting", line(&term, 0));
    // `^B R` is in the key map.
    app.on_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    app.on_key(key(KeyCode::Char('R'), KeyModifiers::SHIFT));
    draw(&mut app, &mut term);
    assert!(
        line(&term, 23).contains("not connected yet"),
        "{}",
        line(&term, 23)
    );
}

#[test]
fn paste_hints_for_files_of_the_other_computer() {
    use crate::tui::app::{paste_hint, pasted_paths};
    // The recogniser: Windows, UNC, POSIX, quoted, several lines; mixed text is not a paste of paths.
    assert_eq!(
        pasted_paths(r"C:\Users\ana\a.png"),
        Some(vec![r"C:\Users\ana\a.png"])
    );
    assert_eq!(
        pasted_paths("\"C:/a b/c.pdf\"\n"),
        Some(vec!["C:/a b/c.pdf"])
    );
    assert_eq!(
        pasted_paths(r"\\nas\share\x.png"),
        Some(vec![r"\\nas\share\x.png"])
    );
    assert_eq!(
        pasted_paths("'/tmp/a b'\n/tmp/c"),
        Some(vec!["/tmp/a b", "/tmp/c"])
    );
    assert_eq!(pasted_paths("look at /tmp/a"), None);
    assert_eq!(pasted_paths("C:relative"), None);
    assert_eq!(pasted_paths("/tmp/a\nhello"), None);
    assert_eq!(pasted_paths("  \n"), None);
    // Rows of contracts/tui.md.
    let yes = |_: &str| true;
    let no = |_: &str| false;
    assert_eq!(
        paste_hint("vps", r"C:\a.png", yes, "pc").as_deref(),
        Some(
            r#"That file is on this computer. Paste it with: divider paste --host vps "C:\a.png""#
        )
    );
    assert_eq!(paste_hint("vps", r"C:\a.png", no, "pc"), None);
    assert_eq!(
        paste_hint("local", r"C:\a.png", no, "vps1").as_deref(),
        Some(r#"That file is on your computer. Run there: divider paste --host vps1 "C:\a.png""#)
    );
    assert_eq!(paste_hint("local", "/etc/hostname", yes, "vps1"), None);
    assert_eq!(paste_hint("vps", "plain text", yes, "pc"), None);

    // Drawn in the hint bar, muted, for 10 s or until a key.
    let (mut app, mut term) = workspace(140, 24, Depth::TrueColor);
    let hint = paste_hint("vps", r"C:\Users\ana\shot.png", yes, "pc").unwrap();
    app.paste_hint = Some((hint, std::time::Instant::now()));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("paste_hint_remote", term.backend());
    let bar = line(&term, 23);
    let x = bar.find("That file").unwrap() as u16;
    assert_eq!(
        term.backend().buffer()[(x, 23)].fg,
        app.theme.muted().fg.unwrap(),
        "muted text, not an error"
    );
    app.on_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
    assert!(app.paste_hint.is_none(), "a key dismisses it");
    let hint = paste_hint("local", r"C:\Users\ana\shot.png", no, "vps1").unwrap();
    app.paste_hint = Some((hint, std::time::Instant::now()));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("paste_hint_on_the_host", term.backend());
}

/// Spec 013: the update notice ends the hint bar, muted, and is dropped
/// first on a narrow bar.
#[test]
fn hint_bar_update_notice() {
    let (mut app, mut term) = workspace(160, 24, Depth::TrueColor);
    let without = line(&term, 23);
    app.update_notice = Some(" · update 0.3.0: divider update".into());
    draw(&mut app, &mut term);
    let with = line(&term, 23);
    assert!(with.contains("· update 0.3.0: divider update"), "{with}");
    assert!(!without.contains("update 0.3.0"));
    insta::assert_snapshot!("hint_update_wide", with.trim_end());
    let (mut narrow, mut term) = workspace(80, 24, Depth::TrueColor);
    narrow.update_notice = Some(" · update 0.3.0: divider update".into());
    draw(&mut narrow, &mut term);
    let bar = line(&term, 23);
    assert!(!bar.contains("divider update"), "{bar}");
    insta::assert_snapshot!("hint_update_narrow", bar.trim_end());
}

mod usage {
    use divider_client::{
        AccountUsage, Billing, CostSource, LimitWindow, Merge, SessionUsage, Tokens, UsageEvent,
        UsageSnapshot, UsageSource,
    };

    use super::*;
    use crate::tui::app::USAGE_HOST;
    use crate::tui::view::{title_usage, usage_rows};

    fn win(minutes: u32, pct: f32, resets_in_min: i64, age_min: u64) -> LimitWindow {
        LimitWindow {
            minutes,
            scope: None,
            used_pct: pct,
            resets_ms: Some((NOW as i64 + resets_in_min * 60_000) as u64),
            observed_ms: NOW - age_min * 60_000,
            source: UsageSource::ClaudeStatusline,
        }
    }

    fn acct(key: &str, provider: &str, windows: Vec<LimitWindow>) -> AccountUsage {
        AccountUsage {
            key: key.into(),
            provider: provider.into(),
            label: format!("{provider} account"),
            plan: None,
            billing: Billing::Subscription,
            merge: Merge::Global,
            observed_ms: NOW,
            windows,
        }
    }

    fn spend(session: u64, cost: Option<f64>, billing: Billing) -> SessionUsage {
        SessionUsage {
            session,
            agent: "claude".into(),
            account: None,
            model: Some("claude-opus-5-5".into()),
            tokens: Tokens {
                input: 1_000,
                output: 40_000,
                cache_write: 0,
                cache_read: 0,
            },
            cost_usd: cost,
            cost_source: CostSource::Agent,
            no_price_model: None,
            billing,
            observed_ms: NOW,
        }
    }

    fn apply(app: &mut App, accounts: Vec<AccountUsage>, sessions: Vec<SessionUsage>) {
        app.handle(Msg::Status(divider_client::StatusEvent::Usage(
            UsageEvent::Snapshot(UsageSnapshot {
                now_ms: NOW,
                accounts,
                sessions,
            }),
        )));
    }

    #[test]
    fn footer_rows_and_title_suffix() {
        let (mut app, _rx) = app(Depth::TrueColor);
        apply(
            &mut app,
            vec![acct(
                "ak_1",
                "anthropic",
                vec![win(300, 62.0, 74, 2), win(10080, 81.0, 600, 2)],
            )],
            vec![],
        );
        let accounts = app.usage.accounts();
        let text = |rows: Vec<Vec<(String, bool)>>| -> Vec<String> {
            rows.into_iter()
                .map(|r| r.into_iter().map(|(t, _)| t).collect())
                .collect()
        };
        assert_eq!(
            text(usage_rows(&accounts, false, 30)),
            ["claude 5h 62% ↻1h14m · wk 81%"]
        );
        // Narrower: the second window goes before anything is cut.
        assert_eq!(
            text(usage_rows(&accounts, true, 24)),
            ["claude 5h 62% ↻1h14m", "* ≈$ at API price"]
        );
        // Percentages are the only default-colour pieces.
        let numbers: Vec<String> = usage_rows(&accounts, false, 30)[0]
            .iter()
            .filter(|(_, n)| *n)
            .map(|(t, _)| t.clone())
            .collect();
        assert_eq!(numbers, ["62%", "81%"]);
        assert_eq!(
            title_usage(&spend(1, Some(1.2), Billing::Subscription)),
            " · 41k ≈$1.20*"
        );
        assert_eq!(
            title_usage(&spend(1, Some(1.2), Billing::Api)),
            " · 41k ≈$1.20"
        );
        assert_eq!(
            title_usage(&spend(1, None, Billing::Unknown)),
            " · 41k no price"
        );
    }

    #[test]
    fn footer_with_one_and_three_accounts() {
        let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
        apply(
            &mut app,
            vec![acct(
                "ak_1",
                "anthropic",
                vec![win(300, 62.0, 74, 2), win(10080, 81.0, 600, 2)],
            )],
            vec![
                spend(1, Some(1.2), Billing::Subscription),
                spend(2, Some(0.4), Billing::Api),
            ],
        );
        draw(&mut app, &mut term);
        insta::assert_snapshot!("usage_one_account", term.backend());
        // Weekly-only Codex window already reset; a stale omp reading.
        apply(
            &mut app,
            vec![
                acct(
                    "ak_1",
                    "anthropic",
                    vec![win(300, 100.0, 30, 1), win(10080, 81.0, 600, 1)],
                ),
                acct("ak_2", "openai", vec![win(10080, 12.0, -5, 3)]),
                acct("ak_3", "zai", vec![win(300, 40.0, 100, 25)]),
            ],
            vec![spend(2, Some(0.4), Billing::Api)],
        );
        draw(&mut app, &mut term);
        insta::assert_snapshot!("usage_three_accounts", term.backend());
        assert!(
            app.usage.session(USAGE_HOST, 1).is_none(),
            "a snapshot replaces"
        );
    }

    #[test]
    fn footer_on_the_narrow_sidebar() {
        let (mut app, mut term) = workspace(80, 24, Depth::TrueColor);
        apply(
            &mut app,
            vec![acct(
                "ak_1",
                "anthropic",
                vec![win(300, 62.0, 74, 2), win(10080, 81.0, 600, 2)],
            )],
            vec![spend(2, Some(0.4), Billing::Subscription)],
        );
        let (x, y) = spot(&app, &Click::Action(Action::Sidebar));
        click(&mut app, x, y);
        draw(&mut app, &mut term);
        insta::assert_snapshot!("usage_narrow_sidebar", term.backend());
    }
}

fn finder(result: divider_client::FindResult) -> crate::tui::finder::Finder {
    crate::tui::finder::Finder {
        root: Some("/home/ana/proj".into()),
        home: Some("/home/ana".into()),
        result,
        shown: 1,
        sent: 1,
        ..Default::default()
    }
}

/// Spec 015 T034: the find-file picker while indexing, with results (bold
/// matched characters), and on an older host; `^B f` in the hint bar.
#[test]
fn find_file_picker() {
    use divider_client::{FindItem, FindResult};
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    assert!(line(&term, 23).contains("^B f file"), "{}", line(&term, 23));
    app.on_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    app.on_key(key(KeyCode::Char('f'), KeyModifiers::NONE));
    assert!(
        matches!(&app.mode, Mode::Finder(f) if f.problem.as_deref() == Some("not connected yet")),
        "opened without a connection"
    );
    app.mode = Mode::Finder(finder(FindResult {
        indexed: 12_345,
        ..Default::default()
    }));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("finder_indexing", term.backend());
    let item = |rel: &str, positions: Vec<u32>| FindItem {
        rel: rel.into(),
        path: format!("/home/ana/proj/{rel}"),
        score: 1,
        positions,
    };
    let mut f = finder(FindResult {
        items: vec![
            item("src/main.rs", vec![4, 5, 6, 7]),
            item("docs/domain.md", vec![2, 9, 10, 11]),
        ],
        matched: 2,
        indexed: 40,
        complete: true,
        capped: false,
    });
    f.query = "main".into();
    app.mode = Mode::Finder(f);
    draw(&mut app, &mut term);
    insta::assert_snapshot!("finder_results", term.backend());
    let b = term.backend().buffer();
    let (row, col) = (0..b.area.height)
        .find_map(|y| line(&term, y).find("src/main.rs").map(|x| (y, x)))
        .expect("row drawn");
    let col = line(&term, row)[..col].chars().count() as u16;
    let bold = |x: u16| {
        b[(x, row)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    };
    assert!(!bold(col) && bold(col + 4) && bold(col + 7) && !bold(col + 8));
    assert_eq!(b[(col + 4, row)].fg, b[(col, row)].fg, "weight, not colour");
    app.on_key(key(KeyCode::Down, KeyModifiers::NONE));
    assert!(matches!(&app.mode, Mode::Finder(f) if f.cursor == 1));
    app.mode = Mode::Finder(crate::tui::finder::Finder {
        problem: Some(crate::tui::finder::OLDER.into()),
        ..Default::default()
    });
    draw(&mut app, &mut term);
    insta::assert_snapshot!("finder_older", term.backend());
    app.on_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal), "any key closes");
    // Narrow terminals drop `^B f` before quit.
    let mut small = Terminal::new(TestBackend::new(40, 10)).unwrap();
    draw(&mut app, &mut small);
    let hint = line(&small, 9);
    assert!(
        !hint.contains("^B f") && hint.trim_end().ends_with("^B q quit"),
        "{hint}"
    );
}

fn changes_overlay() -> crate::tui::changes::ChangesOverlay {
    use divider_client::changes::{
        ChangeEntry, ChangeKind, Group, HeadInfo, ListResult, Namespace, Scope, ToKind, ToSide,
        Turn, TurnState,
    };
    let entry = |path: &str, kind, group, adds: Option<u32>| ChangeEntry {
        path: path.into(),
        abs: format!("/home/ana/api/{path}"),
        old_path: None,
        group,
        kind,
        adds,
        dels: adds.map(|_| 3),
        binary: adds.is_none() && group == Group::Changed,
        size: (group == Group::Untracked).then_some(2150),
        skipped: false,
        lossy: false,
    };
    let mut renamed = entry("src/new.rs", ChangeKind::Renamed, Group::Changed, Some(0));
    renamed.old_path = Some("src/old.rs".into());
    renamed.dels = Some(0);
    let turn = |n: u64, state, files: Option<u32>| Turn {
        turn: n,
        state,
        start_ms: NOW - 3_600_000,
        end_ms: (state == TurnState::Ended).then_some(NOW - 240_000),
        files,
        adds: files.map(|f| f * 10),
        dels: files.map(|_| 2),
        late: false,
        overlap: if n == 11 {
            vec!["reviewer".into()]
        } else {
            vec![]
        },
        skipped: 0,
        error: None,
    };
    crate::tui::changes::ChangesOverlay {
        root: Some("/home/ana/api".into()),
        session: Some((2, "claude-1".into())),
        loaded: Some(crate::tui::changes::Loaded {
            list: ListResult {
                root: "/home/ana/api".into(),
                head: HeadInfo {
                    commit: Some("1a2b3c4d5e".into()),
                    branch: Some("main".into()),
                    unborn: false,
                },
                scope: Scope::Head,
                entries: vec![
                    entry(
                        "src/main.rs",
                        ChangeKind::Modified,
                        Group::Changed,
                        Some(12),
                    ),
                    renamed,
                    entry(
                        "assets/logo.png",
                        ChangeKind::Modified,
                        Group::Changed,
                        None,
                    ),
                    entry("notes.md", ChangeKind::Added, Group::Untracked, None),
                ],
                total: 4,
                capped: false,
                to: ToSide {
                    kind: ToKind::Work,
                    at_ms: None,
                },
                error: None,
            },
            turns: Some(Namespace {
                ns: "0123456789abcdef-2".into(),
                session: Some(2),
                name: "claude-1".into(),
                agent: Some("claude".into()),
                ended: false,
                turns: vec![
                    turn(12, TurnState::Running, None),
                    turn(11, TurnState::Ended, Some(3)),
                    turn(10, TurnState::Ended, Some(0)),
                ],
            }),
        }),
        cursor: 1,
        ..Default::default()
    }
}

/// Spec 017 T027: the changes overview (groups, turns with the working
/// mark), drill-down into a turn, the one-line problems, `^B D` in the
/// prefix hints, narrow paths cut from the left.
#[test]
fn changes_overview() {
    use crate::tui::changes::{ChangesOverlay, OLDER, Row, rows};
    // `^B D` follows `^B f` in the prefix hints (shown when there is room).
    let (mut app, mut wide) = workspace(220, 24, Depth::TrueColor);
    app.on_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    draw(&mut app, &mut wide);
    let hint = line(&wide, 23);
    assert!(hint.contains("f file   D changes"), "{hint}");
    let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
    app.on_key(key(KeyCode::Char('D'), KeyModifiers::SHIFT));
    assert!(
        matches!(&app.mode, Mode::Changes(o) if o.problem.as_deref() == Some("not connected yet")),
        "opened without a connection"
    );
    app.mode = Mode::Changes(Box::new(changes_overlay()));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("changes_overview", term.backend());
    assert!(
        line(&term, 23).contains("enter open"),
        "{}",
        line(&term, 23)
    );
    // The cursor skips headers and notes.
    for _ in 0..4 {
        app.on_key(key(KeyCode::Down, KeyModifiers::NONE));
    }
    let Mode::Changes(o) = &app.mode else {
        panic!()
    };
    assert!(
        matches!(&rows(o)[o.cursor], Row::Turn(t) if t.turn == 12),
        "{:?}",
        rows(o)[o.cursor]
    );
    // A turn's files, then back with Esc.
    let mut o = changes_overlay();
    let mut l = o.loaded.as_ref().unwrap().list.clone();
    l.entries.truncate(1);
    l.total = 1;
    o.drill = Some((11, l));
    o.cursor = 0;
    app.mode = Mode::Changes(Box::new(o));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("changes_turn", term.backend());
    app.on_key(key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(&app.mode, Mode::Changes(o) if o.drill.is_none()));
    app.on_key(key(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
    // Problems: one line, any key closes.
    for p in [OLDER, "/home/ana/notes is not in a git repository"] {
        app.mode = Mode::Changes(Box::new(ChangesOverlay {
            problem: Some(p.into()),
            ..Default::default()
        }));
        draw(&mut app, &mut term);
        assert!((0..24).any(|y| line(&term, y).contains(p)), "{p}");
        app.on_key(key(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(matches!(app.mode, Mode::Normal));
    }
    // A capped list ends with "and N more"; narrow screens cut paths from
    // the left.
    let mut o = changes_overlay();
    {
        let l = &mut o.loaded.as_mut().unwrap().list;
        l.entries[0].path = "crates/divider-desktop/src/changes/some/deep/folder/main.rs".into();
        l.total = 5_004;
        l.capped = true;
    }
    app.mode = Mode::Changes(Box::new(o));
    let mut narrow = Terminal::new(TestBackend::new(60, 24)).unwrap();
    draw(&mut app, &mut narrow);
    insta::assert_snapshot!("changes_narrow_capped", narrow.backend());
}

// ----- ports (spec 018) ----------------------------------------------------------

fn port(n: u16, extra: serde_json::Value) -> divider_client::ports::PortInfo {
    let mut v = json!({"port": n, "addresses": ["127.0.0.1"], "since_ms": NOW});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    serde_json::from_value(v).unwrap()
}

fn ports_snapshot(app: &mut App, ports: Vec<divider_client::ports::PortInfo>) {
    app.handle(Msg::Ports(divider_client::ports::PortEvent::Snapshot {
        ports,
        error: None,
    }));
}

fn host_ports() -> Vec<divider_client::ports::PortInfo> {
    vec![
        port(
            3000,
            json!({"session": 2, "attribution": "process", "pid": 41233,
            "process": "node", "url": "http://localhost:3000/", "auto": true}),
        ),
        port(
            5173,
            json!({"session": 1, "attribution": "url", "state": "announced",
            "addresses": [], "url": "http://localhost:5173/"}),
        ),
        port(
            8000,
            json!({"session": 3, "attribution": "process", "pid": 4120,
            "process": "python3", "addresses": ["0.0.0.0"], "reason": "new"}),
        ),
        port(5432, json!({"reason": "foreign"})),
    ]
}

#[test]
fn ports_list_chip_and_keys() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    ports_snapshot(&mut app, host_ports());
    draw(&mut app, &mut term);
    // Listening ports with a session: 3000 and 8000 (5173 is only announced).
    assert!(line(&term, 0).contains("2 ports"), "{}", line(&term, 0));
    // The prefix hint lists P after i.
    app.on_key(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    let mut wide = Terminal::new(TestBackend::new(220, 24)).unwrap();
    draw(&mut app, &mut wide);
    let hint = line(&wide, 23);
    let (i, p) = (hint.find("i inbox").unwrap(), hint.find("P ports").unwrap());
    assert!(i < p, "{hint}");
    app.on_key(key(KeyCode::Char('P'), KeyModifiers::SHIFT));
    assert!(matches!(app.mode, Mode::Ports(_)));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("ports_list", term.backend());
    // Tab shows the other listeners.
    app.on_key(key(KeyCode::Tab, KeyModifiers::NONE));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("ports_others", term.backend());
    // Down to 5173; a live change elsewhere keeps the selection on it.
    app.on_key(key(KeyCode::Down, KeyModifiers::NONE));
    app.handle(Msg::Ports(divider_client::ports::PortEvent::Changed(port(
        4000,
        json!({"session": 4, "attribution": "process", "process": "vite", "pid": 7}),
    ))));
    let Mode::Ports(l) = &app.mode else { panic!() };
    assert_eq!(l.selected, Some(5173));
    // y copies the URL through OSC 52 and says so.
    app.on_key(key(KeyCode::Char('y'), KeyModifiers::NONE));
    assert_eq!(app.out, crate::tui::pane::osc52(b"http://localhost:5173/"));
    draw(&mut app, &mut term);
    assert!(line(&term, 23).contains("y copied"), "{}", line(&term, 23));
    // Enter opens the owning session as goto does.
    app.on_key(key(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.layout.tab().unwrap().focused().session, 1);
}

#[test]
fn ports_list_empty_and_unsupported() {
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    ports_snapshot(&mut app, Vec::new());
    app.act(Action::Ports);
    draw(&mut app, &mut term);
    insta::assert_snapshot!("ports_empty", term.backend());
    app.handle(Msg::Ports(divider_client::ports::PortEvent::Unsupported));
    draw(&mut app, &mut term);
    assert!(!line(&term, 0).contains("port"), "no chip");
    insta::assert_snapshot!("ports_unsupported", term.backend());
}

/// Spec 019 contracts/tui.md "Tests": history mode under 3 characters, the
/// list with mixed sources and the host state, Tab, the viewer with a gap
/// line, the `W` prompt and the `· not recording` title.
#[test]
fn history_list_viewer_and_record_prompt() {
    use crate::tui::history::{HistoryMsg, HistoryView};
    use divider_client::history::{self as h, HostSearch, SearchLine};
    let (mut app, mut term) = workspace(120, 24, Depth::TrueColor);
    app.mode = Mode::History(Box::default());
    for c in "or".chars() {
        app.on_key(key(KeyCode::Char(c), KeyModifiers::NONE));
    }
    draw(&mut app, &mut term);
    insta::assert_snapshot!("history_short", term.backend());
    for c in "ders_v2".chars() {
        app.on_key(key(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let Mode::History(v) = &mut app.mode else {
        panic!()
    };
    assert!(v.due.is_some(), "debounced search");
    v.due = None;
    v.sent = 1;
    let ended = h::SourceId::parse("s:4f1c9a7e2b3d5f60-7").unwrap();
    let tr = h::SourceId::parse("t:/root/.omp/agent/sessions/x/a.jsonl").unwrap();
    let lines = [
        SearchLine::Source(serde_json::from_value(json!({"id": ended, "kind": "session",
            "agent": "claude", "name": "migrate", "project": "/srv/shop", "started_ms": NOW - 9_000_000,
            "ended_ms": NOW - 7_200_000, "last_pos": 1300, "first_pos": 1})).unwrap()),
        SearchLine::Hit(serde_json::from_value(json!({"source": ended, "pos": 1234, "ts_ms": NOW,
            "text": "ERROR: relation \"orders_v2\" does not exist", "ranges": [[17, 26]]})).unwrap()),
        SearchLine::Source(serde_json::from_value(json!({"id": tr, "kind": "transcript",
            "agent": "omp", "name": "shop work", "cwd": "/srv/shop", "started_ms": NOW - 259_200_000,
            "last_pos": 80, "first_pos": 0})).unwrap()),
        SearchLine::Hit(serde_json::from_value(json!({"source": tr, "pos": 57, "ts_ms": NOW,
            "role": "agent", "text": "… ran psql against orders_v2 and …", "ranges": [[21, 30]]})).unwrap()),
    ];
    for line in lines {
        app.handle(Msg::History(HistoryMsg::Line { seq: 1, line }));
    }
    app.handle(Msg::History(HistoryMsg::Done {
        seq: 1,
        state: HostSearch::Indexing {
            hits: 2,
            more: false,
            pct: 42,
        },
    }));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("history_list", term.backend());
    app.on_key(key(KeyCode::Tab, KeyModifiers::NONE));
    let Mode::History(v) = &app.mode else {
        panic!()
    };
    assert_eq!(v.kind_label(), "sessions");
    let _: &HistoryView = v;
    // The viewer: a gap line before the target, the target selected.
    let read: h::ReadResult = serde_json::from_value(json!({
        "source": {"id": ended, "kind": "session", "name": "migrate", "started_ms": 1,
                   "last_pos": 1235, "first_pos": 1},
        "lines": [{"pos": 1233, "ts_ms": 1, "text": "before"},
                  {"pos": 1234, "ts_ms": 1, "text": "ERROR: relation \"orders_v2\" does not exist"},
                  {"pos": 1235, "ts_ms": 1, "text": "after"}],
        "marks": [{"line": 1234, "kind": "gap", "value": "not_recording"}],
        "more_before": true, "more_after": false}))
    .unwrap();
    app.handle(Msg::History(HistoryMsg::Read {
        target: Some(1234),
        result: Ok(read),
    }));
    assert!(matches!(app.mode, Mode::Viewer(_)));
    draw(&mut app, &mut term);
    insta::assert_snapshot!("history_viewer", term.backend());
    app.on_key(key(KeyCode::Char('q'), KeyModifiers::NONE));
    assert!(matches!(app.mode, Mode::Normal));
    // ^B W: the recording prompt of the focused session.
    app.act(Action::Record);
    draw(&mut app, &mut term);
    assert!(
        line(&term, 23).contains("o recording on/off (now on)"),
        "{}",
        line(&term, 23)
    );
    app.on_key(key(KeyCode::Esc, KeyModifiers::NONE));
    // A session that is not recorded says so in its pane title.
    let focused = app.layout.tab().unwrap().focused().session;
    app.sessions.get_mut(&focused).unwrap().record = false;
    draw(&mut app, &mut term);
    assert!((0..24).any(|y| line(&term, y).contains("· not recording")));
}
