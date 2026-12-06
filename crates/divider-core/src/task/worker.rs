//! The write-back worker (spec 020 research R9, R10): one per daemon,
//! asleep until the earliest settle time or retry; `in_flight` written
//! before and after each attempt; a marker or status check before
//! re-sending an attempt whose outcome is unknown.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use divider_proto::task::{
    CommentFacts, Credential, EntryKind, EntryState, Outcome, Tracker, TrackerAuth, WriteBackEntry,
};
use divider_tracker::TrackerError;
use divider_tracker::github::GitHub;
use divider_tracker::jira::Jira;

use super::calls::Provider;
use super::{Tasks, blocking, git, push_entry};
use crate::{log, now_ms};

/// Retries give up this long after the first attempt.
pub const GIVE_UP_MS: u64 = 72 * 3600 * 1000;

/// The pause before attempt `attempts + 1` (1, 2, 5, 10, 30 minutes, then hourly).
pub fn backoff_ms(attempts: u32) -> u64 {
    const MIN: u64 = 60_000;
    match attempts {
        0 | 1 => MIN,
        2 => 2 * MIN,
        3 => 5 * MIN,
        4 => 10 * MIN,
        5 => 30 * MIN,
        _ => 60 * MIN,
    }
}

/// How an attempt ended.
enum Done {
    Posted(Option<String>),
    NoTransition(String, Vec<String>),
}

impl Tasks {
    pub(crate) async fn run_worker(self: Arc<Self>) {
        loop {
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            let now = now_ms();
            // Settled candidates.
            let due: Vec<(String, Outcome)> = {
                let mut st = self.state.lock().expect("tasks");
                let ids: Vec<String> = st
                    .settle
                    .iter()
                    .filter(|(id, s)| {
                        st.records.get(*id).is_some_and(|r| {
                            r.running()
                                && s.due_ms(r.write_back.settle_secs).is_some_and(|t| t <= now)
                        })
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                ids.into_iter()
                    .filter_map(|id| {
                        let o = st.settle.get_mut(&id)?.take()?;
                        Some((id, o))
                    })
                    .collect()
            };
            for (id, outcome) in due {
                self.settle_task(&id, outcome).await;
            }
            // The next due entry.
            let next = {
                let st = self.state.lock().expect("tasks");
                st.records
                    .values()
                    .flat_map(|r| {
                        r.entries
                            .iter()
                            .filter(|e| e.state == EntryState::Pending && e.next_ms <= now)
                            .map(move |e| (r.id.clone(), e.seq))
                    })
                    .next()
            };
            if let Some((id, seq)) = next {
                self.attempt(&id, seq).await;
                self.maybe_drop_token(&id);
                continue;
            }
            let wake_at = {
                let st = self.state.lock().expect("tasks");
                let entries = st
                    .records
                    .values()
                    .flat_map(|r| r.entries.iter())
                    .filter(|e| e.state == EntryState::Pending)
                    .map(|e| e.next_ms);
                let settles = st.settle.iter().filter_map(|(id, s)| {
                    let r = st.records.get(id)?;
                    r.running()
                        .then(|| s.due_ms(r.write_back.settle_secs))
                        .flatten()
                });
                entries.chain(settles).min()
            };
            match wake_at {
                Some(t) => {
                    let wait = Duration::from_millis(t.saturating_sub(now_ms()).max(1));
                    tokio::select! {
                        () = self.wake.notified() => {}
                        () = tokio::time::sleep(wait) => {}
                    }
                }
                None => self.wake.notified().await,
            }
        }
    }

    /// The task settled (R9): a comment when the branch moved or nothing was
    /// written yet, the finish transition once.
    pub(crate) async fn settle_task(self: &Arc<Self>, id: &str, outcome: Outcome) {
        let Some((dir, branch, worktree, base_sha, base, repo, settings, tracker)) = ({
            let st = self.state.lock().expect("tasks");
            st.records.get(id).map(|r| {
                (
                    PathBuf::from(r.worktree.as_deref().unwrap_or(&r.repo)),
                    r.branch.clone(),
                    r.worktree.is_some(),
                    r.base_sha.clone(),
                    r.base.clone(),
                    r.repo.clone(),
                    r.write_back.clone(),
                    r.issue.tracker,
                )
            })
        }) else {
            return;
        };
        if !settings.enabled {
            return;
        }
        let g = self.git.clone();
        let head_branch = branch.clone().filter(|_| worktree);
        let facts = blocking(move || {
            let head = git::head(&g, &dir, head_branch.as_deref())?;
            let f = git::facts(&g, &dir, &base_sha, &head);
            Some((head, f))
        })
        .await;
        let Some((head, f)) = facts else {
            log!("task {id}: no commit to report (branch gone?)");
            return;
        };
        let folder = std::path::Path::new(&repo)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let now = now_ms();
        let host = self.host.clone();
        self.update(id, |r| {
            if r.written && r.last_written_head.as_deref() == Some(head.as_str()) {
                return;
            }
            let state = match r.credential {
                Credential::Needs | Credential::None => EntryState::NeedsCredential,
                _ => EntryState::Pending,
            };
            if settings.comment {
                let facts = CommentFacts {
                    outcome,
                    branch: if worktree { branch.clone() } else { None },
                    folder: if worktree { None } else { folder.clone() },
                    host,
                    base: base
                        .clone()
                        .unwrap_or_else(|| r.base_sha.chars().take(7).collect()),
                    commits: f.commits,
                    subjects: f.subjects.clone(),
                    files: f.files,
                    insertions: f.insertions,
                    deletions: f.deletions,
                    marker: String::new(),
                };
                push_entry(r, EntryKind::Comment, Some(facts), None, state, now);
            }
            if tracker == Tracker::Jira
                && !r.finish_transition_done
                && let Some(target) = settings.finish_status.clone().filter(|s| !s.is_empty())
            {
                push_entry(
                    r,
                    EntryKind::FinishTransition,
                    None,
                    Some(target),
                    state,
                    now,
                );
                r.finish_transition_done = true;
            }
            r.written = true;
            r.last_written_head = Some(head.clone());
        });
        self.wake.notify_one();
    }

    /// One attempt of entry `seq` of task `id`.
    pub(crate) async fn attempt(self: &Arc<Self>, id: &str, seq: u32) {
        let now = now_ms();
        let prepared = {
            let mut st = self.state.lock().expect("tasks");
            let token = st.tokens.get(id).cloned();
            let Some(r) = st.records.get_mut(id) else {
                return;
            };
            let auth = match (token, r.credential) {
                (Some(a), _) => Some(a),
                (None, Credential::Gh) => Some(TrackerAuth::Gh {
                    account: r.issue.account.clone(),
                }),
                _ => None,
            };
            let issue = r.issue.clone();
            let Some(e) = r.entries.iter_mut().find(|e| e.seq == seq) else {
                return;
            };
            match auth {
                None => {
                    e.state = EntryState::NeedsCredential;
                    e.last_error = Some("no token for this task: open the desktop with the vault unlocked, or run divider task retry".into());
                    r.credential = Credential::Needs;
                    None
                }
                Some(auth) => {
                    let unknown = e.in_flight;
                    e.in_flight = true;
                    e.attempts += 1;
                    Some((auth, issue, e.clone(), unknown))
                }
            }
        };
        // `in_flight` (or the state change) reaches the disk first.
        self.update(id, |_| {});
        let Some((auth, issue, entry, unknown)) = prepared else {
            return;
        };
        let result = self.send_entry(&auth, &issue.key, &entry, unknown).await;
        let now2 = now_ms();
        let mut drop_token = false;
        self.update(id, |r| {
            let gh = r.credential == Credential::Gh;
            let Some(e) = r.entries.iter_mut().find(|e| e.seq == seq) else {
                return;
            };
            // A temporary failure may have reached the tracker (a cut
            // answer, a timeout): the next attempt checks first (R10).
            e.in_flight = matches!(result, Err(TrackerError::Temporary { .. }));
            match result {
                Ok(Done::Posted(link)) => {
                    e.state = EntryState::Posted;
                    e.posted_ms = Some(now2);
                    e.link = link;
                    e.last_error = None;
                    e.transitions_available = None;
                }
                Ok(Done::NoTransition(target, names)) => {
                    e.state = EntryState::Failed;
                    e.last_error = Some(format!("no transition to '{target}'"));
                    e.transitions_available = Some(names);
                }
                Err(TrackerError::Auth(m)) => {
                    e.state = EntryState::NeedsCredential;
                    e.last_error = Some(m);
                    if !gh {
                        r.credential = Credential::Needs;
                        drop_token = true;
                    }
                }
                Err(TrackerError::Temporary {
                    retry_after_secs,
                    message,
                }) => {
                    e.last_error = Some(message);
                    if now2.saturating_sub(e.first_ms) >= GIVE_UP_MS {
                        e.state = EntryState::Failed;
                    } else {
                        let pause = backoff_ms(e.attempts)
                            .max(retry_after_secs.unwrap_or(0).saturating_mul(1000));
                        e.next_ms = now2 + pause;
                    }
                }
                Err(other) => {
                    e.state = EntryState::Failed;
                    e.last_error = Some(other.message());
                }
            }
        });
        if drop_token {
            let mut st = self.state.lock().expect("tasks");
            self.drop_token(&mut st, id);
        }
        let _ = now;
    }

    async fn send_entry(
        &self,
        auth: &TrackerAuth,
        key: &str,
        e: &WriteBackEntry,
        unknown: bool,
    ) -> Result<Done, TrackerError> {
        match self.provider(auth).await? {
            Provider::Jira(j) => match e.kind {
                EntryKind::Comment => {
                    if unknown {
                        let resp = self.call(auth, j.comments(key)).await?;
                        if let Some(cid) = Jira::parse_find_marker(&resp, &e.marker)? {
                            return Ok(Done::Posted(Some(j.comment_link(key, &cid))));
                        }
                    }
                    let facts = e
                        .facts
                        .as_ref()
                        .ok_or_else(|| TrackerError::Malformed("comment without facts".into()))?;
                    let resp = self
                        .call(
                            auth,
                            j.post_comment(key, &divider_tracker::writeback::jira_adf(facts)),
                        )
                        .await?;
                    Ok(Done::Posted(Some(j.parse_post_comment(key, &resp)?)))
                }
                EntryKind::StartTransition | EntryKind::FinishTransition => {
                    let target = e.target.clone().unwrap_or_default();
                    let resp = self.call(auth, j.transitions(key)).await?;
                    let list = Jira::parse_transitions(&resp)?;
                    if unknown {
                        let resp = self.call(auth, j.status(key)).await?;
                        let status = Jira::parse_status(&resp)?;
                        let to = Jira::match_transition(&list, &target).map(|t| t.to.clone());
                        if status.eq_ignore_ascii_case(&target)
                            || to.is_some_and(|t| t.eq_ignore_ascii_case(&status))
                        {
                            return Ok(Done::Posted(None));
                        }
                    }
                    match Jira::match_transition(&list, &target) {
                        Some(t) => {
                            self.call(auth, j.apply_transition(key, &t.id)).await?;
                            Ok(Done::Posted(None))
                        }
                        None => Ok(Done::NoTransition(
                            target,
                            list.into_iter().map(|t| t.name).collect(),
                        )),
                    }
                }
            },
            Provider::GitHub(g) => {
                let (repo, n) = divider_tracker::refs::split_github_key(key)
                    .ok_or_else(|| TrackerError::NotFound(format!("not a GitHub issue: {key}")))?;
                if e.kind != EntryKind::Comment {
                    return Err(TrackerError::Rejected {
                        status: 0,
                        message: "GitHub issues have no status transitions".into(),
                    });
                }
                if unknown {
                    let resp = self.call(auth, g.issue(repo, n)).await?;
                    let total = GitHub::parse_issue(repo, n, &resp)?.comments;
                    for page in GitHub::comment_pages(total).into_iter().rev() {
                        let resp = self.call(auth, g.comments(repo, n, page)).await?;
                        if let Some(link) = GitHub::parse_find_marker(&resp, &e.marker)? {
                            return Ok(Done::Posted(Some(link)));
                        }
                    }
                }
                let facts = e
                    .facts
                    .as_ref()
                    .ok_or_else(|| TrackerError::Malformed("comment without facts".into()))?;
                let resp = self
                    .call(
                        auth,
                        g.post_comment(
                            repo,
                            n,
                            &divider_tracker::writeback::github_markdown(facts),
                        ),
                    )
                    .await?;
                Ok(Done::Posted(Some(GitHub::parse_post_comment(&resp)?)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_schedule() {
        let mins: Vec<u64> = (1..=8).map(|a| backoff_ms(a) / 60_000).collect();
        assert_eq!(mins, [1, 2, 5, 10, 30, 60, 60, 60]);
    }
}
