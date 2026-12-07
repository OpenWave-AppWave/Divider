//! End to end through a throwaway sshd: bootstrap, daemon lifetime,
//! reconnect, reattach exactness, flow control, prompts and the CLI.
#![cfg(unix)]

mod common;
mod handover;
mod sshd;
mod v2;

// The fake language server of the spec 016 tests (runs instead of the tests).
divider_core::fake_lsp_hook!();

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{COLS, ROWS, Screen, create, next_status, reconnected};
use divider_client::{
    AgentState, AttachEvent, Attachment, BlockedKind, Client, CreateOptions, CreateParams, Error,
    PromptKind, SessionState, StatusEvent, StatusSource,
};
use divider_core::testkit::{Rng, Workload, assert_same, state, visible, with_probes, workload};
use divider_core::vt::new_terminal;
use sshd::{Home, Sshd, answering, daemon_pids, divider_bin, kill_tree, no_prompts, rss_kib};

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
    // Agents' status traffic, probes included (spec 003): the daemon removes
    // the probes, so clients follow the visible stream.
    let data = with_probes(
        &workload(kind, seed, 300 + 40 * cycles as u64, COLS, ROWS),
        seed,
    );
    let shown = visible(&data);
    assert!(shown.len() < data.len(), "the workload carries probes");
    let mut reference = new_terminal(COLS, ROWS).unwrap();
    reference.vt_write(&shown);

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
    screen.follow_to(&mut att, shown.len() as u64).await;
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
    // Piped: JSON (spec 004 FR-011).
    let list = cli(&sshd, &["list", a]);
    for name in [
        "\"one\"",
        "\"two\"",
        "\"three\"",
        "running",
        "[\"sleep\",\"600\"]",
    ] {
        assert!(list.contains(name), "{list}");
    }
    cli(&sshd, &["kill", a, "one"]);
    cli(&sshd, &["rename", a, "three", "renamed"]);
    let list = cli(&sshd, &["list", a]);
    assert!(
        !list.contains("\"one\"") && list.contains("renamed"),
        "{list}"
    );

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

/// The next event within 30 s.
async fn next_event(att: &mut Attachment) -> Option<AttachEvent> {
    tokio::time::timeout(Duration::from_secs(30), att.next())
        .await
        .expect("an event within 30 s")
}

/// The next event that is not output, checking skipped output with `check`.
async fn next_control(att: &mut Attachment, mut check: impl FnMut(&[u8])) -> Option<AttachEvent> {
    loop {
        match next_event(att).await {
            Some(AttachEvent::Output { bytes, .. } | AttachEvent::Snapshot { bytes, .. }) => {
                check(&bytes)
            }
            other => return other,
        }
    }
}

fn socket(home: &Home, install_id: &str) -> std::path::PathBuf {
    home.dir.join(format!(".divider/run/{install_id}/d.sock"))
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_get_the_login_umask() {
    let mut sshd = Sshd::start();
    let home = sshd.home("umask", &[], "", true);
    let client = connect(&sshd, &home).await;
    create(
        &client,
        "u",
        &["sh", "-c", "umask; touch probe; ls -l probe"],
    )
    .await;
    wait_exited(&client, "u").await;
    let mut att = client.attach("u", COLS, ROWS).await.unwrap();
    let mut screen = Screen::new();
    let end = client.list_sessions().await.unwrap()[0].seq;
    screen.follow_to(&mut att, end).await;
    // sshd hands the login this test process's umask (no PAM).
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let mine = status
        .lines()
        .find_map(|l| l.strip_prefix("Umask:"))
        .unwrap()
        .trim()
        .to_owned();
    let text = state(&screen.term).content.concat();
    assert!(
        text.contains(&mine),
        "session umask is not the login's {mine}: {text}"
    );
    assert_ne!(
        mine, "0077",
        "the test needs a login umask other than the daemon's"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn kill_detaches_attached_clients() {
    let mut sshd = Sshd::start();
    let home = sshd.home("killdet", &[], "", true);
    let client = connect(&sshd, &home).await;
    create(&client, "k", &["sleep", "600"]).await;
    let mut att = client.attach("k", COLS, ROWS).await.unwrap();
    client.kill_session("k").await.unwrap();
    assert!(matches!(
        next_control(&mut att, |_| {}).await,
        Some(AttachEvent::Exited { .. })
    ));
    assert_eq!(
        next_control(&mut att, |_| {}).await,
        Some(AttachEvent::Detached)
    );
    assert_eq!(next_event(&mut att).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_daemon_is_never_reattached_by_session_id() {
    let mut sshd = Sshd::start();
    let home = sshd.home("restart", &[], "", true);
    let client = connect(&sshd, &home).await;
    let install = client.connect_report().unwrap().install_id;
    let old = create(
        &client,
        "old",
        &["sh", "-c", "while :; do echo old; sleep 0.1; done"],
    )
    .await;
    let mut att = client.attach("old", COLS, ROWS).await.unwrap();
    let pid = client.info().pid;
    kill_tree(pid as i32);
    // A new daemon gets a session with the same id before the client is back.
    let bin = home.dir.join(format!(".divider/bin/{install}/divider"));
    assert!(
        Command::new(&bin)
            .arg("daemon")
            .env("HOME", &home.dir)
            .status()
            .unwrap()
            .success()
    );
    let other = loop {
        if let Ok(c) = common::endpoint_client(socket(&home, &install)).await {
            break c;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let new = create(
        &other,
        "new",
        &["sh", "-c", "while :; do echo NEW; sleep 0.1; done"],
    )
    .await;
    assert_eq!(new.id, old.id, "ids restart with the daemon");
    let event = next_control(&mut att, |bytes| {
        assert!(
            !String::from_utf8_lossy(bytes).contains("NEW"),
            "reattached to another session"
        );
    })
    .await;
    assert_eq!(event, Some(AttachEvent::Detached));
    assert_eq!(next_event(&mut att).await, None);
    assert_ne!(client.info().pid, pid);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_failed_reattach_does_not_stop_the_others() {
    let mut sshd = Sshd::start();
    let home = sshd.home("isolate", &[], "", true);
    let client = connect(&sshd, &home).await;
    create(
        &client,
        "x",
        &["sh", "-c", "while :; do echo x; sleep 0.05; done"],
    )
    .await;
    create(
        &client,
        "y",
        &["sh", "-c", "while :; do echo y; sleep 0.05; done"],
    )
    .await;
    let mut ax = client.attach("x", COLS, ROWS).await.unwrap();
    let mut ay = client.attach("y", COLS, ROWS).await.unwrap();
    // The daemon refuses this size, so re-attaching x fails after the drop.
    ax.resize(0, 0);
    sshd.kill_ssh(&home);
    reconnected(&client).await;
    assert_eq!(
        next_control(&mut ax, |_| {}).await,
        Some(AttachEvent::Detached)
    );
    // y resumed: output produced after the reconnect arrives.
    let after = client
        .list_sessions()
        .await
        .unwrap()
        .iter()
        .find(|s| s.name == "y")
        .unwrap()
        .seq;
    let mut screen = Screen::new();
    screen.follow_to(&mut ay, after + 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resume_after_a_resize_during_the_drop_is_exact() {
    let mut sshd = Sshd::start();
    let home = sshd.home("resize", &[], "", true);
    let client = connect(&sshd, &home).await;
    let install = client.connect_report().unwrap().install_id;
    // A second client on the host itself, unaffected by killing ssh.
    let local = common::endpoint_client(socket(&home, &install))
        .await
        .unwrap();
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
    let mut a = client.attach("w", COLS, ROWS).await.unwrap();
    let mut writer = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
    writer.write_all(b"before\r\n").unwrap();
    let mut screen = Screen::new();
    screen.follow_to(&mut a, 8).await;

    sshd.kill_ssh(&home);
    // While `a` is away, another client makes the session wider and draws
    // where only a wide terminal can.
    let wide = local.attach("w", 100, 30).await.unwrap();
    let drawing = b"\x1b[5;90HX\x1b[30;1Hwide";
    writer.write_all(drawing).unwrap();
    let end = loop {
        let seq = local.list_sessions().await.unwrap()[0].seq;
        if seq >= 8 + drawing.len() as u64 {
            break seq;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    drop(wide);
    reconnected(&client).await;
    screen.follow_to(&mut a, end).await;
    // Reference: a fresh attachment at a's size.
    let mut fresh = local.attach("w", COLS, ROWS).await.unwrap();
    let mut reference = Screen::new();
    reference.follow_to(&mut fresh, end).await;
    assert_same(
        &state(&screen.term),
        &state(&reference.term),
        "resumed after a resize vs fresh",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn oversized_create_is_refused_and_the_daemon_lives() {
    let mut sshd = Sshd::start();
    let home = sshd.home("big", &[], "", true);
    let client = connect(&sshd, &home).await;
    let huge = "x".repeat(20_000);
    let err = client
        .create_session(CreateParams {
            name: None,
            command: vec!["echo".into(), huge],
            cwd: None,
            cols: COLS,
            rows: ROWS,
        })
        .await
        .unwrap_err();
    assert!(matches!(&err, Error::Rpc(e) if e.code == -32602), "{err}");
    let err = client
        .create_session(CreateParams {
            name: None,
            command: vec![],
            cwd: Some("/".repeat(5000)),
            cols: COLS,
            rows: ROWS,
        })
        .await
        .unwrap_err();
    assert!(matches!(&err, Error::Rpc(e) if e.code == -32602), "{err}");
    create(&client, "ok", &["echo", &"y".repeat(10_000)]).await;
    assert_eq!(client.list_sessions().await.unwrap().len(), 1);
}

/// Spec 003 US2: a subscriber sees every session's transitions in order,
/// fast, with a turn counter, and a fresh snapshot after a reconnect; the
/// CLI shows the same status.
#[tokio::test(flavor = "multi_thread")]
async fn status_feed_is_ordered_fast_and_resumes_after_reconnect() {
    let mut sshd = Sshd::start();
    let home = sshd.home("status", &[], "", true);
    let client = connect(&sshd, &home).await;
    let mut feed = client.subscribe_status().await.unwrap();
    assert_eq!(next_status(&mut feed).await, StatusEvent::Snapshot(vec![]));
    let mut atts = Vec::new();
    for name in ["a", "b", "c"] {
        let info = create(&client, name, &["sh", "-c", "stty raw -echo; exec cat"]).await;
        atts.push((info.id, client.attach(name, COLS, ROWS).await.unwrap()));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut seen: std::collections::HashMap<u64, Vec<AgentState>> = Default::default();
    let mut slowest = Duration::ZERO;
    let steps = [
        ("state=working", AgentState::Working),
        ("state=blocked:kind=permission", AgentState::Blocked),
        ("state=working", AgentState::Working),
        ("state=done", AgentState::Done),
    ];
    for (report, want) in steps {
        for (id, att) in &atts {
            let sent = Instant::now();
            // `cat` echoes it: the agent's own report.
            att.send_input(format!("\x1b]7501;{report}:app=t\x07").as_bytes());
            loop {
                if let StatusEvent::Changed { session, status } = next_status(&mut feed).await {
                    let states = seen.entry(session).or_default();
                    if states.last() != Some(&status.state) {
                        states.push(status.state);
                    }
                    if session == *id && status.state == want {
                        slowest = slowest.max(sent.elapsed());
                        break;
                    }
                }
            }
        }
    }
    for (id, _) in &atts {
        assert_eq!(
            seen[id],
            [
                AgentState::Unknown,
                AgentState::Working,
                AgentState::Blocked,
                AgentState::Working,
                AgentState::Done
            ],
            "session {id}"
        );
    }
    assert!(slowest < Duration::from_millis(200), "SC-003: {slowest:?}");
    // A new task is a new turn.
    atts[0].1.send_input(b"\x1b]7501;state=working:app=t\x07");
    loop {
        if let StatusEvent::Changed { session, status } = next_status(&mut feed).await
            && session == atts[0].0
            && status.state == AgentState::Working
        {
            assert_eq!(status.turn, 2);
            break;
        }
    }
    // The CLI shows it: JSON when piped.
    let json: serde_json::Value =
        serde_json::from_str(&cli(&sshd, &["status", &home.alias])).unwrap();
    assert_eq!(json[0]["name"], "a");
    assert_eq!(json[0]["status"]["state"], "working");
    assert_eq!(json[1]["status"]["state"], "done");
    assert_eq!(json[1]["status"]["agent"], "t");
    let detail: serde_json::Value =
        serde_json::from_str(&cli(&sshd, &["status", &home.alias, "b"])).unwrap();
    assert_eq!(detail["records"][0]["source"], "program");
    let list = cli(&sshd, &["list", &home.alias]);
    assert!(
        list.contains("\"status\"") && list.contains("\"done\"") && list.contains("\"working\""),
        "{list}"
    );
    // After a drop the feed starts again from a snapshot, then changes.
    sshd.kill_ssh(&home);
    reconnected(&client).await;
    let snapshot = loop {
        if let StatusEvent::Snapshot(all) = next_status(&mut feed).await {
            break all;
        }
    };
    let states: Vec<_> = snapshot.iter().map(|(_, s)| (s.state, s.turn)).collect();
    assert_eq!(
        states,
        [
            (AgentState::Working, 2),
            (AgentState::Done, 1),
            (AgentState::Done, 1)
        ]
    );
    atts[0].1.send_input(b"\x1b]7501;state=done:app=t\x07");
    loop {
        if let StatusEvent::Changed { session, status } = next_status(&mut feed).await
            && session == atts[0].0
        {
            assert_eq!(status.state, AgentState::Done);
            break;
        }
    }
    client.kill_session("c").await.unwrap();
    loop {
        if let StatusEvent::Removed { session } = next_status(&mut feed).await {
            assert_eq!(session, atts[2].0);
            break;
        }
    }
}

/// Spec 003 US3: the daemon's hook files, the hook command reporting into a
/// session, the per-session switch, and owner files left alone (SC-007).
#[tokio::test(flavor = "multi_thread")]
async fn hooks_report_and_leave_owner_files_alone() {
    let mut sshd = Sshd::start();
    let home = sshd.home("hooks", &[], "", true);
    let owner = home.dir.join(".claude/settings.json");
    std::fs::create_dir_all(owner.parent().unwrap()).unwrap();
    std::fs::write(&owner, b"{\"model\": \"x\", \"hooks\": {}}\n").unwrap();
    let before = std::fs::read(&owner).unwrap();
    let client = connect(&sshd, &home).await;
    let install = client.connect_report().unwrap().install_id;
    let run = home.dir.join(format!(".divider/run/{install}"));
    assert!(run.join("agent-bin/claude").exists());
    assert!(run.join("claude-settings.json").exists());
    let probe = [
        // bash imports the exported `claude` function (dash drops such names).
        "bash",
        "-c",
        "echo \"N=$(type -t claude || echo none) A=$(case \":$PATH:\" in *agent-bin*) echo y;; *) echo n;; esac)\"; sleep 600",
    ];
    let on = create(&client, "on", &probe).await;
    let mut off_opts = CreateOptions::default();
    off_opts.hooks = false;
    let off = client
        .create_session_with(
            CreateParams {
                name: Some("off".into()),
                command: probe.iter().map(|s| s.to_string()).collect(),
                cwd: None,
                cols: COLS,
                rows: ROWS,
            },
            off_opts,
        )
        .await
        .unwrap();
    for (name, want) in [("on", "N=function A=y"), ("off", "N=none A=n")] {
        let deadline = Instant::now() + Duration::from_secs(10);
        let text = loop {
            let mut att = client.attach(name, COLS, ROWS).await.unwrap();
            let mut screen = Screen::new();
            if let Some(ev) = next_event(&mut att).await {
                screen.apply(&ev);
            }
            let text = state(&screen.term).content.concat();
            if text.contains("N=") || Instant::now() > deadline {
                break text;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        assert!(text.contains(want), "{name}: {text}");
    }
    // The hook command, as Claude Code runs it inside session "on".
    let hook = |session: &str, socket: &std::path::Path, input: &str| {
        let mut child = Command::new(home.dir.join(format!(".divider/bin/{install}/divider")))
            .args(["hook", "claude"])
            .env("HOME", &home.dir)
            .env("DIVIDER_SESSION", session)
            .env("DIVIDER_SOCKET", socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "the hook never fails the agent");
        assert!(out.stdout.is_empty(), "the hook never answers Claude Code");
    };
    let sock = socket(&home, &install);
    hook(
        &on.id.to_string(),
        &sock,
        r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"ls"}}"#,
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = client.list_sessions().await.unwrap()[0].status.clone();
        if s.state == AgentState::Blocked {
            assert_eq!(s.kind, Some(BlockedKind::Permission));
            assert_eq!(s.source, Some(StatusSource::Hook));
            assert_eq!(s.message.as_deref(), Some("Permission to use Bash"));
            assert_eq!(s.agent.as_deref(), Some("claude"));
            break;
        }
        assert!(Instant::now() < deadline, "hook report not seen: {s:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // An unreachable daemon: exit 0 and one line in the daemon log.
    hook(
        &off.id.to_string(),
        &home.dir.join("nowhere.sock"),
        r#"{"hook_event_name":"Stop"}"#,
    );
    let log = std::fs::read_to_string(home.dir.join(format!(".divider/log/daemon-{install}.log")))
        .unwrap();
    assert!(log.contains("hook claude: connect"), "{log}");
    assert_eq!(
        std::fs::read(&owner).unwrap(),
        before,
        "owner settings are byte-identical"
    );
    let entries = std::fs::read_dir(home.dir.join(".claude")).unwrap().count();
    assert_eq!(entries, 1, "nothing was added next to the owner's settings");
}

/// Spec 005 FR-001 over SSH: `divider tui --host <alias>` installs, shows a
/// live pane, quits leaving it running; prints the SC-001 numbers against
/// the link's round trip.
#[tokio::test(flavor = "multi_thread")]
async fn tui_over_ssh() {
    use std::ffi::OsStr;
    let mut sshd = Sshd::start();
    let home = sshd.home("tui", &[], "", true);
    let client = connect(&sshd, &home).await;
    let hosts = sshd.dir.join("hosts");
    let args: [&OsStr; 7] = [
        "-F".as_ref(),
        sshd.ssh_config.as_os_str(),
        "--host-binaries".as_ref(),
        hosts.as_os_str(),
        "tui".as_ref(),
        "--host".as_ref(),
        home.alias.as_ref(),
    ];
    // The TUI checks for updates when it starts: a missing folder keeps it off
    // GitHub (spec 023).
    let cfg = sshd.dir.join("client-config");
    std::fs::create_dir_all(cfg.join("divider")).unwrap();
    std::fs::write(
        cfg.join("divider/settings.toml"),
        format!("[update]\nsource = {:?}\n", cfg.join("no-update-feed")),
    )
    .unwrap();
    let mut t = common::TuiPty::spawn_env(&args, 120, 30, &[("XDG_CONFIG_HOME", cfg.as_os_str())]);
    t.wait_text("No sessions yet");
    t.send(b"\x02C");
    t.wait_text("Run command");
    t.send(b"cat\r");
    t.wait_for("cat running", |s| {
        s.lines().nth(1).is_some_and(|l| l.contains("cat"))
    });
    std::thread::sleep(Duration::from_millis(500));
    let base = t.screen().matches('z').count();
    let samples: Vec<f64> = (1..=40).map(|i| t.echo_ms(b'z', base + i)).collect();
    let (median, p95) = common::median_p95(samples[10..].to_vec());
    let mut rtts = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        client.list_sessions().await.unwrap();
        rtts.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    let (rtt, _) = common::median_p95(rtts);
    println!(
        "SC-001 over ssh: typing echo median {median:.1} ms, p95 {p95:.1} ms; \
         link round trip (session.list) {rtt:.1} ms"
    );
    t.send(b"\x02q");
    assert!(t.wait_exit(), "quit exits 0");
    let list = client.list_sessions().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].state, SessionState::Running);
    assert!(p95 < 100.0, "p95 {p95:.1} ms");
}

/// Polls `cond` every 200 ms for up to `secs`.
fn until(what: &str, secs: u64, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn named<'a>(list: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    list.as_array()?.iter().find(|s| s["name"] == name)
}

/// Spec 011 US4 (quickstart §1): helpers on another host through a real
/// ssh link from the daemon on `a` to the daemon on `b`.
#[test]
fn hosts_cross_host_helpers() {
    let mut sshd = Sshd::start();
    // Background connects must never prompt: any askpass run leaves a mark.
    let sentinel = sshd.dir.join("askpass-ran");
    let askpass = sshd.dir.join("askpass.sh");
    std::fs::write(
        &askpass,
        format!("#!/bin/sh\ntouch {}\n", sentinel.display()),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o755)).unwrap();
    // `ssh` reads ~/.ssh/config from the passwd entry, not $HOME: point it at a's.
    let path = fake_bin(
        &sshd,
        "abin",
        &[("ssh", r#"exec /usr/bin/ssh -F "$HOME/.ssh/config" "$@""#)],
    );
    let askpass = askpass.to_str().unwrap().to_owned();
    let a = sshd.home(
        "a",
        &[
            ("PATH", &path),
            ("SSH_ASKPASS", &askpass),
            ("SSH_ASKPASS_REQUIRE", "force"),
            ("DISPLAY", ":0"),
        ],
        "",
        true,
    );
    let b = sshd.home("b", &[], "", true);
    // `c` needs a passphrase: unreachable for a daemon.
    sshd.home("c", &[], "secret", true);
    std::fs::create_dir_all(a.dir.join(".ssh")).unwrap();
    std::fs::copy(&sshd.ssh_config, a.dir.join(".ssh/config")).unwrap();

    cli(&sshd, &["connect", &a.alias]);
    let typed = sshd.dir.join("lead-typed.txt");
    cli(
        &sshd,
        &[
            "new",
            &a.alias,
            "--name",
            "lead",
            "-d",
            "--",
            "sh",
            "-c",
            r#"printf '\033]7501;state=idle:app=fake\007\033[?2004h'; stty raw -echo; exec cat > "$1""#,
            "sh",
            typed.to_str().unwrap(),
        ],
    );
    let list_of = |alias: &str| -> serde_json::Value {
        serde_json::from_str(&cli(&sshd, &["list", alias])).unwrap()
    };
    let lead = named(&list_of(&a.alias), "lead").unwrap()["id"].clone();
    let sock = socket(&a, &installed(&a)[0]);
    let lead_id = lead.to_string();
    let inside = |args: &[&str]| {
        Command::new(divider_bin())
            .args(args)
            .env("DIVIDER_SOCKET", &sock)
            .env("DIVIDER_SESSION", &lead_id)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let out = inside(args);
        assert!(
            out.status.success(),
            "divider {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let typed_text = || std::fs::read_to_string(&typed).unwrap_or_default();

    // run --on: the helper lives on b, listed under the lead on a.
    ok(&[
        "run",
        "--bg",
        "--on",
        "b",
        "--name",
        "h",
        "sleep 1; printf done",
    ]);
    let on_a = list_of(&a.alias);
    let h = named(&on_a, "h").expect("h listed on a");
    assert_eq!(h["parent"], lead, "{on_a}");
    assert_eq!(h["remote"]["host"], "b", "{on_a}");
    let on_b = list_of(&b.alias);
    let hb = named(&on_b, "h").expect("h runs on b");
    assert!(
        hb["origin"].as_str().is_some_and(|o| !o.is_empty()),
        "{on_b}"
    );
    // Its report reaches the lead on a with the host attribute.
    until("report from b", 30, || {
        typed_text().contains("h\" host=\"b\" state=\"exited:0\"")
    });

    // read/send/wait through a.
    ok(&["run", "--bg", "--on", "b", "--name", "sh2", "sh"]);
    ok(&["send", "sh2", "sleep 2; echo steered-$((6*7))"]);
    ok(&["wait", "--output", "steered-42", "--timeout", "20", "sh2"]);
    assert!(ok(&["read", "sh2"]).contains("steered-42"));
    ok(&["kill", "sh2"]);

    // --key with --on: refused before anything reaches b.
    let out = inside(&[
        "run", "--bg", "--on", "b", "--key", "k", "--name", "keyed", "true",
    ]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(named(&list_of(&b.alias), "keyed").is_none());

    // A host that needs a passphrase: exit 12, and nobody was asked.
    let out = inside(&["run", "--bg", "--on", "c", "--name", "nope", "true"]);
    assert_eq!(out.status.code(), Some(12), "{out:?}");
    assert!(!sentinel.exists(), "a background connect ran askpass");

    // Link loss: the helper keeps running (same process) and reports once.
    let pids = b.dir.join("slowpid");
    ok(&[
        "run",
        "--bg",
        "--on",
        "b",
        "--name",
        "slow",
        r#"echo $$ >> "$HOME/slowpid"; sleep 15; printf done"#,
    ]);
    until("slow started", 20, || pids.exists());
    let link = format!("ssh -F {}/.ssh/config .*-- b sh -s", a.dir.display());
    let down = Instant::now();
    let mut kills = 0;
    while down.elapsed() < Duration::from_secs(25) {
        let status = Command::new("pkill").args(["-KILL", "-f", &link]).status();
        kills += usize::from(status.is_ok_and(|s| s.success()));
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(kills > 0, "the link's ssh was never found");
    let report = "slow\" host=\"b\" state=\"exited:0\"";
    until("report after the link returns", 60, || {
        typed_text().contains(report)
    });
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(typed_text().matches(report).count(), 1, "{}", typed_text());
    assert_eq!(
        std::fs::read_to_string(&pids).unwrap().lines().count(),
        1,
        "the helper was restarted"
    );

    // Ending the lead ends its helpers on b, except the outliving one.
    ok(&["run", "--bg", "--on", "b", "--name", "long", "sleep 600"]);
    ok(&[
        "run",
        "--bg",
        "--on",
        "b",
        "--outlive-parent",
        "--name",
        "keeper",
        "sleep 600",
    ]);
    cli(&sshd, &["kill", &a.alias, "lead"]);
    until("helpers on b ended", 15, || {
        let on_b = list_of(&b.alias);
        named(&on_b, "long").is_none_or(|s| s["state"] != "running")
            && named(&on_b, "keeper").is_some_and(|s| s["state"] == "running")
    });
    cli(&sshd, &["kill", &b.alias, "keeper"]);
    assert!(!sentinel.exists(), "a background connect ran askpass");
}

/// `divider` with the sshd's config: (exit code, stdout, stderr).
fn cli_status(sshd: &Sshd, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(divider_bin())
        .arg("-F")
        .arg(&sshd.ssh_config)
        .arg("--host-binaries")
        .arg(sshd.dir.join("hosts"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Spec 018 T025: `divider ports` (JSON when piped, `--all`) and
/// `divider forward` (mapping line, HTTP through it, busy local port,
/// usage errors, Ctrl+C) through ssh.
#[test]
fn cli_ports_and_forward() {
    use std::io::BufRead;
    let mut sshd = Sshd::start();
    let home = sshd.home("cports", &[], "", true);
    let a = &home.alias;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        % 20000
        + 10000;
    let p = port.to_string();
    // The host is this machine: the server leaves 127.0.0.1 to the forward.
    cli(
        &sshd,
        &[
            "new",
            a,
            "--name",
            "web",
            "-d",
            "--",
            "python3",
            "-m",
            "http.server",
            &p,
            "--bind",
            "127.0.0.2",
        ],
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    let listed = loop {
        let out = cli(&sshd, &["ports", "--host", a]);
        let v: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
        if let Some(e) = v.into_iter().find(|e| e["port"] == port) {
            break e;
        }
        assert!(Instant::now() < deadline, "not listed: {out}");
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(listed["process"], "python3", "{listed}");
    assert_eq!(listed["attribution"], "process", "{listed}");
    assert_eq!(listed["addresses"][0], "127.0.0.2", "{listed}");
    let all: Vec<serde_json::Value> =
        serde_json::from_str(&cli(&sshd, &["ports", "--all", "--host", a])).unwrap();
    assert!(
        all.iter()
            .any(|e| e["port"] == sshd.port && e["session"].is_null()),
        "the sshd's own port among other listeners: {all:?}"
    );

    let mut child = Command::new(divider_bin())
        .arg("-F")
        .arg(&sshd.ssh_config)
        .arg("--host-binaries")
        .arg(sshd.dir.join("hosts"))
        .args(["forward", "--host", a, &p])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    // 127.0.0.2:PORT is taken on this computer: the next port, with the reason.
    let local: u16 = first
        .strip_prefix("forwarding localhost:")
        .and_then(|r| r.split_once(' '))
        .map(|(l, _)| l.parse().unwrap())
        .unwrap_or_else(|| panic!("{first}"));
    assert_eq!(
        first,
        format!("forwarding localhost:{local} → {a}:{port} ({port} is in use on this computer)")
    );
    let mut s = std::net::TcpStream::connect(("127.0.0.1", local)).unwrap();
    s.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
    let mut page = String::new();
    s.read_to_string(&mut page).unwrap();
    assert!(page.starts_with("HTTP/1.0 200"), "{page}");
    // An explicit local port that is busy: exit 1 naming it.
    let (code, _, err) = cli_status(&sshd, &["forward", "--host", a, &format!("{p}:{local}")]);
    assert_eq!(code, 1);
    assert!(
        err.contains(&format!(
            "local port {local} is not available: address in use"
        )),
        "{err}"
    );
    // Ctrl+C ends it with 0 and closes the local port.
    // SAFETY: a signal to our own child.
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    assert!(child.wait().unwrap().success());
    assert!(std::net::TcpStream::connect(("127.0.0.1", local)).is_err());
    // Usage errors.
    assert_eq!(cli_status(&sshd, &["forward", "--host", a]).0, 2);
    let (code, _, err) = cli_status(&sshd, &["forward", "--host", "local", "80"]);
    assert_eq!(code, 2);
    assert!(
        err.contains("ports on this computer need no forwarding"),
        "{err}"
    );
}

/// Spec 012 T019: `divider paste --host H FILE…` through ssh.
#[test]
fn paste_files_over_ssh() {
    use std::os::unix::fs::PermissionsExt;
    let mut sshd = Sshd::start();
    let h = sshd.home("paste", &[], "", true);
    cli(&sshd, &["connect", &h.alias]);
    let cwd = h.dir.join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    let typed = sshd.dir.join("omp-typed");
    // A fake omp (bracketed paste on) recording what it receives.
    cli(
        &sshd,
        &[
            "new",
            &h.alias,
            "--name",
            "omp",
            "--cwd",
            cwd.to_str().unwrap(),
            "-d",
            "--",
            "sh",
            "-c",
            r#"printf '\033]7501;state=idle:app=omp\007\033[?2004h'; stty raw -echo; exec cat > "$1""#,
            "sh",
            typed.to_str().unwrap(),
        ],
    );
    let list = |sshd: &Sshd| -> serde_json::Value {
        serde_json::from_str(&cli(sshd, &["list", &h.alias])).unwrap()
    };
    until("agent identified", 10, || {
        named(&list(&sshd), "omp").is_some_and(|s| s["status"]["agent"] == "omp")
    });
    // Nobody typed anywhere yet: a target is needed.
    let shot = sshd.dir.join("shot.png");
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend((0..50_000u32).map(|i| (i % 253) as u8));
    std::fs::write(&shot, &png).unwrap();
    let notes = sshd.dir.join("notes.txt");
    std::fs::write(&notes, b"remember this\n").unwrap();
    let shot_s = shot.to_str().unwrap();
    let (code, out, _) = cli_status(&sshd, &["paste", "--host", &h.alias, shot_s]);
    assert_eq!(code, 7, "{out}");
    let (code, _, err) = cli_status(
        &sshd,
        &["paste", "--host", &h.alias, "--to", "nope", shot_s],
    );
    assert_eq!(code, 3, "{err}");
    let (code, _, err) = cli_status(
        &sshd,
        &[
            "paste",
            "--host",
            &h.alias,
            "--to",
            "omp",
            sshd.dir.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 2, "{err}");

    // Two files, in order; JSON when piped.
    let out = cli(
        &sshd,
        &[
            "paste",
            "--host",
            &h.alias,
            "--to",
            "omp",
            shot_s,
            notes.to_str().unwrap(),
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["name"], "omp");
    let files = v["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(
        (files[0]["label"].as_str(), files[0]["size"].as_u64()),
        (Some("shot.png"), Some(png.len() as u64))
    );
    let p1 = files[0]["path"].as_str().unwrap().to_owned();
    let p2 = files[1]["path"].as_str().unwrap().to_owned();
    let folder = std::path::Path::new(&p1).parent().unwrap().to_owned();
    assert_eq!(folder.parent().unwrap(), h.dir.join(".divider/paste"));
    let id = v["session"].as_u64().unwrap();
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .ends_with(&format!("-{id}"))
    );
    let n1 = std::path::Path::new(&p1)
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    // `<UTC time>-<sha8>-<name>`.
    assert!(
        n1.len() == 34 && n1.ends_with("-shot.png") && n1.as_bytes()[8] == b'T',
        "{n1}"
    );
    assert!(p2.ends_with("-notes.txt"), "{p2}");
    assert_eq!(std::fs::read(&p1).unwrap(), png);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(p1.as_ref()), mode(p2.as_ref())), (0o600, 0o600));
    assert_eq!(
        (mode(&folder), mode(&h.dir.join(".divider/paste"))),
        (0o700, 0o700)
    );
    assert_eq!(
        std::fs::read_dir(&cwd).unwrap().count(),
        0,
        "nothing in the cwd (SC-005)"
    );
    // Each path once, as `@path `, bracketed, never with Enter.
    let want = format!("\x1b[200~@{p1} \x1b[201~\x1b[200~@{p2} \x1b[201~");
    until("pastes recorded", 10, || {
        std::fs::read(&typed).unwrap_or_default() == want.as_bytes()
    });
    let row = named(&list(&sshd), "omp").unwrap().clone();
    assert!(row["last_input_ms"].as_u64().unwrap() > 0);
    // Now the default target is the session last typed into.
    let out = cli(
        &sshd,
        &["paste", "--host", &h.alias, notes.to_str().unwrap()],
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["session"].as_u64(), Some(id));
}

/// One keystroke echo through `att` (a raw `cat`), in ms.
async fn echo_once(att: &mut Attachment) -> f64 {
    let t = Instant::now();
    att.send_input(b"k");
    loop {
        match tokio::time::timeout(Duration::from_secs(10), att.next()).await {
            Ok(Some(AttachEvent::Output { bytes, .. })) if bytes.contains(&b'k') => break,
            Ok(Some(_)) => {}
            other => panic!("no echo: {other:?}"),
        }
    }
    t.elapsed().as_secs_f64() * 1000.0
}

/// Median of `n` keystroke echoes 20 ms apart, in ms.
async fn echo_ms(att: &mut Attachment, n: usize) -> f64 {
    let mut v = Vec::new();
    for _ in 0..n {
        v.push(echo_once(att).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    common::median_p95(v).0
}

/// Median keystroke echo (20 ms apart, at most 40) while `task` runs; at
/// least 5 samples are taken before it ends.
async fn echo_during<T>(att: &mut Attachment, task: &tokio::task::JoinHandle<T>) -> f64 {
    let mut v = Vec::new();
    while v.len() < 40 && !task.is_finished() {
        v.push(echo_once(att).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        v.len() >= 5,
        "the transfer ended before the echo measurement"
    );
    common::median_p95(v).0
}

/// Spec 012 T023 (SC-001, SC-003): a 100 MiB upload while another session
/// echoes keys; a 1 MiB paste end to end, through the local sshd.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn paste_upload_keeps_echo_fast_and_small_pastes_quick() {
    let mut sshd = Sshd::start();
    let home = sshd.home("pastelong", &[], "", true);
    let client = connect(&sshd, &home).await;
    create(&client, "cat", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    create(
        &client,
        "sink",
        &["sh", "-c", "stty raw -echo; exec cat > /dev/null"],
    )
    .await;
    let mut att = client.attach("cat", COLS, ROWS).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let quiet = echo_ms(&mut att, 20).await;
    let big = vec![7u8; 100 << 20];
    let (tx, flowing) = tokio::sync::oneshot::channel();
    let up = {
        let client = client.clone();
        tokio::spawn(async move {
            let upload = divider_client::PasteUpload {
                session: "sink",
                mime: "application/octet-stream",
                name: Some("big.bin"),
                bytes: &big,
            };
            let mut tx = Some(tx);
            let mut done = 0;
            let r = client
                .paste_upload(upload, |sent, _| {
                    done = sent;
                    if sent > 4 << 20
                        && let Some(tx) = tx.take()
                    {
                        let _ = tx.send(());
                    }
                })
                .await;
            r.map(|p| (p.path, done))
        })
    };
    flowing.await.unwrap();
    let busy = echo_ms(&mut att, 20).await;
    let (path, _) = up.await.unwrap().unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 100 << 20);
    let mut img = b"\x89PNG\r\n\x1a\n".to_vec();
    img.resize(1 << 20, 1);
    let t = Instant::now();
    let p = client
        .paste_upload(
            divider_client::PasteUpload {
                session: "sink",
                mime: "image/png",
                name: None,
                bytes: &img,
            },
            |_, _| {},
        )
        .await
        .unwrap();
    client.paste_text("sink", &p.text).await.unwrap();
    let small = t.elapsed();
    println!(
        "SC-003: echo median {quiet:.2} ms quiet, {busy:.2} ms during a 100 MiB paste; SC-001: 1 MiB pasted in {small:?}"
    );
    if !cfg!(debug_assertions) {
        assert!(
            busy <= (quiet * 2.0).max(quiet + 5.0),
            "{busy:.2} vs {quiet:.2} ms"
        );
        assert!(small < Duration::from_millis(500), "{small:?}");
    }
}

/// Spec 018 T031 (SC-006): keystroke echo on a visible terminal while a
/// 100 MiB download comes through a forward of the same host, through the
/// local sshd. The +10 % budget (1 ms of noise allowed) is asserted in
/// release builds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn forward_download_keeps_echo_fast() {
    use divider_client::ports::forward::{Forwarder, HostKind};
    use divider_client::ports::local::LocalPort;
    use tokio::io::AsyncReadExt;
    let mut sshd = Sshd::start();
    let home = sshd.home("fwdlong", &[], "", true);
    let client = connect(&sshd, &home).await;
    create(&client, "cat", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    let mut att = client.attach("cat", COLS, ROWS).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A server outside any session sends 100 MiB to each connection.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in server.incoming() {
            let Ok(mut s) = s else { return };
            std::thread::spawn(move || {
                let chunk = vec![7u8; 1 << 20];
                for _ in 0..100 {
                    if s.write_all(&chunk).is_err() {
                        return;
                    }
                }
            });
        }
    });
    let fwd = Forwarder::new(client.clone(), HostKind::Remote, false);
    let local = fwd
        .forward(port, LocalPort::Same)
        .await
        .unwrap()
        .local_port();
    let quiet = echo_ms(&mut att, 40).await;
    let down = tokio::spawn(async move {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", local))
            .await
            .unwrap();
        let (mut buf, mut n, t) = (vec![0u8; 1 << 16], 0u64, Instant::now());
        loop {
            match s.read(&mut buf).await.unwrap() {
                0 => return (n, t.elapsed()),
                k => n += k as u64,
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let busy = echo_during(&mut att, &down).await;
    let (n, took) = down.await.unwrap();
    assert_eq!(n, 100 << 20);
    println!(
        "SC-006: echo median {quiet:.2} ms quiet, {busy:.2} ms during a 100 MiB download through a forward (in {took:?})"
    );
    fwd.close().await;
    if !cfg!(debug_assertions) {
        assert!(busy <= quiet * 1.1 + 1.0, "{busy:.2} vs {quiet:.2} ms");
    }
}

/// Spec 019 T029 (SC-009): keystroke echo and the daemon's memory while
/// the first indexing of `DIVIDER_BACKFILL_MIB` (default 2048) MiB of
/// Claude transcripts runs, through the local sshd, over the first 90 s
/// of the back-fill. The budgets (median within 5 ms of idle, RSS +15 MB)
/// are asserted in release builds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored; writes DIVIDER_BACKFILL_MIB (default 2048) MiB"]
async fn transcript_backfill_keeps_echo_and_memory() {
    use divider_client::history::IndexState;
    let mib: usize = std::env::var("DIVIDER_BACKFILL_MIB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2048);
    let mut sshd = Sshd::start();
    let home = sshd.home("backfill", &[], "", true);
    let client = connect(&sshd, &home).await;
    create(&client, "cat", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    let mut att = client.attach("cat", COLS, ROWS).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let daemon = daemon_pids(&home.dir)[0];
    let quiet = echo_ms(&mut att, 40).await;
    let idle_rss = rss_kib(daemon);
    let dir = home.dir.join(".claude/projects/-tmp");
    std::fs::create_dir_all(&dir).unwrap();
    let (mut written, mut files, t) = (0usize, 0, Instant::now());
    while written < mib << 20 {
        let id = format!("5b1c0e2a-1111-4c3d-9e8f-{files:012}");
        let mut f = std::io::BufWriter::new(
            std::fs::File::create(dir.join(format!("{id}.jsonl"))).unwrap(),
        );
        for m in 0..2000 {
            let line = serde_json::json!({
                "type": if m % 2 == 0 { "user" } else { "assistant" },
                "message": {"role": if m % 2 == 0 { "user" } else { "assistant" },
                    "content": [{"type": "text", "text": format!(
                        "message {m} of {id}: cargo build --release, warning: unused variable `value_{m}`, GET /api/items/{m} 200"
                    )}]},
                "uuid": format!("u{m}"),
                "timestamp": "2026-12-01T10:00:00.000Z",
                "cwd": "/tmp",
                "sessionId": id,
            });
            let s = format!("{line}\n");
            written += s.len();
            f.write_all(s.as_bytes()).unwrap();
        }
        files += 1;
    }
    println!(
        "wrote {mib} MiB in {files} transcripts in {:?}",
        t.elapsed()
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.history_state().await.unwrap().state != IndexState::Indexing {
        assert!(Instant::now() < deadline, "the back-fill did not start");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let (mut samples, mut peak) = (Vec::new(), idle_rss);
    let end = Instant::now() + Duration::from_secs(90);
    while Instant::now() < end {
        samples.push(echo_once(&mut att).await);
        peak = peak.max(rss_kib(daemon));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let progress = client.history_state().await.unwrap().progress;
    let (busy, p95) = common::median_p95(samples);
    println!(
        "SC-009: echo median {quiet:.2} ms idle, {busy:.2} ms (p95 {p95:.2}) during the back-fill; \
         daemon RSS {idle_rss} KiB idle, peak {peak} KiB (+{} KiB); progress {progress:?}",
        peak - idle_rss
    );
    if !cfg!(debug_assertions) {
        assert!(busy <= quiet + 5.0, "{busy:.2} vs {quiet:.2} ms");
        assert!(peak - idle_rss <= 15 << 10, "+{} KiB", peak - idle_rss);
    }
}

/// Spec 015 T041 (SC-005): an upload and a download of a large file through
/// the local sshd against `scp` of the same file, keystroke echo in another
/// session measured during each. `DIVIDER_BIG_MIB` sets the size (default
/// 1024; about twice that must be free). `DIVIDER_BIG_DIR` puts the files of
/// both ends in that folder instead (a tmpfs such as `/dev/shm` measures the
/// link rather than the disk: Divider fsyncs what it writes, scp does not).
/// The 80 % throughput and 2× echo budgets are asserted in release builds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored; writes 2 × DIVIDER_BIG_MIB (default 1024) MiB"]
async fn big_transfers_keep_up_with_scp() {
    use sha2::{Digest, Sha256};
    let mib: u64 = std::env::var("DIVIDER_BIG_MIB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1024);
    let size = mib << 20;
    let mut sshd = Sshd::start();
    let home = sshd.home("big", &[], "", true);
    let files = std::env::var_os("DIVIDER_BIG_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| {
            let d = std::path::PathBuf::from(d).join(format!("divider-big-{}", std::process::id()));
            std::fs::create_dir_all(d.join("remote")).unwrap();
            d
        });
    let (local_dir, remote_dir) = match &files {
        Some(d) => (d.clone(), d.join("remote")),
        None => (sshd.dir.clone(), home.dir.clone()),
    };
    let client = connect(&sshd, &home).await;
    create(&client, "cat", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    let mut att = client.attach("cat", COLS, ROWS).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let quiet = echo_ms(&mut att, 20).await;
    let sha = |p: &std::path::Path| {
        let mut h = Sha256::new();
        h.update(std::fs::read(p).unwrap());
        h.finalize()
    };
    // `-O`: the scp protocol (the test sshd has no sftp subsystem).
    let scp = |from: &str, to: &str| {
        let t = Instant::now();
        let ok = Command::new("scp")
            .args(["-q", "-O", "-F"])
            .arg(&sshd.ssh_config)
            .args([from, to])
            .status()
            .unwrap()
            .success();
        assert!(ok, "scp {from} {to}");
        t.elapsed()
    };
    // Incompressible (ssh does not compress by default either).
    let local = local_dir.join("big.bin");
    {
        let mut rng = Rng::new(15_005);
        let mut chunk: Vec<u8> = (0..1 << 20).map(|_| rng.next_u64() as u8).collect();
        let mut f = std::fs::File::create(&local).unwrap();
        for i in 0..mib {
            chunk[..8].copy_from_slice(&i.to_le_bytes());
            f.write_all(&chunk).unwrap();
        }
    }
    let remote = remote_dir.join("big.bin");
    let at = |p: &std::path::Path| format!("{}:{}", home.alias, p.display());
    let scp_up = scp(&local.to_string_lossy(), &at(&remote_dir.join("scp.bin")));
    std::fs::remove_file(remote_dir.join("scp.bin")).unwrap();
    let up = {
        let (client, local) = (client.clone(), local.clone());
        let dest = remote_dir.to_string_lossy().into_owned();
        tokio::spawn(async move {
            let t = Instant::now();
            client
                .upload(&local, &dest, divider_client::Conflict::Fail, |_| {})
                .await
                .unwrap();
            t.elapsed()
        })
    };
    let busy_up = echo_during(&mut att, &up).await;
    let up = up.await.unwrap();
    assert_eq!(sha(&local), sha(&remote));
    std::fs::remove_file(&local).unwrap();
    let back = local_dir.join("back");
    std::fs::create_dir(&back).unwrap();
    let scp_down = scp(&at(&remote), &back.join("scp.bin").to_string_lossy());
    std::fs::remove_file(back.join("scp.bin")).unwrap();
    let entry = client
        .fs_stat(&[remote.to_string_lossy().into_owned()])
        .await
        .unwrap()
        .remove(0)
        .unwrap();
    let down = {
        let (client, back) = (client.clone(), back.clone());
        tokio::spawn(async move {
            let t = Instant::now();
            client
                .download(&entry, &back, divider_client::Conflict::Fail, |_| {})
                .await
                .unwrap();
            t.elapsed()
        })
    };
    let busy_down = echo_during(&mut att, &down).await;
    let down = down.await.unwrap();
    assert_eq!(sha(&back.join("big.bin")), sha(&remote));
    let _ = std::fs::remove_file(back.join("big.bin"));
    let _ = std::fs::remove_file(&remote);
    if let Some(d) = &files {
        let _ = std::fs::remove_dir_all(d);
    }
    let rate = |d: Duration| size as f64 / 1e6 / d.as_secs_f64();
    let share = |ours: Duration, scp: Duration| 100.0 * scp.as_secs_f64() / ours.as_secs_f64();
    println!(
        "SC-005 ({mib} MiB, debug build: {}): upload {:.0} MB/s vs scp {:.0} MB/s ({:.0} %), download {:.0} MB/s vs scp {:.0} MB/s ({:.0} %); echo median {quiet:.2} ms quiet, {busy_up:.2} ms uploading, {busy_down:.2} ms downloading",
        cfg!(debug_assertions),
        rate(up),
        rate(scp_up),
        share(up, scp_up),
        rate(down),
        rate(scp_down),
        share(down, scp_down),
    );
    if !cfg!(debug_assertions) {
        assert!(share(up, scp_up) >= 80.0, "upload {up:?} vs scp {scp_up:?}");
        assert!(
            share(down, scp_down) >= 80.0,
            "download {down:?} vs scp {scp_down:?}"
        );
        for busy in [busy_up, busy_down] {
            assert!(
                busy <= (quiet * 2.0).max(quiet + 5.0),
                "{busy:.2} vs {quiet:.2} ms"
            );
        }
    }
}

/// Spec 015 T023, T033 (sshd variant), T039: `divider files ls|get|put`
/// through ssh — ignored marks, a 64 MiB put killed at ~30 % and resumed by
/// re-running it, folder round trip (empty folder kept, link skipped),
/// existing folders refused, conflicting saves, nothing secret in the log.
#[tokio::test(flavor = "multi_thread")]
async fn files_over_ssh() {
    use sha2::{Digest, Sha256};
    let mut sshd = Sshd::start();
    let h = sshd.home("files", &[], "", true);
    cli(&sshd, &["connect", &h.alias]);
    // A project on the host with ignore rules.
    let proj = h.dir.join("proj");
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::create_dir_all(proj.join("target")).unwrap();
    std::fs::write(proj.join(".gitignore"), "target/\n*.log\n").unwrap();
    std::fs::write(
        proj.join("main.rs"),
        "SECRET_CONTENT_xyz zebra_unicorn_42\n",
    )
    .unwrap();
    std::fs::write(proj.join("run.log"), "").unwrap();
    let out = cli(&sshd, &["files", "ls", "--host", &h.alias, "proj"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let ignored: Vec<(String, bool)> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_owned(),
                e["ignored"].as_bool().unwrap(),
            )
        })
        .collect();
    assert!(ignored.contains(&("target".into(), true)), "{ignored:?}");
    assert!(ignored.contains(&("run.log".into(), true)));
    assert!(ignored.contains(&("main.rs".into(), false)));
    let (code, _, _) = cli_status(&sshd, &["files", "ls", "--host", &h.alias, "nope"]);
    assert_eq!(code, 3, "missing remote path → not_found");

    // A 64 MiB put stopped at ~30 %, then re-run: it continues.
    let local = sshd.dir.join("local");
    std::fs::create_dir_all(&local).unwrap();
    let big = local.join("big.bin");
    let body: Vec<u8> = (0..64u32 << 20).map(|i| (i % 251) as u8).collect();
    std::fs::write(&big, &body).unwrap();
    let mut resumed = None;
    for attempt in 0..5 {
        let drop_dir = h.dir.join(format!("drop{attempt}"));
        std::fs::create_dir_all(&drop_dir).unwrap();
        let remote_dir = format!("~/drop{attempt}");
        let mut child = Command::new(divider_bin())
            .arg("-F")
            .arg(&sshd.ssh_config)
            .arg("--host-binaries")
            .arg(sshd.dir.join("hosts"))
            .args([
                "files",
                "put",
                "--host",
                &h.alias,
                big.to_str().unwrap(),
                &remote_dir,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let upload = h.dir.join(".divider/upload");
        let part_len = || {
            std::fs::read_dir(&upload)
                .ok()
                .and_then(|d| {
                    d.flatten()
                        .find(|e| e.file_name().to_string_lossy().ends_with(".part"))
                })
                .and_then(|e| e.metadata().ok())
                .map(|m| m.len())
        };
        let started = Instant::now();
        let mut stopped = false;
        while started.elapsed() < Duration::from_secs(60) {
            if part_len().is_some_and(|n| n > (64 << 20) * 3 / 10) {
                // SAFETY: signalling our own child.
                unsafe { libc::kill(child.id() as i32, libc::SIGSTOP) };
                stopped = part_len().is_some_and(|n| n < 64 << 20);
                break;
            }
            if child.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        kill_tree(child.id() as i32);
        let _ = child.wait();
        if !stopped {
            let _ = std::fs::remove_dir_all(&drop_dir);
            continue;
        }
        assert!(part_len().is_some(), "the part stays for the re-run");
        let out = cli(
            &sshd,
            &[
                "files",
                "put",
                "--host",
                &h.alias,
                big.to_str().unwrap(),
                &remote_dir,
            ],
        );
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        resumed = v["items"][0]["resumed_from"].as_u64();
        assert_eq!(
            Sha256::digest(std::fs::read(drop_dir.join("big.bin")).unwrap()),
            Sha256::digest(&body)
        );
        break;
    }
    let resumed = resumed.expect("one attempt was stopped mid-upload");
    assert!(resumed > 0, "re-running continued from the host's bytes");

    // Folder round trip: empty folder kept, link skipped, never merged.
    let tree = local.join("tree");
    std::fs::create_dir_all(tree.join("sub/empty")).unwrap();
    std::fs::write(tree.join("sub/f.txt"), "f").unwrap();
    std::os::unix::fs::symlink("/etc", tree.join("link")).unwrap();
    let out = cli(
        &sshd,
        &[
            "files",
            "put",
            "--host",
            &h.alias,
            tree.to_str().unwrap(),
            "~",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["items"][0]["skipped_links"], 1);
    assert!(h.dir.join("tree/sub/empty").is_dir());
    assert!(!h.dir.join("tree/link").exists());
    let (code, _, err) = cli_status(
        &sshd,
        &[
            "files",
            "put",
            "--host",
            &h.alias,
            tree.to_str().unwrap(),
            "~",
        ],
    );
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("exists"), "{err}");
    let back = sshd.dir.join("back");
    std::fs::create_dir_all(&back).unwrap();
    let out = cli(
        &sshd,
        &[
            "files",
            "get",
            "--host",
            &h.alias,
            "~/tree",
            back.to_str().unwrap(),
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["items"][0]["local"], back.join("tree").to_str().unwrap());
    assert!(back.join("tree/sub/empty").is_dir());
    assert_eq!(std::fs::read(back.join("tree/sub/f.txt")).unwrap(), b"f");
    let (code, _, _) = cli_status(
        &sshd,
        &[
            "files",
            "get",
            "--host",
            &h.alias,
            "~/tree",
            back.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 1, "existing local folder refused");
    // Files: --force replaces.
    let f = back.join("main.rs");
    std::fs::write(&f, "old").unwrap();
    let (code, _, _) = cli_status(
        &sshd,
        &[
            "files",
            "get",
            "--host",
            &h.alias,
            "proj/main.rs",
            f.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 1);
    cli(
        &sshd,
        &[
            "files",
            "get",
            "--host",
            &h.alias,
            "--force",
            "proj/main.rs",
            f.to_str().unwrap(),
        ],
    );
    assert!(std::fs::read_to_string(&f).unwrap().starts_with("SECRET"));

    // Conflicting saves through ssh (US7): written, read at once (a racy
    // tag), rewritten with the same size in the same second.
    let client = connect(&sshd, &h).await;
    std::fs::write(
        proj.join("main.rs"),
        "SECRET_CONTENT_xyz zebra_unicorn_42\n",
    )
    .unwrap();
    let path = proj.join("main.rs").to_string_lossy().into_owned();
    let divider_client::ReadFile::Content(read) = client.read_file(&path, 1 << 20).await.unwrap()
    else {
        panic!("text");
    };
    let mtime = std::fs::metadata(proj.join("main.rs"))
        .unwrap()
        .modified()
        .unwrap();
    std::fs::write(
        proj.join("main.rs"),
        "SECRET_CONTENT_abc zebra_unicorn_42\n",
    )
    .unwrap();
    std::fs::File::options()
        .write(true)
        .open(proj.join("main.rs"))
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let e = client
        .write_file(&path, b"mine", Some(&read.etag))
        .await
        .unwrap_err();
    assert!(
        matches!(&e, Error::Rpc(r) if r.code == divider_client::code::FS_CONFLICT),
        "{e}"
    );
    // A search, then the log holds neither contents nor the query.
    let mut s = client
        .search(divider_client::SearchParams {
            root: proj.to_string_lossy().into_owned(),
            query: "zebra_unicorn_42".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    while let Some(item) = s.next().await {
        item.unwrap();
    }
    let logs: String = std::fs::read_dir(h.dir.join(".divider/log"))
        .unwrap()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect();
    assert!(logs.contains("fs: "), "file operations are logged");
    assert!(
        !logs.contains("SECRET_CONTENT") && !logs.contains("zebra_unicorn"),
        "{logs}"
    );
}

/// Spec 017 T021/T026 (sshd variant of the local test): a scripted agent
/// session on a host reached through ssh reports two turns by OSC 7501;
/// `changes.turns`, the turn lists and a patch over the `changes.diff`
/// stream match; `divider changes --host --root` prints JSON and the turn's
/// patch; the owner's index, HEAD, branch and config stay byte-identical.
#[tokio::test(flavor = "multi_thread")]
async fn changes_over_ssh() {
    use divider_client::changes::{ChangeKind, Scope, TurnState};
    let mut sshd = Sshd::start();
    let h = sshd.home("changes", &[], "", true);
    let repo = h.dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "o")
            .env("GIT_AUTHOR_EMAIL", "o@x")
            .env("GIT_COMMITTER_NAME", "o")
            .env("GIT_COMMITTER_EMAIL", "o@x")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);
    let owner = || {
        let g = repo.join(".git");
        ["index", "HEAD", "refs/heads/main", "config"].map(|f| std::fs::read(g.join(f)).unwrap())
    };
    let before = owner();
    let root = std::fs::canonicalize(&repo).unwrap().display().to_string();
    let client = connect(&sshd, &h).await;
    assert!(client.has_changes());
    let info = client
        .create_session(CreateParams {
            name: Some("agent".into()),
            command: vec!["sh".into(), "-c".into(), "stty raw -echo; exec cat".into()],
            cwd: Some(root.clone()),
            cols: COLS,
            rows: ROWS,
        })
        .await
        .unwrap();
    let att = client.attach("agent", COLS, ROWS).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ns = format!("{}-{}", client.info().lineage, info.id);
    let until = |n: u64, state: TurnState| {
        let (c, root, ns) = (client.clone(), root.clone(), ns.clone());
        async move {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                let turns = c
                    .changes_turns(&root)
                    .await
                    .unwrap()
                    .namespaces
                    .into_iter()
                    .find(|n| n.ns == ns)
                    .map(|n| n.turns)
                    .unwrap_or_default();
                if turns.iter().any(|t| t.turn == n && t.state == state) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "turn {n} not {state:?}: {turns:?}"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    let osc = |state: &str| format!("\x1b]7501;state={state}:app=scripted\x07").into_bytes();
    let edits: [&dyn Fn(); 2] = [
        &|| std::fs::write(repo.join("a.txt"), "one\nTWO-OVER-SSH\n").unwrap(),
        &|| std::fs::write(repo.join("b.txt"), "new over ssh\n").unwrap(),
    ];
    for (i, edit) in edits.iter().enumerate() {
        let n = i as u64 + 1;
        att.send_input(&osc("working"));
        until(n, TurnState::Running).await;
        edit();
        att.send_input(&osc("done"));
        until(n, TurnState::Ended).await;
    }
    let turn = |n: u64| Scope::Turn {
        ns: ns.clone(),
        turn: n,
    };
    let l1 = client.changes_list(&root, &turn(1)).await.unwrap();
    assert_eq!(l1.entries.len(), 1, "{:?}", l1.entries);
    assert_eq!(
        (l1.entries[0].path.as_str(), l1.entries[0].kind),
        ("a.txt", ChangeKind::Modified)
    );
    let l2 = client.changes_list(&root, &turn(2)).await.unwrap();
    assert_eq!(l2.entries.len(), 1, "{:?}", l2.entries);
    assert_eq!(l2.entries[0].path, "b.txt");
    let d = client
        .changes_diff(&root, &turn(1), "a.txt", None)
        .await
        .unwrap();
    assert!(d.patch.contains("+TWO-OVER-SSH"), "{}", d.patch);
    let head = client.changes_list(&root, &Scope::Head).await.unwrap();
    assert_eq!(head.root, root);
    assert_eq!(head.entries.len(), 2, "{:?}", head.entries);

    // The CLI from outside the session: JSON when piped, the turn's patch.
    let json: serde_json::Value = serde_json::from_str(&cli(
        &sshd,
        &["changes", "--host", &h.alias, "--root", &root],
    ))
    .unwrap();
    assert_eq!(json["root"], root.as_str());
    let id = info.id.to_string();
    let patch = cli(
        &sshd,
        &[
            "changes",
            "--host",
            &h.alias,
            "--root",
            &root,
            "--session",
            &id,
            "--turn",
            "1",
            "--patch",
        ],
    );
    assert!(patch.starts_with("diff --git a/a.txt b/a.txt\n"), "{patch}");
    assert!(patch.contains("+TWO-OVER-SSH"), "{patch}");

    assert_eq!(owner(), before, "the owner's git state is untouched");
    client.kill_session("agent").await.unwrap();
}
