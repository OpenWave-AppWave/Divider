//! Transfers' model (spec 015 research R14, contracts/desktop.md "Transfers"): the window's
//! list with one running transfer per host and direction, conflict decisions before uploads
//! and downloads, where a drop lands, and the rows' phrases.

use std::time::{Duration, Instant};

use divider_client::{Conflict, Progress};

/// Finished rows disappear after this.
pub const DONE_FOR: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    /// Hashing before an upload.
    Checking,
    Running,
    /// The host dropped; the client library resumes.
    Waiting,
    Done(Instant),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: u64,
    pub host: String,
    pub direction: Direction,
    /// Local path (up) or host path (down).
    pub source: String,
    /// Host folder (up) or local folder (down).
    pub dest: String,
    pub name: String,
    pub is_dir: bool,
    pub conflict: Conflict,
    pub progress: Progress,
    pub state: State,
}

/// The window's transfers.
#[derive(Debug, Default)]
pub struct TransferList {
    pub items: Vec<Item>,
    next: u64,
}

impl TransferList {
    /// Queues a transfer; its id.
    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        host: &str,
        direction: Direction,
        source: String,
        dest: String,
        name: String,
        is_dir: bool,
        conflict: Conflict,
    ) -> u64 {
        self.next += 1;
        self.items.push(Item {
            id: self.next,
            host: host.to_owned(),
            direction,
            source,
            dest,
            name,
            is_dir,
            conflict,
            progress: Progress::default(),
            state: State::Queued,
        });
        self.next
    }

    fn busy(&self, host: &str, direction: Direction) -> bool {
        self.items.iter().any(|i| {
            i.host == host
                && i.direction == direction
                && matches!(i.state, State::Checking | State::Running | State::Waiting)
        })
    }

    /// Queued transfers that may start now (first in line per host and direction), marked
    /// running.
    pub fn start_ready(&mut self) -> Vec<Item> {
        let mut started = Vec::new();
        for ix in 0..self.items.len() {
            let (host, dir) = (self.items[ix].host.clone(), self.items[ix].direction);
            if self.items[ix].state == State::Queued && !self.busy(&host, dir) {
                self.items[ix].state = if dir == Direction::Up && !self.items[ix].is_dir {
                    State::Checking
                } else {
                    State::Running
                };
                started.push(self.items[ix].clone());
            }
        }
        started
    }

    fn get(&mut self, id: u64) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    pub fn progress(&mut self, id: u64, p: Progress) {
        if let Some(i) = self.get(id) {
            i.progress = p;
            if matches!(i.state, State::Checking | State::Waiting) {
                i.state = State::Running;
            }
        }
    }

    pub fn waiting(&mut self, id: u64) {
        if let Some(i) = self.get(id) {
            i.state = State::Waiting;
        }
    }

    pub fn finished(&mut self, id: u64, result: Result<(), String>, now: Instant) {
        if let Some(i) = self.get(id) {
            i.state = match result {
                Ok(()) => State::Done(now),
                Err(e) => State::Failed(e),
            };
        }
    }

    /// Retry of a failed row: queued again.
    pub fn retry(&mut self, id: u64) {
        if let Some(i) = self.get(id) {
            i.state = State::Queued;
            i.progress = Progress::default();
        }
    }

    pub fn dismiss(&mut self, id: u64) {
        self.items.retain(|i| i.id != id);
    }

    /// Removes rows finished more than a minute before `now`; whether any went.
    pub fn sweep(&mut self, now: Instant) -> bool {
        let before = self.items.len();
        self.items
            .retain(|i| !matches!(i.state, State::Done(t) if now.duration_since(t) >= DONE_FOR));
        before != self.items.len()
    }

    /// Running (not queued, finished or failed) rows.
    pub fn running(&self) -> usize {
        self.items
            .iter()
            .filter(|i| matches!(i.state, State::Checking | State::Running | State::Waiting))
            .count()
    }
}

/// `1.2 of 3.4 GB · 12 MB/s`, `Checking…`, `Waiting for vps…`, `Queued`, `Failed: …`.
pub fn phrase(item: &Item, rate: Option<u64>) -> String {
    use crate::files::human_size;
    match &item.state {
        State::Queued => "Queued".into(),
        State::Checking => "Checking…".into(),
        State::Waiting => format!("Waiting for {}…", item.host),
        State::Done(_) => "Done".into(),
        State::Failed(e) => format!("Failed: {e}"),
        State::Running => {
            let total = item
                .progress
                .total
                .map(|t| format!(" of {}", human_size(t)))
                .unwrap_or_default();
            let rate = rate
                .map(|r| format!(" · {}/s", human_size(r)))
                .unwrap_or_default();
            format!("{}{total}{rate}", human_size(item.progress.done))
        }
    }
}

/// A name about to be transferred and whether it exists at the destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub is_dir: bool,
    pub exists: bool,
}

/// The conflicts dialog's content: the clashing names (≤ 5 shown + "and N more") and
/// whether "Replace" is offered (never for folders).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictPrompt {
    pub title: String,
    pub names: Vec<String>,
    pub more: usize,
    pub replace: bool,
}

pub fn conflict_prompt(items: &[Candidate], folder: &str) -> Option<ConflictPrompt> {
    let clashing: Vec<&Candidate> = items.iter().filter(|c| c.exists).collect();
    if clashing.is_empty() {
        return None;
    }
    let n = clashing.len();
    let title = if n == 1 {
        format!("{} already exists in {folder}", clashing[0].name)
    } else {
        format!("{n} items already exist in {folder}")
    };
    Some(ConflictPrompt {
        title,
        names: clashing.iter().take(5).map(|c| c.name.clone()).collect(),
        more: n.saturating_sub(5),
        replace: clashing.iter().all(|c| !c.is_dir),
    })
}

/// The owner's answer to the conflicts dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Replace,
    KeepBoth,
    Skip,
}

/// Per item: `None` = skip, else how to send it. New items create only; with "apply to all"
/// off only the first conflict takes the choice (the rest ask again, here: skip).
pub fn decide(items: &[Candidate], choice: Choice, apply_to_all: bool) -> Vec<Option<Conflict>> {
    let mut first = true;
    items
        .iter()
        .map(|c| {
            if !c.exists {
                return Some(Conflict::Fail);
            }
            let applies = apply_to_all || std::mem::replace(&mut first, false);
            if !applies {
                return None;
            }
            match choice {
                Choice::Skip => None,
                Choice::KeepBoth => Some(Conflict::KeepBoth),
                // Folders are never replaced.
                Choice::Replace if c.is_dir => Some(Conflict::KeepBoth),
                Choice::Replace => Some(Conflict::Replace),
            }
        })
        .collect()
}

/// Where a drop on a tree row lands: a folder row → that folder; a file → its folder; empty
/// space (`None`) → the root.
pub fn drop_folder(row: Option<(&str, bool)>, root: &str) -> String {
    match row {
        Some((path, true)) => path.to_owned(),
        Some((path, false)) => crate::files::explorer::parent_of(path)
            .unwrap_or(root)
            .to_owned(),
        None => root.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_per_host_and_direction() {
        let mut t = TransferList::default();
        let a = t.push(
            "vps",
            Direction::Up,
            "a".into(),
            "~".into(),
            "a".into(),
            false,
            Conflict::Fail,
        );
        let b = t.push(
            "vps",
            Direction::Up,
            "b".into(),
            "~".into(),
            "b".into(),
            false,
            Conflict::Fail,
        );
        let c = t.push(
            "vps",
            Direction::Down,
            "c".into(),
            "C:\\".into(),
            "c".into(),
            true,
            Conflict::Fail,
        );
        let d = t.push(
            "gpu",
            Direction::Up,
            "d".into(),
            "~".into(),
            "d".into(),
            true,
            Conflict::Fail,
        );
        let started: Vec<u64> = t.start_ready().iter().map(|i| i.id).collect();
        assert_eq!(started, [a, c, d]);
        assert_eq!(t.items[0].state, State::Checking, "files hash first");
        assert!(t.start_ready().is_empty(), "b waits for a");
        t.waiting(a);
        assert_eq!(phrase(&t.items[0], None), "Waiting for vps…");
        let now = Instant::now();
        t.finished(a, Ok(()), now);
        assert_eq!(t.start_ready()[0].id, b);
        t.finished(b, Err("disk full".into()), now);
        assert_eq!(phrase(&t.items[1], None), "Failed: disk full");
        assert_eq!(t.running(), 2);
        assert!(!t.sweep(now + Duration::from_secs(59)));
        assert!(t.sweep(now + DONE_FOR));
        assert_eq!(t.items.len(), 3, "failed rows stay");
        t.retry(b);
        assert_eq!(t.items[0].state, State::Queued);
        t.dismiss(b);
        assert_eq!(t.items.len(), 2);
    }

    #[test]
    fn progress_phrase() {
        let mut t = TransferList::default();
        let a = t.push(
            "vps",
            Direction::Down,
            "x".into(),
            "/tmp".into(),
            "x".into(),
            false,
            Conflict::Fail,
        );
        t.start_ready();
        t.progress(
            a,
            Progress {
                done: 1_288_490_189,
                total: Some(3_650_722_201),
                files: None,
            },
        );
        assert_eq!(
            phrase(&t.items[0], Some(12_582_912)),
            "1.2 GB of 3.4 GB · 12 MB/s"
        );
    }

    #[test]
    fn conflicts_and_decisions() {
        let c = |name: &str, is_dir, exists| Candidate {
            name: name.into(),
            is_dir,
            exists,
        };
        let items = [
            c("a.txt", false, true),
            c("new", false, false),
            c("dir", true, true),
        ];
        let p = conflict_prompt(&items, "src").unwrap();
        assert_eq!(p.title, "2 items already exist in src");
        assert!(!p.replace, "a folder among the conflicts hides Replace");
        assert!(conflict_prompt(&items[..1], "src").unwrap().replace);
        assert!(conflict_prompt(&items[1..2], "src").is_none());
        assert_eq!(
            decide(&items, Choice::Replace, true),
            [
                Some(Conflict::Replace),
                Some(Conflict::Fail),
                Some(Conflict::KeepBoth)
            ]
        );
        assert_eq!(
            decide(&items, Choice::KeepBoth, false),
            [Some(Conflict::KeepBoth), Some(Conflict::Fail), None]
        );
        assert_eq!(
            decide(&items, Choice::Skip, true),
            [None, Some(Conflict::Fail), None]
        );
        let many: Vec<Candidate> = (0..8).map(|i| c(&format!("f{i}"), false, true)).collect();
        let p = conflict_prompt(&many, "x").unwrap();
        assert_eq!((p.names.len(), p.more), (5, 3));
    }

    #[test]
    fn drop_targets() {
        assert_eq!(drop_folder(Some(("/p/src", true)), "/p"), "/p/src");
        assert_eq!(drop_folder(Some(("/p/src/a.rs", false)), "/p"), "/p/src");
        assert_eq!(drop_folder(None, "/p"), "/p");
    }
}
