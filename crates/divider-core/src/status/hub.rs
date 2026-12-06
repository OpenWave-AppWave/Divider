//! Status subscriptions: every session publishes here; subscribed
//! connections get a snapshot first, then each change in order. One lock
//! covers the snapshot, the subscriber list and every publication, so a
//! subscriber never misses or reorders a change around its snapshot.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock, mpsc};

use divider_proto::Priority;
use divider_proto::rpc::{
    self, Message, RemovedNotice, SessionStatus, StatusEntry, StatusSnapshot, method,
};

use crate::usage::{Event, Usage};
use crate::{Outbox, log};

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
    /// The usage worker hears every status change (spec 014).
    usage: OnceLock<mpsc::Sender<Event>>,
    /// The ports table hears sessions' URL hints and removals (spec 018).
    ports: OnceLock<std::sync::Arc<crate::ports::Ports>>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub").finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct Inner {
    /// Live sessions only: publications for other ids are ignored.
    statuses: BTreeMap<u64, SessionStatus>,
    /// (connection id, its outbox, wants usage)
    subs: Vec<(u64, Outbox, bool)>,
    /// In-daemon observers (spec 017): every change, unthrottled.
    observers: Vec<tokio::sync::mpsc::UnboundedSender<Observed>>,
}

/// What an in-daemon observer hears, in publication order.
#[derive(Debug, Clone, PartialEq)]
pub enum Observed {
    Changed(u64, SessionStatus),
    Removed(u64),
}

impl Inner {
    fn broadcast(&mut self, msg: &Message) {
        let frame = match rpc::control_frame(msg) {
            Ok(f) => f,
            Err(e) => return log!("status notification dropped: {e}"),
        };
        self.subs
            .retain(|(_, out, _)| out.send((Priority::Control, frame.clone())).is_ok());
    }

    fn observe(&mut self, e: &Observed) {
        self.observers.retain(|o| o.send(e.clone()).is_ok());
    }
}

impl Hub {
    /// Tells the usage worker about status changes from now on.
    pub(crate) fn set_usage(&self, tx: mpsc::Sender<Event>) {
        let _ = self.usage.set(tx);
    }

    /// Hands an event to the usage worker (relays: other daemons' usage).
    pub(crate) fn usage_event(&self, e: Event) {
        if let Some(tx) = self.usage.get() {
            let _ = tx.send(e);
        }
    }

    /// Hands URL hints and session removals to the ports table from now on.
    pub(crate) fn set_ports(&self, ports: std::sync::Arc<crate::ports::Ports>) {
        let _ = self.ports.set(ports);
    }

    /// The ports table, when the daemon has one.
    pub(crate) fn ports(&self) -> Option<&std::sync::Arc<crate::ports::Ports>> {
        self.ports.get()
    }

    /// A new session (before its program starts).
    pub fn add(&self, session: u64) {
        self.lock()
            .statuses
            .insert(session, SessionStatus::default());
    }

    pub fn publish(&self, session: u64, status: &SessionStatus) {
        let mut g = self.lock();
        let Some(slot) = g.statuses.get_mut(&session) else {
            return;
        };
        *slot = status.clone();
        self.usage_event(Event::Status {
            session,
            agent: status.agent.clone(),
            state: status.state,
        });
        let msg = Message::notification(
            method::STATUS_CHANGED,
            StatusEntry {
                session,
                status: status.clone(),
            },
        );
        g.broadcast(&msg);
        g.observe(&Observed::Changed(session, status.clone()));
    }

    pub fn remove(&self, session: u64) {
        if let Some(p) = self.ports.get() {
            p.session_removed(session);
        }
        let mut g = self.lock();
        if g.statuses.remove(&session).is_some() {
            self.usage_event(Event::Removed(session));
            g.broadcast(&Message::notification(
                method::STATUS_REMOVED,
                RemovedNotice { session },
            ));
            g.observe(&Observed::Removed(session));
        }
    }

    /// An in-daemon observer: every live session's status now, then each
    /// change in publication order (registered under the publication lock,
    /// so nothing is missed or reordered).
    pub fn observe(&self) -> tokio::sync::mpsc::UnboundedReceiver<Observed> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut g = self.lock();
        for (&session, status) in &g.statuses {
            let _ = tx.send(Observed::Changed(session, status.clone()));
        }
        g.observers.push(tx);
        rx
    }

    /// Queues the snapshot on `out` and adds the connection (once); with
    /// `usage`, the usage snapshot follows and usage changes are pushed to
    /// it (spec 014).
    pub fn subscribe(&self, conn: u64, out: &Outbox, usage: Option<&Usage>) {
        let mut g = self.lock();
        let snapshot = StatusSnapshot {
            sessions: g
                .statuses
                .iter()
                .map(|(&session, status)| StatusEntry {
                    session,
                    status: status.clone(),
                })
                .collect(),
        };
        match rpc::control_frame(&Message::notification(method::STATUS_SNAPSHOT, snapshot)) {
            Ok(frame) => {
                let _ = out.send((Priority::Control, frame));
            }
            Err(e) => log!("status snapshot dropped: {e}"),
        }
        if let Some(u) = usage {
            let msg = Message::notification(method::USAGE_SNAPSHOT, u.snapshot());
            match rpc::control_frame(&msg) {
                Ok(frame) => {
                    let _ = out.send((Priority::Control, frame));
                }
                Err(e) => log!("usage snapshot dropped: {e}"),
            }
        }
        match g.subs.iter_mut().find(|(c, _, _)| *c == conn) {
            Some(sub) => sub.2 = usage.is_some(),
            None => g.subs.push((conn, out.clone(), usage.is_some())),
        }
    }

    pub fn unsubscribe(&self, conn: u64) {
        self.lock().subs.retain(|(c, _, _)| *c != conn);
    }

    /// Whether a connection watches usage (probes run only then).
    pub fn usage_watchers(&self) -> bool {
        self.lock().subs.iter().any(|s| s.2)
    }

    /// Pushes what changed in `usage` to the connections watching it, at
    /// most once per call (the usage worker calls it once a second).
    pub(crate) fn flush_usage(&self, usage: &Usage) {
        let mut g = self.lock();
        let Some(msg) = usage.take_changes() else {
            return;
        };
        if !g.subs.iter().any(|s| s.2) {
            return;
        }
        let frame = match rpc::control_frame(&msg) {
            Ok(f) => f,
            Err(e) => return log!("usage notification dropped: {e}"),
        };
        g.subs.retain(|(_, out, usage)| {
            !*usage || out.send((Priority::Control, frame.clone())).is_ok()
        });
    }

    /// Drops every subscriber (a handover closes all connections).
    pub fn unsubscribe_all(&self) {
        self.lock().subs.clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("status hub")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use divider_proto::Frame;
    use divider_proto::rpc::AgentState;
    use serde_json::Value;
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    fn notes(
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<(Priority, Vec<u8>)>,
    ) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        while let Ok((_, bytes)) = rx.try_recv() {
            let Frame::Control(json) = Frame::decode(&bytes).unwrap().unwrap().0 else {
                panic!("control frame")
            };
            match Message::decode(&json).unwrap() {
                Message::Notification { method, params } => out.push((method, params)),
                other => panic!("{other:?}"),
            }
        }
        out
    }

    fn status(turn: u64) -> SessionStatus {
        SessionStatus {
            state: AgentState::Working,
            turn,
            ..SessionStatus::default()
        }
    }

    #[test]
    fn an_observer_hears_the_present_then_every_change_in_order() {
        let hub = Arc::new(Hub::default());
        hub.add(1);
        hub.publish(1, &status(3));
        // Publications racing the registration are neither lost nor
        // reordered: each turn comes once, ascending, after the snapshot.
        let h = hub.clone();
        let writer = std::thread::spawn(move || {
            for turn in 4..2000 {
                h.publish(1, &status(turn));
            }
        });
        let mut rx = hub.observe();
        writer.join().unwrap();
        hub.remove(1);
        let mut turns = Vec::new();
        let mut removed = false;
        while let Ok(e) = rx.try_recv() {
            match e {
                Observed::Changed(1, s) => turns.push(s.turn),
                Observed::Removed(1) => removed = true,
                other => panic!("{other:?}"),
            }
        }
        assert!(removed);
        assert!(turns.windows(2).all(|w| w[1] == w[0] + 1), "{turns:?}");
        assert_eq!(turns.last(), Some(&1999));
    }

    #[test]
    fn snapshot_then_changes_and_removal() {
        let hub = Hub::default();
        hub.add(1);
        hub.publish(1, &status(1));
        hub.publish(9, &status(1)); // not a live session: ignored
        let (out, mut rx) = unbounded_channel();
        hub.subscribe(7, &out, None);
        hub.add(2);
        hub.publish(2, &status(5));
        hub.remove(1);
        hub.remove(1);
        let got = notes(&mut rx);
        let names: Vec<_> = got.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            names,
            ["status.snapshot", "status.changed", "status.removed"]
        );
        let snap = &got[0].1["sessions"];
        assert_eq!(snap.as_array().unwrap().len(), 1);
        assert_eq!(snap[0]["session"], 1);
        assert_eq!(snap[0]["status"]["turn"], 1);
        assert_eq!(got[1].1["session"], 2);
        // Subscribing again re-sends a snapshot, without duplicate changes.
        hub.subscribe(7, &out, None);
        hub.publish(2, &status(6));
        let names: Vec<_> = notes(&mut rx).into_iter().map(|(m, _)| m).collect();
        assert_eq!(names, ["status.snapshot", "status.changed"]);
        hub.unsubscribe(7);
        hub.publish(2, &status(7));
        assert!(notes(&mut rx).is_empty());
    }

    #[test]
    fn concurrent_publishers_never_reorder_around_the_snapshot() {
        let hub = Arc::new(Hub::default());
        for s in 0..4 {
            hub.add(s);
        }
        let writers: Vec<_> = (0..4u64)
            .map(|s| {
                let hub = hub.clone();
                std::thread::spawn(move || {
                    for turn in 1..=500 {
                        hub.publish(s, &status(turn));
                    }
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(1));
        let (out, mut rx) = unbounded_channel();
        hub.subscribe(1, &out, None);
        for w in writers {
            w.join().unwrap();
        }
        let got = notes(&mut rx);
        assert_eq!(got[0].0, "status.snapshot");
        // Per session: turns continue right after the snapshot's, no gaps.
        let mut last: Vec<u64> = (0..4)
            .map(|s| got[0].1["sessions"][s]["status"]["turn"].as_u64().unwrap())
            .collect();
        for (m, p) in &got[1..] {
            assert_eq!(m, "status.changed");
            let s = p["session"].as_u64().unwrap() as usize;
            let turn = p["status"]["turn"].as_u64().unwrap();
            assert_eq!(turn, last[s] + 1, "session {s}");
            last[s] = turn;
        }
        assert_eq!(last, [500; 4]);
    }
}
