//! End to end through a throwaway sshd: bootstrap, daemon lifetime,
//! reconnect, reattach exactness, flow control, prompts and the CLI.
#![cfg(unix)]

mod sshd;

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_client::{
    AttachEvent, Attachment, Client, ConnectionState, CreateParams, Error, PromptKind, SessionState,
};
use divider_core::testkit::{Rng, Workload, assert_same, state, workload};
use divider_core::vt::new_terminal;
use ghostty_vt::Terminal;
use sshd::{Home, Sshd, answering, daemon_pids, divider_bin, kill_tree, no_prompts, rss_kib};

const COLS: u16 = 80;
const ROWS: u16 = 24;

async fn connect(sshd: &Sshd, home: &Home) -> Client {
    Client::connect(sshd.options(home), no_prompts())
        .await
        .expect("connect")
}

fn installed(home: &Home) -> Vec<String> {
    std::fs::read_dir(home.dir.join(".divider/bin"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

async fn create(client: &Client, name: &str, command: &[&str]) -> divider_client::SessionInfo {
    client
        .create_session(CreateParams {
            name: Some(name.into()),
            command: command.iter().map(|s| s.to_string()).collect(),
            cwd: None,
            cols: COLS,
            rows: ROWS,
        })
        .await
        .expect("create session")
}

/// Waits for the client to report `Connected` after a drop.
async fn reconnected(client: &Client) {
    let mut state = client.state();
    let deadline = Duration::from_secs(30);
    tokio::time::timeout(deadline, async {
        state
            .wait_for(|s| matches!(s, ConnectionState::Reconnecting { .. }))
            .await
            .unwrap();
        state
            .wait_for(|s| *s == ConnectionState::Connected)
            .await
            .unwrap();
    })
    .await
    .expect("reconnected within 30 s");
}

/// A client-side emulator following an attachment, checking contiguity.
struct Screen {
    term: Terminal,
    next: Option<u64>,
    snapshots: usize,
}

impl Screen {
    fn new() -> Screen {
        Screen {
            term: new_terminal(COLS, ROWS).unwrap(),
            next: None,
            snapshots: 0,
        }
    }

    fn apply(&mut self, event: &AttachEvent) {
        match event {
            AttachEvent::Snapshot { seq, bytes } => {
                self.term = new_terminal(COLS, ROWS).unwrap();
                self.term.vt_write(bytes);
                self.next = Some(*seq);
                self.snapshots += 1;
            }
            AttachEvent::Output { seq, bytes } => {
                assert_eq!(Some(*seq), self.next, "gap or duplicate in output");
                self.term.vt_write(bytes);
                self.next = Some(seq + bytes.len() as u64);
            }
            _ => {}
        }
    }

    /// Applies events until the stream reaches `end`.
    async fn follow_to(&mut self, att: &mut Attachment, end: u64) {
        while self.next.is_none_or(|n| n < end) {
            let event = tokio::time::timeout(Duration::from_secs(30), att.next())
                .await
                .expect("output within 30 s")
                .expect("attachment open");
            self.apply(&event);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn fresh_install_then_no_transfer() {
    let mut sshd = Sshd::start();
    let home = sshd.home("fresh", &[], "", true);
    let started = Instant::now();
    let first = connect(&sshd, &home).await;
    let report = first.connect_report().unwrap();
    assert!(report.transferred, "first connect installs");
    assert_eq!(report.platform, "linux-aarch64");
    assert_eq!(installed(&home), vec![report.install_id.clone()]);
    println!("first connect with install: {:?}", started.elapsed());
    first.close().await;

    let started = Instant::now();
    let second = connect(&sshd, &home).await;
    let took = started.elapsed();
    assert!(
        !second.connect_report().unwrap().transferred,
        "no re-transfer"
    );
    assert_eq!(installed(&home).len(), 1);
    // SC-004 (localhost): installed host opens within 2 s. Debug builds
    // hash the (unoptimised, 30 MB) host binary slowly, so only release
    // builds assert it; the time is printed either way.
    if !cfg!(debug_assertions) {
        assert!(took < Duration::from_secs(2), "connect took {took:?}");
    }
    println!("connect with the binary installed: {took:?}");
    assert_eq!(second.info().instance, report.install_id);
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupted_transfer_recovers() {
    let mut sshd = Sshd::start();
    let home = sshd.home("cut", &[], "", true);
    // Drive the bootstrap by hand and drop the connection mid-transfer.
    let mut ssh = Command::new("ssh")
        .arg("-F")
        .arg(&sshd.ssh_config)
        .args(["-T", "--", &home.alias, "sh", "-s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = ssh.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(ssh.stdout.take().unwrap());
    stdin
        .write_all(divider_client::bootstrap::SCRIPT.as_bytes())
        .unwrap();
    let mut line = String::new();
    use std::io::BufRead;
    stdout.read_line(&mut line).unwrap();
    assert!(line.starts_with("DIVIDER1 HELLO Linux"), "{line}");
    stdin.write_all(b"0.0.1-cut 1000000 0000\n").unwrap();
    line.clear();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "DIVIDER1 SEND");
    stdin.write_all(&[7u8; 400_000]).unwrap();
    stdin.flush().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    ssh.kill().unwrap();
    let _ = ssh.wait();
    // The host side notices the dropped connection and cleans up.
    let bin = home.dir.join(".divider/bin");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left: Vec<_> = std::fs::read_dir(&bin)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        if left.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "partial install left behind: {left:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // A normal connect then installs cleanly.
    let client = connect(&sshd, &home).await;
    assert!(client.connect_report().unwrap().transferred);
    assert_eq!(installed(&home).len(), 1);
}

async fn concurrent_trial(sshd: &mut Sshd, n: usize) {
    let home = sshd.home(&format!("race{n}"), &[], "", true);
    let (a, b, c) = tokio::join!(
        connect(sshd, &home),
        connect(sshd, &home),
        connect(sshd, &home)
    );
    assert_eq!(installed(&home).len(), 1, "one installation");
    let pid = a.info().pid;
    assert!(b.info().pid == pid && c.info().pid == pid, "one daemon");
    assert_eq!(daemon_pids(&home.dir), vec![pid as i32]);
    // Free the disk now (each home holds a copy of the binary).
    drop((a, b, c));
    kill_tree(pid as i32);
    let _ = std::fs::remove_dir_all(home.dir.join(".divider"));
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_first_connects_make_one_install_and_one_daemon() {
    let mut sshd = Sshd::start();
    for n in 0..3 {
        concurrent_trial(&mut sshd, n).await;
    }
}

/// SC-009: 20 trials.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn concurrent_first_connects_twenty_trials() {
    let mut sshd = Sshd::start();
    for n in 0..20 {
        concurrent_trial(&mut sshd, n).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_ssh_keeps_the_session_and_the_client_resumes() {
    let mut sshd = Sshd::start();
    let home = sshd.home("survive", &[], "", true);
    let client = connect(&sshd, &home).await;
    let pid_before = client.info().pid;
    let info = create(
        &client,
        "counter",
        &[
            "sh",
            "-c",
            "i=0; while :; do i=$((i+1)); echo $i; sleep 0.02; done",
        ],
    )
    .await;
    let mut att = client.attach("counter", COLS, ROWS).await.unwrap();
    let mut screen = Screen::new();
    for _ in 0..3 {
        // Some output, then the connection dies.
        let until = tokio::time::Instant::now() + Duration::from_millis(300);
        while let Ok(Some(ev)) = tokio::time::timeout_at(until, att.next()).await {
            screen.apply(&ev);
        }
        sshd.kill_ssh(&home);
        reconnected(&client).await;
    }
    let sessions = client.list_sessions().await.unwrap();
    assert_eq!(sessions[0].id, info.id);
    assert_eq!(sessions[0].state, SessionState::Running);
    assert_eq!(
        client.info().pid,
        pid_before,
        "same daemon after reconnects"
    );
    // Output continued exactly across the drops.
    let end = client.list_sessions().await.unwrap()[0].seq;
    screen.follow_to(&mut att, end).await;
    client.kill_session("counter").await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn killed_daemon_reports_lost_sessions() {
    let mut sshd = Sshd::start();
    let home = sshd.home("lost", &[], "", true);
    let client = connect(&sshd, &home).await;
    create(&client, "a", &["sleep", "600"]).await;
    create(&client, "b", &["sleep", "600"]).await;
    let pid = client.info().pid as i32;
    client.close().await;
    kill_tree(pid);
    let client = connect(&sshd, &home).await;
    assert_ne!(client.info().pid as i32, pid);
    assert_eq!(client.info().lost_sessions, 2);
    assert!(client.list_sessions().await.unwrap().is_empty());
}

/// Reattach exactness through ssh: a workload streams into a session while
/// the connection is killed at random points (and sometimes the client
/// re-attaches from scratch); the final screen and history must equal a
/// reference emulator fed the whole workload, with no gap or duplicate.
async fn reattach_through_ssh(cycles: usize, seed: u64) {
    let mut sshd = Sshd::start();
    let home = sshd.home(&format!("exact{seed}"), &[], "", true);
    let client = connect(&sshd, &home).await;
    let mut rng = Rng::new(seed);
    let kind = Workload::ALL[seed as usize % 3];
    let data = workload(kind, seed, 300 + 40 * cycles as u64, COLS, ROWS);
    let mut reference = new_terminal(COLS, ROWS).unwrap();
    reference.vt_write(&data);

    let fifo = home.dir.join("w.fifo");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let cmd = format!("stty raw -echo; exec cat {}", fifo.display());
    create(&client, "w", &["sh", "-c", &cmd]).await;
    let mut att = client.attach("w", COLS, ROWS).await.unwrap();
    let mut screen = Screen::new();

    // The writer paces the workload over the whole test.
    let chunks = cycles * 8 + 8;
    let chunk = data.len().div_ceil(chunks);
    let writer_data = data.clone();
    let writer = std::thread::spawn(move || {
        let mut f = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
        for c in writer_data.chunks(chunk) {
            f.write_all(c).unwrap();
            std::thread::sleep(Duration::from_millis(60));
        }
    });

    for cycle in 0..cycles {
        let until = tokio::time::Instant::now() + Duration::from_millis(50 + rng.below(250));
        while let Ok(Some(ev)) = tokio::time::timeout_at(until, att.next()).await {
            screen.apply(&ev);
        }
        if cycle % 4 == 3 {
            // A new attachment starts from a snapshot.
            drop(att);
            att = client.attach("w", COLS, ROWS).await.unwrap();
        } else {
            sshd.kill_ssh(&home);
            reconnected(&client).await;
        }
    }
    writer.join().unwrap();
    screen.follow_to(&mut att, data.len() as u64).await;
    assert_same(
        &state(&screen.term),
        &state(&reference),
        "reattached client vs reference",
    );
    assert!(
        screen.snapshots > cycles / 4,
        "one snapshot per fresh attachment"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reattach_is_exact_through_ssh() {
    reattach_through_ssh(6, 1).await;
}

/// SC-001: 100 disconnect/reattach cycles over the three workload shapes.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn reattach_is_exact_through_ssh_100_cycles() {
    for seed in 0..3 {
        reattach_through_ssh(34, 10 + seed).await;
    }
}

/// The final `ELAPSED <ms>` line printed by a timed flood.
async fn elapsed_ms(client: &Client, name: &str) -> u64 {
    let mut att = client.attach(name, COLS, ROWS).await.unwrap();
    let mut screen = Screen::new();
    let end = client
        .list_sessions()
        .await
        .unwrap()
        .iter()
        .find(|s| s.name == name)
        .unwrap()
        .seq;
    screen.follow_to(&mut att, end).await;
    let text = state(&screen.term).content.concat();
    let at = text.rfind("ELAPSED ").expect("timing line");
    text[at + 8..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

async fn wait_exited(client: &Client, name: &str) {
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let s = client.list_sessions().await.unwrap();
            if s.iter()
                .any(|s| s.name == name && s.state == SessionState::Exited)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("program finished");
}

const FLOOD: &str = "sleep 0.3; s=$(date +%s%N); head -c 64000000 /dev/zero | tr '\\0' x; \
                     e=$(date +%s%N); printf '\\r\\nELAPSED %d\\r\\n' $(( (e-s)/1000000 ))";

#[tokio::test(flavor = "multi_thread")]
async fn stalled_client_does_not_slow_the_program_and_memory_stays_bounded() {
    let mut sshd = Sshd::start();
    let home = sshd.home("stall", &[], "", true);
    let client = connect(&sshd, &home).await;
    let daemon = client.info().pid as i32;
    let idle = rss_kib(daemon);

    create(&client, "free", &["sh", "-c", FLOOD]).await;
    wait_exited(&client, "free").await;
    let free = elapsed_ms(&client, "free").await;

    create(&client, "stalled", &["sh", "-c", FLOOD]).await;
    // Attached but never read: the client stalls for the whole flood.
    let mut stalled = client.attach("stalled", COLS, ROWS).await.unwrap();
    wait_exited(&client, "stalled").await;
    let with_stall = elapsed_ms(&client, "stalled").await;
    let rss = rss_kib(daemon);
    println!(
        "64 MB flood: {free} ms unattached, {with_stall} ms with a stalled client; daemon RSS {idle} KiB idle, {rss} KiB after"
    );
    // SC-006 asks < 10 %; timing on a shared VPS is noisy, so the automated
    // bound is loose and the measured numbers are reported above.
    assert!(
        with_stall <= free * 3 / 2 + 300,
        "stalled client slowed the program: {free} vs {with_stall} ms"
    );
    // FR-009 / SC-008: two flooded sessions stay within 32 MiB each.
    assert!(
        rss <= idle + 2 * 32 * 1024 + 8 * 1024,
        "daemon RSS {rss} KiB (idle {idle} KiB)"
    );
    assert!(idle < 30 * 1024, "idle daemon RSS {idle} KiB");

    // The stalled client catches up (by snapshot: it fell out of the ring).
    let end = client
        .list_sessions()
        .await
        .unwrap()
        .iter()
        .find(|s| s.name == "stalled")
        .unwrap()
        .seq;
    let mut screen = Screen::new();
    screen.follow_to(&mut stalled, end).await;
    assert!(screen.snapshots >= 2, "caught up by snapshot");
    assert!(state(&screen.term).content.concat().contains("ELAPSED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn prompts_host_key_and_passphrase_once_per_client() {
    let mut sshd = Sshd::start();
    let home = sshd.home("auth", &[], "s3cret", false);
    let (prompter, seen) = answering(vec![
        (PromptKind::HostKey, "yes"),
        (PromptKind::Password, "s3cret"),
    ]);
    let client = Client::connect(sshd.options(&home), prompter)
        .await
        .expect("connect");
    let kinds = |seen: &Arc<Mutex<Vec<divider_client::Prompt>>>| -> Vec<PromptKind> {
        seen.lock().unwrap().iter().map(|p| p.kind).collect()
    };
    assert_eq!(
        kinds(&seen),
        vec![PromptKind::HostKey, PromptKind::Password]
    );
    assert!(seen.lock().unwrap()[0].text.contains("fingerprint"));
    // A reconnect asks nothing: the host is known, the passphrase cached.
    sshd.kill_ssh(&home);
    reconnected(&client).await;
    assert_eq!(kinds(&seen).len(), 2);

    // A refused host key stops before anything is sent.
    let other = sshd.home("refuse", &[], "", false);
    let (prompter, _) = answering(vec![(PromptKind::HostKey, "no")]);
    let err = Client::connect(sshd.options(&other), prompter)
        .await
        .err()
        .expect("refused");
    assert!(matches!(err, Error::Ssh(_)), "{err}");
    assert!(installed(&other).is_empty());
}

fn fake_bin(sshd: &Sshd, name: &str, scripts: &[(&str, &str)]) -> String {
    let dir = sshd.dir.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    for (tool, body) in scripts {
        let path = dir.join(tool);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    format!("{}:/usr/bin:/bin", dir.display())
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_alive_offer_and_unsupported_platform() {
    let mut sshd = Sshd::start();
    let loginctl = r#"case "$1" in
  show-session) echo KillUserProcesses=yes ;;
  show-user) echo Linger=no ;;
  enable-linger) echo "$2" >> "$HOME/linger-enabled" ;;
esac"#;
    let path = fake_bin(&sshd, "kup", &[("loginctl", loginctl)]);
    let yes = sshd.home("kupyes", &[("PATH", &path)], "", true);
    let (prompter, seen) = answering(vec![(PromptKind::EnableLinger, "yes")]);
    let client = Client::connect(sshd.options(&yes), prompter).await.unwrap();
    let report = client.connect_report().unwrap();
    assert!(report.kills_at_logout && report.linger_enabled);
    assert!(
        yes.dir.join("linger-enabled").exists(),
        "loginctl enable-linger ran"
    );
    assert_eq!(seen.lock().unwrap().len(), 1);

    let no = sshd.home("kupno", &[("PATH", &path)], "", true);
    let (prompter, _) = answering(vec![(PromptKind::EnableLinger, "no")]);
    let client = Client::connect(sshd.options(&no), prompter).await.unwrap();
    assert!(!client.connect_report().unwrap().linger_enabled);
    assert!(!no.dir.join("linger-enabled").exists(), "consent respected");

    let path = fake_bin(
        &sshd,
        "sun",
        &[("uname", r#"[ "$1" = -s ] && echo SunOS || echo sparc"#)],
    );
    let sun = sshd.home("sun", &[("PATH", &path)], "", true);
    let err = Client::connect(sshd.options(&sun), no_prompts())
        .await
        .err()
        .unwrap();
    assert!(err.to_string().contains("SunOS sparc"), "{err}");
}

fn cli(sshd: &Sshd, args: &[&str]) -> String {
    let out = Command::new(divider_bin())
        .arg("-F")
        .arg(&sshd.ssh_config)
        .arg("--host-binaries")
        .arg(sshd.dir.join("hosts"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "divider {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

type PtyChild = Box<dyn portable_pty::Child + Send + Sync>;
type Captured = Arc<Mutex<Vec<u8>>>;

/// Runs `divider attach` in a PTY and returns (keyboard, captured output, child).
fn attach_in_pty(
    sshd: &Sshd,
    alias: &str,
    session: &str,
) -> (Box<dyn Write + Send>, Captured, PtyChild) {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    let pty = native_pty_system()
        .openpty(PtySize {
            rows: ROWS,
            cols: COLS,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut cmd = CommandBuilder::new(divider_bin());
    cmd.arg("-F");
    cmd.arg(&sshd.ssh_config);
    cmd.arg("--host-binaries");
    cmd.arg(sshd.dir.join("hosts"));
    cmd.args(["attach", alias, session]);
    let child = pty.slave.spawn_command(cmd).unwrap();
    drop(pty.slave);
    let mut reader = pty.master.try_clone_reader().unwrap();
    let out = Arc::new(Mutex::new(Vec::new()));
    let sink = out.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            sink.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    let writer = pty.master.take_writer().unwrap();
    // The PTY must outlive the test's use of it; the process exits soon.
    std::mem::forget(pty.master);
    (writer, out, child)
}

fn wait_output(out: &Captured, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if String::from_utf8_lossy(&out.lock().unwrap()).contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no {needle:?} in output: {}",
            String::from_utf8_lossy(&out.lock().unwrap()).escape_debug()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_child(child: &mut PtyChild) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.success();
        }
        assert!(Instant::now() < deadline, "divider attach did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn cli_manages_sessions_and_the_detach_key() {
    let mut sshd = Sshd::start();
    let home = sshd.home("cli", &[], "", true);
    let a = &home.alias;
    assert!(cli(&sshd, &["connect", a]).contains("installed"));
    cli(
        &sshd,
        &["new", a, "--name", "one", "-d", "--", "sleep", "600"],
    );
    cli(&sshd, &["new", a, "--name", "two", "-d", "--", "cat"]);
    cli(
        &sshd,
        &["new", a, "--name", "three", "-d", "--", "sleep", "600"],
    );
    let list = cli(&sshd, &["list", a]);
    for name in ["one", "two", "three", "running", "sleep 600"] {
        assert!(list.contains(name), "{list}");
    }
    cli(&sshd, &["kill", a, "one"]);
    cli(&sshd, &["rename", a, "three", "renamed"]);
    let list = cli(&sshd, &["list", a]);
    assert!(!list.contains("one ") && list.contains("renamed"), "{list}");

    // Typing reaches the program unchanged; Ctrl+\ twice sends one Ctrl+\
    // (SIGQUIT for `cat` on a cooked terminal), which ends it.
    let (mut keys, out, mut child) = attach_in_pty(&sshd, a, "two");
    wait_output(&out, "\x1bc");
    keys.write_all(b"hello divider\r").unwrap();
    wait_output(&out, "hello divider\r\nhello divider");
    keys.write_all(b"\x1c\x1c").unwrap();
    wait_output(&out, "[program exited");
    assert!(wait_child(&mut child));
    assert!(cli(&sshd, &["list", a]).contains("exited"));

    // A single Ctrl+\ detaches; the program keeps running.
    let (mut keys, out, mut child) = attach_in_pty(&sshd, a, "renamed");
    wait_output(&out, "\x1bc"); // the snapshot arrived: attached, raw mode on
    keys.write_all(b"\x1c").unwrap();
    wait_output(&out, "[detached]");
    assert!(wait_child(&mut child));
    let list = cli(&sshd, &["list", a]);
    assert!(
        list.lines()
            .any(|l| l.contains("renamed") && l.contains("running")),
        "{list}"
    );

    // `divider detach` detaches other clients.
    let (_keys, out, mut child) = attach_in_pty(&sshd, a, "renamed");
    wait_output(&out, "\x1bc");
    cli(&sshd, &["detach", a, "renamed"]);
    wait_output(&out, "[detached by another client]");
    assert!(wait_child(&mut child));
}
