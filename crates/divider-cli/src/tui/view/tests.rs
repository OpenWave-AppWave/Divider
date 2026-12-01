//! The whole screen, drawn into ratatui's `TestBackend`: `insta` snapshots
//! of the text, plus checks of the colour rules and of clicks and keys.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use divider_client::vault::{Inject, Item, Project};
use divider_client::{
    AttachEvent, AuditEntry, AuditEvent, GrantMode, GrantRow, KeySource, Secret, SessionInfo,
    VaultResolveResult,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;
use serde_json::json;
use tokio::sync::mpsc;

use crate::tui::app::{App, Click, Mode, Msg, Target};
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
    let (x, y) = spot(&app, &Click::Action(Action::Help));
    click(&mut app, x, y);
    assert!(matches!(app.mode, Mode::Help));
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
