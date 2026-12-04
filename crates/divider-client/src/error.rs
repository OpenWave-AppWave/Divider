use divider_proto::RpcError;
use divider_proto::rpc::SignInKind;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// `ssh` could not run, could not connect or authenticate; carries its
    /// last stderr lines.
    #[error("ssh: {0}")]
    Ssh(String),
    /// The host-side bootstrap reported a failure.
    #[error("bootstrap: {0}")]
    Bootstrap(String),
    #[error(
        "unsupported host platform: {os} {arch} (supported: Linux x86_64/aarch64, macOS, Windows x64/arm64)"
    )]
    UnsupportedPlatform { os: String, arch: String },
    #[error("no host binary for {platform}: looked for {looked}")]
    NoHostBinary { platform: String, looked: String },
    #[error("daemon: {0}")]
    Rpc(#[from] RpcError),
    #[error("protocol: {0}")]
    Protocol(String),
    /// The daemon refused, cancelled or failed a byte stream (spec 009).
    #[error("stream closed by the daemon: {message} (code {code})")]
    Stream { code: u8, message: String },
    #[error("not connected")]
    Disconnected,
    /// The host's daemon does not offer the key vault (spec 010).
    #[error(
        "the host's Divider is too old for keys; update it (reconnect installs the current version)"
    )]
    NoVault,
    /// An attempt needed a prompt the connection's policy refused, or the
    /// server refused every key (spec 011).
    #[error("sign-in needed ({})", .0.label())]
    SignIn(SignInKind),
    /// The daemon speaks only newer protocols, even after the protocol-1
    /// fallback (spec 013 FR-023); `version` from the daemon's message.
    #[error(
        "{host} runs a newer Divider{} that this version cannot talk to; update this computer",
        .version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default()
    )]
    TooOld {
        host: String,
        version: Option<String>,
    },
    #[error("client closed")]
    Closed,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
