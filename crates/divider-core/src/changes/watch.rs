//! Daemon-side refresh (spec 017 research R9): one loop per watched
//! working tree combining 015's watch hub (in-daemon subscriber), status
//! triggers and an adaptive poll; the head list's fingerprint decides
//! whether `changes.changed {list}` goes out, checkpoints give `{turns}`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use divider_proto::Priority;
use divider_proto::changes::ChangesChanged;
use divider_proto::rpc::{self, Message, method};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::Outbox;
use crate::fs::watch::WatchHub;

/// Poll floor while a session of the tree is in a turn, and otherwise.
pub const POLL_WORKING: Duration = Duration::from_secs(2);
pub const POLL_IDLE: Duration = Duration::from_secs(10);
pub const POLL_MAX: Duration = Duration::from_secs(60);
pub const DEBOUNCE: Duration = Duration::from_millis(300);
/// At most one notification per second per tree (and so per connection).
pub const RATE: Duration = Duration::from_secs(1);
/// Folders of listed entries watched besides the fixed ones.
pub const MAX_FOLDERS: usize = 256;

/// Why the loop should look again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// A status change of a session of this tree.
    Status,
    /// A checkpoint was written or deleted here.
    Turns,
}

/// The head list's fingerprint and its entries' folders (blocking).
pub type ListFn = Box<dyn Fn() -> Option<([u8; 32], Vec<PathBuf>)> + Send + Sync>;

/// What the loop needs from the service.
pub struct Source {
    pub list: ListFn,
    /// A session of this tree is in a turn.
    pub working: Box<dyn Fn() -> bool + Send + Sync>,
    /// Always watched: root, git dir, the branch ref's folder.
    pub fixed: Vec<PathBuf>,
    pub hub: Option<Arc<WatchHub>>,
}

/// Connections watching one tree.
pub type Conns = Arc<Mutex<HashMap<u64, Outbox>>>;

/// One watched tree: its connections and loop.
pub struct TreeWatch {
    pub conns: Conns,
    trigger: mpsc::UnboundedSender<Trigger>,
    task: tokio::task::JoinHandle<()>,
}

impl TreeWatch {
    pub fn start(root: String, src: Source) -> TreeWatch {
        let conns: Conns = Arc::default();
        let (tx, rx) = mpsc::unbounded_channel();
        let c = conns.clone();
        let task = tokio::spawn(run(root, src, rx, move |n| {
            for out in c.lock().expect("conns").values() {
                send(out, &n);
            }
        }));
        TreeWatch {
            conns,
            trigger: tx,
            task,
        }
    }

    pub fn trigger(&self, t: Trigger) {
        let _ = self.trigger.send(t);
    }
}

impl Drop for TreeWatch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Sends `changes.changed` at Control priority.
pub fn send(out: &Outbox, n: &ChangesChanged) {
    let msg = Message::notification(method::CHANGES_CHANGED, n);
    if let Ok(frame) = rpc::control_frame(&msg) {
        let _ = out.send((Priority::Control, frame));
    }
}

/// The poll interval after a list that took `took`.
pub fn interval(working: bool, took: Duration) -> Duration {
    let floor = if working { POLL_WORKING } else { POLL_IDLE };
    floor.max(took * 10).min(POLL_MAX)
}

async fn run(
    root: String,
    src: Source,
    mut rx: mpsc::UnboundedReceiver<Trigger>,
    notify: impl Fn(ChangesChanged),
) {
    let src = Arc::new(src);
    let mut sub = src
        .hub
        .as_ref()
        .map(|h| h.subscribe_internal(src.fixed.clone()));
    let mut every = POLL_IDLE;
    let mut fingerprint: Option<[u8; 32]> = None;
    let mut last_sent: Option<Instant> = None;
    let mut first = true;
    loop {
        let (mut list, mut turns) = (first, false);
        if !first {
            tokio::select! {
                Some(_) = async { match sub.as_mut() { Some(s) => s.rx.recv().await, None => std::future::pending().await } } => list = true,
                t = rx.recv() => match t {
                    None => return,
                    Some(Trigger::Turns) => turns = true,
                    Some(Trigger::Status) => list = true,
                },
                () = tokio::time::sleep(every) => list = true,
            }
            // Debounce: until 300 ms pass without another trigger.
            loop {
                tokio::select! {
                    Some(_) = async { match sub.as_mut() { Some(s) => s.rx.recv().await, None => std::future::pending().await } } => list = true,
                    t = rx.recv() => match t {
                        None => return,
                        Some(Trigger::Turns) => turns = true,
                        Some(Trigger::Status) => list = true,
                    },
                    () = tokio::time::sleep(DEBOUNCE) => break,
                }
            }
        }
        let mut list_changed = false;
        if list {
            let started = Instant::now();
            let s = src.clone();
            let r = tokio::task::spawn_blocking(move || (s.list)())
                .await
                .ok()
                .flatten();
            every = interval((src.working)(), started.elapsed());
            if let Some((fp, folders)) = r {
                list_changed = !first && fingerprint != Some(fp);
                fingerprint = Some(fp);
                if let Some(sub) = &sub {
                    let mut paths = src.fixed.clone();
                    for f in folders {
                        if paths.len() >= src.fixed.len() + MAX_FOLDERS {
                            break;
                        }
                        if !paths.contains(&f) {
                            paths.push(f);
                        }
                    }
                    sub.set_paths(paths);
                }
            }
        }
        first = false;
        // A running turn's files may change with any change of the tree.
        let list_flag = list_changed || (turns && (src.working)());
        if !list_flag && !turns {
            continue;
        }
        if let Some(t) = last_sent {
            let wait = RATE.saturating_sub(t.elapsed());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
        last_sent = Some(Instant::now());
        notify(ChangesChanged {
            root: root.clone(),
            list: list_flag,
            turns,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

    struct Fake {
        fp: Arc<AtomicU8>,
        working: Arc<AtomicBool>,
        lists: Arc<std::sync::atomic::AtomicUsize>,
    }

    fn start() -> (
        TreeWatch,
        Fake,
        mpsc::UnboundedReceiver<(Priority, Vec<u8>)>,
    ) {
        let fake = Fake {
            fp: Arc::default(),
            working: Arc::default(),
            lists: Arc::default(),
        };
        let (fp, w, n) = (fake.fp.clone(), fake.working.clone(), fake.lists.clone());
        let src = Source {
            list: Box::new(move || {
                n.fetch_add(1, Ordering::SeqCst);
                Some(([fp.load(Ordering::SeqCst); 32], Vec::new()))
            }),
            working: Box::new(move || w.load(Ordering::SeqCst)),
            fixed: Vec::new(),
            hub: None,
        };
        let tw = TreeWatch::start("/r".into(), src);
        let (out, rx) = mpsc::unbounded_channel();
        tw.conns.lock().unwrap().insert(1, out);
        (tw, fake, rx)
    }

    fn notes(rx: &mut mpsc::UnboundedReceiver<(Priority, Vec<u8>)>) -> Vec<ChangesChanged> {
        let mut v = Vec::new();
        while let Ok((_, f)) = rx.try_recv() {
            let divider_proto::Frame::Control(json) =
                divider_proto::Frame::decode(&f).unwrap().unwrap().0
            else {
                panic!()
            };
            if let Message::Notification { params, .. } = Message::decode(&json).unwrap() {
                v.push(serde_json::from_value(params).unwrap());
            }
        }
        v
    }

    async fn settle(d: Duration) {
        tokio::time::sleep(d).await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn no_notification_without_a_change_one_after() {
        let (tw, fake, mut rx) = start();
        settle(Duration::from_millis(50)).await;
        tw.trigger(Trigger::Status);
        settle(Duration::from_secs(1)).await;
        assert!(notes(&mut rx).is_empty());
        fake.fp.store(1, Ordering::SeqCst);
        tw.trigger(Trigger::Status);
        settle(Duration::from_secs(1)).await;
        let n = notes(&mut rx);
        assert_eq!(n.len(), 1);
        assert!(n[0].list && !n[0].turns);
        tw.trigger(Trigger::Turns);
        settle(Duration::from_secs(2)).await;
        let n = notes(&mut rx);
        assert_eq!(n.len(), 1);
        assert!(n[0].turns && !n[0].list);
    }

    #[tokio::test(start_paused = true)]
    async fn the_poll_runs_faster_while_a_session_works() {
        let (_tw, fake, mut rx) = start();
        settle(Duration::from_millis(50)).await;
        let base = fake.lists.load(Ordering::SeqCst);
        settle(Duration::from_secs(9)).await;
        assert_eq!(fake.lists.load(Ordering::SeqCst), base, "idle: 10 s poll");
        settle(Duration::from_secs(2)).await;
        assert_eq!(fake.lists.load(Ordering::SeqCst), base + 1);
        fake.working.store(true, Ordering::SeqCst);
        settle(Duration::from_secs(11)).await; // next idle poll picks up the gate
        let mid = fake.lists.load(Ordering::SeqCst);
        settle(Duration::from_secs(5)).await;
        assert!(
            fake.lists.load(Ordering::SeqCst) >= mid + 2,
            "2 s poll while working"
        );
        // A change found by the poll is notified.
        fake.fp.store(9, Ordering::SeqCst);
        settle(Duration::from_secs(3)).await;
        assert!(notes(&mut rx).iter().any(|n| n.list));
    }

    #[test]
    fn the_interval_backs_off_with_list_cost() {
        assert_eq!(interval(true, Duration::from_millis(10)), POLL_WORKING);
        assert_eq!(interval(false, Duration::from_millis(10)), POLL_IDLE);
        assert_eq!(
            interval(true, Duration::from_secs(1)),
            Duration::from_secs(10)
        );
        assert_eq!(interval(false, Duration::from_secs(9)), POLL_MAX);
    }

    #[tokio::test(start_paused = true)]
    async fn notifications_are_at_most_one_per_second() {
        let (tw, fake, mut rx) = start();
        settle(Duration::from_millis(50)).await;
        for i in 1..=5u8 {
            fake.fp.store(i, Ordering::SeqCst);
            tw.trigger(Trigger::Status);
            settle(Duration::from_millis(400)).await;
        }
        let n = notes(&mut rx).len();
        assert!((1..=3).contains(&n), "{n} notifications in 2 s");
    }
}
