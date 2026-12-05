//! Which language server a language gets (contracts/servers.md
//! "Discovery"): servers from host settings that list the language first,
//! then the built-in ones not disabled; the first whose command is found on
//! the login `PATH` (or is an absolute executable) wins. Hits are kept until
//! the settings file changes; misses are looked up again after 60 s.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use divider_proto::lsp::languages;
use serde_json::Value;

use crate::settings::{LspSettings, toml_to_json};

/// A miss is looked up again after this long.
pub const MISS_RECHECK: Duration = Duration::from_secs(60);

/// A server as configured (built-in table merged with settings).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub name: String,
    pub command: Vec<String>,
    pub markers: Vec<String>,
    pub init_options: Value,
    pub settings: Value,
    pub enabled: bool,
}

/// The server named `name` (a built-in or one from settings), even when
/// disabled; `None` for an unknown name.
pub fn candidate(name: &str, settings: &LspSettings) -> Option<Candidate> {
    let builtin = languages::builtin(name);
    let over = settings.servers.get(name);
    if builtin.is_none() && over.is_none() {
        return None;
    }
    let command = over
        .and_then(|o| o.command.clone())
        .or_else(|| builtin.map(|b| b.command.iter().map(|s| s.to_string()).collect()))?;
    let markers = over
        .and_then(|o| o.markers.clone())
        .or_else(|| builtin.map(|b| b.markers.iter().map(|s| s.to_string()).collect()))
        .unwrap_or_default();
    let init_options = over
        .and_then(|o| o.init_options.as_ref())
        .map(toml_to_json)
        .or_else(|| {
            builtin
                .and_then(|b| b.init_options)
                .and_then(|j| serde_json::from_str(j).ok())
        })
        .unwrap_or(Value::Null);
    let settings_value = over
        .and_then(|o| o.settings.as_ref())
        .map(toml_to_json)
        .unwrap_or(Value::Null);
    Some(Candidate {
        name: name.to_owned(),
        command,
        markers,
        init_options,
        settings: settings_value,
        enabled: over.is_none_or(|o| o.enabled),
    })
}

/// The languages a server serves (built-in table plus settings).
pub fn languages_of(name: &str, settings: &LspSettings) -> Vec<String> {
    let mut out: Vec<String> = languages::LANGUAGES
        .iter()
        .filter(|l| l.servers.contains(&name))
        .map(|l| l.id.to_owned())
        .collect();
    if let Some(o) = settings.servers.get(name) {
        for l in &o.languages {
            if !out.contains(l) {
                out.push(l.clone());
            }
        }
    }
    out
}

/// Candidates for `language` in order; disabled ones are left out.
pub fn candidates(language: &str, settings: &LspSettings) -> Vec<Candidate> {
    let mut names: Vec<&str> = settings
        .servers
        .iter()
        .filter(|(_, o)| o.languages.iter().any(|l| l == language))
        .map(|(n, _)| n.as_str())
        .collect();
    if let Some(l) = languages::language(language) {
        for s in l.servers {
            if !names.contains(s) {
                names.push(s);
            }
        }
    }
    names
        .into_iter()
        .filter_map(|n| candidate(n, settings))
        .filter(|c| c.enabled)
        .collect()
}

/// Whether a language has servers that are all disabled.
pub fn all_disabled(language: &str, settings: &LspSettings) -> bool {
    candidates(language, settings).is_empty()
        && languages::language(language).is_some_and(|l| !l.servers.is_empty())
}

/// `command` as an absolute executable: an absolute path must be an
/// executable regular file; a name is looked up in `path`.
pub fn which_in(command: &str, path: Option<&OsStr>, cwd: &Path) -> Option<PathBuf> {
    let p = Path::new(command);
    if p.is_absolute() {
        let m = std::fs::metadata(p).ok()?;
        return (m.is_file() && executable(&m)).then(|| p.to_path_buf());
    }
    // Never relative paths (a repository must not choose the program).
    if p.components().count() > 1 {
        return None;
    }
    which::which_in(command, path, cwd).ok()
}

#[cfg(unix)]
fn executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    true
}

/// A server found for a language: `command[0]` resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub candidate: Candidate,
    pub program: PathBuf,
}

/// What a lookup found.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    Found(Box<Found>),
    /// No candidate's command exists; the first candidate's name and every
    /// command looked up.
    NoServer {
        first: Option<String>,
        tried: Vec<String>,
    },
    /// The host or every server of the language is disabled.
    Disabled,
}

/// The per-language cache.
#[derive(Default)]
pub struct Discovery {
    cache: HashMap<String, (Lookup, Instant)>,
    settings_mtime: Option<SystemTime>,
}

impl Discovery {
    /// The server for `language`, cached (hits until `settings_mtime`
    /// changes, misses for `MISS_RECHECK`). `path` is the login `PATH`.
    pub fn find(
        &mut self,
        language: &str,
        settings: &LspSettings,
        settings_mtime: Option<SystemTime>,
        path: Option<&OsStr>,
        now: Instant,
    ) -> Lookup {
        if settings_mtime != self.settings_mtime {
            self.cache.clear();
            self.settings_mtime = settings_mtime;
        }
        if !settings.enabled {
            return Lookup::Disabled;
        }
        if let Some((l, at)) = self.cache.get(language) {
            let fresh =
                matches!(l, Lookup::Found(_)) || now.saturating_duration_since(*at) < MISS_RECHECK;
            if fresh {
                return l.clone();
            }
        }
        let l = lookup(language, settings, path);
        self.cache.insert(language.to_owned(), (l.clone(), now));
        l
    }

    /// Whether a cached miss for `language` is due for a new lookup (the
    /// caller then resolves the login environment again).
    pub fn miss_due(&self, language: &str, now: Instant) -> bool {
        match self.cache.get(language) {
            Some((Lookup::Found(_), _)) => false,
            Some((_, at)) => now.saturating_duration_since(*at) >= MISS_RECHECK,
            None => true,
        }
    }
}

/// An uncached lookup.
pub fn lookup(language: &str, settings: &LspSettings, path: Option<&OsStr>) -> Lookup {
    if !settings.enabled || all_disabled(language, settings) {
        return Lookup::Disabled;
    }
    let cands = candidates(language, settings);
    let cwd = std::env::temp_dir();
    let mut tried = Vec::new();
    for c in &cands {
        if let Some(program) = which_in(&c.command[0], path, &cwd) {
            return Lookup::Found(Box::new(Found {
                candidate: c.clone(),
                program,
            }));
        }
        tried.push(c.command[0].clone());
    }
    Lookup::NoServer {
        first: cands.first().map(|c| c.name.clone()),
        tried,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::ServerOverride;

    fn exe(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn order_overrides_and_disabled() {
        let mut s = LspSettings::default();
        s.servers.insert(
            "mine".into(),
            ServerOverride {
                command: Some(vec!["my-py".into(), "--stdio".into()]),
                languages: vec!["python".into()],
                ..Default::default()
            },
        );
        s.servers.insert(
            "basedpyright-langserver".into(),
            ServerOverride {
                enabled: false,
                ..Default::default()
            },
        );
        s.servers.insert(
            "pylsp".into(),
            ServerOverride {
                markers: Some(vec!["x.cfg".into()]),
                ..Default::default()
            },
        );
        let names: Vec<String> = candidates("python", &s)
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["mine", "pyright-langserver", "pylsp"]);
        let pylsp = candidate("pylsp", &s).unwrap();
        assert_eq!(pylsp.command, ["pylsp"], "unset fields keep the built-in");
        assert_eq!(pylsp.markers, ["x.cfg"]);
        let gopls = candidate("gopls", &s).unwrap();
        assert_eq!(gopls.init_options["fileWatcher"], "fsnotify");
        assert!(candidate("nope", &s).is_none());
        assert!(!candidate("basedpyright-langserver", &s).unwrap().enabled);
        assert_eq!(languages_of("mine", &s), ["python"]);
        assert_eq!(languages_of("clangd", &s), ["c", "cpp"]);
        s.servers.insert(
            "rust-analyzer".into(),
            ServerOverride {
                enabled: false,
                ..Default::default()
            },
        );
        assert_eq!(lookup("rust", &s, None), Lookup::Disabled);
        assert!(!all_disabled("plaintext", &s));
    }

    #[test]
    fn found_missed_and_rechecked() {
        let dir = crate::fs::test_dir("lsp-discover");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        let s = LspSettings::default();
        let mut d = Discovery::default();
        let t0 = Instant::now();
        let miss = d.find("python", &s, None, Some(&path), t0);
        assert_eq!(
            miss,
            Lookup::NoServer {
                first: Some("pyright-langserver".into()),
                tried: vec![
                    "pyright-langserver".into(),
                    "basedpyright-langserver".into(),
                    "pylsp".into()
                ],
            }
        );
        exe(&bin, "pylsp");
        // Cached miss until 60 s passed.
        assert_eq!(
            d.find(
                "python",
                &s,
                None,
                Some(&path),
                t0 + Duration::from_secs(30)
            ),
            miss
        );
        assert!(!d.miss_due("python", t0 + Duration::from_secs(30)));
        let later = t0 + MISS_RECHECK;
        assert!(d.miss_due("python", later));
        let Lookup::Found(f) = d.find("python", &s, None, Some(&path), later) else {
            panic!("found after the re-check");
        };
        assert_eq!(f.candidate.name, "pylsp");
        assert_eq!(f.program, bin.join("pylsp"));
        // A better candidate installed later: the hit stays until settings change.
        exe(&bin, "pyright-langserver");
        let hit = d.find("python", &s, None, Some(&path), later + MISS_RECHECK * 10);
        assert!(matches!(&hit, Lookup::Found(f) if f.candidate.name == "pylsp"));
        let changed = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(5));
        let hit = d.find("python", &s, changed, Some(&path), later);
        assert!(matches!(&hit, Lookup::Found(f) if f.candidate.name == "pyright-langserver"));
        // Absolute commands are checked directly.
        let abs = exe(&dir, "abs-ls");
        assert_eq!(
            which_in(&abs.to_string_lossy(), None, &dir),
            Some(abs.clone())
        );
        assert_eq!(
            which_in(&dir.join("none").to_string_lossy(), None, &dir),
            None
        );
        assert_eq!(which_in("./abs-ls", None, &dir), None, "no relative paths");
        let off = LspSettings {
            enabled: false,
            ..Default::default()
        };
        assert_eq!(
            d.find("python", &off, changed, Some(&path), later),
            Lookup::Disabled
        );
    }
}
