//! Status subscriptions: every session publishes here; subscribed
//! connections get a snapshot first, then each change in order. One lock
//! covers the snapshot, the subscriber list and every publication, so a
//! subscriber never misses or reorders a change around its snapshot.

use std::collections::BTreeMap;
use std::sync::Mutex;

use divider_proto::Priority;
use divider_proto::rpc::{
    self, Message, RemovedNotice, SessionStatus, StatusEntry, StatusSnapshot, method,
};

use crate::{Outbox, log};

#[derive(Debug, Default)]
pub struct Hub {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    /// Live sessions only: publications for other ids are ignored.
    statuses: BTreeMap<u64, SessionStatus>,
    /// (connection id, its outbox)
    subs: Vec<(u64, Outbox)>,
}

impl Inner {
    fn broadcast(&mut self, msg: &Message) {
        let frame = match rpc::control_frame(msg) {
            Ok(f) => f,
            Err(e) => return log!("status notification dropped: {e}"),
        };
        self.subs
            .retain(|(_, out)| out.send((Priority::Control, frame.clone())).is_ok());
    }
}

impl Hub {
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
        let msg = Message::notification(
            method::STATUS_CHANGED,
            StatusEntry {
                session,
                status: status.clone(),
            },
        );
        g.broadcast(&msg);
    }

    pub fn remove(&self, session: u64) {
        let mut g = self.lock();
        if g.statuses.remove(&session).is_some() {
            g.broadcast(&Message::notification(
                method::STATUS_REMOVED,
                RemovedNotice { session },
            ));
        }
    }

    /// Queues the snapshot on `out` and adds the connection (once).
    pub fn subscribe(&self, conn: u64, out: &Outbox) {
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
        if !g.subs.iter().any(|(c, _)| *c == conn) {
            g.subs.push((conn, out.clone()));
        }
    }

    pub fn unsubscribe(&self, conn: u64) {
        self.lock().subs.retain(|(c, _)| *c != conn);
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
    fn snapshot_then_changes_and_removal() {
        let hub = Hub::default();
        hub.add(1);
        hub.publish(1, &status(1));
        hub.publish(9, &status(1)); // not a live session: ignored
        let (out, mut rx) = unbounded_channel();
        hub.subscribe(7, &out);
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
        hub.subscribe(7, &out);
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
        hub.subscribe(1, &out);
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
