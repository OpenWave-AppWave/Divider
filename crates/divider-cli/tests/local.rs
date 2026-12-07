//! End to end on this computer (spec 006): the local transport and daemon,
//! and the WSL transport against a fake `wsl.exe`.
//!
//! Own harness (`harness = false`): the local transport and daemon read
//! `HOME`, so `main` points it at a private directory before any thread
//! exists, then runs the tests in order. Long tests run only with
//! `--ignored`; a name argument filters.

#[cfg(unix)]
mod common;
#[cfg(unix)]
mod sshd;
#[cfg(unix)]
#[path = "local/tui.rs"]
mod tui_suite;
#[cfg(unix)]
#[path = "local/usage.rs"]
mod usage_suite;
#[cfg(unix)]
#[path = "local/vault.rs"]
mod vault_suite;

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() {
    suite::main();
}

#[cfg(unix)]
mod suite {
    use std::io::Write;
    use std::panic::AssertUnwindSafe;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::process::{Command, Output, Stdio};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use divider_client::{AgentState, Client, ConnectOptions, SessionState, StatusEvent};
    use divider_core::testkit::{
        Rng, Workload, assert_same, state, visible, with_probes, workload,
    };
    use divider_core::vt::new_terminal;

    use super::common::{
        COLS, ROWS, Screen, children_of, create, next_status, reconnected, second_build, serving,
    };
    use super::sshd::{daemon_pids, divider_bin, kill_tree, no_prompts};

    struct Env {
        base: PathBuf,
        /// `HOME` of this process: the local host's home.
        home: PathBuf,
        /// `--host-binaries` for in-process clients.
        hosts: PathBuf,
        /// Root of the fake WSL: one directory (= HOME) per distro.
        wsl: PathBuf,
    }

    static ENV: OnceLock<Env> = OnceLock::new();

    fn env() -> &'static Env {
        ENV.get().expect("set up in main")
    }

    type Test = Pin<Box<dyn Future<Output = ()>>>;

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let tests: Vec<(&str, bool, Test)> = vec![
            (
                "local_daemon_outlives_the_cli",
                false,
                Box::pin(local_daemon_outlives_the_cli()),
            ),
            (
                "concurrent_local_connects",
                false,
                Box::pin(concurrent_local_connects()),
            ),
            (
                "local_reattach_is_exact",
                false,
                Box::pin(reattach_locally(6, 1)),
            ),
            (
                "local_lost_sessions",
                false,
                Box::pin(local_lost_sessions()),
            ),
            (
                "local_handover_keeps_sessions",
                false,
                Box::pin(local_handover_keeps_sessions()),
            ),
            (
                "local_status_and_hooks",
                false,
                Box::pin(local_status_and_hooks()),
            ),
            (
                "changes_turns_hooks_cli_and_handover",
                false,
                Box::pin(changes_end_to_end()),
            ),
            (
                "divider_update_installs_hands_over_and_prunes",
                false,
                Box::pin(divider_update()),
            ),
            (
                "default_host_inside_a_session",
                false,
                Box::pin(default_host_inside_a_session()),
            ),
            (
                "wsl_through_a_fake_bridge",
                false,
                Box::pin(wsl_through_a_fake_bridge()),
            ),
            (
                "agent_run_wait_read",
                false,
                Box::pin(agent_run_wait_read()),
            ),
            (
                "agent_helpers_and_reports",
                false,
                Box::pin(agent_helpers_and_reports()),
            ),
            ("agent_skill", false, Box::pin(agent_skill())),
            ("history_search_cli", false, Box::pin(history_search_cli())),
            (
                "vault_cli_and_sessions",
                false,
                Box::pin(vault(VaultTest::CliAndSessions)),
            ),
            (
                "vault_handover",
                false,
                Box::pin(vault(VaultTest::Handover)),
            ),
            (
                "usage_statusline_and_cli",
                false,
                Box::pin(usage(UsageTest::StatuslineAndCli)),
            ),
            (
                "usage_statusline_switch",
                false,
                Box::pin(usage(UsageTest::Switch)),
            ),
            ("usage_relay", false, Box::pin(usage(UsageTest::Relay))),
            (
                "usage_handover_and_restart",
                false,
                Box::pin(usage(UsageTest::Handover)),
            ),
            (
                "tui_workspace_survives_quit",
                false,
                Box::pin(tui(TuiTest::Workspace)),
            ),
            ("tui_typing_latency", true, Box::pin(tui(TuiTest::Latency))),
            (
                "tui_cpu_20_sessions_6_panes",
                true,
                Box::pin(tui(TuiTest::Cpu)),
            ),
            (
                "local_reattach_is_exact_100_cycles",
                true,
                Box::pin(reattach_100_cycles()),
            ),
        ];
        if args.iter().any(|a| a == "--list") {
            for (name, _, _) in &tests {
                println!("{name}: test");
            }
            return;
        }
        let ignored = args.iter().any(|a| a == "--ignored");
        let all = args.iter().any(|a| a == "--include-ignored");
        let filters: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
        let chosen: Vec<_> = tests
            .into_iter()
            .filter(|(name, long, _)| {
                (all || *long == ignored)
                    && (filters.is_empty() || filters.iter().any(|f| name.contains(f.as_str())))
            })
            .collect();
        if chosen.is_empty() {
            println!("running 0 tests");
            return;
        }
        setup();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut failed = Vec::new();
        println!("running {} tests", chosen.len());
        for (name, _, test) in chosen {
            let started = Instant::now();
            let ok = std::panic::catch_unwind(AssertUnwindSafe(|| runtime.block_on(test))).is_ok();
            println!(
                "test {name} ... {} ({:.1?})",
                if ok { "ok" } else { "FAILED" },
                started.elapsed()
            );
            if !ok {
                failed.push(name);
            }
        }
        drop(runtime);
        cleanup();
        if failed.is_empty() {
            println!("test result: ok");
        } else {
            println!("test result: FAILED: {failed:?}");
            std::process::exit(101);
        }
    }

    /// Fake `wsl.exe`: `--list --quiet` prints `list.bin` (UTF-16LE); a
    /// distro is a directory under the root and runs `--exec …` as its HOME.
    const FAKE_WSL: &str = r#"#!/bin/sh
root="$FAKE_WSL_ROOT"
if [ "$1" = --list ]; then cat "$root/list.bin"; exit 0; fi
[ "$1" = --distribution ] || exit 2
d=$2; shift 2
if [ ! -d "$root/$d" ]; then
  echo "There is no distribution with the supplied name." >&2
  exit 1
fi
if [ "$1" = --cd ]; then shift 2; fi
[ "$1" = --exec ] || exit 2
shift
cd "$root/$d" || exit 1
HOME="$root/$d" PATH="$root/bin:$PATH" exec "$@"
"#;

    /// Fake `wslpath`: logs its use, fails while `wslpath.fail` exists.
    const FAKE_WSLPATH: &str = r#"#!/bin/sh
echo "$*" >> "$FAKE_WSL_ROOT/wslpath.log"
[ -e "$FAKE_WSL_ROOT/wslpath.fail" ] && exit 1
[ "$1" = -u ] && shift
printf '%s\n' "$1"
"#;

    const DISTRO: &str = "Ubuntu";
    /// A non-ASCII distro name (short: the socket path must fit 108 bytes).
    const DISTRO2: &str = "Gęś";

    fn setup() {
        let tmp = std::env::var_os("TMPDIR").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
        let base = tmp.join(format!("dl{}", std::process::id()));
        let home = base.join("h");
        let wsl = base.join("w");
        let platform = divider_client::bootstrap::platform(
            if cfg!(target_os = "macos") {
                "Darwin"
            } else {
                "Linux"
            },
            std::env::consts::ARCH,
        )
        .expect("a host platform");
        let hosts = base.join("hosts");
        for dir in [
            home.clone(),
            hosts.join(platform),
            wsl.join("bin"),
            wsl.join(DISTRO),
            wsl.join(DISTRO2),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::os::unix::fs::symlink(divider_bin(), hosts.join(platform).join("divider")).unwrap();
        let script = |path: PathBuf, text: &str| {
            std::fs::write(&path, text).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let fake = script(base.join("wsl.exe"), FAKE_WSL);
        script(wsl.join("bin/wslpath"), FAKE_WSLPATH);
        // Probes (spec 014) find these before the owner's real tools.
        let fakes = base.join("fakes");
        std::fs::create_dir_all(&fakes).unwrap();
        script(fakes.join("claude"), super::usage_suite::FAKE_CLAUDE);
        script(fakes.join("codex"), super::usage_suite::FAKE_OTHER);
        script(fakes.join("omp"), super::usage_suite::FAKE_OTHER);
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(std::iter::once(fakes).chain(std::env::split_paths(&path)))
            .unwrap();
        let list = format!("{DISTRO}\r\n{DISTRO2}\r\ndocker-desktop\r\ndocker-desktop-data\r\n");
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(list.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(wsl.join("list.bin"), utf16).unwrap();
        // SAFETY: no other thread exists yet.
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("PATH", path);
            std::env::set_var("DIVIDER_WSL", &fake);
            std::env::set_var("FAKE_WSL_ROOT", &wsl);
            std::env::remove_var("DIVIDER_SOCKET");
            std::env::remove_var("DIVIDER_SESSION");
            std::env::remove_var("XDG_CONFIG_HOME");
            std::env::remove_var("CLAUDE_CONFIG_DIR");
            // History (spec 019) never depends on this machine's free space.
            std::env::set_var("DIVIDER_TEST_FREE_SPACE", (100u64 << 30).to_string());
        }
        let _ = ENV.set(Env {
            base,
            home,
            hosts,
            wsl,
        });
        no_updates(&env().home);
        super::vault_suite::setup(&env().base);
    }

    /// The TUI checks for updates when it starts; a missing folder as the
    /// source keeps the tests off GitHub (spec 023). Vault tests delete the
    /// folder, so every `reset_home` writes it again.
    fn no_updates(home: &Path) {
        let cfg = home.join(".config/divider");
        let file = cfg.join("settings.toml");
        if file.exists() {
            return;
        }
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(
            file,
            format!("[update]\nsource = {:?}\n", home.join("no-update-feed")),
        )
        .unwrap();
    }

    fn homes() -> Vec<PathBuf> {
        let e = env();
        vec![e.home.clone(), e.wsl.join(DISTRO), e.wsl.join(DISTRO2)]
    }

    fn cleanup() {
        for home in homes() {
            for pid in daemon_pids(&home) {
                kill_tree(pid);
            }
        }
        pkill(&format!("{}/", env().base.display()));
        let _ = std::fs::remove_dir_all(&env().base);
    }

    fn pkill(pattern: &str) {
        let _ = Command::new("pkill")
            .args(["-KILL", "-f", pattern])
            .status();
    }

    fn pgrep(pattern: &str) -> bool {
        Command::new("pgrep")
            .args(["-f", pattern])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Kills the local daemon and forgets the installation.
    fn reset_home() {
        let home = &env().home;
        for pid in daemon_pids(home) {
            kill_tree(pid);
        }
        let _ = std::fs::remove_dir_all(home.join(".divider"));
        no_updates(home);
    }

    fn installed(home: &Path) -> Vec<String> {
        std::fs::read_dir(home.join(".divider/bin"))
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Kills the local transport (the proxy the bootstrap execs), as when
    /// the client's child dies.
    fn kill_transport(home: &Path) {
        pkill(&format!(
            "{}/.divider/bin/[^ ]*/divider proxy --stdio",
            home.display()
        ));
    }

    async fn try_connect(host: &str) -> Result<Client, divider_client::Error> {
        let mut opts = ConnectOptions::new(host);
        opts.host_binaries = Some(env().hosts.clone());
        Client::connect(opts, no_prompts()).await
    }

    async fn connect(host: &str) -> Client {
        try_connect(host)
            .await
            .unwrap_or_else(|e| panic!("connect {host}: {e}"))
    }

    fn cli(args: &[&str]) -> Output {
        Command::new(divider_bin())
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn cli_ok(args: &[&str]) -> String {
        let out = cli(args);
        assert!(
            out.status.success(),
            "divider {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn proc_field(pid: i32, file: &str) -> String {
        std::fs::read_to_string(format!("/proc/{pid}/{file}")).unwrap_or_default()
    }

    /// Session id of a process (`/proc/<pid>/stat` field 6).
    fn session_of(pid: i32) -> i32 {
        let stat = proc_field(pid, "stat");
        let after = &stat[stat.rfind(')').unwrap() + 2..];
        after.split(' ').nth(3).unwrap().parse().unwrap()
    }

    /// US1 / FR-001 / FR-002 / SC-002: a CLI command starts the local daemon
    /// without SSH; the daemon is detached from the CLI's session, in its own
    /// systemd scope where a user manager runs, without the starting
    /// terminal's variables, and keeps the session after the CLI exited.
    async fn local_daemon_outlives_the_cli() {
        reset_home();
        let started = Instant::now();
        let out = Command::new(divider_bin())
            .args([
                "new",
                "local",
                "--name",
                "t",
                "-d",
                "--",
                "sh",
                "-c",
                "sleep 600",
            ])
            .env("TMUX", "/tmp/tmux-0/default,1,0")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let cold = started.elapsed();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("t (id 1)"));
        let home = &env().home;
        assert_eq!(
            installed(home).len(),
            1,
            "installed once under ~/.divider/bin"
        );
        let pids = daemon_pids(home);
        assert_eq!(pids.len(), 1);
        let pid = pids[0];
        assert!(
            Path::new(&format!("/proc/{pid}")).exists(),
            "the daemon outlived the CLI"
        );
        assert_ne!(
            session_of(pid),
            session_of(std::process::id() as i32),
            "own session"
        );
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        for var in environ.split(|&b| b == 0).map(String::from_utf8_lossy) {
            assert!(
                !var.starts_with("TMUX=") && !var.starts_with("DIVIDER_LOCAL_HOST="),
                "{var}"
            );
        }
        let user_manager = std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|d| Path::new(&d).join("systemd/private").exists());
        if user_manager {
            let cgroup = proc_field(pid, "cgroup");
            assert!(
                cgroup.contains("/run-") && cgroup.contains(".scope"),
                "own scope: {cgroup}"
            );
        }
        let started = Instant::now();
        let list = cli_ok(&["list", "local"]);
        let warm = started.elapsed();
        // Piped: JSON (spec 004 FR-011).
        let list: serde_json::Value = serde_json::from_str(&list).unwrap();
        assert!(
            list.as_array()
                .unwrap()
                .iter()
                .any(|s| s["name"] == "t" && s["state"] == "running"),
            "{list}"
        );
        println!("    cold start + install: {cold:?}; warm list: {warm:?}");
        // SC-002 in release builds (debug builds hash the unoptimised binary slowly).
        if !cfg!(debug_assertions) {
            assert!(cold < Duration::from_secs(2), "cold {cold:?}");
            assert!(warm < Duration::from_millis(500), "warm {warm:?}");
        }
        cli_ok(&["kill", "local", "t"]);
    }

    /// Spec 002 locking on the local host: concurrent first connects make
    /// one installation and one daemon.
    async fn concurrent_local_connects() {
        reset_home();
        let (a, b, c) = tokio::join!(connect("local"), connect("local"), connect("local"));
        assert_eq!(installed(&env().home).len(), 1, "one installation");
        let pid = a.info().pid;
        assert!(b.info().pid == pid && c.info().pid == pid, "one daemon");
        assert_eq!(daemon_pids(&env().home), vec![pid as i32]);
    }

    /// FR-008 / SC-001: exact reattach on the local host while the transport
    /// is killed at random points (spec 002's ssh suite, locally).
    async fn reattach_locally(cycles: usize, seed: u64) {
        let home = &env().home;
        let client = connect("local").await;
        let mut rng = Rng::new(seed);
        let kind = Workload::ALL[seed as usize % 3];
        let data = with_probes(
            &workload(kind, seed, 300 + 40 * cycles as u64, COLS, ROWS),
            seed,
        );
        let shown = visible(&data);
        let mut reference = new_terminal(COLS, ROWS).unwrap();
        reference.vt_write(&shown);
        let fifo = home.join(format!("w{seed}.fifo"));
        let _ = std::fs::remove_file(&fifo);
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let name = format!("w{seed}-{cycles}");
        let cmd = format!("stty raw -echo; exec cat {}", fifo.display());
        create(&client, &name, &["sh", "-c", &cmd]).await;
        let mut att = client.attach(&name, COLS, ROWS).await.unwrap();
        let mut screen = Screen::new();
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
                drop(att);
                att = client.attach(&name, COLS, ROWS).await.unwrap();
            } else {
                kill_transport(home);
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
        client.kill_session(&name).await.unwrap();
    }

    async fn reattach_100_cycles() {
        for seed in 0..3 {
            reattach_locally(34, 10 + seed).await;
        }
    }

    /// Spec 009 on the local host: a daemon with sessions hands them to the
    /// next build (the same binary with bytes appended) when that build's
    /// client connects; ids, pids and screens stay, the attached client of
    /// the old build resumes by replay.
    /// Spec 013 T038: build B (this binary plus bytes) in a signed folder
    /// feed; `divider update` installs it beside A, the session moves to it
    /// with the same id and program, `~/.local/bin` follows, old builds go.
    async fn divider_update() {
        reset_home();
        let home = &env().home;
        let old = connect("local").await;
        let daemon = old.info().pid;
        let a_id = old.info().instance.clone();
        let s = create(
            &old,
            "count",
            &[
                "sh",
                "-c",
                "i=0; while :; do i=$((i+1)); echo $i; sleep 0.2; done",
            ],
        )
        .await;
        let programs = children_of(daemon);
        // An old build outside the keep rules, and a link into A.
        let stale = home.join(".divider/bin/0.0.0-0123456789abcdef");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("divider"), "old").unwrap();
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::open(&stale)
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
        let local_bin = home.join(".local/bin");
        std::fs::create_dir_all(&local_bin).unwrap();
        let _ = std::fs::remove_file(local_bin.join("divider"));
        std::os::unix::fs::symlink(
            home.join(".divider/bin").join(&a_id).join("divider"),
            local_bin.join("divider"),
        )
        .unwrap();

        // The feed: B = this binary + bytes, signed with a throwaway key.
        let feed = env().base.join("update-feed");
        let _ = std::fs::remove_dir_all(&feed);
        let platform = divider_client::bootstrap::local_platform().unwrap();
        let files = feed.join("files/0.0.1").join(format!("host-{platform}"));
        std::fs::create_dir_all(&files).unwrap();
        let mut b = std::fs::read(divider_bin()).unwrap();
        b.extend_from_slice(b"\ndivider-update-test build B\n");
        std::fs::write(files.join("divider"), &b).unwrap();
        let sha: String = {
            use sha2::Digest;
            sha2::Sha256::digest(&b)
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect()
        };
        let b_id = format!("0.0.1-{}", &sha[..16]);
        std::fs::create_dir_all(feed.join("stable")).unwrap();
        let manifest = serde_json::json!({
            "format": 1, "product": "divider", "channel": "stable", "version": "0.0.1",
            "commit": "0".repeat(40), "published": "2026-12-01T12:00:00Z",
            "protocol": divider_proto::PROTOCOL_VERSION, "min_protocol": divider_proto::MIN_PROTOCOL,
            "notes": "test: build B",
            "packages": [{"kind": "host", "platform": platform, "files": [{
                "path": "divider", "url": format!("../files/0.0.1/host-{platform}/divider"),
                "size": b.len(), "sha256": sha,
            }]}],
        });
        std::fs::write(
            feed.join("stable/manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let keys = env().base.join("update-keys");
        std::fs::create_dir_all(&keys).unwrap();
        let rsign = |args: &[&std::ffi::OsStr]| {
            let ok = Command::new("rsign")
                .args(args)
                .stdout(Stdio::null())
                .status();
            assert!(
                ok.is_ok_and(|s| s.success()),
                "rsign (cargo install --root .dev/cargo-home rsign2) failed: {args:?}"
            );
        };
        let (pubf, key) = (keys.join("k.pub"), keys.join("k.key"));
        rsign(&[
            "generate".as_ref(),
            "-W".as_ref(),
            "-f".as_ref(),
            "-p".as_ref(),
            pubf.as_os_str(),
            "-s".as_ref(),
            key.as_os_str(),
        ]);
        rsign(&[
            "sign".as_ref(),
            "-W".as_ref(),
            "-s".as_ref(),
            key.as_os_str(),
            "-t".as_ref(),
            "divider stable 0.0.1 2026-12-01T12:00:00Z".as_ref(),
            "-x".as_ref(),
            feed.join("stable/manifest.json.minisig").as_os_str(),
            feed.join("stable/manifest.json").as_os_str(),
        ]);
        let pubkey = std::fs::read_to_string(&pubf)
            .unwrap()
            .lines()
            .nth(1)
            .unwrap()
            .to_owned();
        let update = |from: &Path, extra: &[&str]| {
            let mut args = vec!["update", "--json", "--from", from.to_str().unwrap()];
            args.extend_from_slice(extra);
            Command::new(divider_bin())
                .args(&args)
                .env("DIVIDER_UPDATE_TEST_KEY", &pubkey)
                .env("DIVIDER_UPDATE_TEST_RUNNING", "0.0.0")
                .stdin(Stdio::null())
                .output()
                .unwrap()
        };
        let json = |o: &Output| -> serde_json::Value {
            serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
                panic!(
                    "{e}: {} / {}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
            })
        };

        let out = update(&feed, &["--check"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json(&out);
        assert_eq!(
            (v["available"].as_bool(), v["latest"].as_str()),
            (Some(true), Some("0.0.1"))
        );
        assert!(v.get("installed").is_none());
        assert!(
            !home.join(".divider/bin").join(&b_id).exists(),
            "--check installs nothing"
        );
        let cache: serde_json::Value = serde_json::from_slice(
            &std::fs::read(home.join(".divider/update/check.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(cache["latest"], "0.0.1");

        // A tampered copy: rejected with 50, nothing installed.
        let bad = env().base.join("update-feed-bad");
        let _ = std::fs::remove_dir_all(&bad);
        std::fs::create_dir_all(bad.join("files/0.0.1")).unwrap();
        Command::new("cp")
            .args(["-r"])
            .arg(feed.join("stable"))
            .arg(&bad)
            .status()
            .unwrap();
        let mut tampered = b.clone();
        let last = tampered.len() - 2;
        tampered[last] ^= 1;
        let bad_files = bad.join("files/0.0.1").join(format!("host-{platform}"));
        std::fs::create_dir_all(&bad_files).unwrap();
        std::fs::write(bad_files.join("divider"), &tampered).unwrap();
        let before = installed(home);
        let out = update(&bad, &[]);
        assert_eq!(
            out.status.code(),
            Some(50),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stderr).contains("update rejected"));
        assert_eq!(
            installed(home),
            before,
            "nothing installed from a tampered feed"
        );

        let out = update(&feed, &[]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json(&out);
        assert_eq!(v["installed"], true);
        assert_eq!(v["install_id"], b_id.as_str());
        assert_eq!(v["older"], 0);
        assert!(v["moved"].as_u64().unwrap() >= 1);
        assert!(
            home.join(".divider/bin")
                .join(&b_id)
                .join("divider")
                .is_file()
        );
        // B's daemon (the same process) holds the session: same id, same program.
        let b_client =
            super::common::endpoint_client(home.join(".divider/run").join(&b_id).join("d.sock"))
                .await
                .unwrap();
        assert_eq!(b_client.info().instance, b_id);
        assert_eq!(b_client.info().pid, daemon);
        let list = b_client.list_sessions().await.unwrap();
        assert!(
            list.iter()
                .any(|x| x.id == s.id && x.name == "count" && x.instance.is_none())
        );
        assert_eq!(children_of(daemon), programs, "program pids unchanged");
        assert_eq!(
            std::fs::read_link(local_bin.join("divider")).unwrap(),
            home.join(".divider/bin").join(&b_id).join("divider")
        );
        assert!(!stale.exists(), "the stale build was pruned");
        assert_eq!(v["removed"], serde_json::json!(["0.0.0-0123456789abcdef"]));
        assert!(
            home.join(".divider/bin").join(&a_id).exists(),
            "A is kept (its endpoint is served)"
        );
        // Up to date afterwards (running = 0.0.1 now).
        let out = Command::new(divider_bin())
            .args(["update", "--from", feed.to_str().unwrap()])
            .env("DIVIDER_UPDATE_TEST_KEY", &pubkey)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("\"available\":false"));
        let _ = std::fs::remove_file(local_bin.join("divider"));
        drop((old, b_client));
    }

    async fn local_handover_keeps_sessions() {
        reset_home();
        let home = &env().home;
        let old = connect("local").await;
        let daemon = old.info().pid;
        let lineage = old.info().lineage.clone();
        let data = with_probes(&workload(Workload::ALL[2], 21, 300, COLS, ROWS), 21);
        let shown = visible(&data);
        let mut reference = new_terminal(COLS, ROWS).unwrap();
        reference.vt_write(&shown);
        let fifo = home.join("h.fifo");
        let _ = std::fs::remove_file(&fifo);
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let cmd = format!("stty raw -echo; cat {}; exec sleep 600", fifo.display());
        create(&old, "w", &["sh", "-c", &cmd]).await;
        create(
            &old,
            "shell",
            &["sh", "-c", "echo ready-$((6*7)); exec sleep 600"],
        )
        .await;
        let mut att = old.attach("w", COLS, ROWS).await.unwrap();
        let mut screen = Screen::new();
        let writer_data = data.clone();
        let writer = std::thread::spawn(move || {
            let mut f = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
            for c in writer_data.chunks(writer_data.len().div_ceil(30)) {
                f.write_all(c).unwrap();
                std::thread::sleep(Duration::from_millis(40));
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !old
            .read_session("shell", None)
            .await
            .is_ok_and(|r| r.text.contains("ready-42"))
        {
            assert!(Instant::now() < deadline, "shell output");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let until = tokio::time::Instant::now() + Duration::from_millis(400);
        while let Ok(Some(ev)) = tokio::time::timeout_at(until, att.next()).await {
            screen.apply(&ev);
        }
        let ids = |l: &[divider_client::SessionInfo]| {
            let mut v: Vec<_> = l
                .iter()
                .map(|s| (s.id, s.name.clone(), s.created_ms))
                .collect();
            v.sort();
            v
        };
        let before = old.list_sessions().await.unwrap();
        let programs = children_of(daemon);
        assert_eq!(programs.len(), before.len(), "one program per session");
        let shell_before = old.read_session("shell", None).await.unwrap().text;

        let mut opts = ConnectOptions::new("local");
        opts.host_binaries = Some(second_build(&env().base, "b2"));
        let new = Client::connect(opts, no_prompts()).await.expect("build 2");
        let new_install = new.connect_report().unwrap().install_id;
        assert_eq!(new.info().instance, new_install, "build 2's daemon answers");
        assert_eq!(new.info().pid, daemon, "the same process, now build 2");
        assert_eq!(new.info().lineage, lineage, "the same sessions");
        assert!(new.info().other_daemons.is_empty());
        assert_eq!(daemon_pids(home), vec![daemon as i32]);
        let after = new.list_sessions().await.unwrap();
        assert_eq!(ids(&after), ids(&before));
        assert_eq!(children_of(daemon), programs, "program pids unchanged");
        assert_eq!(
            new.read_session("shell", None).await.unwrap().text,
            shell_before
        );

        serving(&old, &new_install).await;
        writer.join().unwrap();
        screen.follow_to(&mut att, shown.len() as u64).await;
        assert_same(
            &state(&screen.term),
            &state(&reference),
            "client attached across the handover vs reference",
        );
        assert_eq!(screen.snapshots, 1, "resumed by replay, no new snapshot");
        let next = create(&new, "fresh", &["sleep", "600"]).await;
        assert!(next.id > before.iter().map(|s| s.id).max().unwrap());
        for name in ["w", "shell", "fresh"] {
            new.kill_session(name).await.unwrap();
        }
    }

    /// Spec 017 T021/T026/T029/T033 on the local daemon: a scripted agent
    /// session reporting turns by OSC 7501, a hook-reported turn whose first
    /// write follows the hook at once, `divider changes` (table, JSON,
    /// patches, exit codes), a handover in the middle of a turn, the owner's
    /// git state untouched, and no file contents in the daemon log.
    async fn changes_end_to_end() {
        use divider_client::changes::{Scope, TurnState};
        reset_home();
        let home = &env().home;
        let repo = home.join("chg-repo");
        let _ = std::fs::remove_dir_all(&repo);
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
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        let owner = || {
            let g = repo.join(".git");
            [
                std::fs::read(g.join("index")).unwrap(),
                std::fs::read(g.join("HEAD")).unwrap(),
                std::fs::read(g.join("refs/heads/main")).unwrap(),
                std::fs::read(g.join("config")).unwrap(),
            ]
        };
        let before = owner();
        let root = std::fs::canonicalize(&repo).unwrap().display().to_string();
        let client = connect("local").await;
        assert!(client.has_changes());
        let info = client
            .create_session(divider_client::CreateParams {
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
        let turns_of = |c: Client, root: String, ns: String| async move {
            c.changes_turns(&root)
                .await
                .unwrap()
                .namespaces
                .into_iter()
                .find(|n| n.ns == ns)
                .map(|n| n.turns)
                .unwrap_or_default()
        };
        // Waits until turn `n` is in `state`.
        let until = |n: u64, state: TurnState| {
            let (c, root, ns) = (client.clone(), root.clone(), ns.clone());
            async move {
                let deadline = Instant::now() + Duration::from_secs(15);
                loop {
                    let t = turns_of(c.clone(), root.clone(), ns.clone()).await;
                    if t.iter().any(|t| t.turn == n && t.state == state) {
                        return t;
                    }
                    assert!(Instant::now() < deadline, "turn {n} not {state:?}: {t:?}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        };
        let osc = |state: &str| format!("\x1b]7501;state={state}:app=scripted\x07").into_bytes();
        // Three OSC 7501 turns: edit, create, delete.
        let edits: [&dyn Fn(); 3] = [
            &|| std::fs::write(repo.join("a.txt"), "one\nTWO-SECRET-CONTENT\n").unwrap(),
            &|| std::fs::write(repo.join("b.txt"), "new file\n").unwrap(),
            &|| std::fs::remove_file(repo.join("a.txt")).unwrap(),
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
        assert_eq!(l1.entries.len(), 1);
        assert_eq!(l1.entries[0].path, "a.txt");
        let l2 = client.changes_list(&root, &turn(2)).await.unwrap();
        assert_eq!(l2.entries[0].path, "b.txt");
        let l3 = client.changes_list(&root, &turn(3)).await.unwrap();
        assert_eq!(
            l3.entries[0].kind,
            divider_client::changes::ChangeKind::Deleted
        );
        let d = client
            .changes_diff(&root, &turn(2), "b.txt", None)
            .await
            .unwrap();
        assert!(d.patch.contains("+new file"), "{}", d.patch);
        let t = turns_of(client.clone(), root.clone(), ns.clone()).await;
        assert_eq!(t.iter().find(|t| t.turn == 1).unwrap().files, Some(1));

        // The hook path: the agent writes the moment the hook returns.
        let install = client.connect_report().unwrap().install_id;
        let socket = home.join(format!(".divider/run/{install}/d.sock"));
        let hook = |event: &str| {
            let mut h = Command::new(home.join(format!(".divider/bin/{install}/divider")))
                .args(["hook", "claude"])
                .env("DIVIDER_SESSION", info.id.to_string())
                .env("DIVIDER_SOCKET", &socket)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            h.stdin
                .take()
                .unwrap()
                .write_all(format!(r#"{{"hook_event_name":"{event}"}}"#).as_bytes())
                .unwrap();
            assert!(h.wait().unwrap().success());
        };
        hook("UserPromptSubmit");
        std::fs::write(repo.join("c.txt"), "written right after the hook\n").unwrap();
        hook("Stop");
        until(4, TurnState::Ended).await;
        let l4 = client.changes_list(&root, &turn(4)).await.unwrap();
        assert_eq!(l4.entries.len(), 1, "{:?}", l4.entries);
        assert_eq!(
            l4.entries[0].path, "c.txt",
            "the start was taken before the write"
        );

        // The CLI: table, JSON, patch, turns, exit codes.
        let host = ["--host", "local", "--root", root.as_str()];
        let json: serde_json::Value =
            serde_json::from_str(&cli_ok(&[&["changes"][..], &host].concat())).unwrap();
        assert_eq!(json["root"], root.as_str());
        assert!(json["entries"].as_array().unwrap().len() >= 2, "{json}");
        let id = info.id.to_string();
        let turns: serde_json::Value = serde_json::from_str(&cli_ok(
            &[&["changes", "--turns", "--session", id.as_str()][..], &host].concat(),
        ))
        .unwrap();
        assert_eq!(turns["namespaces"][0]["turns"].as_array().unwrap().len(), 4);
        let patch = cli_ok(
            &[
                &[
                    "changes",
                    "--turn",
                    "1",
                    "--session",
                    id.as_str(),
                    "--patch",
                ][..],
                &host,
            ]
            .concat(),
        );
        assert!(patch.starts_with("diff --git a/a.txt b/a.txt\n"), "{patch}");
        assert!(patch.contains("+TWO-SECRET-CONTENT"));
        let last = cli_ok(
            &[
                &["changes", "--turn", "last", "--session", "agent", "--patch"][..],
                &host,
            ]
            .concat(),
        );
        assert!(last.contains("+written right after the hook"), "{last}");
        let gone = cli(&[
            &["changes", "--turn", "99", "--session", id.as_str()][..],
            &host,
        ]
        .concat());
        assert_eq!(gone.status.code(), Some(3), "{gone:?}");
        let outside = cli(&["changes", "--host", "local", "--root", "/"]);
        assert_eq!(outside.status.code(), Some(1), "{outside:?}");
        let usage = cli(&["changes", "--host", "elsewhere"]);
        assert_eq!(usage.status.code(), Some(2), "{usage:?}");

        // A handover in the middle of turn 5: its start is kept, its end
        // recorded by the new build, no duplicate refs.
        att.send_input(&osc("working"));
        until(5, TurnState::Running).await;
        let mut opts = ConnectOptions::new("local");
        opts.host_binaries = Some(second_build(&env().base, "b2"));
        let new = Client::connect(opts, no_prompts()).await.expect("build 2");
        assert_eq!(new.info().lineage, client.info().lineage);
        std::fs::write(repo.join("d.txt"), "during the handover turn\n").unwrap();
        let att2 = new.attach("agent", COLS, ROWS).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        att2.send_input(&osc("done"));
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let t = turns_of(new.clone(), root.clone(), ns.clone()).await;
            if t.iter().any(|t| t.turn == 5 && t.state == TurnState::Ended) {
                break;
            }
            assert!(Instant::now() < deadline, "turn 5 not ended: {t:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let refs = git(&[
            "for-each-ref",
            "--format=%(refname)",
            "refs/divider/checkpoints/",
        ]);
        let five: Vec<&str> = refs
            .lines()
            .filter(|r| r.contains(&format!("{ns}/5/")))
            .collect();
        assert_eq!(five.len(), 2, "{refs}");
        let l5 = new.changes_list(&root, &turn(5)).await.unwrap();
        assert!(
            l5.entries.iter().any(|e| e.path == "d.txt"),
            "{:?}",
            l5.entries
        );

        // The owner's index, HEAD, branch and config are byte-identical.
        assert_eq!(owner(), before);
        assert!(git(&["status", "--porcelain"]).contains("?? b.txt"));
        // No file contents or patch text in the daemon logs.
        for e in std::fs::read_dir(home.join(".divider/log"))
            .unwrap()
            .flatten()
        {
            let log = std::fs::read_to_string(e.path()).unwrap_or_default();
            assert!(
                !log.contains("TWO-SECRET-CONTENT"),
                "{}",
                e.path().display()
            );
            assert!(
                !log.contains("written right after"),
                "{}",
                e.path().display()
            );
        }
        new.kill_session("agent").await.unwrap();
    }

    /// A killed local daemon (as at logout or reboot) is reported on the
    /// next connect.
    async fn local_lost_sessions() {
        let client = connect("local").await;
        create(&client, "lost-a", &["sleep", "600"]).await;
        create(&client, "lost-b", &["sleep", "600"]).await;
        let pid = client.info().pid as i32;
        client.close().await;
        kill_tree(pid);
        let client = connect("local").await;
        assert_ne!(client.info().pid as i32, pid);
        assert_eq!(client.info().lost_sessions, 2);
        assert!(client.list_sessions().await.unwrap().is_empty());
    }

    /// FR-008: spec 003 status on the local host — ordered changes, a new
    /// snapshot after the transport dies, and hook reports.
    async fn local_status_and_hooks() {
        let home = &env().home;
        let client = connect("local").await;
        let install = client.connect_report().unwrap().install_id;
        let mut feed = client.subscribe_status().await.unwrap();
        assert!(matches!(
            next_status(&mut feed).await,
            StatusEvent::Snapshot(_)
        ));
        let info = create(&client, "agent", &["sh", "-c", "stty raw -echo; exec cat"]).await;
        let att = client.attach("agent", COLS, ROWS).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        att.send_input(b"\x1b]7501;state=working:app=t\x07");
        loop {
            if let StatusEvent::Changed { session, status } = next_status(&mut feed).await
                && session == info.id
                && status.state == AgentState::Working
            {
                break;
            }
        }
        kill_transport(home);
        reconnected(&client).await;
        let snapshot = loop {
            if let StatusEvent::Snapshot(all) = next_status(&mut feed).await {
                break all;
            }
        };
        assert!(
            snapshot
                .iter()
                .any(|(id, s)| *id == info.id && s.state == AgentState::Working),
            "{snapshot:?}"
        );
        // The hook command, as Claude Code runs it inside the session.
        let socket = home.join(format!(".divider/run/{install}/d.sock"));
        let mut hook = Command::new(home.join(format!(".divider/bin/{install}/divider")))
            .args(["hook", "claude"])
            .env("DIVIDER_SESSION", info.id.to_string())
            .env("DIVIDER_SOCKET", &socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        hook.stdin
            .take()
            .unwrap()
            .write_all(br#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"ls"}}"#)
            .unwrap();
        assert!(hook.wait().unwrap().success());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let sessions = client.list_sessions().await.unwrap();
            let s = &sessions.iter().find(|s| s.id == info.id).unwrap().status;
            if s.state == AgentState::Blocked {
                break;
            }
            assert!(Instant::now() < deadline, "hook report not seen: {s:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        client.kill_session("agent").await.unwrap();
    }

    /// FR-006 / US4: inside a session a command without a host goes to that
    /// session's daemon; outside, `list` lists the hosts and other commands
    /// ask for one.
    async fn default_host_inside_a_session() {
        let home = &env().home;
        let client = connect("local").await;
        let out = home.join("inside.txt");
        let script = "\"$0\" list > \"$1\" 2>&1; exec sleep 600";
        let bin = divider_bin();
        create(
            &client,
            "inside",
            &[
                "sh",
                "-c",
                script,
                bin.to_str().unwrap(),
                out.to_str().unwrap(),
            ],
        )
        .await;
        let deadline = Instant::now() + Duration::from_secs(20);
        let text = loop {
            let text = std::fs::read_to_string(&out).unwrap_or_default();
            if text.contains("inside") || Instant::now() > deadline {
                break text;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert!(
            text.contains("inside") && text.contains("running"),
            "{text}"
        );
        client.kill_session("inside").await.unwrap();
        let attach = cli(&["attach", "inside"]);
        assert!(!attach.status.success());
        assert!(
            String::from_utf8_lossy(&attach.stderr).contains("no host given"),
            "{attach:?}"
        );
        let hosts: serde_json::Value = serde_json::from_str(&cli_ok(&["list"])).unwrap();
        assert_eq!(hosts[0]["host"], "local");
    }

    /// US2 against a fake `wsl.exe`: the UTF-16 distro list, an install
    /// through the `/mnt` copy, the stdin fallback, a session, the keeper,
    /// and a clear error for an unknown distro.
    async fn wsl_through_a_fake_bridge() {
        let e = env();
        // FR-003: names decoded from UTF-16LE, helper distros hidden.
        let hosts: serde_json::Value = serde_json::from_str(&cli_ok(&["hosts", "--json"])).unwrap();
        let names: Vec<&str> = hosts
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["host"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["local", "wsl:Ubuntu", "wsl:Gęś"], "{hosts}");
        assert_eq!(hosts[1]["kind"], "wsl");

        // FR-004: first install copies the binary through wslpath + cp.
        let ubuntu = e.wsl.join(DISTRO);
        let client = connect(&format!("wsl:{DISTRO}")).await;
        let report = client.connect_report().unwrap();
        assert!(report.transferred);
        assert_eq!(installed(&ubuntu), vec![report.install_id.clone()]);
        let log = std::fs::read_to_string(e.wsl.join("wslpath.log")).unwrap();
        assert!(
            log.contains(e.hosts.to_str().unwrap()),
            "copied from the client's file: {log}"
        );
        let again = connect(&format!("wsl:{DISTRO}")).await;
        assert!(
            !again.connect_report().unwrap().transferred,
            "no second install"
        );
        drop(again);

        // FR-005: a session starts the keeper inside the distro.
        create(&client, "w", &["sleep", "600"]).await;
        let keeper = format!("{}/.divider/bin/[^ ]*/divider keep", ubuntu.display());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !pgrep(&keeper) {
            assert!(Instant::now() < deadline, "keeper started");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // The keeper's lifecycle, with a short grace: alone per distro, alive
        // while a session runs, gone after the last one.
        pkill(&keeper);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let keep = || {
            Command::new(ubuntu.join(format!(".divider/bin/{}/divider", report.install_id)))
                .args(["keep", "--grace", "1"])
                .env("HOME", &ubuntu)
                .stdin(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut first = keep();
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(
            first.try_wait().unwrap().is_none(),
            "kept while a session runs"
        );
        let mut second = keep();
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(s) = second.try_wait().unwrap() {
                break s;
            }
            assert!(Instant::now() < deadline, "a second keeper exits at once");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert!(status.success());
        client.kill_session("w").await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(s) = first.try_wait().unwrap() {
                assert!(s.success());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "keeper exits after the last session"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            client
                .list_sessions()
                .await
                .unwrap()
                .iter()
                .filter(|s| s.state == SessionState::Running)
                .count(),
            0
        );

        // Copy fails (no wslpath result): the binary is streamed instead.
        std::fs::write(e.wsl.join("wslpath.fail"), b"").unwrap();
        let other = connect(&format!("wsl:{DISTRO2}")).await;
        assert!(other.connect_report().unwrap().transferred);
        assert_eq!(installed(&e.wsl.join(DISTRO2)).len(), 1);
        let log = std::fs::read_to_string(e.wsl.join("wslpath.log")).unwrap();
        assert_eq!(log.lines().count(), 2, "the copy was tried first: {log}");

        // An unknown distro: wsl.exe's own message.
        let err = try_connect("wsl:Nope").await.err().expect("no such distro");
        assert!(
            err.to_string().contains("There is no distribution"),
            "{err}"
        );
    }

    enum TuiTest {
        Workspace,
        Latency,
        Cpu,
    }

    /// Spec 005: `divider tui` against a fresh local daemon.
    async fn tui(test: TuiTest) {
        use super::tui_suite as t;
        reset_home();
        let ctx = || t::Ctx {
            hosts: env().hosts.clone(),
        };
        match test {
            TuiTest::Workspace => t::workspace_survives_quit(ctx()).await,
            TuiTest::Latency => t::typing_latency(ctx()).await,
            TuiTest::Cpu => t::cpu_20_sessions_6_panes(ctx()).await,
        }
        reset_home();
    }

    enum VaultTest {
        CliAndSessions,
        Handover,
    }

    /// Spec 010: the key vault against a fresh local daemon.
    async fn vault(test: VaultTest) {
        use super::vault_suite as v;
        reset_home();
        let ctx = || v::Ctx {
            base: env().base.clone(),
            home: env().home.clone(),
            hosts: env().hosts.clone(),
        };
        match test {
            VaultTest::CliAndSessions => v::cli_and_sessions(ctx()).await,
            VaultTest::Handover => v::handover(ctx()).await,
        }
        reset_home();
    }

    enum UsageTest {
        StatuslineAndCli,
        Switch,
        Relay,
        Handover,
    }

    /// Spec 014 against a fresh local daemon.
    async fn usage(test: UsageTest) {
        use super::usage_suite as u;
        reset_home();
        let ctx = |client: Client| u::Ctx {
            base: env().base.clone(),
            home: env().home.clone(),
            fakes: env().base.join("fakes"),
            hosts: env().hosts.clone(),
            socket: super::agent_suite::socket(&env().home),
            client,
        };
        let client = connect("local").await;
        match test {
            UsageTest::StatuslineAndCli => u::statusline_and_cli(ctx(client)).await,
            UsageTest::Switch => u::statusline_switch(ctx(client)).await,
            UsageTest::Relay => u::relay(ctx(client)).await,
            UsageTest::Handover => {
                let pid = u::handover(ctx(client), second_build(&env().base, "u2")).await;
                kill_tree(pid as i32);
                u::after_restart(ctx(connect("local").await)).await;
            }
        }
        reset_home();
    }

    /// Spec 019 US1/US2/US4 on the CLI: search (JSON, refs, exit codes),
    /// show, --no-record, record off, forget, and an ended session found
    /// after the daemon restarts.
    async fn history_search_cli() {
        use super::agent_suite::{cli, code, json, until};
        let ctx = agent_ctx();
        let h = ["--host", "local"];
        let run = |name: &str, script: &str, extra: &[&str]| {
            let mut args = vec!["run", h[0], h[1], "--bg", "--name", name];
            args.extend_from_slice(extra);
            args.push(script);
            let out = cli(&ctx, &args, &[]);
            assert_eq!(code(&out), 0, "{out:?}");
        };
        run(
            "h1",
            "for i in $(seq 1 300); do echo \"probe-019 line $i\"; done; echo orders_v2 missing",
            &[],
        );
        let out = cli(&ctx, &["wait", h[0], h[1], "h1"], &[]);
        assert_eq!(code(&out), 11, "{out:?}");
        let search = |q: &str| cli(&ctx, &["search", h[0], h[1], q], &[]);
        until("orders_v2 indexed", 20, || code(&search("orders_v2")) == 0).await;
        let r = json(&search("probe-019 line 123"));
        let hit = &r["hits"][0];
        assert_eq!(hit["hit"]["pos"], 123, "{r}");
        let reference = hit["ref"].as_str().unwrap().to_owned();
        assert!(
            reference.starts_with("s:") && reference.ends_with("#123"),
            "{reference}"
        );
        assert_eq!(r["hosts"][0]["state"], "done", "{r}");
        // Exit codes: none → 3; under 3 characters → 2.
        assert_eq!(code(&search("zzz-no-such-019")), 3);
        assert_eq!(code(&search("ab")), 2);
        // show around the hit.
        let out = cli(
            &ctx,
            &["history", "show", h[0], h[1], "--around", "2", &reference],
            &[],
        );
        assert_eq!(code(&out), 0, "{out:?}");
        let r = json(&out);
        let texts: Vec<&str> = r["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["text"].as_str().unwrap())
            .collect();
        assert_eq!(
            texts,
            [
                "probe-019 line 121",
                "probe-019 line 122",
                "probe-019 line 123",
                "probe-019 line 124",
                "probe-019 line 125"
            ]
        );
        let bad = cli(
            &ctx,
            &["history", "show", h[0], h[1], "s:0000000000000000-9#1"],
            &[],
        );
        assert_eq!(code(&bad), 3, "{bad:?}");
        // --no-record: never found, not even on screen.
        run(
            "h2",
            "echo nothing-019; seq 1 100; sleep 30",
            &["--no-record"],
        );
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(code(&search("nothing-019")), 3);
        // A live session's screen is found ("on screen").
        run("h3", "echo screen-only-019; sleep 30", &[]);
        until("on-screen hit", 10, || {
            code(&search("screen-only-019")) == 0
        })
        .await;
        let r = json(&search("screen-only-019"));
        assert_eq!(r["hits"][0]["hit"]["on_screen"], true, "{r}");
        let out = cli(&ctx, &["history", "record", "off", h[0], h[1], "h3"], &[]);
        assert_eq!(code(&out), 0, "{out:?}");
        assert_eq!(
            code(&search("screen-only-019")),
            3,
            "recording off hides the screen"
        );
        // State.
        let st = json(&cli(&ctx, &["history", h[0], h[1]], &[]));
        assert_eq!(st["host"], "local");
        assert!(st["sessions"].as_u64().unwrap() >= 1, "{st}");
        // The ended session survives a daemon restart.
        for pid in super::sshd::daemon_pids(&ctx.home) {
            kill_tree(pid);
        }
        until("found after restart", 30, || {
            code(&search("orders_v2")) == 0
        })
        .await;
        // Forget: gone from search.
        let id = reference
            .trim_start_matches("s:")
            .split('#')
            .next()
            .unwrap()
            .to_owned();
        let out = cli(
            &ctx,
            &["history", "forget", h[0], h[1], &format!("s:{id}")],
            &[],
        );
        assert_eq!(code(&out), 0, "{out:?}");
        assert!(json(&out)["bytes"].as_u64().unwrap() > 0);
        assert_eq!(code(&search("orders_v2")), 3);
        reset_home();
    }

    fn agent_ctx() -> super::agent_suite::Ctx {
        super::agent_suite::Ctx {
            home: env().home.clone(),
            hosts: env().hosts.clone(),
        }
    }

    /// Spec 004 US1/US2: run (background, foreground, timeout), wait, read,
    /// send, keys; JSON shapes and exit codes (contracts/cli.md).
    async fn agent_run_wait_read() {
        use super::agent_suite::{cli, code, json};
        let ctx = agent_ctx();
        let h = ["--host", "local"];
        let out = cli(
            &ctx,
            &[
                "run",
                h[0],
                h[1],
                "--bg",
                "--name",
                "tests",
                "sleep 1; echo all tests passed",
            ],
            &[],
        );
        assert_eq!(code(&out), 0, "{out:?}");
        assert_eq!(json(&out)["name"], "tests");
        let out = cli(&ctx, &["wait", h[0], h[1], "tests"], &[]);
        let r = json(&out);
        assert_eq!(
            (code(&out), &r["reason"], &r["exit_code"]),
            (11, &"exited".into(), &0.into()),
            "{r}"
        );
        let out = cli(&ctx, &["read", h[0], h[1], "tests", "--lines", "40"], &[]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("all tests passed") && !text.contains('\x1b'),
            "{text}"
        );
        let r = json(&cli(&ctx, &["read", h[0], h[1], "--json", "tests"], &[]));
        assert_eq!(r["incomplete"], false);
        // Foreground: the program's text and exit code; past the timeout, 124.
        let out = cli(&ctx, &["run", h[0], h[1], "echo hi there; exit 3"], &[]);
        assert_eq!(code(&out), 3);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi there");
        let out = cli(
            &ctx,
            &[
                "run",
                h[0],
                h[1],
                "--name",
                "slow",
                "--timeout",
                "1",
                "sleep 30",
            ],
            &[],
        );
        assert_eq!(code(&out), 124);
        assert!(String::from_utf8_lossy(&out.stderr).contains("still running as slow"));
        // Steering a shell: send types a line, keys press Ctrl+C. Through the
        // daemon socket (as inside a session): a debug-build local connect
        // takes seconds, and output printed before `wait` starts does not count.
        let sock = super::agent_suite::socket(&ctx.home);
        let on = [("DIVIDER_SOCKET", sock.to_str().unwrap())];
        let out = cli(&ctx, &["run", "--bg", "--name", "sh2", "sh"], &on);
        assert_eq!(code(&out), 0);
        let r = json(&cli(
            &ctx,
            &["send", "sh2", "sleep 2; echo steered-$((6*7))"],
            &on,
        ));
        assert_eq!(r["delivered"], true);
        let out = cli(
            &ctx,
            &["wait", "--output", "steered-42", "--timeout", "10", "sh2"],
            &on,
        );
        assert_eq!((code(&out), &json(&out)["reason"]), (0, &"output".into()));
        let r = json(&cli(&ctx, &["keys", "sh2", "ctrl+c", "enter"], &on));
        assert_eq!(r["keys"], serde_json::json!(["ctrl+c", "enter"]));
        // Errors: typed codes, JSON on stdout.
        let out = cli(&ctx, &["send", h[0], h[1], "nosuch", "x"], &[]);
        assert_eq!(
            (code(&out), &json(&out)["error"]["code"]),
            (3, &"not_found".into())
        );
        let out = cli(&ctx, &["wait", h[0], h[1]], &[]);
        assert_eq!(code(&out), 7);
        let out = cli(
            &ctx,
            &["run", h[0], h[1], "--bg", "--name", "tests", "true"],
            &[],
        );
        assert_eq!(code(&out), 4, "name taken");
        for s in ["tests", "slow", "sh2"] {
            cli(&ctx, &["kill", "local", s], &[]);
        }
    }

    /// Spec 004 US3: helpers started from inside a session form a tree,
    /// report into the parent agent and end with it (SC-005).
    async fn agent_helpers_and_reports() {
        use super::agent_suite::{cli, code, connect, json, socket, until};
        let ctx = agent_ctx();
        let client = connect(&ctx).await;
        let typed = ctx.home.join("parent-typed.txt");
        // A fake agent: idle, bracketed paste on, records what is typed.
        let parent = create(
            &client,
            "lead",
            &[
                "sh",
                "-c",
                r#"printf '\033]7501;state=idle:app=fake\007\033[?2004h'; stty raw -echo; exec cat > "$1""#,
                "sh",
                typed.to_str().unwrap(),
            ],
        )
        .await;
        let sock = socket(&ctx.home);
        let pid = parent.id.to_string();
        let inside = [
            ("DIVIDER_SOCKET", sock.to_str().unwrap()),
            ("DIVIDER_SESSION", pid.as_str()),
        ];
        let run = |args: &[&str]| {
            let mut all = vec!["run", "--bg"];
            all.extend_from_slice(args);
            cli(&ctx, &all, &inside)
        };
        let kid = json(&run(&["--name", "kid", "sleep 1; echo kid finished"]));
        assert_eq!(kid["parent"], parent.id);
        run(&["--name", "long", "sleep 600"]);
        run(&["--name", "keeper", "--outlive-parent", "sleep 600"]);
        run(&["--name", "quiet", "--no-report", "sleep 0.5"]);
        let list = json(&cli(&ctx, &["ls"], &inside));
        let helpers: Vec<&serde_json::Value> = list
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["parent"] == parent.id)
            .collect();
        assert_eq!(helpers.len(), 4, "{list}");
        assert!(
            helpers
                .iter()
                .any(|s| s["name"] == "keeper" && s["outlive"] == true)
        );
        // `wait --children any`: the first helper to finish.
        let out = cli(
            &ctx,
            &["wait", "--children", "any", "--timeout", "20"],
            &inside,
        );
        assert_eq!(json(&out)["reason"], "exited");
        // kid's exit is typed into the lead once, framed; quiet's is not.
        until("report typed", 20, || {
            std::fs::read_to_string(&typed)
                .unwrap_or_default()
                .contains("state=\"exited:0\"")
        })
        .await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let got = std::fs::read_to_string(&typed).unwrap();
        assert!(
            got.contains(&format!(
                "<divider from=\"{} kid\" state=\"exited:0\">",
                kid["session"]
            )),
            "{got}"
        );
        assert!(
            got.contains("| kid finished") && !got.contains(" quiet\""),
            "{got}"
        );
        // Ending the lead ends its helpers, except the outliving one.
        client.kill_session("lead").await.unwrap();
        let took = until("helpers ended", 10, || {
            let list = json(&cli(&ctx, &["list", "local"], &[]));
            let names: Vec<&str> = list
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|s| s["name"].as_str())
                .collect();
            !names.contains(&"long") && names.contains(&"keeper")
        })
        .await;
        // Each poll runs the CLI, whose connect hashes the (40 MB, debug)
        // host binary: only optimised builds measure the daemon's time.
        println!("SC-005: helpers gone after {took:?}");
        assert!(
            cfg!(debug_assertions) || took < Duration::from_secs(3),
            "SC-005: {took:?}"
        );
        let out = cli(&ctx, &["kill", "local", "keeper"], &[]);
        assert_eq!(code(&out), 0);
    }

    /// Spec 004 US4: the manual and its installation.
    async fn agent_skill() {
        use super::agent_suite::{cli, code};
        let ctx = agent_ctx();
        let out = cli(&ctx, &["--skill"], &[]);
        assert_eq!(code(&out), 0);
        assert!(
            out.stdout.len() < 8192
                && String::from_utf8_lossy(&out.stdout).contains("divider wait")
        );
        let home = ctx.home.join("skillhome");
        let h = home.to_str().unwrap();
        let first = cli(&ctx, &["skill", "install", "--claude"], &[("HOME", h)]);
        let again = cli(&ctx, &["skill", "install", "--claude"], &[("HOME", h)]);
        assert_eq!(super::agent_suite::json(&first)[0]["status"], "installed");
        assert_eq!(super::agent_suite::json(&again)[0]["status"], "up to date");
        let md = std::fs::read_to_string(home.join(".claude/skills/divider/SKILL.md")).unwrap();
        assert!(md.starts_with("---\nname: divider\n"));
    }
}

/// Spec 004 end to end: the agent verbs through the real binary and daemon.
#[cfg(unix)]
mod agent_suite {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::time::{Duration, Instant};

    use divider_client::{Client, ConnectOptions};
    use serde_json::Value;

    use super::sshd::{divider_bin, no_prompts};

    pub struct Ctx {
        pub home: PathBuf,
        pub hosts: PathBuf,
    }

    /// `divider ARGS` (stdout piped: JSON) with extra environment.
    pub fn cli(ctx: &Ctx, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut c = Command::new(divider_bin());
        c.arg("--host-binaries")
            .arg(&ctx.hosts)
            .args(args)
            .stdin(Stdio::null());
        for (k, v) in env {
            c.env(k, v);
        }
        c.output().unwrap()
    }

    pub fn json(out: &Output) -> Value {
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {:?} {:?}", out, String::from_utf8_lossy(&out.stderr)))
    }

    pub fn code(out: &Output) -> i32 {
        out.status.code().unwrap_or(-1)
    }

    pub async fn connect(ctx: &Ctx) -> Client {
        let mut opts = ConnectOptions::new("local");
        opts.host_binaries = Some(ctx.hosts.clone());
        Client::connect(opts, no_prompts()).await.unwrap()
    }

    /// The local daemon's socket.
    pub fn socket(home: &Path) -> PathBuf {
        std::fs::read_dir(home.join(".divider/run"))
            .unwrap()
            .flatten()
            .map(|d| d.path().join("d.sock"))
            .find(|p| p.exists())
            .expect("a daemon socket")
    }

    pub async fn until(what: &str, secs: u64, mut cond: impl FnMut() -> bool) -> Duration {
        let started = Instant::now();
        while !cond() {
            assert!(
                started.elapsed() < Duration::from_secs(secs),
                "timed out: {what}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        started.elapsed()
    }
}
