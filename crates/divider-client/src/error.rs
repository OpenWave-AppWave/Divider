use divider_proto::RpcError;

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
    #[error("client closed")]
    Closed,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
