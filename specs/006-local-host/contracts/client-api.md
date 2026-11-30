# Contract: `divider-client` additions

Everything in `specs/002-daemon-ssh-reattach/contracts/client-api.md` and
`specs/003-agent-status/contracts/client-api.md` is unchanged. Additions only.

```rust
/// `local`, `wsl:<name>`, an SSH name (`ssh:<name>` forces SSH).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostAddress { Local, Wsl(String), Ssh(String) }
impl HostAddress {
    pub fn parse(text: &str) -> Result<HostAddress, Error>;   // Error::Io(InvalidInput) when bad
    pub fn label(&self) -> String;                             // "This computer", "Ubuntu (WSL)", "vps"
}
impl std::fmt::Display for HostAddress;                       // the text form

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostEntry { pub address: HostAddress, pub label: String }
/// This computer, WSL distros (Windows), `~/.ssh/config` aliases.
pub fn hosts() -> Vec<HostEntry>;
/// Visible WSL distros (empty off Windows unless `DIVIDER_WSL` is set).
pub fn wsl_distros() -> Result<Vec<String>, Error>;
/// `Host` aliases of an OpenSSH config, without patterns, in order (moved from the desktop).
pub fn ssh_config_hosts(config: &str) -> Vec<String>;
pub fn user_ssh_hosts() -> Vec<String>;
```

`Client::connect(opts, prompter)` parses `opts.host` as a `HostAddress`:

- `Local` → local transport (`opts.host_binaries` honoured; the prompter is never called).
- `Wsl(name)` → WSL transport (same; keeper started after connect and after `create_session*`).
- `Ssh(name)` → spec 002 SSH transport with `name` as the host.

`connect_report()` is `Some` for all three. Errors specific to local/WSL hosts are `Error::Io` with
the messages in hosts.md and transports.md.
