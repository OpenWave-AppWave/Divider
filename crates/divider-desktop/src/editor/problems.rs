//! The Problems list (spec 016 contracts/desktop.md "Problems view"): the
//! latest diagnostics of every language server of a window and host,
//! filtered, sorted by path then position, capped, with truncation notes,
//! and F8 / Shift+F8 order within a file.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use divider_client::HostPlatform;
use divider_client::lsp::uri_to_path;
use serde_json::Value;

/// Rows shown at most.
pub const ROWS_MAX: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    fn from_lsp(n: Option<u64>) -> Severity {
        match n {
            Some(1) | None => Severity::Error,
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            _ => Severity::Hint,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Severity::Error => "Error",
            Severity::Warning => "Warning",
            Severity::Info => "Info",
            Severity::Hint => "Hint",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    /// LSP positions (0-based, in the server's encoding).
    pub start: (u32, u32),
    pub end: (u32, u32),
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
}

impl Problem {
    /// `rustc(E0308)`.
    pub fn origin(&self) -> Option<String> {
        match (&self.source, &self.code) {
            (Some(s), Some(c)) => Some(format!("{s}({c})")),
            (Some(s), None) => Some(s.clone()),
            (None, Some(c)) => Some(c.clone()),
            (None, None) => None,
        }
    }

    /// `Ln 12, Col 4`.
    pub fn place(&self) -> String {
        format!("Ln {}, Col {}", self.start.0 + 1, self.start.1 + 1)
    }
}

fn pos(v: &Value) -> (u32, u32) {
    (
        v["line"].as_u64().unwrap_or(0) as u32,
        v["character"].as_u64().unwrap_or(0) as u32,
    )
}

/// The problems of one `publishDiagnostics` (path, problems).
pub fn parse_publish(params: &Value, platform: HostPlatform) -> Option<(String, Vec<Problem>)> {
    let path = uri_to_path(params["uri"].as_str()?, platform)?;
    let problems = params["diagnostics"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|d| Problem {
                    path: path.clone(),
                    start: pos(&d["range"]["start"]),
                    end: pos(&d["range"]["end"]),
                    severity: Severity::from_lsp(d["severity"].as_u64()),
                    message: d["message"].as_str().unwrap_or("").to_owned(),
                    source: d["source"].as_str().map(str::to_owned),
                    code: match &d["code"] {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    },
                })
                .collect()
        })
        .unwrap_or_default();
    Some((path, problems))
}

/// Which severities are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filters {
    pub errors: bool,
    pub warnings: bool,
    pub info: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Filters {
            errors: true,
            warnings: true,
            info: true,
        }
    }
}

impl Filters {
    fn shows(&self, s: Severity) -> bool {
        match s {
            Severity::Error => self.errors,
            Severity::Warning => self.warnings,
            Severity::Info => self.info,
            Severity::Hint => false,
        }
    }
}

/// A file group of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGroup<'a> {
    pub path: &'a str,
    pub problems: Vec<&'a Problem>,
}

#[derive(Debug, Default)]
pub struct ProblemsModel {
    /// Server key (`server` + root) → path → problems.
    by_server: HashMap<String, BTreeMap<String, Vec<Problem>>>,
    /// Server key → paths with cut diagnostics, and whether the server's were cut.
    truncated: HashMap<String, (BTreeSet<String>, bool)>,
    pub filters: Filters,
}

impl ProblemsModel {
    /// A server's stream is ready (again): its old entries go.
    pub fn reset_server(&mut self, server: &str) {
        self.by_server.remove(server);
        self.truncated.remove(server);
    }

    pub fn publish(&mut self, server: &str, path: String, problems: Vec<Problem>) {
        let files = self.by_server.entry(server.to_owned()).or_default();
        if problems.is_empty() {
            files.remove(&path);
        } else {
            files.insert(path, problems);
        }
    }

    pub fn truncated(&mut self, server: &str, path: Option<String>) {
        let t = self.truncated.entry(server.to_owned()).or_default();
        match path {
            Some(p) => {
                t.0.insert(p);
            }
            None => t.1 = true,
        }
    }

    /// Every problem of `path` (hints included), sorted by position.
    pub fn of_file(&self, path: &str) -> Vec<&Problem> {
        let mut v: Vec<&Problem> = self
            .by_server
            .values()
            .filter_map(|f| f.get(path))
            .flatten()
            .collect();
        v.sort_by_key(|p| (p.start, p.severity));
        v
    }

    /// Error, warning and info counts (hints are never listed).
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut c = (0, 0, 0);
        for p in self.by_server.values().flat_map(|f| f.values()).flatten() {
            match p.severity {
                Severity::Error => c.0 += 1,
                Severity::Warning => c.1 += 1,
                Severity::Info => c.2 += 1,
                Severity::Hint => {}
            }
        }
        c
    }

    /// Listed problems (with the filters).
    pub fn listed(&self) -> usize {
        let (e, w, i) = self.counts();
        [
            (self.filters.errors, e),
            (self.filters.warnings, w),
            (self.filters.info, i),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| n)
        .sum()
    }

    /// File groups sorted by path, problems by position; at most `ROWS_MAX`
    /// problems in all, and the total.
    pub fn groups(&self) -> (Vec<FileGroup<'_>>, usize) {
        let mut by_path: BTreeMap<&str, Vec<&Problem>> = BTreeMap::new();
        for files in self.by_server.values() {
            for (path, ps) in files {
                let shown = ps.iter().filter(|p| self.filters.shows(p.severity));
                by_path.entry(path).or_default().extend(shown);
            }
        }
        let total = by_path.values().map(Vec::len).sum();
        let mut left = ROWS_MAX;
        let mut out = Vec::new();
        for (path, mut ps) in by_path {
            if ps.is_empty() {
                continue;
            }
            if left == 0 {
                break;
            }
            ps.sort_by_key(|p| (p.start, p.severity));
            ps.truncate(left);
            left -= ps.len();
            out.push(FileGroup { path, problems: ps });
        }
        (out, total)
    }

    /// Notes for cut diagnostics: per file, then per server.
    pub fn truncation_notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut servers: Vec<_> = self.truncated.iter().collect();
        servers.sort_by_key(|(k, _)| k.as_str());
        for (server, (files, all)) in servers {
            for f in files {
                out.push(format!(
                    "Some problems were not kept (more than 500 in {})",
                    f.rsplit(['/', '\\']).next().unwrap_or(f)
                ));
            }
            if *all {
                let name = server.split('\u{0}').next().unwrap_or(server);
                out.push(format!(
                    "Some problems were not kept (more than 20,000 from {name})"
                ));
            }
        }
        out
    }

    /// F8 / Shift+F8: the next (or previous) problem of `path` after (or
    /// before) `at`, wrapping.
    pub fn step(&self, path: &str, at: (u32, u32), forward: bool) -> Option<&Problem> {
        let ps = self.of_file(path);
        if forward {
            ps.iter().find(|p| p.start > at).or(ps.first()).copied()
        } else {
            ps.iter()
                .rev()
                .find(|p| p.start < at)
                .or(ps.last())
                .copied()
        }
    }

    /// Whether any server has entries.
    pub fn has_servers(&self) -> bool {
        !self.by_server.is_empty()
    }
}

/// The key of a server in a window: name and root.
pub fn server_key(server: &str, root: &str) -> String {
    format!("{server}\u{0}{root}")
}

/// A server's pushed and pulled diagnostics of one file as one list; a
/// diagnostic in both (a server that does both for the same check) once.
pub fn merge(pushed: &[Value], pulled: &[Value]) -> Vec<Value> {
    let mut all = pushed.to_vec();
    all.extend(pulled.iter().filter(|d| !pushed.contains(d)).cloned());
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(path: &str, line: u32, s: Severity) -> Problem {
        Problem {
            path: path.into(),
            start: (line, 0),
            end: (line, 1),
            severity: s,
            message: format!("m{line}"),
            source: Some("rustc".into()),
            code: Some("E1".into()),
        }
    }

    #[test]
    fn merge_keeps_both_sources_once() {
        let a = json!({"message": "a"});
        let b = json!({"message": "b"});
        let c = json!({"message": "c"});
        assert_eq!(
            merge(&[a.clone(), b.clone()], &[b.clone(), c.clone()]),
            [a.clone(), b, c.clone()]
        );
        assert_eq!(merge(&[], std::slice::from_ref(&c)), [c]);
        assert_eq!(merge(std::slice::from_ref(&a), &[]), [a]);
    }

    #[test]
    fn merge_replace_filters_sort_and_cap() {
        let mut m = ProblemsModel::default();
        let ra = server_key("rust-analyzer", "/p");
        let ts = server_key("tsls", "/p");
        m.publish(
            &ra,
            "/p/b.rs".into(),
            vec![
                p("/p/b.rs", 5, Severity::Error),
                p("/p/b.rs", 1, Severity::Warning),
            ],
        );
        m.publish(
            &ts,
            "/p/a.ts".into(),
            vec![
                p("/p/a.ts", 2, Severity::Info),
                p("/p/a.ts", 3, Severity::Hint),
            ],
        );
        assert_eq!(m.counts(), (1, 1, 1));
        let (groups, total) = m.groups();
        assert_eq!(total, 3, "hints are not listed");
        assert_eq!(groups[0].path, "/p/a.ts");
        assert_eq!(
            groups[1]
                .problems
                .iter()
                .map(|p| p.start.0)
                .collect::<Vec<_>>(),
            [1, 5]
        );
        m.filters.warnings = false;
        assert_eq!(m.listed(), 2);
        assert_eq!(m.groups().0[1].problems.len(), 1);
        m.filters = Filters::default();
        // A new ready replaces the server's entries; an empty publish clears a file.
        m.reset_server(&ra);
        assert_eq!(m.counts(), (0, 0, 1));
        m.publish(&ts, "/p/a.ts".into(), vec![]);
        assert!(m.groups().0.is_empty());
        // Cap.
        let many: Vec<Problem> = (0..12_000)
            .map(|i| p("/p/x.rs", i, Severity::Error))
            .collect();
        m.publish(&ra, "/p/x.rs".into(), many);
        let (groups, total) = m.groups();
        assert_eq!((groups[0].problems.len(), total), (ROWS_MAX, 12_000));
        m.truncated(&ra, Some("/p/x.rs".into()));
        m.truncated(&ra, None);
        assert_eq!(
            m.truncation_notes(),
            [
                "Some problems were not kept (more than 500 in x.rs)",
                "Some problems were not kept (more than 20,000 from rust-analyzer)"
            ]
        );
    }

    #[test]
    fn parse_and_navigate() {
        let params = json!({"uri": "file:///p/a%20b.rs", "diagnostics": [
            {"range": {"start": {"line": 3, "character": 4}, "end": {"line": 3, "character": 9}},
             "severity": 2, "message": "unused", "source": "rustc", "code": 1},
            {"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}}, "message": "bad"}
        ]});
        let (path, ps) = parse_publish(&params, HostPlatform::Unix).unwrap();
        assert_eq!(path, "/p/a b.rs");
        assert_eq!(ps[0].severity, Severity::Warning);
        assert_eq!(ps[0].origin().as_deref(), Some("rustc(1)"));
        assert_eq!(ps[0].place(), "Ln 4, Col 5");
        assert_eq!(ps[1].severity, Severity::Error, "no severity: error");
        let mut m = ProblemsModel::default();
        m.publish("s", path.clone(), ps);
        assert_eq!(m.step(&path, (0, 0), true).unwrap().start, (1, 0));
        assert_eq!(m.step(&path, (1, 0), true).unwrap().start, (3, 4));
        assert_eq!(m.step(&path, (3, 4), true).unwrap().start, (1, 0), "wraps");
        assert_eq!(
            m.step(&path, (1, 0), false).unwrap().start,
            (3, 4),
            "wraps back"
        );
        assert!(m.step("/other", (0, 0), true).is_none());
    }
}
