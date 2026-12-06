//! Delivering a task's prompt exactly once (spec 020 research R8, decision
//! I1): spec 004's `Cmd::Send` with an in-process reply channel. While the
//! session needs the owner it waits without limit; otherwise up to 120 s of
//! unblocked time. The reply is taken from its channel and applied under
//! one lock, so a handover's flush and the delivery task never both apply
//! (or both miss) it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_proto::rpc::{AgentState, Message, code};
use divider_proto::task::PromptState;
use divider_proto::{Frame, Priority};
use tokio::sync::mpsc::UnboundedReceiver;

use super::Tasks;
use crate::log;
use crate::session::{Cmd, Reply};

/// Unblocked time the agent gets to become ready.
pub const READY_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a waiting delivery looks at the session and its reply.
const POLL: Duration = Duration::from_millis(50);
const BLOCKED_POLL: Duration = Duration::from_millis(500);

/// What a reply meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Got {
    Delivered,
    Blocked,
    Handover,
    Failed,
}

type Replies = UnboundedReceiver<(Priority, Vec<u8>)>;

/// Replies outstanding and the delivery tasks, per task id.
#[derive(Default)]
pub(crate) struct Deliveries {
    /// The reply channel and the session's turn when the prompt was sent.
    replies: Mutex<HashMap<String, (Replies, u64)>>,
    tasks: Mutex<HashMap<String, tokio::task::AbortHandle>>,
}

impl Deliveries {
    /// Stops the delivery of `id` (task removed).
    pub(crate) fn cancel(&self, id: &str) {
        if let Some(h) = self.tasks.lock().expect("deliveries").remove(id) {
            h.abort();
        }
        self.replies.lock().expect("replies").remove(id);
    }

    /// Stops every delivery task (handover; `flush` applied what arrived).
    pub(crate) fn abort_all(&self) {
        for (_, h) in self.tasks.lock().expect("deliveries").drain() {
            h.abort();
        }
    }
}

impl Tasks {
    pub(crate) fn spawn_delivery(self: &Arc<Self>, id: &str) {
        let (me, task) = (self.clone(), id.to_owned());
        let h = tokio::spawn(async move { me.deliver(&task).await });
        if let Some(old) = self
            .deliveries
            .tasks
            .lock()
            .expect("deliveries")
            .insert(id.to_owned(), h.abort_handle())
        {
            old.abort();
        }
    }

    /// The prompt and session of `id` while its prompt waits.
    fn waiting(&self, id: &str) -> Option<(u64, String)> {
        let st = self.state.lock().expect("tasks");
        let r = st.records.get(id)?;
        (r.prompt_state == PromptState::Waiting && r.running())
            .then(|| Some((r.session?, r.prompt.clone())))
            .flatten()
    }

    fn fail_delivery(&self, id: &str, why: &str) {
        self.update(id, |r| {
            if r.prompt_state == PromptState::Waiting {
                r.prompt_state = PromptState::Failed;
                r.prompt_error = Some(why.to_owned());
            }
        });
    }

    async fn deliver(self: Arc<Self>, id: &str) {
        let mut budget = READY_TIMEOUT;
        while let Some((session, prompt)) = self.waiting(id) {
            let Some(daemon) = self.daemon() else { break };
            let status = daemon
                .sessions
                .lock()
                .expect("sessions")
                .get(&session)
                .map(|s| s.info());
            let Some(info) = status else {
                self.fail_delivery(id, "the session ended before the prompt was delivered");
                break;
            };
            if info.state != divider_proto::rpc::SessionState::Running {
                self.fail_delivery(id, "the session ended before the prompt was delivered");
                break;
            }
            if info.status.state == AgentState::Blocked {
                tokio::time::sleep(BLOCKED_POLL).await;
                continue;
            }
            if budget.is_zero() {
                self.fail_delivery(id, "the program did not become ready for input in time");
                break;
            }
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            // The agent is ready (idle) when the text goes in, so this is
            // the turn before the prompt's: it may start working before the
            // reply is read.
            self.deliveries
                .replies
                .lock()
                .expect("replies")
                .insert(id.to_owned(), (rx, info.status.turn));
            let sent = daemon
                .sessions
                .lock()
                .expect("sessions")
                .get(&session)
                .map(|s| {
                    s.send(Cmd::Send {
                        reply: Reply {
                            request_id: 1,
                            out: tx,
                        },
                        text: prompt,
                        force: false,
                        timeout: budget,
                    })
                })
                .is_some();
            if !sent {
                self.deliveries.replies.lock().expect("replies").remove(id);
                continue;
            }
            let started = Instant::now();
            let got = loop {
                tokio::time::sleep(POLL).await;
                match self.take_reply(id) {
                    Some(g) => break Some(g),
                    None if !self
                        .deliveries
                        .replies
                        .lock()
                        .expect("replies")
                        .contains_key(id) =>
                    {
                        break None;
                    }
                    None => {}
                }
            };
            match got {
                Some(Got::Blocked) => {
                    budget = budget.saturating_sub(started.elapsed());
                }
                Some(Got::Delivered | Got::Handover | Got::Failed) | None => break,
            }
        }
        self.deliveries.tasks.lock().expect("deliveries").remove(id);
    }

    /// Takes and applies the reply of `id` if it arrived.
    pub(crate) fn take_reply(&self, id: &str) -> Option<Got> {
        let mut replies = self.deliveries.replies.lock().expect("replies");
        let (rx, turn) = replies.get_mut(id)?;
        let turn = *turn;
        let (_, bytes) = match rx.try_recv() {
            Ok(m) => m,
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => return None,
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                // The owner ended without answering.
                replies.remove(id);
                drop(replies);
                self.fail_delivery(id, "the session ended before the prompt was delivered");
                return Some(Got::Failed);
            }
        };
        replies.remove(id);
        let result = match Frame::decode(&bytes) {
            Ok(Some((Frame::Control(json), _))) => match Message::decode(&json) {
                Ok(Message::Response { result, .. }) => result,
                _ => return Some(Got::Failed),
            },
            _ => return Some(Got::Failed),
        };
        // Applied while the reply map is held: the flush sees either the
        // reply in its channel or its effect on the record.
        match result {
            Ok(_) => {
                let session = self
                    .update(id, |r| {
                        (r.prompt_state == PromptState::Waiting).then(|| {
                            r.prompt_state = PromptState::Delivered;
                            r.prompt_error = None;
                            r.delivered_turn = Some(turn);
                            r.session
                        })
                    })
                    .flatten()
                    .flatten();
                drop(replies);
                log!("task {id}: prompt delivered");
                // The agent may have ended its turn before the reply was
                // taken (its status events found no delivered turn yet):
                // settle on the status it shows now.
                if let Some(sid) = session
                    && let Some(status) = self.daemon().and_then(|d| {
                        let sessions = d.sessions.lock().expect("sessions");
                        sessions.get(&sid).map(|s| s.info().status)
                    })
                {
                    self.on_status(sid, &status);
                }
                Some(Got::Delivered)
            }
            Err(e) if e.code == code::BLOCKED => Some(Got::Blocked),
            Err(e) if e.code == code::HANDOVER => Some(Got::Handover),
            Err(e) => {
                self.fail_delivery(id, &e.message);
                Some(Got::Failed)
            }
        }
    }

    /// Applies every reply that arrived (handover, after the freeze).
    pub(crate) fn take_all_replies(&self) {
        let ids: Vec<String> = self
            .deliveries
            .replies
            .lock()
            .expect("replies")
            .keys()
            .cloned()
            .collect();
        for id in ids {
            let _ = self.take_reply(&id);
        }
    }
}
