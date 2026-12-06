//! Runs a tracker [`HttpRequest`] (spec 020 contracts/tracker.md): spec
//! 010's hyper http1 client over rustls with the host's roots (the vault's
//! upstream settings, which tests replace), 15 s per request including
//! redirects, bodies ≤ 4 MiB, ≤ 2 redirects and only to allowed hosts. The
//! domain gate runs before any connection.

use std::time::Duration;

use bytes::Bytes;
use divider_tracker::{HttpRequest, HttpResponse, TrackerError};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;

use crate::vault::Vault;

pub const TIMEOUT: Duration = Duration::from_secs(15);
pub const BODY_MAX: usize = 4 << 20;
const REDIRECTS: usize = 2;

/// Where a request may go.
#[derive(Debug, Clone)]
pub enum Allow {
    /// A vault key's allowed domains (patterns, `*.example.com`).
    Key { hosts: Vec<String>, key: String },
    /// Fixed hosts (`gh`: `api.github.com`; Jira's `tenant_info`: the site).
    Hosts(Vec<String>),
}

impl Allow {
    pub fn permits(&self, host: &str) -> bool {
        match self {
            Allow::Key { hosts, .. } => hosts
                .iter()
                .any(|p| divider_proto::vault::host_matches(p, host, 443)),
            Allow::Hosts(h) => h.iter().any(|x| x.eq_ignore_ascii_case(host)),
        }
    }

    pub fn refuse(&self, host: &str) -> TrackerError {
        TrackerError::Domain {
            host: host.to_owned(),
            key: match self {
                Allow::Key { key, .. } => key.clone(),
                Allow::Hosts(_) => "gh".into(),
            },
        }
    }
}

/// Sends `req` (following allowed redirects) within [`TIMEOUT`].
pub async fn send(
    vault: &Vault,
    req: HttpRequest,
    allow: &Allow,
) -> Result<HttpResponse, TrackerError> {
    if !allow.permits(&req.host) {
        return Err(allow.refuse(&req.host));
    }
    let host = req.host.clone();
    tokio::time::timeout(TIMEOUT, follow(vault, req, allow))
        .await
        .unwrap_or_else(|_| {
            Err(TrackerError::Temporary {
                retry_after_secs: None,
                message: format!("{host} did not answer within {} s", TIMEOUT.as_secs()),
            })
        })
}

async fn follow(
    vault: &Vault,
    mut req: HttpRequest,
    allow: &Allow,
) -> Result<HttpResponse, TrackerError> {
    for _ in 0..=REDIRECTS {
        let resp = once(vault, &req).await?;
        if !matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            return Ok(resp);
        }
        let Some(location) = resp.header("location") else {
            return Ok(resp);
        };
        let (host, path) = match location.strip_prefix("https://") {
            Some(rest) => match rest.split_once('/') {
                Some((h, p)) => (h.to_owned(), format!("/{p}")),
                None => (rest.to_owned(), "/".to_owned()),
            },
            None if location.starts_with('/') => (req.host.clone(), location.to_owned()),
            None => {
                return Err(TrackerError::Malformed(format!(
                    "redirect to a non-HTTPS address from {}",
                    req.host
                )));
            }
        };
        if host.contains(':') || !allow.permits(&host) {
            return Err(allow.refuse(&host));
        }
        if resp.status == 303 {
            req.method = "GET";
            req.body = None;
            req.headers.retain(|(n, _)| *n != "content-type");
        }
        req.host = host;
        req.path_and_query = path;
    }
    Err(TrackerError::Malformed("too many redirects".into()))
}

fn unreachable(host: &str, what: impl std::fmt::Display) -> TrackerError {
    TrackerError::Temporary {
        retry_after_secs: None,
        message: format!("cannot reach {host}: {what}"),
    }
}

async fn once(vault: &Vault, req: &HttpRequest) -> Result<HttpResponse, TrackerError> {
    let tcp = vault
        .connect_upstream(&req.host, 443)
        .await
        .map_err(|e| unreachable(&req.host, e.kind()))?;
    let _ = tcp.set_nodelay(true);
    let name = rustls::pki_types::ServerName::try_from(req.host.clone())
        .map_err(|_| unreachable(&req.host, "bad name"))?;
    let tls = tokio_rustls::TlsConnector::from(vault.client_config())
        .connect(name, tcp)
        .await
        .map_err(|e| {
            let cert = e
                .get_ref()
                .and_then(|i| i.downcast_ref::<rustls::Error>())
                .is_some();
            if cert {
                unreachable(&req.host, "its certificate is not valid")
            } else {
                unreachable(&req.host, e.kind())
            }
        })?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .map_err(|e| unreachable(&req.host, e))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut b = hyper::Request::builder()
        .method(req.method)
        .uri(&req.path_and_query)
        .header("host", &req.host);
    for (n, v) in &req.headers {
        b = b.header(*n, v);
    }
    if let Some(a) = &req.authorization {
        b = b.header("authorization", a.expose());
    }
    let body = req.body.clone().unwrap_or_default();
    let request = b
        .header("content-length", body.len())
        .body(Full::new(Bytes::from(body)))
        .map_err(|e| TrackerError::Malformed(format!("request: {e}")))?;
    let resp = sender
        .send_request(request)
        .await
        .map_err(|e| unreachable(&req.host, e))?;
    let status = resp.status().as_u16();
    let headers = resp
        .headers()
        .iter()
        .map(|(n, v)| {
            (
                n.as_str().to_ascii_lowercase(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let body = Limited::new(resp.into_body(), BODY_MAX)
        .collect()
        .await
        .map_err(|e| {
            if e.downcast_ref::<http_body_util::LengthLimitError>()
                .is_some()
            {
                TrackerError::Malformed(format!("the answer is larger than {} MiB", BODY_MAX >> 20))
            } else {
                unreachable(&req.host, e)
            }
        })?
        .to_bytes()
        .to_vec();
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}
