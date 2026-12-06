//! Tasks across a daemon handover (spec 020 contracts/handover.md): held
//! tokens move in the header field `tasks` of the memory file only; records
//! are flushed after the freeze; B rebuilds deliveries, settle candidates
//! and the worker from records.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use divider_proto::task::TrackerAuth;
use serde::{Deserialize, Serialize};

use super::{CREATE_WAIT, Tasks};

pub const FORMAT: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct HandedCredential {
    pub task: String,
    pub auth: TrackerAuth,
}

/// Header field `tasks` (data-model.md "Handover header field").
#[derive(Debug, Serialize, Deserialize)]
pub struct Handed {
    pub format: u32,
    pub credentials: Vec<HandedCredential>,
}

impl Handed {
    /// `--check-handover`: format 1, every token valid.
    pub fn check(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!(
                "tasks: format {}, this build reads {FORMAT}",
                self.format
            ));
        }
        for c in &self.credentials {
            if !super::record::valid_id(&c.task) {
                return Err("tasks: bad task id".into());
            }
            c.auth
                .check()
                .map_err(|e| format!("tasks: task {}: {e}", c.task))?;
        }
        Ok(())
    }
}

impl Tasks {
    /// Before the freeze: the worker stops (an attempt in flight is
    /// abandoned and keeps `in_flight`), creations finish (≤ 10 s).
    pub async fn prepare(&self) -> Result<(), String> {
        self.stopped.store(true, Ordering::Release);
        if let Some(w) = self.worker.lock().expect("worker").take() {
            w.abort();
        }
        let deadline = Instant::now() + CREATE_WAIT;
        while self.creating.load(Ordering::Acquire) > 0 {
            if Instant::now() >= deadline {
                return Err("a task is being created".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Ok(())
    }

    /// After the freeze, before the state is written: a prompt whose paste
    /// completed during the freeze is recorded as delivered (records are
    /// written through, so they are on disk now).
    pub fn flush(&self) {
        self.take_all_replies();
        self.deliveries.abort_all();
    }

    /// The handover did not happen.
    pub fn thaw(self: &Arc<Self>) {
        self.resume();
    }

    /// Held tokens for the memory file; `None` when none is held.
    pub fn handed(&self) -> Option<Handed> {
        let st = self.state.lock().expect("tasks");
        if st.tokens.is_empty() {
            return None;
        }
        Some(Handed {
            format: FORMAT,
            credentials: st
                .tokens
                .iter()
                .map(|(task, auth)| HandedCredential {
                    task: task.clone(),
                    auth: auth.clone(),
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_field_round_trips_and_is_checked() {
        let h = Handed {
            format: FORMAT,
            credentials: vec![HandedCredential {
                task: "7f3a9c21".into(),
                auth: super::super::tests::jira_auth(&["acme.atlassian.net"]),
            }],
        };
        let json = serde_json::to_string(&h).unwrap();
        let token = super::super::tests::JIRA_TOKEN.as_str();
        assert!(json.contains(token), "the memory file carries the token");
        let back: Handed = serde_json::from_str(&json).unwrap();
        assert!(back.check().is_ok());
        assert!(!format!("{back:?}").contains(token));
        let bad: Handed = serde_json::from_str(&json.replace("7f3a9c21", "../x")).unwrap();
        assert!(bad.check().is_err());
        let wrong: Handed =
            serde_json::from_str(&json.replace("\"format\":1", "\"format\":2")).unwrap();
        assert!(wrong.check().is_err());
    }
}
