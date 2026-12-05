//! The search panel's model (spec 015 contracts/desktop.md "Search panel"): 300 ms debounce
//! (2+ characters) or Enter at once, every edit cancelling the running search, grouped
//! results and the summary line.

use std::time::{Duration, Instant};

use divider_client::{SearchFile, SearchSummary};

pub const DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Debug, Default)]
pub struct SearchModel {
    /// Bumped by every edit: results of an older run are dropped.
    pub generation: u64,
    pub due: Option<Instant>,
    pub running: bool,
    pub results: Vec<SearchFile>,
    pub collapsed: std::collections::BTreeSet<String>,
    pub summary: Option<SearchSummary>,
    pub error: Option<String>,
}

/// What the view must do after an input event.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Cancel what runs (if anything) and wait.
    Cancel,
    /// Cancel and start generation `n` now.
    Start(u64),
}

impl SearchModel {
    /// The query or an option changed at `now`.
    pub fn edited(&mut self, query: &str, now: Instant) -> Step {
        self.generation += 1;
        self.running = false;
        self.due = (query.chars().count() >= 2).then(|| now + DEBOUNCE);
        Step::Cancel
    }

    /// Enter: run at once (any non-empty query).
    pub fn enter(&mut self, query: &str) -> Option<Step> {
        if query.is_empty() {
            return None;
        }
        self.due = None;
        Some(self.start())
    }

    /// Esc: stop the running search.
    pub fn escape(&mut self) -> Step {
        self.generation += 1;
        self.running = false;
        self.due = None;
        Step::Cancel
    }

    /// The debounce ran out.
    pub fn tick(&mut self, now: Instant) -> Option<Step> {
        if self.due.is_some_and(|t| now >= t) {
            self.due = None;
            return Some(self.start());
        }
        None
    }

    fn start(&mut self) -> Step {
        self.generation += 1;
        self.running = true;
        self.results.clear();
        self.summary = None;
        self.error = None;
        Step::Start(self.generation)
    }

    /// A result of generation `generation`; dropped when stale.
    pub fn file(&mut self, generation: u64, f: SearchFile) {
        if generation == self.generation {
            self.results.push(f);
        }
    }

    pub fn done(&mut self, generation: u64, s: SearchSummary) {
        if generation == self.generation {
            self.running = false;
            self.summary = Some(s);
        }
    }

    pub fn failed(&mut self, generation: u64, message: String) {
        if generation == self.generation {
            self.running = false;
            self.error = Some(message);
        }
    }

    /// The connection dropped and the search runs again: results replaced.
    pub fn restarted(&mut self, generation: u64) {
        if generation == self.generation {
            self.results.clear();
        }
    }

    /// The summary line and whether it is an error.
    pub fn line(&self) -> Option<(String, bool)> {
        if let Some(e) = &self.error {
            return Some((e.clone(), true));
        }
        if self.running {
            let n: usize = self.results.len();
            return Some((format!("Searching… {n} files with results"), false));
        }
        let s = self.summary.as_ref()?;
        if s.truncated {
            return Some((
                "Showing the first 10,000 results — refine the search".into(),
                false,
            ));
        }
        if s.matches == 0 {
            return Some(("No results".into(), false));
        }
        let secs = f64::from(s.ms) / 1000.0;
        Some((
            format!("{} results in {} files · {secs:.1} s", s.matches, s.files),
            false,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> SearchFile {
        SearchFile {
            file: name.into(),
            path: format!("/p/{name}"),
            matches: Vec::new(),
            more: false,
        }
    }

    #[test]
    fn debounce_enter_and_cancel_on_edit() {
        let mut m = SearchModel::default();
        let t = Instant::now();
        assert_eq!(m.edited("a", t), Step::Cancel);
        assert!(m.due.is_none(), "one character waits for Enter");
        m.edited("ab", t);
        assert!(m.tick(t + Duration::from_millis(299)).is_none());
        let Some(Step::Start(g)) = m.tick(t + DEBOUNCE) else {
            panic!()
        };
        m.file(g, file("a.rs"));
        assert!(m.line().unwrap().0.starts_with("Searching…"));
        // An edit cancels: results of the old run are dropped.
        m.edited("abc", t);
        m.file(g, file("late.rs"));
        assert_eq!(m.results.len(), 1);
        let Some(Step::Start(g2)) = m.enter("abc") else {
            panic!()
        };
        assert!(m.results.is_empty());
        m.file(g2, file("b.rs"));
        m.done(
            g2,
            SearchSummary {
                done: true,
                files: 1,
                matches: 48,
                searched: 9,
                truncated: false,
                ms: 400,
            },
        );
        assert_eq!(m.line().unwrap().0, "48 results in 1 files · 0.4 s");
        assert_eq!(m.escape(), Step::Cancel);
        assert!(m.enter("").is_none());
        m.restarted(m.generation);
    }
}
