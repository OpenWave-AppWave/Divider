//! Tracker calls on the host (spec 020 research R1): providers from a
//! [`TrackerAuth`], the domain gate, `tracker_use` audit entries, and the
//! `tracker.check/search/issue` methods.

use std::sync::Arc;

use divider_proto::rpc::{AuditEntry, AuditEvent, RpcError};
use divider_proto::task::{
    IssueContext, IssueInput, IssueSummary, JiraApi, QUERY_MAX, SEARCH_LIMIT_MAX, Tracker,
    TrackerAuth, TrackerCheckParams, TrackerCheckResult, TrackerIssueParams, TrackerIssueResult,
    TrackerSearchParams, TrackerSearchResult,
};
use divider_tracker::github::GitHub;
use divider_tracker::jira::Jira;
use divider_tracker::refs::RefInput;
use divider_tracker::{HttpRequest, HttpResponse, TrackerError};
use serde_json::{Value, json};

use super::http::{self, Allow};
use super::{Tasks, blocking, expand};

/// A provider with its token.
pub(crate) enum Provider {
    Jira(Jira),
    GitHub(GitHub),
}

/// The API host requests of `auth` go to.
pub(crate) fn api_host(auth: &TrackerAuth) -> String {
    match auth {
        TrackerAuth::Vault {
            tracker: Tracker::Jira,
            site,
            api,
            ..
        } => match api {
            Some(JiraApi::Gateway) => divider_tracker::jira::GATEWAY.to_owned(),
            _ => site.clone().unwrap_or_default(),
        },
        _ => divider_tracker::github::API.to_owned(),
    }
}

/// Where requests of `auth` may go.
pub(crate) fn allow_of(auth: &TrackerAuth) -> Allow {
    match auth {
        TrackerAuth::Vault { hosts, key, .. } => Allow::Key {
            hosts: hosts.clone(),
            key: key.name.clone(),
        },
        TrackerAuth::Gh { .. } => Allow::Hosts(vec![divider_tracker::github::API.to_owned()]),
    }
}

fn now_secs() -> u64 {
    crate::now_ms() / 1000
}

impl Tasks {
    /// The provider of `auth` (`gh`: its token read now).
    pub(crate) async fn provider(&self, auth: &TrackerAuth) -> Result<Provider, TrackerError> {
        Ok(match auth {
            TrackerAuth::Vault {
                tracker: Tracker::Jira,
                site,
                email,
                api,
                cloud_id,
                token,
                ..
            } => Provider::Jira(Jira {
                site: site.clone().unwrap_or_default(),
                email: email.clone().unwrap_or_default(),
                api: api.unwrap_or(JiraApi::Site),
                cloud_id: cloud_id.clone(),
                token: token.clone(),
            }),
            TrackerAuth::Vault { token, .. } => Provider::GitHub(GitHub {
                token: token.clone(),
            }),
            TrackerAuth::Gh { .. } => {
                let how = self.gh.lock().expect("gh").clone();
                Provider::GitHub(GitHub {
                    token: super::gh::token(&how, &self.host).await?,
                })
            }
        })
    }

    /// Sends `req` for `auth` and classifies the answer; one `tracker_use`
    /// entry per request made with a vault token.
    pub(crate) async fn call(
        &self,
        auth: &TrackerAuth,
        req: HttpRequest,
    ) -> Result<HttpResponse, TrackerError> {
        let allow = allow_of(auth);
        let (host, method) = (req.host.clone(), req.method);
        let r = http::send(&self.vault, req, &allow).await;
        if let TrackerAuth::Vault { key, account, .. } = auth {
            let mut e = AuditEntry::new(AuditEvent::TrackerUse, &self.host);
            e.account = Some(account.clone());
            e.key = Some(key.name.clone());
            e.domain = Some(host);
            e.method = Some(method.to_owned());
            match &r {
                Ok(resp) => e.status = Some(resp.status),
                Err(err) => {
                    e.reason = Some(match err {
                        TrackerError::Domain { .. } => "domain".into(),
                        TrackerError::Temporary { .. } => "unreachable".into(),
                        _ => "error".into(),
                    })
                }
            }
            self.vault.audit_log().append(&e);
        }
        let resp = r?;
        divider_tracker::classify(&resp, now_secs())?;
        Ok(resp)
    }

    pub(crate) async fn tracker_check(
        self: &Arc<Self>,
        p: TrackerCheckParams,
    ) -> Result<Value, RpcError> {
        p.auth.check().map_err(|e| super::invalid(e))?;
        let r = match &p.auth {
            TrackerAuth::Vault {
                tracker: Tracker::Jira,
                api,
                site,
                ..
            } => {
                let site = site.clone().unwrap_or_default();
                match api {
                    Some(a) => {
                        let user = self.jira_user(&p.auth).await.map_err(|e| e.rpc())?;
                        TrackerCheckResult {
                            user,
                            api: Some(*a),
                            cloud_id: None,
                        }
                    }
                    // Classic first, then the gateway (scoped tokens).
                    None => match self.jira_user(&p.auth).await {
                        Ok(user) => TrackerCheckResult {
                            user,
                            api: Some(JiraApi::Site),
                            cloud_id: None,
                        },
                        Err(TrackerError::Auth(first))
                        | Err(TrackerError::Domain { host: first, .. }) => {
                            let tenant = http::send(
                                &self.vault,
                                Jira::tenant_info(&site),
                                &Allow::Hosts(vec![site.clone()]),
                            )
                            .await
                            .and_then(|r| {
                                divider_tracker::classify(&r, now_secs())?;
                                Jira::parse_tenant_info(&r)
                            })
                            .map_err(|e| e.rpc())?;
                            let mut gw = p.auth.clone();
                            if let TrackerAuth::Vault { api, cloud_id, .. } = &mut gw {
                                *api = Some(JiraApi::Gateway);
                                *cloud_id = Some(tenant.clone());
                            }
                            let user = self.jira_user(&gw).await.map_err(|e| {
                                let mut r = e.rpc();
                                r.message = format!("{} (classic: {first})", r.message);
                                r
                            })?;
                            TrackerCheckResult {
                                user,
                                api: Some(JiraApi::Gateway),
                                cloud_id: Some(tenant),
                            }
                        }
                        Err(e) => return Err(e.rpc()),
                    },
                }
            }
            auth => {
                let Provider::GitHub(g) = self.provider(auth).await.map_err(|e| e.rpc())? else {
                    unreachable!("a GitHub account")
                };
                let resp = self.call(auth, g.check()).await.map_err(|e| e.rpc())?;
                TrackerCheckResult {
                    user: GitHub::parse_check(&resp).map_err(|e| e.rpc())?,
                    api: None,
                    cloud_id: None,
                }
            }
        };
        Ok(json!(r))
    }

    async fn jira_user(&self, auth: &TrackerAuth) -> Result<String, TrackerError> {
        let Provider::Jira(j) = self.provider(auth).await? else {
            unreachable!("a Jira account")
        };
        let resp = self.call(auth, j.check()).await?;
        Jira::parse_check(&resp)
    }

    pub(crate) async fn tracker_search(
        self: &Arc<Self>,
        p: TrackerSearchParams,
    ) -> Result<Value, RpcError> {
        p.auth.check().map_err(super::invalid)?;
        let limit = p
            .limit
            .unwrap_or(SEARCH_LIMIT_MAX)
            .clamp(1, SEARCH_LIMIT_MAX);
        let query = p.query.as_deref().map(str::trim).filter(|q| !q.is_empty());
        if query.is_some_and(|q| q.len() > QUERY_MAX) {
            return Err(super::invalid(format!(
                "the query has at most {QUERY_MAX} bytes"
            )));
        }
        if let Some(r) = p.repo.as_deref()
            && !divider_tracker::refs::check_repo(r)
        {
            return Err(super::invalid(format!("not a GitHub repository: {r}")));
        }
        let provider = self.provider(&p.auth).await.map_err(|e| e.rpc())?;
        let issues: Vec<IssueSummary> = match provider {
            Provider::Jira(j) => {
                // A pasted URL or `jira:KEY` searches its key.
                let q = query.map(|q| match divider_tracker::refs::parse(q, true) {
                    Ok(RefInput::Jira { key, .. }) => key,
                    _ => q.to_owned(),
                });
                let resp = self
                    .call(&p.auth, j.search(p.mine, q.as_deref(), limit))
                    .await
                    .map_err(|e| e.rpc())?;
                j.parse_search(&resp).map_err(|e| e.rpc())?
            }
            Provider::GitHub(g) => {
                // `#N` / `N` with a repository, or a reference: that issue.
                let direct = query.and_then(|q| {
                    let n = q.trim_start_matches('#');
                    match (n.parse::<u32>(), divider_tracker::refs::parse(q, false)) {
                        (Ok(n), _) if n > 0 => p.repo.clone().map(|r| (r, n)),
                        (
                            _,
                            Ok(RefInput::GitHub {
                                repo: Some(r),
                                number,
                            }),
                        ) => Some((r, number)),
                        _ => None,
                    }
                });
                match direct {
                    Some((repo, n)) => {
                        let resp = self.call(&p.auth, g.issue(&repo, n)).await;
                        match resp {
                            Ok(resp) => {
                                let f =
                                    GitHub::parse_issue(&repo, n, &resp).map_err(|e| e.rpc())?;
                                vec![IssueSummary {
                                    issue: f.context.issue,
                                    title: f.context.title,
                                    status: f.context.status,
                                    kind: f.context.kind,
                                    priority: None,
                                    updated: String::new(),
                                    project: Some(repo),
                                }]
                            }
                            Err(TrackerError::NotFound(_)) => Vec::new(),
                            Err(e) => return Err(e.rpc()),
                        }
                    }
                    None => {
                        let resp = self
                            .call(&p.auth, g.search(p.mine, query, p.repo.as_deref(), limit))
                            .await
                            .map_err(|e| e.rpc())?;
                        GitHub::parse_search(&resp).map_err(|e| e.rpc())?
                    }
                }
            }
        };
        Ok(json!(TrackerSearchResult { issues }))
    }

    /// The issue of `p`, read for the prompt.
    pub(crate) async fn read_issue(
        self: &Arc<Self>,
        p: &TrackerIssueParams,
    ) -> Result<IssueContext, TrackerError> {
        let not_found = |m: String| TrackerError::NotFound(m);
        let (tracker, key) = match &p.issue {
            IssueInput::Ref(r) => (r.tracker, r.key.clone()),
            IssueInput::Text(t) => {
                match divider_tracker::refs::parse(t, true).map_err(not_found)? {
                    RefInput::Jira { site, key, .. } => {
                        if let (
                            Some(s),
                            TrackerAuth::Vault {
                                site: Some(mine), ..
                            },
                        ) = (&site, &p.auth)
                            && s != mine
                        {
                            return Err(not_found(format!(
                                "{t} is on {s}; the account is for {mine}"
                            )));
                        }
                        (Tracker::Jira, key)
                    }
                    RefInput::GitHub { repo, number } => {
                        let repo = match repo {
                            Some(r) => r,
                            None => {
                                let folder = p.repo.clone().ok_or_else(|| {
                                    not_found(format!(
                                        "{t} needs a repository with a GitHub origin"
                                    ))
                                })?;
                                let git = self.git.clone();
                                blocking(move || {
                                    super::git::inspect(&git, &expand(&folder))
                                        .ok()
                                        .and_then(|r| r.github)
                                })
                                .await
                                .ok_or_else(|| {
                                    not_found(format!("{t}: the repository has no GitHub origin"))
                                })?
                            }
                        };
                        (
                            Tracker::Github,
                            divider_tracker::refs::github_key(&repo, number),
                        )
                    }
                }
            }
        };
        if tracker != p.auth.tracker() {
            return Err(not_found(format!(
                "{key} is not an issue of this account's tracker"
            )));
        }
        match self.provider(&p.auth).await? {
            Provider::Jira(j) => {
                let resp = self.call(&p.auth, j.issue(&key)).await?;
                let fields = j.parse_issue(&resp)?;
                let resp = self.call(&p.auth, j.comments(&key)).await?;
                let (comments, total) = Jira::parse_comments(&resp, &fields.media)?;
                let transitions = match self.call(&p.auth, j.transitions(&key)).await {
                    Ok(r) => Jira::parse_transitions(&r)
                        .map(|ts| ts.into_iter().map(|t| t.name).collect())
                        .unwrap_or_default(),
                    Err(_) => Vec::new(),
                };
                let mut c = Jira::finish_issue(fields);
                c.comments = comments;
                c.comments_total = total;
                c.transitions = transitions;
                Ok(c)
            }
            Provider::GitHub(g) => {
                let (repo, n) = divider_tracker::refs::split_github_key(&key)
                    .ok_or_else(|| not_found(format!("not a GitHub issue: {key}")))?;
                let resp = self.call(&p.auth, g.issue(repo, n)).await?;
                let f = GitHub::parse_issue(repo, n, &resp)?;
                let mut all = Vec::new();
                for page in GitHub::comment_pages(f.comments) {
                    let resp = self.call(&p.auth, g.comments(repo, n, page)).await?;
                    all.extend(GitHub::parse_comments(&resp)?);
                }
                let mut c = f.context;
                c.comments_total = f.comments.max(all.len() as u32);
                c.comments = GitHub::newest(all);
                Ok(c)
            }
        }
    }

    pub(crate) async fn tracker_issue(
        self: &Arc<Self>,
        p: TrackerIssueParams,
    ) -> Result<Value, RpcError> {
        p.auth.check().map_err(super::invalid)?;
        let issue = self.read_issue(&p).await.map_err(|e| e.rpc())?;
        let branch = divider_tracker::slug::branch_for(&issue.issue, &issue.title);
        let r = divider_tracker::prompt::render(&issue, Some(&branch));
        Ok(json!(TrackerIssueResult {
            issue,
            prompt: r.prompt,
            notes: r.notes,
            branch,
        }))
    }
}
