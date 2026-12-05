//! Spec 010 end to end: `divider vault …` in a pseudo-terminal (the password
//! is typed like a person would), `--key` sessions against a local HTTPS
//! service, the common HTTP clients through the hidden-mode proxy (SC-002),
//! grants/revoke/audit, a live handover with keys (SC-004) and its refusal,
//! and byte searches of every file Divider wrote for values and
//! placeholders (SC-001).

use std::ffi::OsStr;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use divider_client::{AuditEvent, Client, ConnectOptions, GrantMode, SendParams};
use divider_core::testkit::tls::{Pki, SLOW_LEN, Seen, slow_byte};
use serde_json::Value;

use super::common::{TuiPty, children_of, second_build};
use super::sshd::{divider_bin, no_prompts};

pub struct Ctx {
    pub base: PathBuf,
    pub home: PathBuf,
    pub hosts: PathBuf,
}

const PW1: &str = "first-password-1";
const PW2: &str = "second-password-2";
const PW3: &str = "third-password-3";
const VALUE_A: &str = "sk-test-REALVALUEAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const VALUE_ENV: &str = "postgres://user:REALVALUEENVENVENV@db/x";
const VALUE_IMPORT: &str = "ghp_REALVALUEIMPORTEDIMPORTEDIMPORTED";
const PROJECT: &str = "shopproject";
const OTHER: &str = "otherproject";
const NO_TERMINAL: &str = "the vault password can only be typed on a terminal";
const ENV_LABEL: &str = "agent can read this";

static PKI: OnceLock<Pki> = OnceLock::new();

/// Before any thread exists: daemons started from now on trust the test
/// root only (rustls-native-certs reads `SSL_CERT_FILE`), and the vault
/// lives under the private HOME.
pub fn setup(base: &Path) {
    let pki = Pki::new();
    let pem = base.join("test-root.pem");
    std::fs::write(&pem, pki.root_pem()).unwrap();
    // SAFETY: called from the suite's setup, before any thread exists.
    unsafe {
        std::env::set_var("SSL_CERT_FILE", &pem);
        std::env::remove_var("SSL_CERT_DIR");
        std::env::remove_var("XDG_CONFIG_HOME");
        for v in [
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
        ] {
            std::env::remove_var(v);
        }
    }
    let _ = PKI.set(pki);
}

fn pki() -> &'static Pki {
    PKI.get().expect("vault::setup ran")
}

fn vault_dir(ctx: &Ctx) -> PathBuf {
    ctx.home.join(".config/divider")
}

/// `divider ARGS` in a pseudo-terminal (stdin and stdout are terminals).
fn pty(ctx: &Ctx, args: &[&str]) -> TuiPty {
    let mut all: Vec<&OsStr> = vec!["--host-binaries".as_ref(), ctx.hosts.as_os_str()];
    all.extend(args.iter().map(|a| OsStr::new(*a)));
    TuiPty::spawn(&all, 200, 60)
}

/// `divider ARGS` with stdin from /dev/null and stdout piped (JSON).
fn piped(ctx: &Ctx, args: &[&str]) -> Output {
    Command::new(divider_bin())
        .arg("--host-binaries")
        .arg(&ctx.hosts)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {:?} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// Waits for `prompt`, types `text` and Enter.
fn answer(t: &mut TuiPty, prompt: &str, text: &str) {
    t.wait_text(prompt);
    t.send(text.as_bytes());
    t.send(b"\r");
}

/// The exit code once the program ends (30 s).
fn exit_code(t: &mut TuiPty) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let _ = t.screen();
        if let Some(s) = t.child.try_wait().unwrap() {
            let _ = t.screen();
            return s.exit_code();
        }
        assert!(
            Instant::now() < deadline,
            "still running; screen:\n{}",
            t.screen()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn ok(t: &mut TuiPty) -> String {
    let code = exit_code(t);
    let screen = t.screen();
    assert_eq!(code, 0, "screen:\n{screen}");
    screen
}

/// A command whose only prompt is the vault password.
fn with_password(ctx: &Ctx, pw: &str, args: &[&str]) -> String {
    let mut t = pty(ctx, args);
    answer(&mut t, "Vault password:", pw);
    ok(&mut t)
}

/// The numbered recovery-key groups on the screen.
fn groups(screen: &str) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for line in screen.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() || !tokens.len().is_multiple_of(2) {
            continue;
        }
        let pairs: Option<Vec<(usize, String)>> = tokens
            .chunks(2)
            .map(|p| {
                let n = p[0].parse().ok()?;
                let g = p[1];
                (g.len() <= 6
                    && g.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
                .then(|| (n, g.to_owned()))
            })
            .collect();
        if let Some(p) = pairs {
            found.extend(p);
        }
    }
    found.sort();
    assert!(
        found.len() >= 12 && found[0] == (1, "AGESEC".to_owned()),
        "{screen}"
    );
    found.into_iter().map(|(_, g)| g).collect()
}

/// Types back the groups the program asks for (`wrong` spoils the first).
fn confirm_groups(t: &mut TuiPty, groups: &[String], wrong: bool) {
    for asked in 1..=3 {
        let screen = t.wait_for("a recovery key group prompt", |s| {
            s.matches("Recovery key group").count() >= asked
        });
        let line = screen
            .lines()
            .filter(|l| l.contains("Recovery key group"))
            .nth(asked - 1)
            .unwrap()
            .to_owned();
        let n: usize = line
            .split("group ")
            .nth(1)
            .and_then(|r| r.split(':').next())
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or_else(|| panic!("{line}"));
        let typed = if wrong { "ZZZZZZ" } else { &groups[n - 1] };
        t.send(typed.as_bytes());
        t.send(b"\r");
        if wrong {
            return;
        }
    }
}

/// `vault init` with `pw`; returns the recovery key's groups.
fn init(ctx: &Ctx, pw: &str, backup: Option<&Path>) -> Vec<String> {
    let mut t = pty(ctx, &["vault", "init"]);
    answer(&mut t, "characters):", pw);
    answer(&mut t, "again:", pw);
    let screen = t.wait_text("press Enter");
    let g = groups(&screen);
    t.send(b"\r");
    confirm_groups(&mut t, &g, false);
    let path = backup.map(|p| p.to_string_lossy().into_owned());
    answer(&mut t, "empty to skip):", path.as_deref().unwrap_or(""));
    ok(&mut t);
    g
}

fn add_key(ctx: &Ctx, pw: &str, args: &[&str], name: &str, value: &str, env_mode: bool) {
    let mut all = vec!["vault", "add", name];
    all.extend_from_slice(args);
    let mut t = pty(ctx, &all);
    if env_mode {
        t.wait_text("In env mode every program in the session");
        answer(&mut t, "Use env mode? [y/N]", "y");
    }
    answer(&mut t, "Vault password:", pw);
    answer(&mut t, &format!("Value of {name}:"), value);
    answer(&mut t, "again:", value);
    ok(&mut t);
}

fn audit_events(ctx: &Ctx) -> Vec<String> {
    let out = piped(ctx, &["vault", "audit", "--local", "--limit", "500"]);
    assert!(out.status.success(), "{out:?}");
    let mut events: Vec<String> = json(&out)
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap().to_owned())
        .collect();
    events.reverse();
    events
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    let s = s.trim();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Every regular file under `root` (no symlinks; `skip` folders left out)
/// containing one of `needles`.
fn files_with(root: &Path, needles: &[&[u8]], skip: &[PathBuf]) -> Vec<String> {
    let mut hits = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !skip.contains(&p) {
                    stack.push(p);
                }
            } else if ft.is_file()
                && let Ok(data) = std::fs::read(&p)
            {
                for n in needles {
                    if !n.is_empty() && data.windows(n.len()).any(|w| w == *n) {
                        hits.push(format!(
                            "{} holds {:?}",
                            p.display(),
                            String::from_utf8_lossy(n)
                        ));
                    }
                }
            }
        }
    }
    hits
}

/// SC-001/SC-004: nothing Divider wrote (state, logs, layout, audit, run
/// directories, the vault and its backups, session folders) holds a value
/// or placeholder.
fn assert_no_secrets(ctx: &Ctx, needles: &[&[u8]]) {
    let skip = vec![ctx.home.join(".divider/bin")];
    let mut hits = files_with(&ctx.base, needles, &skip);
    // Files the daemons or sessions put under the shared TMPDIR.
    if let Some(tmp) = std::env::var_os("TMPDIR") {
        let tmp = PathBuf::from(tmp);
        for e in std::fs::read_dir(&tmp).into_iter().flatten().flatten() {
            let p = e.path();
            if p != ctx.base
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().contains("divider"))
            {
                hits.extend(files_with(&p, needles, &[]));
            }
        }
    }
    assert!(hits.is_empty(), "{hits:#?}");
}

async fn client(hosts: &Path) -> Client {
    let mut o = ConnectOptions::new("local");
    o.host_binaries = Some(hosts.to_path_buf());
    Client::connect(o, no_prompts()).await.unwrap()
}

/// Types `cmd` into the session's shell; waits for `marker` to hold text
/// (30 s) and returns it.
async fn run_in(c: &Client, session: &str, cmd: &str, marker: &Path) -> String {
    let _ = std::fs::remove_file(marker);
    c.send_text(SendParams {
        session: session.into(),
        text: cmd.into(),
        force: true,
        timeout_ms: None,
    })
    .await
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(s) = std::fs::read_to_string(marker)
            && s.ends_with('\n')
        {
            return s;
        }
        assert!(
            Instant::now() < deadline,
            "no output from {cmd:?}; screen: {}",
            c.read_session(session, None)
                .await
                .map(|r| r.text)
                .unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The header lines the service saw for requests to `path`.
fn seen_at(seen: &Seen, path: &str) -> Vec<String> {
    let all = seen.lock().unwrap().clone();
    let mut out = Vec::new();
    let mut inside = false;
    for l in all {
        if l.contains(' ') && !l.contains(": ") {
            inside = l.split(' ').nth(1).is_some_and(|p| p.starts_with(path));
            continue;
        }
        if inside {
            out.push(l);
        }
    }
    out
}

fn bearer(seen: &Seen, path: &str) -> Option<String> {
    seen_at(seen, path)
        .into_iter()
        .find_map(|l| l.strip_prefix("authorization: Bearer ").map(str::to_owned))
}

async fn wait_bearer(seen: &Seen, path: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(b) = bearer(seen, path) {
            return b;
        }
        assert!(Instant::now() < deadline, "no request to {path}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn have(tool: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn node_ok() -> bool {
    // `NODE_USE_ENV_PROXY` needs Node 24.5 or later.
    Command::new("node")
        .args(["-e", "const [a,b]=process.versions.node.split('.').map(Number);process.exit(a>24||(a==24&&b>=5)?0:1)"])
        .status()
        .is_ok_and(|s| s.success())
}

fn python_requests_ok() -> bool {
    Command::new("python3")
        .args(["-c", "import requests"])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A project folder (a git repository) under the base.
fn project_dir(ctx: &Ctx, name: &str) -> PathBuf {
    let dir = ctx.base.join(name);
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    dir.canonicalize().unwrap()
}

/// T016, T026, T028, T031, T038, SC-001, SC-002, SC-008, FR-024.
pub async fn cli_and_sessions(ctx: Ctx) {
    let _ = std::fs::remove_dir_all(vault_dir(&ctx));
    let vault = vault_dir(&ctx).join("vault.json");
    let shop = project_dir(&ctx, "shop");
    let other = project_dir(&ctx, "other");
    let (allowed, seen) = pki().serve(IpAddr::from([127, 0, 0, 2])).await;
    let domain = format!("127.0.0.2:{}", allowed.port());

    // No terminal: refused before anything else.
    let out = piped(&ctx, &["vault", "list"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains(NO_TERMINAL));

    // A wrong group: the vault is not created.
    let mut t = pty(&ctx, &["vault", "init"]);
    answer(&mut t, "characters):", PW1);
    answer(&mut t, "again:", PW1);
    let g = groups(&t.wait_text("press Enter"));
    t.send(b"\r");
    confirm_groups(&mut t, &g, true);
    assert_eq!(exit_code(&mut t), 2, "{}", t.screen());
    assert!(!vault.exists());

    let backup = ctx.base.join("vault-backup.json");
    let g = init(&ctx, PW1, Some(&backup));
    assert!(backup.exists());
    let recovery: String = g.concat();

    let shop_s = shop.to_string_lossy().into_owned();
    let other_s = other.to_string_lossy().into_owned();
    with_password(
        &ctx,
        PW1,
        &["vault", "project", "add", PROJECT, "--path", &shop_s],
    );
    with_password(
        &ctx,
        PW1,
        &["vault", "project", "add", OTHER, "--path", &other_s],
    );
    add_key(
        &ctx,
        PW1,
        &[
            "--project",
            PROJECT,
            "--env",
            "OPENAI_API_KEY",
            "--domain",
            &domain,
        ],
        "OpenAI",
        VALUE_A,
        false,
    );
    add_key(
        &ctx,
        PW1,
        &["--project", PROJECT, "--env", "DATABASE_URL", "--env-mode"],
        "Postgres",
        VALUE_ENV,
        true,
    );
    let dotenv = ctx.base.join("import.env");
    std::fs::write(
        &dotenv,
        format!("# tokens\nexport GITHUB_TOKEN=\"{VALUE_IMPORT}\"\n"),
    )
    .unwrap();
    let dotenv_s = dotenv.to_string_lossy().into_owned();
    with_password(
        &ctx,
        PW1,
        &["vault", "import", &dotenv_s, "--project", PROJECT, "--yes"],
    );
    std::fs::remove_file(&dotenv).unwrap();
    with_password(
        &ctx,
        PW1,
        &[
            "vault",
            "edit",
            "GITHUB_TOKEN",
            "--project",
            PROJECT,
            "--move-to",
            OTHER,
        ],
    );
    let list = with_password(&ctx, PW1, &["vault", "list"]);
    assert!(
        list.contains("OpenAI") && list.contains("GITHUB_TOKEN"),
        "{list}"
    );
    let env_rows: Vec<&str> = list.lines().filter(|l| l.contains(" env ")).collect();
    assert!(!env_rows.is_empty(), "{list}");
    for row in env_rows {
        assert!(row.contains(ENV_LABEL), "{row}");
    }
    assert!(
        list.lines()
            .any(|l| l.contains("GITHUB_TOKEN") && l.contains(OTHER)),
        "moved: {list}"
    );

    // Wrong password.
    let mut t = pty(&ctx, &["vault", "list"]);
    answer(&mut t, "Vault password:", "not-the-password");
    assert_eq!(exit_code(&mut t), 2);
    assert!(t.screen().contains("wrong password"));

    // passwd, then the new password works.
    let mut t = pty(&ctx, &["vault", "passwd"]);
    answer(&mut t, "Vault password:", PW1);
    answer(&mut t, "characters):", PW2);
    answer(&mut t, "again:", PW2);
    ok(&mut t);
    assert!(with_password(&ctx, PW2, &["vault", "list"]).contains("OpenAI"));

    // Forgotten password: the recovery key sets a new one; nothing lost.
    let mut t = pty(&ctx, &["vault", "recover"]);
    answer(&mut t, "Recovery key:", &recovery.to_lowercase());
    answer(&mut t, "characters):", PW3);
    answer(&mut t, "again:", PW3);
    ok(&mut t);
    let list = with_password(&ctx, PW3, &["vault", "list"]);
    assert!(
        list.contains("OpenAI") && list.contains("Postgres") && list.contains("GITHUB_TOKEN"),
        "{list}"
    );

    // One client audit entry per command (init also records its backup).
    assert_eq!(
        audit_events(&ctx),
        [
            "create",
            "backup",
            "add",
            "add",
            "add",
            "add",
            "import",
            "edit",
            "unlock",
            "unlock_failed",
            "password",
            "unlock",
            "recovered",
            "unlock",
        ]
    );

    // The vault file and its copies reveal nothing.
    let needles: Vec<&[u8]> = vec![
        VALUE_A.as_bytes(),
        VALUE_ENV.as_bytes(),
        VALUE_IMPORT.as_bytes(),
        b"OpenAI",
        b"Postgres",
        b"OPENAI_API_KEY",
        b"DATABASE_URL",
        b"GITHUB_TOKEN",
        PROJECT.as_bytes(),
        OTHER.as_bytes(),
        b"127.0.0.2",
        shop_s.as_bytes(),
        recovery.as_bytes(),
    ];
    for f in [
        vault.clone(),
        vault.with_file_name("vault.json.bak"),
        backup.clone(),
    ] {
        if let Ok(data) = std::fs::read(&f) {
            for n in &needles {
                assert!(
                    !data.windows(n.len()).any(|w| w == *n),
                    "{} holds {:?}",
                    f.display(),
                    String::from_utf8_lossy(n)
                );
            }
        }
    }
    let log = std::fs::read(vault.with_file_name("vault-audit.jsonl")).unwrap();
    for n in [
        VALUE_A.as_bytes(),
        VALUE_ENV.as_bytes(),
        recovery.as_bytes(),
    ] {
        assert!(!log.windows(n.len()).any(|w| w == n));
    }

    // --key: an unknown key and a missing terminal are refused (exit 2).
    let mut t = pty(
        &ctx,
        &[
            "new", "--host", "local", "--cwd", &shop_s, "--key", "Nope", "-d", "--", "sh",
        ],
    );
    answer(&mut t, "Vault password:", PW3);
    assert_eq!(exit_code(&mut t), 2, "{}", t.screen());
    assert!(t.screen().contains("Nope"));
    let out = piped(
        &ctx,
        &[
            "new", "--host", "local", "--cwd", &shop_s, "--key", "OpenAI", "-d", "--", "sh",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");

    // A session with a hidden and an env key; the creating CLI then exits.
    let mut t = pty(
        &ctx,
        &[
            "new", "--host", "local", "--cwd", &shop_s, "--key", "OpenAI", "--key", "Postgres",
            "--name", "k1", "-d", "--", "sh",
        ],
    );
    answer(&mut t, "Vault password:", PW3);
    let screen = ok(&mut t);
    assert!(
        screen.contains(&format!("Postgres: {ENV_LABEL}")),
        "{screen}"
    );
    assert!(screen.contains("k1 (id"), "{screen}");

    // FR-024: another connection drives the session; the hidden key works.
    let c = client(&ctx.hosts).await;
    let info = c
        .list_sessions()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.name == "k1")
        .unwrap();
    assert_eq!(info.keys.len(), 2);
    assert!(
        info.keys
            .iter()
            .any(|k| k.name == "Postgres" && k.mode == GrantMode::Env)
    );
    let out_dir = ctx.base.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let f = |n: &str| out_dir.join(n);
    let probe = run_in(
        &c,
        "k1",
        &format!(
            "{{ printenv OPENAI_API_KEY | od -An -tx1 | tr -d ' \\n'; echo; printenv DATABASE_URL | od -An -tx1 | tr -d ' \\n'; echo; echo \"$HTTPS_PROXY\"; }} > {}",
            f("env").display()
        ),
        &f("env"),
    )
    .await;
    let mut lines = probe.lines();
    let placeholder = unhex(lines.next().unwrap());
    let placeholder = String::from_utf8(placeholder).unwrap();
    let placeholder = placeholder.trim_end().to_owned();
    assert!(!placeholder.is_empty() && placeholder != VALUE_A);
    assert_eq!(placeholder.len(), VALUE_A.len());
    assert!(placeholder.starts_with("sk-"), "the prefix rule");
    assert_eq!(
        lines.next().unwrap(),
        hex(format!("{VALUE_ENV}\n").as_bytes()),
        "env mode: the real value"
    );
    assert!(lines.next().unwrap().starts_with("http://127.0.0.1:"));

    // SC-002: the common clients reach the service with the real value.
    let url = format!("https://{domain}");
    let mut ran = Vec::new();
    let mut skipped = Vec::new();
    run_in(
        &c,
        "k1",
        &format!(
            "curl -sS -o /dev/null -w '%{{http_code}}\\n' -H \"Authorization: Bearer $OPENAI_API_KEY\" {url}/curl > {} 2>&1",
            f("curl").display()
        ),
        &f("curl"),
    )
    .await;
    assert_eq!(wait_bearer(&seen, "/curl").await, VALUE_A);
    ran.push("curl");
    if have("python3") && python_requests_ok() {
        run_in(
            &c,
            "k1",
            &format!(
                "python3 -c 'import os,requests; print(requests.get(\"{url}/python\", headers={{\"Authorization\": \"Bearer \" + os.environ[\"OPENAI_API_KEY\"]}}).status_code)' > {} 2>&1",
                f("python").display()
            ),
            &f("python"),
        )
        .await;
        assert_eq!(wait_bearer(&seen, "/python").await, VALUE_A);
        ran.push("python3+requests");
    } else {
        skipped.push("python3+requests");
    }
    if have("node") && node_ok() {
        run_in(
            &c,
            "k1",
            &format!(
                "node -e 'fetch(\"{url}/node\",{{headers:{{authorization:\"Bearer \"+process.env.OPENAI_API_KEY}}}}).then(r=>console.log(r.status),e=>console.log(String(e.cause||e)))' > {} 2>&1",
                f("node").display()
            ),
            &f("node"),
        )
        .await;
        assert_eq!(wait_bearer(&seen, "/node").await, VALUE_A);
        ran.push("node fetch");
    } else {
        skipped.push("node>=24.5");
    }
    if have("git") {
        run_in(
            &c,
            "k1",
            &format!(
                "git -c http.extraHeader=\"Authorization: Bearer $OPENAI_API_KEY\" ls-remote {url}/repo.git > /dev/null 2>&1; echo $? > {}",
                f("git").display()
            ),
            &f("git"),
        )
        .await;
        assert_eq!(wait_bearer(&seen, "/repo.git").await, VALUE_A);
        ran.push("git ls-remote");
    } else {
        skipped.push("git");
    }
    println!("    SC-002 clients: ran {ran:?}, skipped {skipped:?}");

    // T031: labels in `divider list` and `vault grants`.
    let mut t = pty(&ctx, &["list", "--host", "local"]);
    let screen = ok(&mut t);
    assert!(
        screen.contains(&format!("Postgres (env — {ENV_LABEL})")),
        "{screen}"
    );
    let mut t = pty(&ctx, &["vault", "grants", "--host", "local"]);
    let screen = ok(&mut t);
    let rows: Vec<&str> = screen.lines().filter(|l| l.contains("Postgres")).collect();
    assert!(
        !rows.is_empty() && rows.iter().all(|l| l.contains(ENV_LABEL)),
        "{screen}"
    );
    let grants = json(&piped(&ctx, &["vault", "grants", "--host", "local", "k1"]));
    let openai = grants
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "OpenAI")
        .unwrap();
    assert!(openai["uses"].as_u64().unwrap() >= 1);

    // SC-008: revoke → the next request carries the placeholder.
    let out = piped(
        &ctx,
        &["vault", "revoke", "--host", "local", "k1", "OpenAI"],
    );
    assert!(out.status.success(), "{out:?}");
    run_in(
        &c,
        "k1",
        &format!(
            "curl -sS -o /dev/null -w '%{{http_code}}\\n' -H \"Authorization: Bearer $OPENAI_API_KEY\" {url}/after > {} 2>&1",
            f("after").display()
        ),
        &f("after"),
    )
    .await;
    assert_eq!(wait_bearer(&seen, "/after").await, placeholder);
    let out = piped(
        &ctx,
        &["vault", "revoke", "--host", "local", "k1", "Postgres"],
    );
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("Postgres was in env mode: its value is already inside the session"),
        "{out:?}"
    );

    // The host audit log: grants, uses, revocations, never a value.
    let out = piped(
        &ctx,
        &["vault", "audit", "--host", "local", "--limit", "200"],
    );
    let events: Vec<String> = json(&out)
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap().to_owned())
        .collect();
    for want in ["grant", "use", "revoke"] {
        assert!(events.iter().any(|e| e == want), "{events:?}");
    }
    for n in [VALUE_A, VALUE_ENV, placeholder.as_str()] {
        assert!(!String::from_utf8_lossy(&out.stdout).contains(n));
    }
    assert!(
        audit_events(&ctx)
            .iter()
            .filter(|e| *e == "grant_sent")
            .count()
            >= 2
    );

    c.kill_session("k1").await.unwrap();
    assert_no_secrets(
        &ctx,
        &[
            VALUE_A.as_bytes(),
            VALUE_ENV.as_bytes(),
            VALUE_IMPORT.as_bytes(),
            placeholder.as_bytes(),
        ],
    );
}

/// T035/T036 (SC-004): a handover refused while keys are live and the
/// target build lacks `vault`; then a real exec handover: same program
/// pids, same placeholders and proxy port, counters kept, a tunnelled
/// download across it arrives complete, the hidden key still works.
pub async fn handover(ctx: Ctx) {
    let _ = std::fs::remove_dir_all(vault_dir(&ctx));
    let shop = project_dir(&ctx, "shop2");
    let shop_s = shop.to_string_lossy().into_owned();
    let (allowed, seen) = pki().serve(IpAddr::from([127, 0, 0, 2])).await;
    let (tunnelled, _) = pki().serve(IpAddr::from([127, 0, 0, 3])).await;
    let domain = format!("127.0.0.2:{}", allowed.port());
    init(&ctx, PW1, None);
    with_password(
        &ctx,
        PW1,
        &["vault", "project", "add", PROJECT, "--path", &shop_s],
    );
    add_key(
        &ctx,
        PW1,
        &[
            "--project",
            PROJECT,
            "--env",
            "OPENAI_API_KEY",
            "--domain",
            &domain,
        ],
        "OpenAI",
        VALUE_A,
        false,
    );
    let mut t = pty(
        &ctx,
        &[
            "new", "--host", "local", "--cwd", &shop_s, "--key", "OpenAI", "--name", "k2", "-d",
            "--", "sh",
        ],
    );
    answer(&mut t, "Vault password:", PW1);
    ok(&mut t);

    let old = client(&ctx.hosts).await;
    let daemon = old.info().pid;
    let out_dir = ctx.base.join("out2");
    std::fs::create_dir_all(&out_dir).unwrap();
    let f = |n: &str| out_dir.join(n);
    let url = format!("https://{domain}");
    let probe =
        "{ printenv OPENAI_API_KEY | od -An -tx1 | tr -d ' \\n'; echo; echo \"$HTTPS_PROXY\"; }";
    let before = run_in(
        &old,
        "k2",
        &format!("{probe} > {}", f("env1").display()),
        &f("env1"),
    )
    .await;
    let placeholder = String::from_utf8(unhex(before.lines().next().unwrap())).unwrap();
    let placeholder = placeholder.trim_end().to_owned();
    let curl = |path: &str, out: &Path| {
        format!(
            "curl -sS -o /dev/null -w '%{{http_code}}\\n' -H \"Authorization: Bearer $OPENAI_API_KEY\" {url}{path} > {} 2>&1",
            out.display()
        )
    };
    run_in(&old, "k2", &curl("/before", &f("before")), &f("before")).await;
    assert_eq!(wait_bearer(&seen, "/before").await, VALUE_A);
    let socket = super::agent_suite::socket(&ctx.home);

    // T036: a build without `vault` is refused while a grant is live.
    let instance = old.info().instance.clone();
    let version = instance.rsplit_once('-').unwrap().0.to_owned();
    let fake = format!("{version}-00000000000000ff");
    let fake_dir = ctx.home.join(".divider/bin").join(&fake);
    std::fs::create_dir_all(&fake_dir).unwrap();
    let fake_exe = fake_dir.join("divider");
    std::os::unix::fs::symlink(divider_bin(), &fake_exe).unwrap();
    let refused = tokio::task::spawn_blocking({
        let socket = socket.clone();
        let fake = fake.clone();
        let exe = fake_exe.to_string_lossy().into_owned();
        move || {
            use divider_proto::rpc::{HandoverParams, HelloParams, method};
            let mut s = divider_core::ipc::connect_blocking(&socket, Some(Duration::from_secs(10)))
                .unwrap();
            let hello = HelloParams {
                protocol: divider_proto::PROTOCOL_VERSION,
                client_version: "test".into(),
                capabilities: vec!["handover".into()],
            };
            divider_core::ipc::call(&mut s, 1, method::HELLO, hello).unwrap();
            let p = HandoverParams {
                exe,
                instance: fake,
                capabilities: vec!["streams".into(), "handover".into(), "instances".into()],
            };
            divider_core::ipc::call(&mut s, 2, method::DAEMON_HANDOVER, p)
        }
    })
    .await
    .unwrap();
    let err = refused.expect_err("refused");
    assert!(err.contains("keys are in use"), "{err}");
    std::fs::remove_dir_all(&fake_dir).unwrap();
    run_in(&old, "k2", &curl("/refused", &f("refused")), &f("refused")).await;
    assert_eq!(wait_bearer(&seen, "/refused").await, VALUE_A, "keys stayed");
    assert_eq!(old.info().pid, daemon);

    // A tunnelled download runs across the handover.
    let programs = children_of(daemon);
    let download = f("download");
    let _ = std::fs::remove_file(f("dl-done"));
    old.send_text(SendParams {
        session: "k2".into(),
        text: format!(
            "curl -sS https://127.0.0.3:{}/slow -o {}; echo dl-$? > {}",
            tunnelled.port(),
            download.display(),
            f("dl-done").display()
        ),
        force: true,
        timeout_ms: None,
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let uses_before = old
        .vault_grants(Some("k2"))
        .await
        .unwrap()
        .iter()
        .map(|r| r.uses)
        .sum::<u64>();
    let keys_before = old.list_sessions().await.unwrap()[0].keys.clone();

    let new = client(&second_build(&ctx.base, "vault-b2")).await;
    assert_eq!(new.info().pid, daemon, "the same process, now build 2");
    assert_ne!(new.info().instance, instance);
    assert_eq!(children_of(daemon), programs, "program pids unchanged");
    let k2 = new
        .list_sessions()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.name == "k2")
        .unwrap();
    assert_eq!(k2.keys, keys_before, "SessionInfo.keys kept");
    let uses_after: u64 = new
        .vault_grants(Some("k2"))
        .await
        .unwrap()
        .iter()
        .map(|r| r.uses)
        .sum();
    assert_eq!(uses_after, uses_before, "counters kept");

    let after = run_in(
        &new,
        "k2",
        &format!("{probe} > {}", f("env2").display()),
        &f("env2"),
    )
    .await;
    assert_eq!(after, before, "same placeholder and proxy port");
    run_in(&new, "k2", &curl("/handed", &f("handed")), &f("handed")).await;
    assert_eq!(
        wait_bearer(&seen, "/handed").await,
        VALUE_A,
        "the proxy keeps working"
    );

    let deadline = Instant::now() + Duration::from_secs(30);
    while std::fs::read_to_string(f("dl-done")).is_err() {
        assert!(Instant::now() < deadline, "download");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        std::fs::read_to_string(f("dl-done")).unwrap().trim(),
        "dl-0"
    );
    let data = std::fs::read(&download).unwrap();
    assert_eq!(data.len(), SLOW_LEN);
    assert!(
        data.iter().enumerate().all(|(i, b)| *b == slow_byte(i)),
        "in order"
    );
    let audit = new.vault_audit(Some(500), None).await.unwrap();
    assert!(audit.iter().any(|e| e.event == AuditEvent::Handover));
    assert!(audit.iter().any(|e| e.event == AuditEvent::Veto));

    new.kill_session("k2").await.unwrap();
    assert_no_secrets(&ctx, &[VALUE_A.as_bytes(), placeholder.as_bytes()]);
}
