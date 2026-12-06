//! Jira Cloud REST v3 (contracts/tracker.md "Jira", research R3).

use std::collections::HashMap;

use base64::Engine;
use divider_proto::task::{
    Attachment, IssueComment, IssueContext, IssueRef, IssueSummary, JiraApi, Secret, Tracker,
    jira_account,
};
use serde_json::{Value, json};

use crate::{HttpRequest, HttpResponse, TrackerError, body_json, malformed, opt_str};

/// Atlassian's gateway for scoped tokens.
pub const GATEWAY: &str = "api.atlassian.com";
/// Comments read for a prompt and for marker checks.
pub const COMMENTS: u32 = 20;

/// One Jira Cloud account with its token.
#[derive(Debug, Clone)]
pub struct Jira {
    pub site: String,
    pub email: String,
    pub api: JiraApi,
    pub cloud_id: Option<String>,
    pub token: Secret,
}

/// A workflow transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub id: String,
    pub name: String,
    pub to: String,
}

/// The issue's own fields and its attachments' media names.
#[derive(Debug, Clone)]
pub struct IssueFields {
    pub context: IssueContext,
    /// media id/file name → name, for ADF media nodes.
    pub media: HashMap<String, String>,
    /// The raw description ADF (converted once comments' media are known).
    pub description: Value,
}

impl Jira {
    fn account(&self) -> String {
        jira_account(&self.site)
    }

    /// The API host and path prefix.
    pub fn base(&self) -> (String, String) {
        match self.api {
            JiraApi::Site => (self.site.clone(), String::new()),
            JiraApi::Gateway => (
                GATEWAY.to_owned(),
                format!("/ex/jira/{}", self.cloud_id.as_deref().unwrap_or("")),
            ),
        }
    }

    /// The host every request of this account goes to.
    pub fn host(&self) -> String {
        self.base().0
    }

    fn req(&self, method: &'static str, path: &str) -> HttpRequest {
        let (host, prefix) = self.base();
        let mut r = HttpRequest::new(method, &host, format!("{prefix}{path}"))
            .header("accept", "application/json");
        let basic = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            self.email,
            self.token.expose()
        ));
        r.authorization = Some(Secret::new(format!("Basic {basic}")));
        r
    }

    /// The issue's browser URL.
    pub fn browse_url(&self, key: &str) -> String {
        format!("https://{}/browse/{key}", self.site)
    }

    fn issue_ref(&self, key: &str) -> IssueRef {
        IssueRef {
            tracker: Tracker::Jira,
            account: self.account(),
            key: key.to_owned(),
            url: self.browse_url(key),
        }
    }

    pub fn check(&self) -> HttpRequest {
        self.req("GET", "/rest/api/3/myself")
    }

    pub fn parse_check(r: &HttpResponse) -> Result<String, TrackerError> {
        let v = body_json(r)?;
        opt_str(&v["displayName"])
            .or_else(|| opt_str(&v["emailAddress"]))
            .ok_or_else(|| malformed("myself without displayName"))
    }

    /// `GET https://<site>/_edge/tenant_info` (no `Authorization`).
    pub fn tenant_info(site: &str) -> HttpRequest {
        HttpRequest::new("GET", site, "/_edge/tenant_info".into())
            .header("accept", "application/json")
    }

    pub fn parse_tenant_info(r: &HttpResponse) -> Result<String, TrackerError> {
        let v = body_json(r)?;
        opt_str(&v["cloudId"]).ok_or_else(|| malformed("tenant_info without cloudId"))
    }

    /// The JQL of a search (contracts/tracker.md).
    pub fn jql(mine: bool, query: Option<&str>) -> String {
        const OPEN: &str = "statusCategory != Done ORDER BY updated DESC";
        let query = query.map(str::trim).filter(|q| !q.is_empty());
        match query {
            Some(q) if crate::refs::is_jira_key(q) => {
                let key = format!("key = \"{q}\"");
                if mine {
                    format!("assignee = currentUser() AND {key}")
                } else {
                    key
                }
            }
            Some(q) => {
                let text = format!("text ~ \"{}\"", escape(q));
                if mine {
                    format!("assignee = currentUser() AND {text} AND {OPEN}")
                } else {
                    format!("{text} AND {OPEN}")
                }
            }
            None => format!("assignee = currentUser() AND {OPEN}"),
        }
    }

    pub fn search(&self, mine: bool, query: Option<&str>, limit: u32) -> HttpRequest {
        self.req("POST", "/rest/api/3/search/jql").json(&json!({
            "jql": Self::jql(mine, query),
            "fields": ["summary", "status", "issuetype", "priority", "updated", "project"],
            "maxResults": limit,
        }))
    }

    pub fn parse_search(&self, r: &HttpResponse) -> Result<Vec<IssueSummary>, TrackerError> {
        let v = body_json(r)?;
        let issues = v["issues"]
            .as_array()
            .ok_or_else(|| malformed("search without issues"))?;
        issues
            .iter()
            .map(|i| {
                let key = i["key"]
                    .as_str()
                    .ok_or_else(|| malformed("issue without key"))?;
                let f = &i["fields"];
                Ok(IssueSummary {
                    issue: self.issue_ref(key),
                    title: f["summary"].as_str().unwrap_or("").to_owned(),
                    status: f["status"]["name"].as_str().unwrap_or("").to_owned(),
                    kind: opt_str(&f["issuetype"]["name"]),
                    priority: opt_str(&f["priority"]["name"]),
                    updated: f["updated"].as_str().unwrap_or("").to_owned(),
                    project: opt_str(&f["project"]["key"]),
                })
            })
            .collect()
    }

    pub fn issue(&self, key: &str) -> HttpRequest {
        self.req(
            "GET",
            &format!(
                "/rest/api/3/issue/{key}?fields=summary,description,status,issuetype,priority,assignee,reporter,labels,project,attachment,updated"
            ),
        )
    }

    pub fn parse_issue(&self, r: &HttpResponse) -> Result<IssueFields, TrackerError> {
        let v = body_json(r)?;
        let key = v["key"]
            .as_str()
            .ok_or_else(|| malformed("issue without key"))?;
        let f = &v["fields"];
        if !f.is_object() {
            return Err(malformed("issue without fields"));
        }
        let mut media = HashMap::new();
        let mut attachments = Vec::new();
        for a in f["attachment"].as_array().into_iter().flatten() {
            let name = a["filename"].as_str().unwrap_or("file").to_owned();
            if let Some(id) = a["id"].as_str() {
                media.insert(id.to_owned(), name.clone());
            }
            media.insert(name.clone(), name.clone());
            attachments.push(Attachment {
                name,
                url: a["content"].as_str().unwrap_or("").to_owned(),
            });
        }
        Ok(IssueFields {
            context: IssueContext {
                issue: self.issue_ref(key),
                title: f["summary"].as_str().unwrap_or("").to_owned(),
                status: f["status"]["name"].as_str().unwrap_or("").to_owned(),
                kind: opt_str(&f["issuetype"]["name"]),
                priority: opt_str(&f["priority"]["name"]),
                assignee: opt_str(&f["assignee"]["displayName"]),
                reporter: opt_str(&f["reporter"]["displayName"]),
                labels: f["labels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l.as_str().map(str::to_owned))
                    .collect(),
                description: String::new(),
                comments: Vec::new(),
                comments_total: 0,
                attachments,
                transitions: Vec::new(),
            },
            media,
            description: f["description"].clone(),
        })
    }

    /// Fills the description from the raw ADF.
    pub fn finish_issue(fields: IssueFields) -> IssueContext {
        let mut c = fields.context;
        c.description = if fields.description.is_null() {
            String::new()
        } else {
            crate::adf::to_markdown(&fields.description, &fields.media)
        };
        c
    }

    pub fn comments(&self, key: &str) -> HttpRequest {
        self.req(
            "GET",
            &format!("/rest/api/3/issue/{key}/comment?orderBy=-created&maxResults={COMMENTS}"),
        )
    }

    /// Newest 20, oldest first, and the total.
    pub fn parse_comments(
        r: &HttpResponse,
        media: &HashMap<String, String>,
    ) -> Result<(Vec<IssueComment>, u32), TrackerError> {
        let v = body_json(r)?;
        let list = v["comments"]
            .as_array()
            .ok_or_else(|| malformed("comments without comments"))?;
        let mut out: Vec<IssueComment> = list
            .iter()
            .take(COMMENTS as usize)
            .map(|c| IssueComment {
                author: c["author"]["displayName"]
                    .as_str()
                    .unwrap_or("someone")
                    .to_owned(),
                created: c["created"].as_str().unwrap_or("").to_owned(),
                body: crate::adf::to_markdown(&c["body"], media),
            })
            .collect();
        out.reverse();
        let total = v["total"].as_u64().unwrap_or(list.len() as u64) as u32;
        Ok((out, total))
    }

    /// Whether a comment of the newest page carries `marker`.
    pub fn parse_find_marker(
        r: &HttpResponse,
        marker: &str,
    ) -> Result<Option<String>, TrackerError> {
        let v = body_json(r)?;
        let list = v["comments"]
            .as_array()
            .ok_or_else(|| malformed("comments without comments"))?;
        Ok(list
            .iter()
            .find(|c| crate::adf::plain_text(&c["body"]).contains(marker))
            .map(|c| c["id"].as_str().unwrap_or("").to_owned()))
    }

    pub fn transitions(&self, key: &str) -> HttpRequest {
        self.req("GET", &format!("/rest/api/3/issue/{key}/transitions"))
    }

    pub fn parse_transitions(r: &HttpResponse) -> Result<Vec<Transition>, TrackerError> {
        let v = body_json(r)?;
        let list = v["transitions"]
            .as_array()
            .ok_or_else(|| malformed("no transitions"))?;
        Ok(list
            .iter()
            .filter_map(|t| {
                Some(Transition {
                    id: t["id"].as_str()?.to_owned(),
                    name: t["name"].as_str().unwrap_or("").to_owned(),
                    to: t["to"]["name"].as_str().unwrap_or("").to_owned(),
                })
            })
            .collect())
    }

    /// The transition for `target`: its name, else its target status's name
    /// (case-insensitive).
    pub fn match_transition<'a>(list: &'a [Transition], target: &str) -> Option<&'a Transition> {
        list.iter()
            .find(|t| t.name.eq_ignore_ascii_case(target))
            .or_else(|| list.iter().find(|t| t.to.eq_ignore_ascii_case(target)))
    }

    pub fn apply_transition(&self, key: &str, id: &str) -> HttpRequest {
        self.req("POST", &format!("/rest/api/3/issue/{key}/transitions"))
            .json(&json!({"transition": {"id": id}}))
    }

    pub fn post_comment(&self, key: &str, adf: &Value) -> HttpRequest {
        self.req("POST", &format!("/rest/api/3/issue/{key}/comment"))
            .json(&json!({"body": adf}))
    }

    /// The posted comment's link.
    pub fn parse_post_comment(&self, key: &str, r: &HttpResponse) -> Result<String, TrackerError> {
        let v = body_json(r)?;
        let id = v["id"]
            .as_str()
            .ok_or_else(|| malformed("comment without id"))?;
        Ok(self.comment_link(key, id))
    }

    pub fn comment_link(&self, key: &str, id: &str) -> String {
        format!("{}?focusedCommentId={id}", self.browse_url(key))
    }

    pub fn status(&self, key: &str) -> HttpRequest {
        self.req("GET", &format!("/rest/api/3/issue/{key}?fields=status"))
    }

    pub fn parse_status(r: &HttpResponse) -> Result<String, TrackerError> {
        let v = body_json(r)?;
        opt_str(&v["fields"]["status"]["name"]).ok_or_else(|| malformed("issue without status"))
    }
}

/// JQL string escaping inside double quotes.
pub fn escape(q: &str) -> String {
    q.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jira(api: JiraApi) -> Jira {
        Jira {
            site: "acme.atlassian.net".into(),
            email: "kc@example.com".into(),
            api,
            cloud_id: Some("abc-123".into()),
            token: Secret::new("tok".into()),
        }
    }

    fn fixture(name: &str) -> HttpResponse {
        let path = format!("{}/tests/parsers/{name}", env!("CARGO_MANIFEST_DIR"));
        HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")),
        }
    }

    #[test]
    fn requests_go_to_the_site_or_the_gateway_with_basic_auth() {
        let r = jira(JiraApi::Site).check();
        assert_eq!(
            (r.host.as_str(), r.path_and_query.as_str()),
            ("acme.atlassian.net", "/rest/api/3/myself")
        );
        // base64("kc@example.com:tok")
        assert_eq!(
            r.authorization.unwrap().expose(),
            "Basic a2NAZXhhbXBsZS5jb206dG9r"
        );
        let g = jira(JiraApi::Gateway).issue("PROJ-1");
        assert_eq!(g.host, "api.atlassian.com");
        assert!(
            g.path_and_query
                .starts_with("/ex/jira/abc-123/rest/api/3/issue/PROJ-1?fields=")
        );
        let t = Jira::tenant_info("acme.atlassian.net");
        assert!(t.authorization.is_none());
        let s = jira(JiraApi::Site).search(true, None, 50);
        let body: Value = serde_json::from_slice(s.body.as_ref().unwrap()).unwrap();
        assert_eq!(body["maxResults"], 50);
        assert_eq!(s.method, "POST");
    }

    #[test]
    fn jql_builder_and_escaping() {
        assert_eq!(
            Jira::jql(true, None),
            "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"
        );
        assert_eq!(Jira::jql(false, Some("PROJ-12")), "key = \"PROJ-12\"");
        assert_eq!(
            Jira::jql(false, Some(r#"say "hi" \o/"#)),
            r#"text ~ "say \"hi\" \\o/" AND statusCategory != Done ORDER BY updated DESC"#
        );
        assert_eq!(
            Jira::jql(true, Some("login")),
            "assignee = currentUser() AND text ~ \"login\" AND statusCategory != Done ORDER BY updated DESC"
        );
    }

    #[test]
    fn parsers_on_recorded_json() {
        let j = jira(JiraApi::Site);
        let rows = j.parse_search(&fixture("jira_search.json")).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].issue.key, "DIV-1");
        assert_eq!(rows[0].issue.url, "https://acme.atlassian.net/browse/DIV-1");
        assert_eq!(rows[0].status, "In Progress");
        assert_eq!(rows[1].priority, None, "missing optional fields");

        let fields = j.parse_issue(&fixture("jira_issue.json")).unwrap();
        let (comments, total) =
            Jira::parse_comments(&fixture("jira_comments.json"), &fields.media).unwrap();
        let issue = Jira::finish_issue(fields);
        assert_eq!(issue.title, "Popraw przekierowanie po zalogowaniu");
        assert_eq!(issue.assignee.as_deref(), Some("Kasia"));
        assert_eq!(issue.reporter, None);
        assert_eq!(issue.labels, ["auth", "web"]);
        assert!(
            issue.description.contains("[attachment: screenshot.png]"),
            "{}",
            issue.description
        );
        assert_eq!(issue.attachments[0].name, "screenshot.png");
        assert_eq!(total, 3);
        assert_eq!(comments.len(), 3);
        assert_eq!(comments[0].author, "Marek", "oldest first");
        assert_eq!(comments[2].body, "Newest");

        assert_eq!(
            Jira::parse_find_marker(&fixture("jira_comments.json"), "divider-task 7f3a9c21#1")
                .unwrap(),
            Some("10002".into())
        );
        assert_eq!(
            Jira::parse_find_marker(&fixture("jira_comments.json"), "divider-task 7f3a9c21#9")
                .unwrap(),
            None
        );

        let ts = Jira::parse_transitions(&fixture("jira_transitions.json")).unwrap();
        assert_eq!(Jira::match_transition(&ts, "in review").unwrap().id, "31");
        assert_eq!(Jira::match_transition(&ts, "Review it").unwrap().id, "31");
        assert!(Jira::match_transition(&ts, "Closed").is_none());
        assert!(
            j.parse_search(&HttpResponse::json(200, &json!({"x": 1})))
                .is_err()
        );
        assert_eq!(
            j.parse_post_comment("DIV-1", &HttpResponse::json(201, &json!({"id": "10010"})))
                .unwrap(),
            "https://acme.atlassian.net/browse/DIV-1?focusedCommentId=10010"
        );
        assert_eq!(
            Jira::parse_tenant_info(&HttpResponse::json(200, &json!({"cloudId": "c-1"}))).unwrap(),
            "c-1"
        );
    }
}
