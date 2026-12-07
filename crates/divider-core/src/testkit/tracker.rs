//! A fake Jira Cloud and GitHub over local HTTPS for spec 020 tests: one
//! server whose certificate names `acme.atlassian.net`, `api.atlassian.com`
//! and `api.github.com` (point them at [`FakeTracker::addr`] with the
//! daemon's test network), issues with comments and transitions, and
//! faults injected into the next write.

use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};

pub const JIRA_SITE: &str = "acme.atlassian.net";
pub const NAMES: [&str; 3] = [JIRA_SITE, "api.atlassian.com", "api.github.com"];

/// One request as received.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub host: String,
    pub path: String,
    pub authorization: Option<String>,
    pub body: Vec<u8>,
}

/// What happens to the next write (POST).
#[derive(Debug, Clone)]
pub enum Fault {
    /// Answer this status without doing anything.
    Status(u16),
    /// Answer 429 with `retry-after`.
    RateLimit(u64),
    /// Do the write, then drop the connection without an answer.
    CutAfterWrite,
    /// Wait this long before answering (the write is done first).
    Delay(Duration),
}

#[derive(Debug, Clone)]
pub struct FakeComment {
    pub id: u64,
    pub author: String,
    /// GitHub: markdown string; Jira: an ADF document.
    pub body: Value,
}

#[derive(Debug, Clone)]
pub struct FakeIssue {
    pub title: String,
    pub status: String,
    pub description: Value,
    pub comments: Vec<FakeComment>,
}

#[derive(Debug, Default)]
pub struct FakeState {
    pub seen: Vec<Seen>,
    /// Expected `Authorization` values; anything else is 401.
    pub accept: Vec<String>,
    /// Jira keys or GitHub `o/r#N`.
    pub issues: BTreeMap<String, FakeIssue>,
    /// (id, name, to)
    pub transitions: Vec<(String, String, String)>,
    pub faults: VecDeque<Fault>,
    pub cloud_id: String,
    next_id: u64,
}

impl FakeState {
    pub fn comments(&self, key: &str) -> Vec<FakeComment> {
        self.issues
            .get(key)
            .map(|i| i.comments.clone())
            .unwrap_or_default()
    }
}

pub struct FakeTracker {
    pub addr: SocketAddr,
    pub state: Arc<Mutex<FakeState>>,
    root: CertificateDer<'static>,
}

impl FakeTracker {
    /// Starts the server on the current runtime; `accept` = the
    /// `Authorization` values it takes.
    pub async fn start(accept: &[String]) -> FakeTracker {
        let ca_key = KeyPair::generate().expect("key");
        let ca = || {
            let mut p = CertificateParams::default();
            p.distinguished_name
                .push(rcgen::DnType::CommonName, "Divider tracker test root");
            p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            p
        };
        let root = ca().self_signed(&ca_key).expect("root").der().clone();
        let issuer = Issuer::new(ca(), ca_key);
        let leaf_key = KeyPair::generate().expect("key");
        let params =
            CertificateParams::new(NAMES.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
                .expect("names");
        let leaf = params.signed_by(&leaf_key, &issuer).expect("leaf");
        let mut config = rustls::ServerConfig::builder_with_provider(crate::vault::ca::provider())
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der())),
            )
            .expect("cert");
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let state = Arc::new(Mutex::new(FakeState {
            accept: accept.to_vec(),
            cloud_id: "c0ffee-1".into(),
            next_id: 10_000,
            ..FakeState::default()
        }));
        let st = state.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let st = st.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(s).await else {
                        return;
                    };
                    let svc = hyper::service::service_fn(move |r| answer(r, st.clone()));
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), svc)
                        .await;
                });
            }
        });
        FakeTracker { addr, state, root }
    }

    /// Roots that trust the server.
    pub fn roots(&self) -> rustls::RootCertStore {
        let mut r = rustls::RootCertStore::empty();
        r.add(self.root.clone()).expect("root");
        r
    }

    /// Name overrides for the daemon's test network.
    pub fn resolve(&self) -> std::collections::HashMap<String, SocketAddr> {
        NAMES.iter().map(|n| ((*n).to_owned(), self.addr)).collect()
    }

    pub fn add_issue(&self, key: &str, title: &str, description: Value) {
        self.state.lock().expect("fake").issues.insert(
            key.to_owned(),
            FakeIssue {
                title: title.into(),
                status: "To Do".into(),
                description,
                comments: Vec::new(),
            },
        );
    }

    pub fn fault(&self, f: Fault) {
        self.state.lock().expect("fake").faults.push_back(f);
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().expect("fake").seen.clone()
    }

    pub fn comments(&self, key: &str) -> Vec<FakeComment> {
        self.state.lock().expect("fake").comments(key)
    }

    pub fn status(&self, key: &str) -> String {
        self.state.lock().expect("fake").issues[key].status.clone()
    }
}

type Body = http_body_util::combinators::BoxBody<Bytes, Infallible>;

fn reply(status: u16, v: Value) -> Response<Body> {
    let mut r = Response::new(Full::new(Bytes::from(v.to_string())).boxed());
    *r.status_mut() = hyper::StatusCode::from_u16(status).expect("status");
    r.headers_mut()
        .insert("content-type", "application/json".parse().expect("ct"));
    r
}

fn jira_issue_json(key: &str, i: &FakeIssue) -> Value {
    json!({"id": "1", "key": key, "fields": {
        "summary": i.title, "status": {"name": i.status}, "issuetype": {"name": "Bug"},
        "priority": {"name": "High"}, "assignee": {"displayName": "KC"},
        "reporter": {"displayName": "Marek"}, "labels": ["auth"], "project": {"key": key.split('-').next().unwrap_or("")},
        "updated": "2026-12-01T10:00:00.000+0100", "attachment": [], "description": i.description}})
}

async fn answer(
    req: Request<Incoming>,
    st: Arc<Mutex<FakeState>>,
) -> Result<Response<Body>, String> {
    let method = req.method().as_str().to_owned();
    let host = req
        .headers()
        .get("host")
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default();
    let path = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    let authorization = req
        .headers()
        .get("authorization")
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let body = req
        .into_body()
        .collect()
        .await
        .map(|b| b.to_bytes().to_vec())
        .unwrap_or_default();
    let seen = Seen {
        method: method.clone(),
        host: host.clone(),
        path: path.clone(),
        authorization: authorization.clone(),
        body: body.clone(),
    };
    let (fault, out) = {
        let mut s = st.lock().expect("fake");
        s.seen.push(seen);
        let fault = if method == "POST" && !path.contains("/search") {
            s.faults.pop_front()
        } else {
            None
        };
        match &fault {
            Some(Fault::Status(code)) => return Ok(reply(*code, json!({"message": "injected"}))),
            Some(Fault::RateLimit(secs)) => {
                let mut r = reply(429, json!({"message": "slow down"}));
                r.headers_mut()
                    .insert("retry-after", secs.to_string().parse().expect("ra"));
                return Ok(r);
            }
            _ => {}
        }
        if path == "/_edge/tenant_info" {
            let id = s.cloud_id.clone();
            return Ok(reply(200, json!({"cloudId": id})));
        }
        if !authorization.as_ref().is_some_and(|a| s.accept.contains(a)) {
            return Ok(reply(401, json!({"message": "Bad credentials"})));
        }
        let out = route(&mut s, &method, &host, &path, &body);
        (fault, out)
    };
    match fault {
        Some(Fault::CutAfterWrite) => Err("cut".into()),
        Some(Fault::Delay(d)) => {
            tokio::time::sleep(d).await;
            Ok(out)
        }
        _ => Ok(out),
    }
}

fn route(s: &mut FakeState, method: &str, host: &str, path: &str, body: &[u8]) -> Response<Body> {
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let (p, _query) = path.split_once('?').unwrap_or((path, ""));
    if host == "api.github.com" {
        return github(s, method, p, path, &body);
    }
    let gateway_prefix = format!("/ex/jira/{}", s.cloud_id);
    let p = if host == "api.atlassian.com" {
        match p.strip_prefix(&gateway_prefix) {
            Some(rest) => rest,
            None => return reply(404, json!({"errorMessages": ["no such cloud"]})),
        }
    } else {
        p
    };
    let parts: Vec<&str> = p.trim_start_matches('/').split('/').collect();
    match (method, parts.as_slice()) {
        ("GET", ["rest", "api", "3", "myself"]) => {
            reply(200, json!({"displayName": "KC", "accountId": "a1"}))
        }
        ("POST", ["rest", "api", "3", "search", "jql"]) => {
            let issues: Vec<Value> = s
                .issues
                .iter()
                .filter(|(k, _)| !k.contains('#'))
                .map(|(k, i)| jira_issue_json(k, i))
                .collect();
            reply(200, json!({"issues": issues, "isLast": true}))
        }
        ("GET", ["rest", "api", "3", "issue", key]) => match s.issues.get(*key) {
            Some(i) => reply(200, jira_issue_json(key, i)),
            None => reply(404, json!({"errorMessages": ["Issue does not exist"]})),
        },
        ("GET", ["rest", "api", "3", "issue", key, "comment"]) => match s.issues.get(*key) {
            Some(i) => {
                let list: Vec<Value> = i
                    .comments
                    .iter()
                    .rev()
                    .take(20)
                    .map(|c| json!({"id": c.id.to_string(), "author": {"displayName": c.author}, "created": "2026-12-01T10:00:00.000+0100", "body": c.body}))
                    .collect();
                reply(200, json!({"comments": list, "total": i.comments.len()}))
            }
            None => reply(404, json!({})),
        },
        ("POST", ["rest", "api", "3", "issue", key, "comment"]) => {
            s.next_id += 1;
            let id = s.next_id;
            match s.issues.get_mut(*key) {
                Some(i) => {
                    i.comments.push(FakeComment {
                        id,
                        author: "KC".into(),
                        body: body["body"].clone(),
                    });
                    reply(201, json!({"id": id.to_string()}))
                }
                None => reply(404, json!({})),
            }
        }
        ("GET", ["rest", "api", "3", "issue", _key, "transitions"]) => {
            let list: Vec<Value> = s
                .transitions
                .iter()
                .map(|(id, name, to)| json!({"id": id, "name": name, "to": {"name": to}}))
                .collect();
            reply(200, json!({"transitions": list}))
        }
        ("POST", ["rest", "api", "3", "issue", key, "transitions"]) => {
            let id = body["transition"]["id"].as_str().unwrap_or("");
            let to = s
                .transitions
                .iter()
                .find(|t| t.0 == id)
                .map(|t| t.2.clone());
            match (to, s.issues.get_mut(*key)) {
                (Some(to), Some(i)) => {
                    i.status = to;
                    let mut r = reply(204, Value::Null);
                    *r.body_mut() = Full::new(Bytes::new()).boxed();
                    r
                }
                _ => reply(400, json!({"errorMessages": ["bad transition"]})),
            }
        }
        _ => reply(404, json!({"errorMessages": ["unknown path"]})),
    }
}

fn github(s: &mut FakeState, method: &str, p: &str, full: &str, body: &Value) -> Response<Body> {
    let parts: Vec<&str> = p.trim_start_matches('/').split('/').collect();
    let html = |key: &str| {
        let (repo, n) = key.rsplit_once('#').unwrap_or((key, "0"));
        format!("https://github.com/{repo}/issues/{n}")
    };
    match (method, parts.as_slice()) {
        ("GET", ["user"]) => reply(200, json!({"login": "kc"})),
        ("GET", ["search", "issues"]) => {
            let items: Vec<Value> = s
                .issues
                .iter()
                .filter(|(k, _)| k.contains('#'))
                .map(|(k, i)| {
                    let (repo, n) = k.rsplit_once('#').unwrap_or((k, "0"));
                    json!({"number": n.parse::<u64>().unwrap_or(0), "title": i.title, "state": "open",
                        "html_url": html(k), "updated_at": "2026-12-01T10:00:00Z",
                        "repository_url": format!("https://api.github.com/repos/{repo}")})
                })
                .collect();
            let _ = full;
            reply(200, json!({"total_count": items.len(), "items": items}))
        }
        ("GET", ["repos", o, r, "issues", n]) => {
            let key = format!("{o}/{r}#{n}");
            match s.issues.get(&key) {
                Some(i) => reply(
                    200,
                    json!({"number": n.parse::<u64>().unwrap_or(0), "title": i.title,
                    "state": "open", "html_url": html(&key), "body": i.description,
                    "labels": [{"name": "bug"}], "assignee": {"login": "kc"}, "user": {"login": "octo"},
                    "comments": i.comments.len()}),
                ),
                None => reply(404, json!({"message": "Not Found"})),
            }
        }
        ("GET", ["repos", o, r, "issues", n, "comments"]) => {
            let key = format!("{o}/{r}#{n}");
            let list: Vec<Value> = s
                .comments(&key)
                .iter()
                .map(|c| json!({"id": c.id, "user": {"login": c.author}, "created_at": "2026-12-01T10:00:00Z",
                    "body": c.body, "html_url": format!("{}#issuecomment-{}", html(&key), c.id)}))
                .collect();
            reply(200, Value::Array(list))
        }
        ("POST", ["repos", o, r, "issues", n, "comments"]) => {
            let key = format!("{o}/{r}#{n}");
            s.next_id += 1;
            let id = s.next_id;
            match s.issues.get_mut(&key) {
                Some(i) => {
                    i.comments.push(FakeComment {
                        id,
                        author: "kc".into(),
                        body: body["body"].clone(),
                    });
                    reply(
                        201,
                        json!({"id": id, "html_url": format!("{}#issuecomment-{id}", html(&key))}),
                    )
                }
                None => reply(404, json!({"message": "Not Found"})),
            }
        }
        _ => reply(404, json!({"message": "Not Found"})),
    }
}
