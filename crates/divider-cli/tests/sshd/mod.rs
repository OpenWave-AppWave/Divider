//! A throwaway `sshd` for end-to-end tests: own port, host key, authorized
//! keys and per-alias home directories, all under `$TMPDIR`. Never touches
//! `/etc/ssh` or `~/.ssh`.

#![allow(dead_code)]

use std::fmt::Write as _;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use divider_client::{ConnectOptions, Prompt, PromptKind, Prompter};

static NEXT: AtomicU32 = AtomicU32::new(0);

pub fn divider_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_divider"))
}

pub struct Sshd {
    pub dir: PathBuf,
    pub port: u16,
    pub ssh_config: PathBuf,
    child: Child,
    homes: Vec<PathBuf>,
}

/// A login on the test sshd: an ssh alias whose key selects its own HOME.
#[derive(Clone)]
pub struct Home {
    pub alias: String,
    pub dir: PathBuf,
}

fn keygen(path: &Path, passphrase: &str) {
    let ok = Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            passphrase,
            "-C",
            "divider-test",
            "-f",
        ])
        .arg(path)
        .status()
        .expect("ssh-keygen")
        .success();
    assert!(ok, "ssh-keygen failed");
}

impl Sshd {
    pub fn start() -> Sshd {
        // Short paths: the daemon socket must fit in 108 bytes.
        let tmp = std::env::temp_dir();
        let dir = tmp.join(format!(
            "d{:x}{}",
            std::process::id() % 0xfffff,
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        keygen(&dir.join("host_key"), "");
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = dir.join("sshd_config");
        fs::write(
            &config,
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {d}/host_key\nPidFile {d}/sshd.pid\n\
                 AuthorizedKeysFile {d}/authorized_keys\nStrictModes no\nUsePAM no\n\
                 PasswordAuthentication no\nKbdInteractiveAuthentication no\nPubkeyAuthentication yes\n\
                 PermitUserEnvironment yes\nPermitRootLogin yes\nLogLevel ERROR\nMaxStartups 100\n",
                d = dir.display()
            ),
        )
        .unwrap();
        fs::write(dir.join("authorized_keys"), "").unwrap();
        fs::write(dir.join("ssh_config"), "").unwrap();
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(&config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("sshd.log")).unwrap())
            .spawn()
            .expect("start sshd");
        let deadline = Instant::now() + Duration::from_secs(10);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                Instant::now() < deadline,
                "sshd did not start: {}",
                fs::read_to_string(dir.join("sshd.log")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Sshd {
            ssh_config: dir.join("ssh_config"),
            dir,
            port,
            child,
            homes: Vec::new(),
        }
    }

    /// A new alias with an empty HOME. `env` adds environment for the login
    /// (e.g. a PATH with fake tools); `passphrase` protects its key.
    pub fn home(
        &mut self,
        alias: &str,
        env: &[(&str, &str)],
        passphrase: &str,
        known_host: bool,
    ) -> Home {
        let home = self.dir.join(alias);
        fs::create_dir_all(&home).unwrap();
        let key = self.dir.join(format!("key_{alias}"));
        keygen(&key, passphrase);
        let public = fs::read_to_string(key.with_extension("pub")).unwrap();
        // Free-space checks must not depend on this disk (testkit daemons).
        let mut options = format!(
            "environment=\"HOME={}\",environment=\"DIVIDER_TEST_FREE_SPACE={}\"",
            home.display(),
            1u64 << 40
        );
        for (k, v) in env {
            write!(options, ",environment=\"{k}={v}\"").unwrap();
        }
        let mut keys = fs::read_to_string(self.dir.join("authorized_keys")).unwrap();
        writeln!(keys, "{options} {}", public.trim()).unwrap();
        fs::write(self.dir.join("authorized_keys"), keys).unwrap();
        let user =
            String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap();
        let mut cfg = fs::read_to_string(&self.ssh_config).unwrap();
        write!(
            cfg,
            "Host {alias}\n  HostName 127.0.0.1\n  Port {port}\n  User {user}\n  IdentityFile {key}\n  \
             IdentitiesOnly yes\n  IdentityAgent none\n  UserKnownHostsFile {d}/known_hosts_{alias}\n  \
             GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking {strict}\n  LogLevel ERROR\n",
            port = self.port,
            user = user.trim(),
            key = key.display(),
            d = self.dir.display(),
            strict = if known_host { "accept-new" } else { "ask" },
        )
        .unwrap();
        fs::write(&self.ssh_config, cfg).unwrap();
        self.homes.push(home.clone());
        Home {
            alias: alias.to_owned(),
            dir: home,
        }
    }

    pub fn options(&self, home: &Home) -> ConnectOptions {
        let mut opts = ConnectOptions::new(&home.alias);
        opts.ssh_args = vec!["-F".into(), self.ssh_config.clone().into_os_string()];
        opts.askpass_program = Some(divider_bin());
        // The test binary is not named `divider`: point at the CLI binary.
        let hosts = self.dir.join("hosts").join("linux-aarch64");
        if !hosts.exists() {
            fs::create_dir_all(&hosts).unwrap();
            std::os::unix::fs::symlink(divider_bin(), hosts.join("divider")).unwrap();
        }
        opts.host_binaries = Some(self.dir.join("hosts"));
        opts
    }

    /// Kills the `ssh` client processes of `home` (simulates a dropped
    /// connection; the daemon and its sessions must survive).
    pub fn kill_ssh(&self, home: &Home) {
        let pattern = format!(
            "ssh .*-F {} .*-- {} sh -s",
            self.ssh_config.display(),
            home.alias
        );
        let _ = Command::new("pkill")
            .args(["-KILL", "-f", &pattern])
            .status();
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        // The listener and every connection it forked (an in-flight
        // bootstrap would start a new daemon once the old one is killed).
        kill_tree(self.child.id() as i32);
        let _ = self.child.wait();
        for home in &self.homes {
            for pid in daemon_pids(home) {
                kill_tree(pid);
            }
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Pids recorded by daemons under `home`.
pub fn daemon_pids(home: &Path) -> Vec<i32> {
    let Ok(dirs) = fs::read_dir(home.join(".divider/run")) else {
        return Vec::new();
    };
    dirs.flatten()
        .filter_map(|d| fs::read_to_string(d.path().join("daemon.pid")).ok())
        .filter_map(|s| s.trim().parse().ok())
        .collect()
}

/// SIGKILLs a process and all its descendants.
pub fn kill_tree(pid: i32) {
    let mut children = Vec::new();
    if let Ok(procs) = fs::read_dir("/proc") {
        for p in procs.flatten() {
            let Ok(stat) = fs::read_to_string(p.path().join("stat")) else {
                continue;
            };
            // pid (comm) state ppid ...; comm may contain spaces.
            let Some(after) = stat.rfind(')').map(|i| &stat[i + 2..]) else {
                continue;
            };
            let ppid: i32 = after
                .split(' ')
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            if ppid == pid {
                children.push(p.file_name().to_string_lossy().parse::<i32>().unwrap_or(0));
            }
        }
    }
    let _ = Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .stderr(Stdio::null())
        .status();
    for c in children.into_iter().filter(|&c| c > 0) {
        kill_tree(c);
    }
}

/// Resident memory of a process in KiB.
pub fn rss_kib(pid: i32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

/// A prompter that answers from a fixed list per kind and records prompts.
pub fn answering(
    answers: Vec<(PromptKind, &'static str)>,
) -> (Prompter, Arc<std::sync::Mutex<Vec<Prompt>>>) {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    let prompter: Prompter = Arc::new(move |p: Prompt| {
        let answer = answers
            .iter()
            .find(|(k, _)| *k == p.kind)
            .map(|(_, a)| a.to_string());
        log.lock().unwrap().push(p);
        Box::pin(async move { answer })
    });
    (prompter, seen)
}

/// Prompter for tests that expect no prompt: cancels (and the test fails
/// on the resulting error).
pub fn no_prompts() -> Prompter {
    Arc::new(|p: Prompt| {
        eprintln!("unexpected prompt: {p:?}");
        Box::pin(async { None })
    })
}
