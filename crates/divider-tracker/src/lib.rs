//! Jira Cloud and GitHub issue providers without I/O (spec 020
//! contracts/tracker.md): every function builds an [`HttpRequest`] or
//! parses an [`HttpResponse`]; the daemon executes them. Also the ADF
//! converter, the prompt renderer, the branch slug, issue references and
//! write-back bodies.

pub mod adf;
pub mod github;
pub mod jira;
pub mod prompt;
pub mod refs;
pub mod slug;
pub mod writeback;

use divider_proto::rpc::{RpcError, code};
use divider_proto::task::Secret;
use serde_json::{Value, json};

/// `User-Agent` of every request.
pub fn user_agent() -> String {
    format!("divider/{}", divider_proto::VERSION)
}

/// One HTTPS request (always port 443). The `Authorization` value is kept
/// apart as a [`Secret`] so no `Debug` of a request shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: &'static str,
    pub host: String,
    pub path_and_query: String,
    pub headers: Vec<(&'static str, String)>,
    pub authorization: Option<Secret>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    fn new(method: &'static str, host: &str, path_and_query: String) -> HttpRequest {
        HttpRequest {
            method,
            host: host.to_owned(),
            path_and_query,
            headers: vec![("user-agent", user_agent())],
            authorization: None,
            body: None,
        }
    }

    fn header(mut self, name: &'static str, value: &str) -> HttpRequest {
        self.headers.push((name, value.to_owned()));
        self
    }

    fn json(mut self, body: &Value) -> HttpRequest {
        self.headers
            .push(("content-type", "application/json".into()));
        self.body = Some(serde_json::to_vec(body).expect("json serializes"));
        self
    }
}

/// A response: lower-case header names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// A response with a JSON body (tests, fakes).
    pub fn json(status: u16, body: &Value) -> HttpResponse {
        HttpResponse {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: serde_json::to_vec(body).expect("json"),
        }
    }
}

/// What can go wrong with a tracker call (data-model.md `TrackerError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackerError {
    /// 401, 403 without rate-limit signs, `gh` missing or signed out, no token.
    Auth(String),
    /// 404 / 410, or a reference that does not resolve.
    NotFound(String),
    /// The request's host is not in the vault key's allowed domains.
    Domain { host: String, key: String },
    /// Network, timeout, 5xx, 429, rate limit; retry after the given seconds.
    Temporary {
        retry_after_secs: Option<u64>,
        message: String,
    },
    /// Other 4xx.
    Rejected { status: u16, message: String },
    /// A 2xx of an unexpected shape.
    Malformed(String),
}

impl TrackerError {
    pub fn is_retryable(&self) -> bool {
        matches!(self, TrackerError::Temporary { .. })
    }

    pub fn message(&self) -> String {
        match self {
            TrackerError::Auth(m) | TrackerError::NotFound(m) => m.clone(),
            TrackerError::Domain { host, key } => format!(
                "the vault key {key:?} may not be sent to {host}: add {host} to the key's allowed domains"
            ),
            TrackerError::Temporary { message, .. } => message.clone(),
            TrackerError::Rejected { status, message } => {
                format!("the tracker refused the request ({status}): {message}")
            }
            TrackerError::Malformed(what) => format!("unexpected answer from the tracker: {what}"),
        }
    }

    /// The protocol error (contracts/rpc.md codes 121–125).
    pub fn rpc(&self) -> RpcError {
        let m = self.message();
        match self {
            TrackerError::Auth(_) => RpcError::new(code::TRACKER_AUTH, m),
            TrackerError::NotFound(_) => RpcError::new(code::TRACKER_ISSUE_NOT_FOUND, m),
            TrackerError::Domain { host, key } => {
                RpcError::new(code::TRACKER_DOMAIN, m).with_data(json!({"host": host, "key": key}))
            }
            TrackerError::Temporary { .. } => {
                RpcError::new(code::TRACKER_FAILED, m).with_data(json!({"retryable": true}))
            }
            TrackerError::Rejected { status, .. } => RpcError::new(code::TRACKER_FAILED, m)
                .with_data(json!({"retryable": false, "status": status})),
            TrackerError::Malformed(_) => {
                RpcError::new(code::TRACKER_FAILED, m).with_data(json!({"retryable": false}))
            }
        }
    }
}

/// Sorts a response into success or a [`TrackerError`] (contracts/tracker.md
/// "Response classification"); `now_secs` = Unix time for
/// `x-ratelimit-reset`.
pub fn classify(r: &HttpResponse, now_secs: u64) -> Result<(), TrackerError> {
    let rate_limited = r.header("x-ratelimit-remaining").map(str::trim) == Some("0")
        || r.header("retry-after").is_some();
    match r.status {
        200..=299 => Ok(()),
        401 => Err(TrackerError::Auth(format!(
            "the tracker rejected the token: {}",
            error_text(&r.body).unwrap_or_else(|| "401 Unauthorized".into())
        ))),
        403 if !rate_limited => Err(TrackerError::Auth(format!(
            "the token may not do this: {}",
            error_text(&r.body).unwrap_or_else(|| "403 Forbidden".into())
        ))),
        404 | 410 => Err(TrackerError::NotFound(
            "issue not found, or the token has no access to it".into(),
        )),
        403 | 429 => Err(TrackerError::Temporary {
            retry_after_secs: retry_after(r, now_secs),
            message: "rate limited by the tracker".into(),
        }),
        500..=599 => Err(TrackerError::Temporary {
            retry_after_secs: retry_after(r, now_secs),
            message: format!("the tracker answered {}", r.status),
        }),
        s => Err(TrackerError::Rejected {
            status: s,
            message: error_text(&r.body).unwrap_or_else(|| format!("HTTP {s}")),
        }),
    }
}

fn retry_after(r: &HttpResponse, now_secs: u64) -> Option<u64> {
    if let Some(s) = r
        .header("retry-after")
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Some(s);
    }
    r.header("x-ratelimit-reset")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|reset| reset.saturating_sub(now_secs))
}

/// The tracker's error text: Jira `errorMessages`/`errors`, GitHub `message`.
fn error_text(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let mut parts: Vec<String> = Vec::new();
    if let Some(m) = v["message"].as_str() {
        parts.push(m.to_owned());
    }
    if let Some(a) = v["errorMessages"].as_array() {
        parts.extend(a.iter().filter_map(|m| m.as_str().map(str::to_owned)));
    }
    if let Some(o) = v["errors"].as_object() {
        parts.extend(
            o.iter()
                .filter_map(|(k, m)| m.as_str().map(|m| format!("{k}: {m}"))),
        );
    }
    let text = parts.join("; ");
    (!text.is_empty()).then(|| clip(&text, 300))
}

/// `s` cut to at most `max` bytes at a character boundary.
pub fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Parses a 2xx body as JSON.
pub(crate) fn body_json(r: &HttpResponse) -> Result<Value, TrackerError> {
    serde_json::from_slice(&r.body).map_err(|_| TrackerError::Malformed("not JSON".into()))
}

pub(crate) fn malformed(what: &str) -> TrackerError {
    TrackerError::Malformed(what.to_owned())
}

/// A JSON string field or `None` (null/missing/empty).
pub(crate) fn opt_str(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
        HttpResponse {
            status,
            headers: headers
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn classification_table() {
        let now = 1_000;
        assert_eq!(classify(&resp(200, &[], "{}"), now), Ok(()));
        assert_eq!(classify(&resp(204, &[], ""), now), Ok(()));
        assert!(matches!(
            classify(&resp(401, &[], ""), now),
            Err(TrackerError::Auth(_))
        ));
        assert!(matches!(
            classify(&resp(403, &[], r#"{"message":"Resource not accessible"}"#), now),
            Err(TrackerError::Auth(m)) if m.contains("Resource not accessible")
        ));
        // GitHub's rate limit answers 403 with remaining 0 and a reset time.
        assert_eq!(
            classify(
                &resp(
                    403,
                    &[
                        ("x-ratelimit-remaining", "0"),
                        ("x-ratelimit-reset", "1060")
                    ],
                    ""
                ),
                now
            ),
            Err(TrackerError::Temporary {
                retry_after_secs: Some(60),
                message: "rate limited by the tracker".into()
            })
        );
        assert!(matches!(
            classify(&resp(429, &[("Retry-After", "17")], ""), now),
            Err(TrackerError::Temporary {
                retry_after_secs: Some(17),
                ..
            })
        ));
        assert!(matches!(
            classify(&resp(403, &[("retry-after", "5")], ""), now),
            Err(TrackerError::Temporary {
                retry_after_secs: Some(5),
                ..
            })
        ));
        assert!(matches!(
            classify(&resp(503, &[], ""), now),
            Err(TrackerError::Temporary {
                retry_after_secs: None,
                ..
            })
        ));
        assert!(matches!(
            classify(&resp(404, &[], ""), now),
            Err(TrackerError::NotFound(_))
        ));
        assert!(matches!(
            classify(&resp(410, &[], ""), now),
            Err(TrackerError::NotFound(_))
        ));
        assert_eq!(
            classify(
                &resp(
                    400,
                    &[],
                    r#"{"errorMessages":["bad jql"],"errors":{"x":"y"}}"#
                ),
                now
            ),
            Err(TrackerError::Rejected {
                status: 400,
                message: "bad jql; x: y".into()
            })
        );
    }

    #[test]
    fn errors_map_to_codes_with_data() {
        let e = TrackerError::Domain {
            host: "evil.com".into(),
            key: "Jira".into(),
        }
        .rpc();
        assert_eq!(e.code, code::TRACKER_DOMAIN);
        assert_eq!(e.data.unwrap()["host"], "evil.com");
        let t = TrackerError::Temporary {
            retry_after_secs: None,
            message: "x".into(),
        }
        .rpc();
        assert_eq!(
            (t.code, t.data.unwrap()["retryable"].clone()),
            (122, json!(true))
        );
        assert_eq!(TrackerError::Malformed("x".into()).rpc().code, 122);
        assert_eq!(TrackerError::Auth("x".into()).rpc().code, 121);
        assert_eq!(TrackerError::NotFound("x".into()).rpc().code, 123);
    }

    #[test]
    fn request_debug_never_shows_the_authorization() {
        let mut r = HttpRequest::new("GET", "api.github.com", "/user".into());
        r.authorization = Some(Secret::new("Bearer ghp_SECRET".into()));
        assert!(!format!("{r:?}").contains("ghp_SECRET"));
    }
}
