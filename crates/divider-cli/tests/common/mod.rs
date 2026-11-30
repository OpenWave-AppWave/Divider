//! Helpers shared by the end-to-end suites (`e2e.rs` through sshd, `local.rs`
//! on this computer and a fake WSL).

#![allow(dead_code)]

use std::time::Duration;

use divider_client::{
    AttachEvent, Attachment, Client, ConnectionState, CreateParams, StatusEvent, StatusFeed,
};
use divider_core::vt::new_terminal;
use ghostty_vt::Terminal;

pub const COLS: u16 = 80;
pub const ROWS: u16 = 24;

pub async fn create(client: &Client, name: &str, command: &[&str]) -> divider_client::SessionInfo {
    client
        .create_session(CreateParams {
            name: Some(name.into()),
            command: command.iter().map(|s| s.to_string()).collect(),
            cwd: None,
            cols: COLS,
            rows: ROWS,
        })
        .await
        .expect("create session")
}

/// Waits for the client to report `Connected` after a drop.
pub async fn reconnected(client: &Client) {
    let mut state = client.state();
    let deadline = Duration::from_secs(30);
    tokio::time::timeout(deadline, async {
        state
            .wait_for(|s| matches!(s, ConnectionState::Reconnecting { .. }))
            .await
            .unwrap();
        state
            .wait_for(|s| *s == ConnectionState::Connected)
            .await
            .unwrap();
    })
    .await
    .expect("reconnected within 30 s");
}

/// The next status event within 30 s.
pub async fn next_status(feed: &mut StatusFeed) -> StatusEvent {
    tokio::time::timeout(Duration::from_secs(30), feed.next())
        .await
        .expect("a status event within 30 s")
        .expect("feed open")
}

/// A client-side emulator following an attachment, checking contiguity.
pub struct Screen {
    pub term: Terminal,
    pub next: Option<u64>,
    pub snapshots: usize,
}

impl Screen {
    pub fn new() -> Screen {
        Screen {
            term: new_terminal(COLS, ROWS).unwrap(),
            next: None,
            snapshots: 0,
        }
    }

    pub fn apply(&mut self, event: &AttachEvent) {
        match event {
            AttachEvent::Snapshot { seq, bytes } => {
                self.term = new_terminal(COLS, ROWS).unwrap();
                self.term.vt_write(bytes);
                self.next = Some(*seq);
                self.snapshots += 1;
            }
            AttachEvent::Output { seq, bytes } => {
                assert_eq!(Some(*seq), self.next, "gap or duplicate in output");
                self.term.vt_write(bytes);
                self.next = Some(seq + bytes.len() as u64);
            }
            _ => {}
        }
    }

    /// Applies events until the stream reaches `end`.
    pub async fn follow_to(&mut self, att: &mut Attachment, end: u64) {
        while self.next.is_none_or(|n| n < end) {
            let event = tokio::time::timeout(Duration::from_secs(30), att.next())
                .await
                .expect("output within 30 s")
                .expect("attachment open");
            self.apply(&event);
        }
    }
}
