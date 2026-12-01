# Contract: `divider-client` and protocol changes

## Protocol (`divider-proto`)

`HelloResult.elevated: bool`, `#[serde(default)]`. Additive; `PROTOCOL_VERSION` stays 1.

## `Client`

- Removed: `Client::connect_unix(socket)`.
- Added: `Client::connect_with(connect) -> Result<Client, Error>` where

  ```rust
  F: Fn() -> Fut + Send + Sync + 'static,
  Fut: Future<Output = io::Result<S>> + Send + 'static,
  S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
  ```

  `connect` runs for the first connection and for every reconnect; `connect_report()` is
  `None`. Callers with a daemon endpoint (CLI inside a session, WSL keeper, tests) pass a closure
  around `divider_core::ipc::connect`; the client library itself contains no endpoint code.
- Added: `divider_client::elevated()` (this process runs elevated; `false` off Windows).
- `Client::connect(opts, prompter)`: `local` on Windows uses the native local install
  (bootstrap-windows.md); SSH hosts may be Windows (fallback rule). Signature unchanged.

## Bootstrap

- `bootstrap::platform("Windows", "AMD64" | "x86_64")` → `windows-x86_64`, `("Windows", "ARM64" |
  "aarch64")` → `windows-aarch64`.
- `ConnectReport.platform` may be `windows-x86_64` / `windows-aarch64`.
- `Error::UnsupportedPlatform` text lists Windows among the supported platforms.

## Hosts

`HostAddress::Local.label()` is "This computer (administrator)" when the calling process is an
elevated Windows process, else "This computer". `divider hosts` prints the same mark; the
interim "not yet on Windows" text is removed.
