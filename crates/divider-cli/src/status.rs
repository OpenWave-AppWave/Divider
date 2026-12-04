//! Agent status in the CLI (spec 003, contracts/cli.md): the `divider list`
//! column and `divider status [session] [--follow] [--json]`.

use std::collections::HashMap;
use std::io::IsTerminal;

use divider_client::{
    AgentState, Client, Error, SessionStatus, StatusDetail, StatusEvent, StatusSource,
};
use serde_json::json;

use crate::term::{self, Band};

/// `blocked:permission`, `working (inferred)`, `-` for unknown.
pub fn word(s: &SessionStatus) -> String {
    let mut w = match s.state {
        AgentState::Unknown => "-".to_owned(),
        state => state.as_str().to_owned(),
    };
    if let Some(k) = s.kind {
        w.push(':');
        w.push_str(k.as_str());
    }
    if s.source == Some(StatusSource::Screen) {
        w.push_str(" (inferred)");
    }
    w
}

/// [`word`] padded to `width`, in its Pryzmat band (idle/unknown plain).
pub fn cell(s: &SessionStatus, width: usize) -> String {
    let padded = format!("{:<width$}", word(s));
    let band = match s.state {
        AgentState::Working => Band::Blue,
        AgentState::Blocked => Band::Amber,
        AgentState::Done => Band::Green,
        AgentState::Error => Band::Red,
        AgentState::Idle | AgentState::Unknown => return padded,
    };
    term::status_word(&padded, band)
}

pub fn agent(s: &SessionStatus) -> &str {
    s.agent.as_deref().unwrap_or("-")
}

/// `divider status`.
pub async fn run(
    client: &Client,
    session: Option<&str>,
    follow: bool,
    force_json: bool,
) -> Result<(), Error> {
    let json = force_json || !std::io::stdout().is_terminal();
    if follow {
        return follow_feed(client, json).await;
    }
    match session {
        Some(s) => {
            let detail = client.session_status(s).await?;
            if json {
                println!("{}", serde_json::to_string(&detail).expect("json"));
            } else {
                print_detail(&detail);
            }
        }
        None => {
            let sessions = client.list_sessions().await?;
            if json {
                let all: Vec<_> = sessions
                    .iter()
                    .map(|s| json!({"session": s.id, "name": s.name, "status": s.status}))
                    .collect();
                println!("{}", serde_json::Value::Array(all));
            } else if sessions.is_empty() {
                println!("no sessions");
            } else {
                println!(
                    "{:<4} {:<16} {:<24} {:<12} {:>4}  MESSAGE",
                    "ID", "NAME", "STATUS", "AGENT", "TURN"
                );
                for s in &sessions {
                    line(s.id, &s.name, &s.status);
                }
            }
        }
    }
    Ok(())
}

fn line(id: u64, name: &str, s: &SessionStatus) {
    println!(
        "{id:<4} {name:<16} {} {:<12} {:>4}  {}",
        cell(s, 24),
        agent(s),
        s.turn,
        s.message.as_deref().unwrap_or("")
    );
}

fn print_detail(d: &StatusDetail) {
    let s = &d.status;
    let now = divider_now();
    let source = s.source.map_or("-", |src| match src {
        StatusSource::Program => "program",
        StatusSource::Hook => "hook",
        StatusSource::Screen => "screen (inferred)",
    });
    println!(
        "session {}: {}  agent {}  turn {}  source {}  changed {}",
        d.session,
        cell(s, 0).trim_end(),
        agent(s),
        s.turn,
        source,
        crate::ago(now.saturating_sub(s.changed_ms))
    );
    if let Some(m) = &s.message {
        println!("  {m}");
    }
    if d.records.is_empty() {
        println!("no records");
        return;
    }
    println!(
        "{:<20} {:<20} {:<8} {:<14} {:<8} MESSAGE",
        "RECORD", "STATE", "PROGRESS", "APP", "SOURCE"
    );
    for r in &d.records {
        let st = SessionStatus {
            state: r.state,
            kind: r.kind,
            ..SessionStatus::default()
        };
        let src = match r.source {
            StatusSource::Program => "program",
            StatusSource::Hook => "hook",
            StatusSource::Screen => "screen",
        };
        let message = match (&r.title, &r.message) {
            (Some(t), Some(m)) => format!("{t}: {m}"),
            (Some(t), None) => t.clone(),
            (None, Some(m)) => m.clone(),
            (None, None) => String::new(),
        };
        println!(
            "{:<20} {} {:<8} {:<14} {:<8} {message}",
            if r.id.is_empty() { "(root)" } else { &r.id },
            cell(&st, 20),
            r.progress.map_or(String::new(), |p| format!("{p}%")),
            r.app.as_deref().unwrap_or("-"),
            src,
        );
    }
}

fn divider_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `divider status --follow`: the snapshot, then one line per change.
async fn follow_feed(client: &Client, json: bool) -> Result<(), Error> {
    let mut feed = client.subscribe_status().await?;
    let mut names: HashMap<u64, String> = HashMap::new();
    while let Some(event) = feed.next().await {
        if json {
            let v = match &event {
                StatusEvent::Snapshot(all) => json!({
                    "event": "snapshot",
                    "sessions": all.iter().map(|(id, s)| json!({"session": id, "status": s})).collect::<Vec<_>>(),
                }),
                StatusEvent::Changed { session, status } => {
                    json!({"event": "changed", "session": session, "status": status})
                }
                StatusEvent::Removed { session } => json!({"event": "removed", "session": session}),
                StatusEvent::Usage(_) => continue,
            };
            println!("{v}");
            continue;
        }
        match event {
            StatusEvent::Snapshot(all) => {
                names = session_names(client).await;
                println!("-- {} session(s)", all.len());
                for (id, s) in &all {
                    line(*id, names.get(id).map_or("?", String::as_str), s);
                }
            }
            StatusEvent::Changed { session, status } => {
                if !names.contains_key(&session) {
                    names = session_names(client).await;
                }
                line(
                    session,
                    names.get(&session).map_or("?", String::as_str),
                    &status,
                );
            }
            StatusEvent::Removed { session } => {
                println!(
                    "{session:<4} {:<16} removed",
                    names.remove(&session).unwrap_or_default()
                );
            }
            StatusEvent::Usage(_) => {}
        }
    }
    Ok(())
}

async fn session_names(client: &Client) -> HashMap<u64, String> {
    client
        .list_sessions()
        .await
        .map(|all| all.into_iter().map(|s| (s.id, s.name)).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use divider_client::BlockedKind;

    use super::*;

    #[test]
    fn status_words() {
        let mut s = SessionStatus::default();
        assert_eq!(word(&s), "-");
        s.state = AgentState::Blocked;
        s.kind = Some(BlockedKind::Permission);
        assert_eq!(word(&s), "blocked:permission");
        s.source = Some(StatusSource::Screen);
        assert_eq!(word(&s), "blocked:permission (inferred)");
    }
}
