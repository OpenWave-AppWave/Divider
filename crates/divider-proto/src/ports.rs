//! Port forwarding (spec 018 contracts/protocol.md): the `ports.*` methods'
//! params and results, their notifications, and the `port.connect` stream
//! kind. Every object ignores unknown fields; optional fields are omitted.

use serde::{Deserialize, Serialize};

/// Stream kind: one forwarded TCP connection.
pub const STREAM_PORT_CONNECT: &str = "port.connect";
/// Window of a `port.connect` stream (009's default, 1 MiB).
pub const PORT_WINDOW: u32 = crate::stream::DEFAULT_WINDOW;
/// Open `port.connect` streams per connection.
pub const MAX_PORT_STREAMS: usize = 256;
/// Automatic forwards per host and client.
pub const MAX_AUTO_FORWARDS: usize = 20;

/// Why a port is not forwarded automatically (`PortInfo.reason`).
pub mod reason {
    /// Another user's socket, or a process the daemon may not inspect.
    pub const FOREIGN: &str = "foreign";
    /// The owner's process outside Divider sessions.
    pub const OUTSIDE: &str = "outside";
    /// A session's listener in the system's ephemeral port range.
    pub const EPHEMERAL: &str = "ephemeral";
    /// A session's listener younger than 2 seconds.
    pub const NEW: &str = "new";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PortState {
    #[default]
    Listening,
    /// A URL printed by a session names the port; nothing listens yet.
    Announced,
}

/// How `PortInfo.session` was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Attribution {
    Process,
    Url,
    #[default]
    None,
}

/// One TCP port on the daemon's host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PortInfo {
    pub port: u16,
    /// Bound addresses, sorted and de-duplicated; empty while announced.
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub state: PortState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<u64>,
    #[serde(default)]
    pub attribution: Attribution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// Normalised printed URL (`http://localhost:5173/app`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Eligible for automatic forwarding.
    #[serde(default)]
    pub auto: bool,
    /// When `!auto`: one of [`reason`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Unix ms: first seen listening, or the hint's time while announced.
    #[serde(default)]
    pub since_ms: u64,
}

impl PortInfo {
    /// The path (with query) of the printed URL, `/` without one.
    pub fn url_path(&self) -> &str {
        self.url
            .as_deref()
            .and_then(|u| u.split_once("://"))
            .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
            .unwrap_or("/")
    }

    /// `https` when the printed URL is, else `http`.
    pub fn scheme(&self) -> &str {
        match self.url.as_deref() {
            Some(u) if u.starts_with("https://") => "https",
            _ => "http",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortsListParams {
    /// Every listener, not only ports with a session.
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortsListResult {
    pub ports: Vec<PortInfo>,
}

/// `ports.snapshot`: every port, sorted, first after `ports.subscribe`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortsSnapshot {
    pub ports: Vec<PortInfo>,
    /// Scans are failing (the table may be empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `ports.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortsChanged {
    pub port: PortInfo,
}

/// `ports.removed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortsRemoved {
    pub port: u16,
}

/// Params of a `port.connect` stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortConnectParams {
    pub port: u16,
    /// An IP literal; absent → the daemon picks targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_info_round_trip_omits_absent_fields() {
        let p = PortInfo {
            port: 5173,
            addresses: vec!["::1".into()],
            session: Some(7),
            attribution: Attribution::Process,
            pid: Some(41),
            process: Some("node".into()),
            url: Some("http://localhost:5173/app?x=1".into()),
            auto: true,
            since_ms: 9,
            ..PortInfo::default()
        };
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["state"], "listening");
        assert_eq!(v["attribution"], "process");
        assert!(v.get("reason").is_none());
        assert_eq!(serde_json::from_value::<PortInfo>(v).unwrap(), p);
        assert_eq!(p.url_path(), "/app?x=1");
        assert_eq!(p.scheme(), "http");
        let bare: PortInfo =
            serde_json::from_str(r#"{"port":80,"future":1,"state":"announced"}"#).unwrap();
        assert_eq!(bare.state, PortState::Announced);
        assert_eq!(bare.attribution, Attribution::None);
        assert_eq!(bare.url_path(), "/");
        let v = serde_json::to_value(&bare).unwrap();
        assert!(v.get("session").is_none() && v.get("url").is_none() && v.get("pid").is_none());
    }

    #[test]
    fn params_defaults() {
        assert!(!serde_json::from_str::<PortsListParams>("{}").unwrap().all);
        let c: PortConnectParams = serde_json::from_str(r#"{"port":1}"#).unwrap();
        assert_eq!(c.address, None);
        assert_eq!(
            serde_json::to_string(&c).unwrap(),
            r#"{"port":1}"#,
            "absent address omitted"
        );
        let s: PortsSnapshot = serde_json::from_str(r#"{"ports":[]}"#).unwrap();
        assert_eq!(s.error, None);
        assert_eq!(PORT_WINDOW, 1 << 20);
    }
}
