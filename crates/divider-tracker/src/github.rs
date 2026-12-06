//! GitHub.com REST (contracts/tracker.md "GitHub", research R5).

use divider_proto::task::{
    GITHUB_ACCOUNT, IssueComment, IssueContext, IssueRef, IssueSummary, Secret, Tracker,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::json;

use crate::refs::github_key;
use crate::{HttpRequest, HttpResponse, TrackerError, body_json, malformed, opt_str};

pub const API: &str = "api.github.com";
/// Comments per page (the most GitHub serves).
const PAGE: u32 = 100;
/// Comments kept for a prompt.
pub const COMMENTS: usize = 20;

/// Query characters left as they are (`+` encodes a space).
const QUERY: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b':')
    .remove(b'/')
    .remove(b'@');

/// GitHub.com with a token (from the vault or `gh`).
#[derive(Debug, Clone)]
pub struct GitHub {
    pub token: Secret,
}

/// The issue and what reading its comments needs.
#[derive(Debug, Clone)]
pub struct IssueFields {
    pub context: IssueContext,
    pub comments: u32,
}

fn issue_ref(repo: &str, number: u32, url: &str) -> IssueRef {
    IssueRef {
        tracker: Tracker::Github,
        account: GITHUB_ACCOUNT.into(),
        key: github_key(repo, number),
        url: url.to_owned(),
    }
}

/// `html_url` of an issue when the answer lacks it.
pub fn issue_url(repo: &str, number: u32) -> String {
    format!("https://github.com/{repo}/issues/{number}")
}

/// `<!-- <marker> -->`: the hidden marker of a markdown comment.
pub fn hidden_marker(marker: &str) -> String {
    format!("<!-- {marker} -->")
}

impl GitHub {
    fn req(&self, method: &'static str, path: String) -> HttpRequest {
        let mut r = HttpRequest::new(method, API, path)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28");
        r.authorization = Some(Secret::new(format!("Bearer {}", self.token.expose())));
        r
    }

    pub fn check(&self) -> HttpRequest {
        self.req("GET", "/user".into())
    }

    pub fn parse_check(r: &HttpResponse) -> Result<String, TrackerError> {
        let v = body_json(r)?;
        opt_str(&v["login"]).ok_or_else(|| malformed("user without login"))
    }

    /// The search terms (contracts/tracker.md).
    pub fn terms(mine: bool, query: Option<&str>, repo: Option<&str>) -> String {
        let mut t = vec![
            "is:issue".to_owned(),
            "is:open".into(),
            "archived:false".into(),
        ];
        if mine {
            t.push("assignee:@me".into());
        }
        if let Some(r) = repo {
            t.push(format!("repo:{r}"));
        }
        if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
            t.push(q.to_owned());
        }
        t.join(" ")
    }

    pub fn search(
        &self,
        mine: bool,
        query: Option<&str>,
        repo: Option<&str>,
        limit: u32,
    ) -> HttpRequest {
        let q: String = Self::terms(mine, query, repo)
            .split(' ')
            .map(|w| utf8_percent_encode(w, QUERY).to_string())
            .collect::<Vec<_>>()
            .join("+");
        self.req(
            "GET",
            format!("/search/issues?q={q}&sort=updated&order=desc&per_page={limit}"),
        )
    }

    pub fn parse_search(r: &HttpResponse) -> Result<Vec<IssueSummary>, TrackerError> {
        let v = body_json(r)?;
        let items = v["items"]
            .as_array()
            .ok_or_else(|| malformed("search without items"))?;
        items
            .iter()
            .map(|i| {
                let number = i["number"]
                    .as_u64()
                    .ok_or_else(|| malformed("item without number"))?
                    as u32;
                let repo = i["repository_url"]
                    .as_str()
                    .and_then(|u| u.strip_prefix("https://api.github.com/repos/"))
                    .ok_or_else(|| malformed("item without repository_url"))?;
                let url = opt_str(&i["html_url"]).unwrap_or_else(|| issue_url(repo, number));
                Ok(IssueSummary {
                    issue: issue_ref(repo, number, &url),
                    title: i["title"].as_str().unwrap_or("").to_owned(),
                    status: i["state"].as_str().unwrap_or("").to_owned(),
                    kind: Some(if i["pull_request"].is_object() {
                        "pull request".to_owned()
                    } else {
                        "issue".to_owned()
                    }),
                    priority: None,
                    updated: i["updated_at"].as_str().unwrap_or("").to_owned(),
                    project: Some(repo.to_owned()),
                })
            })
            .collect()
    }

    pub fn issue(&self, repo: &str, number: u32) -> HttpRequest {
        self.req("GET", format!("/repos/{repo}/issues/{number}"))
    }

    pub fn parse_issue(
        repo: &str,
        number: u32,
        r: &HttpResponse,
    ) -> Result<IssueFields, TrackerError> {
        let v = body_json(r)?;
        if !v["number"].is_u64() {
            return Err(malformed("issue without number"));
        }
        let url = opt_str(&v["html_url"]).unwrap_or_else(|| issue_url(repo, number));
        Ok(IssueFields {
            comments: v["comments"].as_u64().unwrap_or(0) as u32,
            context: IssueContext {
                issue: issue_ref(repo, number, &url),
                title: v["title"].as_str().unwrap_or("").to_owned(),
                status: v["state"].as_str().unwrap_or("").to_owned(),
                kind: v["pull_request"]
                    .is_object()
                    .then(|| "Pull request".to_owned()),
                priority: None,
                assignee: opt_str(&v["assignee"]["login"]),
                reporter: opt_str(&v["user"]["login"]),
                labels: v["labels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l["name"].as_str().or_else(|| l.as_str()).map(str::to_owned))
                    .collect(),
                description: v["body"].as_str().unwrap_or("").to_owned(),
                comments: Vec::new(),
                comments_total: 0,
                attachments: Vec::new(),
                transitions: Vec::new(),
            },
        })
    }

    /// The pages holding the newest 20 of `total` comments (one or two).
    pub fn comment_pages(total: u32) -> Vec<u32> {
        if total == 0 {
            return Vec::new();
        }
        let last = total.div_ceil(PAGE);
        let on_last = total - (last - 1) * PAGE;
        if on_last < COMMENTS as u32 && last > 1 {
            vec![last - 1, last]
        } else {
            vec![last]
        }
    }

    pub fn comments(&self, repo: &str, number: u32, page: u32) -> HttpRequest {
        self.req(
            "GET",
            format!("/repos/{repo}/issues/{number}/comments?per_page={PAGE}&page={page}"),
        )
    }

    /// One page's comments in order (oldest first).
    pub fn parse_comments(r: &HttpResponse) -> Result<Vec<IssueComment>, TrackerError> {
        let v = body_json(r)?;
        let list = v
            .as_array()
            .ok_or_else(|| malformed("comments are not a list"))?;
        Ok(list
            .iter()
            .map(|c| IssueComment {
                author: c["user"]["login"].as_str().unwrap_or("someone").to_owned(),
                created: c["created_at"].as_str().unwrap_or("").to_owned(),
                body: c["body"].as_str().unwrap_or("").to_owned(),
            })
            .collect())
    }

    /// The newest 20 of the given pages' comments, oldest first.
    pub fn newest(mut all: Vec<IssueComment>) -> Vec<IssueComment> {
        if all.len() > COMMENTS {
            all.drain(..all.len() - COMMENTS);
        }
        all
    }

    pub fn post_comment(&self, repo: &str, number: u32, markdown: &str) -> HttpRequest {
        self.req("POST", format!("/repos/{repo}/issues/{number}/comments"))
            .json(&json!({"body": markdown}))
    }

    pub fn parse_post_comment(r: &HttpResponse) -> Result<String, TrackerError> {
        let v = body_json(r)?;
        opt_str(&v["html_url"]).ok_or_else(|| malformed("comment without html_url"))
    }

    /// The link of a comment carrying the hidden `marker`, if any.
    pub fn parse_find_marker(
        r: &HttpResponse,
        marker: &str,
    ) -> Result<Option<String>, TrackerError> {
        let needle = hidden_marker(marker);
        let v = body_json(r)?;
        let list = v
            .as_array()
            .ok_or_else(|| malformed("comments are not a list"))?;
        Ok(list
            .iter()
            .find(|c| c["body"].as_str().is_some_and(|b| b.contains(&needle)))
            .map(|c| c["html_url"].as_str().unwrap_or("").to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> HttpResponse {
        let path = format!("{}/tests/parsers/{name}", env!("CARGO_MANIFEST_DIR"));
        HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")),
        }
    }

    fn gh() -> GitHub {
        GitHub {
            token: Secret::new("ghp_x".into()),
        }
    }

    #[test]
    fn requests() {
        let r = gh().check();
        assert_eq!((r.host.as_str(), r.path_and_query.as_str()), (API, "/user"));
        assert_eq!(r.authorization.unwrap().expose(), "Bearer ghp_x");
        assert!(
            r.headers
                .contains(&("x-github-api-version", "2022-11-28".into()))
        );
        let s = gh().search(true, Some("login bug"), Some("o/r"), 50);
        assert_eq!(
            s.path_and_query,
            "/search/issues?q=is:issue+is:open+archived:false+assignee:@me+repo:o/r+login+bug&sort=updated&order=desc&per_page=50"
        );
        let s = gh().search(false, Some("a&b=c ü"), None, 5);
        assert!(
            s.path_and_query.contains("+a%26b%3Dc+%C3%BC&"),
            "{}",
            s.path_and_query
        );
        let p = gh().post_comment("o/r", 3, "hi");
        assert_eq!(p.method, "POST");
        assert_eq!(p.path_and_query, "/repos/o/r/issues/3/comments");
    }

    #[test]
    fn comment_paging_for_the_newest_twenty() {
        assert_eq!(GitHub::comment_pages(0), Vec::<u32>::new());
        assert_eq!(GitHub::comment_pages(5), [1]);
        assert_eq!(GitHub::comment_pages(100), [1]);
        assert_eq!(GitHub::comment_pages(105), [1, 2]);
        assert_eq!(GitHub::comment_pages(130), [2]);
    }

    #[test]
    fn parsers_on_recorded_json() {
        let rows = GitHub::parse_search(&fixture("github_search.json")).unwrap();
        assert_eq!(rows[0].issue.key, "o/r#12");
        assert_eq!(rows[0].issue.url, "https://github.com/o/r/issues/12");
        assert_eq!(rows[1].kind.as_deref(), Some("pull request"));
        let f = GitHub::parse_issue("o/r", 7, &fixture("github_pull.json")).unwrap();
        assert_eq!(f.context.kind.as_deref(), Some("Pull request"));
        assert_eq!(f.comments, 2);
        assert_eq!(f.context.labels, ["bug"]);
        assert_eq!(f.context.assignee, None);
        assert_eq!(f.context.reporter.as_deref(), Some("octo"));
        let c = GitHub::parse_comments(&fixture("github_comments.json")).unwrap();
        assert_eq!(c[0].author, "octo");
        assert_eq!(
            GitHub::parse_find_marker(&fixture("github_comments.json"), "divider-task 7f3a9c21#2")
                .unwrap(),
            Some("https://github.com/o/r/issues/7#issuecomment-2".into())
        );
        assert_eq!(
            GitHub::parse_find_marker(&fixture("github_comments.json"), "divider-task 7f3a9c21#3")
                .unwrap(),
            None
        );
        let many: Vec<IssueComment> = (0..30)
            .map(|i| IssueComment {
                author: format!("a{i}"),
                created: String::new(),
                body: String::new(),
            })
            .collect();
        let kept = GitHub::newest(many);
        assert_eq!((kept.len(), kept[0].author.as_str()), (20, "a10"));
        assert!(GitHub::parse_check(&HttpResponse::json(200, &json!({}))).is_err());
    }
}
