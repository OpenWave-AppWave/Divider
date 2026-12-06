//! Host aliases of the user's ssh config, following `Include` the way ssh
//! does (spec 011 contracts/ssh-config.md, research R1). Only names are
//! collected; `ssh -G` gives the effective values (`hosts::resolve`).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Include depth limit (OpenSSH `READCONF_MAX_DEPTH`); the top file is 0.
const MAX_DEPTH: usize = 16;
const MAX_FILES: usize = 256;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// What one scan of the config found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshConfigScan {
    /// Concrete `Host` names in read order, unique ignoring ASCII case.
    pub aliases: Vec<String>,
    /// Every file read: (path, size, mtime) — the cache key for targets.
    pub files: Vec<(PathBuf, u64, SystemTime)>,
    /// A `Match` line with an `exec` criterion was seen.
    pub match_exec: bool,
}

/// The user's config: `$HOME/.ssh/config` (`%USERPROFILE%` on Windows).
pub fn scan_user() -> SshConfigScan {
    match home() {
        Some(home) => scan(&home.join(".ssh").join("config"), &home, &user_name()),
        None => SshConfigScan::default(),
    }
}

pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|_| cfg!(windows))
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn user_name() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default()
}

/// Scans `top` (missing → empty), resolving includes against `home`.
pub fn scan(top: &Path, home: &Path, user: &str) -> SshConfigScan {
    let mut s = Scanner {
        home,
        user,
        out: SshConfigScan::default(),
        stack: Vec::new(),
    };
    s.file(top, 0);
    s.out
}

struct Scanner<'a> {
    home: &'a Path,
    user: &'a str,
    out: SshConfigScan,
    /// Files being read (cycle check).
    stack: Vec<PathBuf>,
}

impl Scanner<'_> {
    fn file(&mut self, path: &Path, depth: usize) {
        if depth > MAX_DEPTH || self.out.files.len() >= MAX_FILES {
            return;
        }
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if self.stack.contains(&key) {
            return;
        }
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        self.out.files.push((
            path.to_path_buf(),
            meta.len(),
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        ));
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        self.stack.push(key);
        for line in text.lines() {
            let Some((keyword, args)) = split_line(line) else {
                continue;
            };
            if keyword.eq_ignore_ascii_case("host") {
                for a in args {
                    self.alias(a);
                }
            } else if keyword.eq_ignore_ascii_case("match") {
                if args
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case("exec") || a.eq_ignore_ascii_case("!exec"))
                {
                    self.out.match_exec = true;
                }
            } else if keyword.eq_ignore_ascii_case("include") {
                for a in args {
                    for p in self.include_paths(&a) {
                        self.file(&p, depth + 1);
                    }
                }
            }
        }
        self.stack.pop();
    }

    fn alias(&mut self, pattern: String) {
        if pattern.is_empty() || pattern.contains(['*', '?']) || pattern.starts_with('!') {
            return;
        }
        if !self
            .out
            .aliases
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&pattern))
        {
            self.out.aliases.push(pattern);
        }
    }

    /// One `Include` argument → the files it names, in ssh's order.
    fn include_paths(&self, arg: &str) -> Vec<PathBuf> {
        let Some(expanded) = expand(arg, self.home, self.user) else {
            return Vec::new();
        };
        let path = if expanded == "~" {
            self.home.to_path_buf()
        } else if let Some(rest) = expanded
            .strip_prefix("~/")
            .or_else(|| expanded.strip_prefix("~\\"))
        {
            self.home.join(rest)
        } else if Path::new(&expanded).is_absolute() {
            PathBuf::from(&expanded)
        } else {
            self.home.join(".ssh").join(&expanded)
        };
        glob(&path)
    }
}

/// `${VAR}`, `%d`, `%u`, `%%`; `None` when the argument must be skipped.
fn expand(arg: &str, home: &Path, user: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = arg;
    while let Some(i) = rest.find(['$', '%']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if let Some(var) = tail.strip_prefix("${") {
            let end = var.find('}')?;
            out.push_str(&std::env::var(&var[..end]).ok()?);
            rest = &var[end + 1..];
        } else if let Some(after) = tail.strip_prefix('$') {
            out.push('$');
            rest = after;
        } else {
            match tail.as_bytes().get(1) {
                Some(b'd') => out.push_str(&home.to_string_lossy()),
                Some(b'u') => out.push_str(user),
                Some(b'%') => out.push('%'),
                _ => return None,
            }
            rest = &tail[2..];
        }
    }
    out.push_str(rest);
    Some(out)
}

/// Expands `*`/`?` in any component against the directory entries (hidden
/// ones only for patterns starting with `.`), sorted per component.
fn glob(path: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for comp in path.components() {
        let text = comp.as_os_str().to_string_lossy();
        if !text.contains(['*', '?']) {
            for p in &mut found {
                p.push(comp.as_os_str());
            }
            continue;
        }
        let mut next = Vec::new();
        for dir in &found {
            let Ok(entries) = std::fs::read_dir(if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            }) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| (!n.starts_with('.') || text.starts_with('.')) && matches(&text, n))
                .collect();
            names.sort();
            next.extend(names.into_iter().map(|n| dir.join(n)));
        }
        found = next;
    }
    found
}

/// Shell-style match of `*` and `?` (`[` is literal).
fn matches(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// `Keyword args…` / `Keyword=args…`, quotes removed, `#` outside quotes
/// ends the line; `None` for blank and comment lines.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let keyword = line[..end].to_owned();
    let mut rest = line[end..].trim_start();
    if let Some(r) = rest.strip_prefix('=') {
        rest = r.trim_start();
    }
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    for c in rest.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            '#' if !quoted => break,
            c if c.is_whitespace() && !quoted => {
                if has {
                    args.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        args.push(cur);
    }
    Some((keyword, args))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("divider-sshcfg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".ssh")).unwrap();
        d
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn the_contract_fixture_lists_exactly_the_expected_aliases() {
        let home = dir("fixture");
        let ssh = home.join(".ssh");
        put(
            &ssh.join("config"),
            "Include config.d/*  work.conf\n\
             Host *\n  ServerAliveInterval 30\n\
             Host=vps\n\
             Host \"my box\" !jump *.lan\n\
             Match host gpu exec \"true\"\n\
             Include ~/.ssh/config          # cycle\n",
        );
        put(&ssh.join("config.d/10-home"), "Host pi nas\n");
        put(
            &ssh.join("config.d/20-cloud"),
            "Host gpu\n  Include deep/a       # relative to ~/.ssh, not to this file\n",
        );
        put(&ssh.join("config.d/.hidden"), "Host hidden\n");
        put(&ssh.join("deep/a"), "Host deep1\n");
        put(
            &ssh.join("work.conf"),
            "host WORK-db\n  HOST pi              # duplicate\n",
        );
        let s = scan(&ssh.join("config"), &home, "kc");
        assert_eq!(
            s.aliases,
            ["pi", "nas", "gpu", "deep1", "WORK-db", "vps", "my box"]
        );
        assert!(s.match_exec);
        assert_eq!(s.files.len(), 5);
    }

    #[test]
    fn line_forms_bom_crlf_and_case() {
        let home = dir("forms");
        let cfg = home.join(".ssh/config");
        put(
            &cfg,
            "\u{feff}# c\r\nHost vps \"my box\" *.corp !bastion\r\nhost=gpu\r\nHOST VPS\r\n  host = x # y z\r\nMatch !exec \"a\"\r\n",
        );
        let s = scan(&cfg, &home, "u");
        assert_eq!(s.aliases, ["vps", "my box", "gpu", "x"]);
        assert!(s.match_exec);
    }

    #[test]
    fn missing_files_tokens_and_unknown_tokens() {
        let home = dir("tokens");
        let ssh = home.join(".ssh");
        // SAFETY: tests in this module do not read this variable concurrently.
        unsafe { std::env::set_var("DIVIDER_SSHCFG_TEST", "env.conf") };
        put(
            &ssh.join("config"),
            "Include nothing-here missing/*\n\
             Include ${DIVIDER_SSHCFG_TEST} ${DIVIDER_UNSET_VAR_X}\n\
             Include %d/.ssh/home.conf %u.conf %h.conf\n\
             Host last\n",
        );
        put(&ssh.join("env.conf"), "Host fromenv\n");
        put(&ssh.join("home.conf"), "Host fromhome\n");
        put(&ssh.join("kc.conf"), "Host fromuser\n");
        put(&ssh.join("%h.conf"), "Host never\n");
        let s = scan(&ssh.join("config"), &home, "kc");
        assert_eq!(s.aliases, ["fromenv", "fromhome", "fromuser", "last"]);
        assert!(!s.match_exec);
        assert!(scan(&ssh.join("absent"), &home, "kc").aliases.is_empty());
    }

    #[test]
    fn depth_is_limited_to_sixteen() {
        let home = dir("depth");
        let ssh = home.join(".ssh");
        put(&ssh.join("config"), "Host d0\nInclude f1\n");
        for i in 1..=17 {
            put(
                &ssh.join(format!("f{i}")),
                &format!("Host d{i}\nInclude f{}\n", i + 1),
            );
        }
        let s = scan(&ssh.join("config"), &home, "u");
        assert_eq!(s.aliases.len(), 17, "{:?}", s.aliases);
        assert_eq!(s.aliases.last().unwrap(), "d16");
    }

    #[test]
    fn five_hundred_aliases_scan_quickly() {
        let home = dir("big");
        let ssh = home.join(".ssh");
        let mut text = String::new();
        for i in 0..500 {
            text.push_str(&format!(
                "Host h{i}\n  HostName 10.0.{}.{}\n  User u\n",
                i / 250,
                i % 250
            ));
        }
        put(&ssh.join("config"), &text);
        let t = std::time::Instant::now();
        let s = scan(&ssh.join("config"), &home, "u");
        assert_eq!(s.aliases.len(), 500);
        assert!(
            t.elapsed() < std::time::Duration::from_millis(50),
            "{:?}",
            t.elapsed()
        );
    }

    #[test]
    fn wildcard_matching() {
        assert!(matches("*", "a"));
        assert!(matches("a*c", "abbc"));
        assert!(matches("?b", "ab"));
        assert!(!matches("a?", "a"));
        assert!(matches("[x]*", "[x]1"));
        assert!(!matches("[x]*", "x1"));
    }
}
