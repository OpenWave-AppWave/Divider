//! `divider attach`: the session in the local terminal, raw mode, until the
//! detach key, the program's exit or a detach by someone else.

use std::time::{Duration, Instant};

use divider_client::{AttachEvent, Client, ConnectionState, Error};

use crate::detach::DetachFilter;
use crate::term::{self, Input, RawMode};

/// Modes a full-screen program may leave on; reset after detaching, as
/// tmux does, so the local shell is usable again.
pub(crate) const RESTORE: &[u8] =
    b"\x1b[?1049l\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b>\x1b[0m\r\n";
const TICK: Duration = Duration::from_millis(100);
/// A session behind a lost host link is reattached this often (spec 011).
const REATTACH_EVERY: Duration = Duration::from_secs(5);

pub enum Ended {
    Detached,
    DetachedByOther,
    Exited(Option<u32>),
}

pub async fn run(client: &Client, session: &str, input: &Input) -> Result<Ended, Error> {
    let (cols, rows) = term::size();
    let mut attachment = client.attach(session, cols, rows).await?;
    // The owner is looking at it: a finished agent counts as seen.
    attachment.set_focused(true);
    let ended = {
        let _raw = RawMode::enable();
        let mut filter = DetachFilter::default();
        let mut state = client.state();
        let mut size = (cols, rows);
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                event = attachment.next() => match event {
                    Some(AttachEvent::Snapshot { bytes, .. } | AttachEvent::Output { bytes, .. }) => {
                        term::write_out(&bytes);
                    }
                    Some(AttachEvent::Resized { .. }) => {}
                    Some(AttachEvent::Exited { exit_code }) => break Ended::Exited(exit_code),
                    Some(AttachEvent::Detached) | None => break Ended::DetachedByOther,
                    Some(AttachEvent::Unreachable) => {
                        // The serving daemon lost the host: the session
                        // runs on; resume exactly where the stream stopped.
                        term::write_out(b"\x1b]2;divider: host unreachable; still running there\x07");
                        let id = attachment.session().id.to_string();
                        let at = attachment.position();
                        loop {
                            tokio::time::sleep(REATTACH_EVERY).await;
                            match client.attach_at(&id, size.0, size.1, at).await {
                                Ok(a) => {
                                    attachment = a;
                                    attachment.set_focused(true);
                                    break;
                                }
                                Err(Error::Rpc(e)) if e.code == divider_client::code::NO_SUCH_SESSION => {
                                    return Ok(Ended::DetachedByOther);
                                }
                                Err(_) => {}
                            }
                        }
                    }
                },
                chunk = input.recv() => {
                    let Some(chunk) = chunk else {
                        break Ended::Detached; // stdin closed
                    };
                    let (bytes, detach) = filter.feed(&chunk, Instant::now());
                    if !bytes.is_empty() {
                        attachment.send_input(&bytes);
                    }
                    if detach {
                        break Ended::Detached;
                    }
                }
                _ = tick.tick() => {
                    if filter.timed_out(Instant::now()) {
                        break Ended::Detached;
                    }
                    let now = term::size();
                    if now != size {
                        size = now;
                        attachment.resize(now.0, now.1);
                    }
                }
                Ok(()) = state.changed() => {
                    // The window title shows the link state without
                    // drawing over the program's screen.
                    let s = state.borrow_and_update().clone();
                    match s {
                        ConnectionState::Reconnecting { attempt, error, .. } => {
                            term::write_out(format!("\x1b]2;divider: reconnecting (attempt {attempt}: {error})\x07").as_bytes());
                        }
                        ConnectionState::SignIn { kind, .. } => {
                            term::write_out(format!("\x1b]2;divider: sign-in needed ({})\x07", kind.label()).as_bytes());
                        }
                        _ => {}
                    }
                }
            }
        }
    };
    term::write_out(RESTORE);
    if matches!(ended, Ended::Detached) {
        let _ = attachment.detach().await;
    }
    Ok(ended)
}
