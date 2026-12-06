//! Port forwarding, client side (spec 018 contracts/client-api.md): typed
//! `ports.*` calls, the port feed (re-subscribed after reconnects), the
//! `port.connect` stream, local listeners and the forwarding policy.

pub mod forward;
pub mod local;

use divider_proto::Priority;
pub use divider_proto::ports::{
    Attribution, MAX_AUTO_FORWARDS, PortInfo, PortState, PortsSnapshot, reason,
};
use divider_proto::ports::{
    PortConnectParams, PortsChanged, PortsListParams, PortsListResult, PortsRemoved,
    STREAM_PORT_CONNECT,
};
use divider_proto::rpc::{capability, code, method};
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::atomic::Ordering;
use tokio::sync::broadcast;

use crate::link::Link;
use crate::stream::Stream;
use crate::{Client, Error, RpcError};

/// What the daemon says about its ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortEvent {
    /// Every port (first after each subscription).
    Snapshot {
        ports: Vec<PortInfo>,
        error: Option<String>,
    },
    Changed(PortInfo),
    Removed(u16),
    /// After a reconnect the daemon does not offer `ports` (an older build).
    Unsupported,
}

/// The message of `PORTS_UNSUPPORTED`.
pub const UNSUPPORTED_TEXT: &str = "runs an older Divider that cannot list or forward ports";

fn unsupported() -> Error {
    Error::Rpc(RpcError::new(
        code::PORTS_UNSUPPORTED,
        format!("the host {UNSUPPORTED_TEXT}"),
    ))
}

/// Whether `e` is `PORTS_UNSUPPORTED`.
pub fn is_unsupported(e: &Error) -> bool {
    matches!(e, Error::Rpc(r) if r.code == code::PORTS_UNSUPPORTED)
}

impl Client {
    /// `ports` and `streams` both negotiated.
    pub fn has_ports(&self) -> bool {
        let info = self.info();
        info.has(capability::PORTS) && info.has(capability::STREAMS)
    }

    /// `ports.list` (every listener with `all`).
    pub async fn list_ports(&self, all: bool) -> Result<Vec<PortInfo>, Error> {
        if !self.has_ports() {
            return Err(unsupported());
        }
        let link = self.shared.link()?;
        let p = PortsListParams { all };
        let r: PortsListResult = match link.call(method::PORTS_LIST, p.clone()).await {
            Err(Error::Rpc(e)) if e.code == code::HANDOVER => {
                self.shared
                    .next_link(&link)
                    .await?
                    .call(method::PORTS_LIST, p)
                    .await?
            }
            r => r?,
        };
        Ok(r.ports)
    }

    /// `ports.subscribe`: a snapshot first, then changes; again after every
    /// reconnect.
    pub async fn subscribe_ports(&self) -> Result<PortFeed, Error> {
        if !self.has_ports() {
            return Err(unsupported());
        }
        let link = self.shared.link()?;
        let rx = self.shared.ports_events.subscribe();
        self.shared.ports_feeds.fetch_add(1, Ordering::AcqRel);
        let feed = PortFeed {
            client: self.clone(),
            rx,
        };
        link.call::<Value>(method::PORTS_SUBSCRIBE, json!({}))
            .await
            .map(|_| feed)
    }

    /// Opens a `port.connect` stream (window 1 MiB); a refusal arrives as
    /// `Error::Stream { code: REFUSED }` from the first `recv`.
    pub async fn connect_port(&self, port: u16, address: Option<IpAddr>) -> Result<Stream, Error> {
        if !self.has_ports() {
            return Err(unsupported());
        }
        let p = PortConnectParams {
            port,
            address: address.map(|a| a.to_string()),
        };
        self.open_stream(STREAM_PORT_CONNECT, json!(p)).await
    }
}

/// Port events of one subscriber.
pub struct PortFeed {
    client: Client,
    rx: broadcast::Receiver<PortEvent>,
}

impl PortFeed {
    /// The next event; a lagging feed asks for a fresh snapshot.
    pub async fn next(&mut self) -> Option<PortEvent> {
        loop {
            match self.rx.recv().await {
                Ok(e) => return Some(e),
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(link) = self.client.shared.current_link() {
                        link.send_request(Priority::Control, method::PORTS_SUBSCRIBE, json!({}));
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl Drop for PortFeed {
    fn drop(&mut self) {
        if self
            .client
            .shared
            .ports_feeds
            .fetch_sub(1, Ordering::AcqRel)
            == 1
            && self.client.has_ports()
            && let Some(link) = self.client.shared.current_link()
        {
            link.send_request(Priority::Control, method::PORTS_UNSUBSCRIBE, json!({}));
        }
    }
}

/// A `ports.*` notification as an event; `None` if it is not one.
pub(crate) fn event(name: &str, params: Value) -> Option<PortEvent> {
    Some(match name {
        method::PORTS_SNAPSHOT => {
            let s: PortsSnapshot = serde_json::from_value(params).ok()?;
            PortEvent::Snapshot {
                ports: s.ports,
                error: s.error,
            }
        }
        method::PORTS_CHANGED => {
            PortEvent::Changed(serde_json::from_value::<PortsChanged>(params).ok()?.port)
        }
        method::PORTS_REMOVED => {
            PortEvent::Removed(serde_json::from_value::<PortsRemoved>(params).ok()?.port)
        }
        _ => return None,
    })
}

/// Re-subscribes after a reconnect when a feed is open.
pub(crate) fn resubscribe(shared: &crate::Shared, link: &Link) {
    if shared.ports_feeds.load(Ordering::Acquire) == 0 {
        return;
    }
    let ok = shared
        .info
        .lock()
        .expect("info")
        .as_ref()
        .is_some_and(|i| i.has(capability::PORTS) && i.has(capability::STREAMS));
    if ok {
        link.send_request(Priority::Control, method::PORTS_SUBSCRIBE, json!({}));
    } else {
        let _ = shared.ports_events.send(PortEvent::Unsupported);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::forward::{Forward, HostKind, Origin};

    #[test]
    fn notifications_become_events() {
        let snap = event(
            method::PORTS_SNAPSHOT,
            json!({"ports": [{"port": 3000, "auto": true}], "error": "x"}),
        );
        assert!(matches!(
            &snap,
            Some(PortEvent::Snapshot { ports, error: Some(e) }) if ports[0].port == 3000 && e == "x"
        ));
        assert_eq!(
            event(method::PORTS_REMOVED, json!({"port": 5})),
            Some(PortEvent::Removed(5))
        );
        assert!(matches!(
            event(method::PORTS_CHANGED, json!({"port": {"port": 7}})),
            Some(PortEvent::Changed(p)) if p.port == 7
        ));
        assert_eq!(event(method::PORTS_CHANGED, json!({})), None);
        assert_eq!(event("other", json!({})), None);
    }

    #[test]
    fn forward_urls_and_kinds() {
        let f = Forward {
            remote: 5173,
            local: Some(5174),
            origin: Origin::Auto,
            direct: false,
            connections: 0,
            notified: true,
        };
        let p = PortInfo {
            port: 5173,
            url: Some("https://localhost:5173/app?x=1".into()),
            ..PortInfo::default()
        };
        assert_eq!(f.url(Some(&p)), "https://localhost:5174/app?x=1");
        assert_eq!(f.url(None), "http://localhost:5174/");
        assert!(f.mapped());
        let direct = Forward { local: None, ..f };
        assert_eq!(direct.local_port(), 5173);
        assert_eq!(HostKind::of("local"), HostKind::Local);
        assert_eq!(HostKind::of("wsl:Ubuntu"), HostKind::Wsl);
        assert_eq!(HostKind::of("vps"), HostKind::Remote);
    }
}
