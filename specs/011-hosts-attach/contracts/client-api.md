# Contract: `divider-client` additions

Everything in specs 002/003/006/007/009 client contracts is unchanged unless listed. Types:
data-model.md "Client".

```rust
// sshconfig.rs / hosts.rs
pub struct SshTarget { pub user: Option<String>, pub hostname: String, pub port: u16,
                       pub proxy_jump: Option<String>, pub proxy_command: bool }
impl std::fmt::Display for SshTarget;           // "kc@203.0.113.7:2222 via bastion"
pub fn hosts() -> Vec<HostEntry>;               // now Include-aware (contracts/ssh-config.md)
/// `ssh -G` of one alias (3 s, ≤ 4 concurrent, cached; None when unresolvable or Match exec).
pub async fn resolve(alias: &str, ssh_program: &Path, ssh_args: &[OsString]) -> Option<SshTarget>;
/// The config uses `Match exec` (targets are not resolved).
pub fn ssh_config_uses_match_exec() -> bool;

// problem.rs
pub enum ProblemClass { Offline, SignIn, Error }
pub enum SignInKind { Password, Code, Key, HostKey }
pub struct Problem { pub class: ProblemClass, pub kind: Option<SignInKind>, pub fatal: bool,
                     pub message: String, pub fix: String }
pub fn problem(host: &HostAddress, error: &Error) -> Problem;   // contracts/hosts.md table

// lib.rs
pub enum PromptPolicy { Always, Initial, Never, Unattended }
pub struct ConnectOptions { /* existing fields */ pub prompts: PromptPolicy }  // default Always
pub enum ConnectionState {
    Connecting, Connected,
    Reconnecting { attempt: u32, error: String, next_in: Duration },
    SignIn { kind: SignInKind, problem: Problem },
    Disconnected { error: String },
}
pub enum Error { /* existing */ SignIn(SignInKind) }
impl Client {
    /// Wake the supervisor and run one attempt now with `policy` (no-op when connected).
    pub async fn retry_now(&self, policy: PromptPolicy) -> ConnectionState;
    /// Capabilities and lineage from `hello` (spec 009).
    pub fn capabilities(&self) -> &[String];
    pub fn lineage(&self) -> &str;
    pub async fn host_list(&self) -> Result<Vec<HostInfo>, Error>;              // HOSTS_UNSUPPORTED
    pub async fn host_connect(&self, host: &str) -> Result<LinkInfo, Error>;
    pub async fn list_sessions_on(&self, host: &str) -> Result<Vec<SessionInfo>, Error>;
}
/// Transport + bootstrap up to `DIVIDER1 PROXY`; the raw stream for a daemon host link.
/// `opts.prompts` must be `Unattended` (anything else → InvalidInput).
pub async fn dial(opts: ConnectOptions) -> Result<(BoxRead, BoxWrite, ConnectReport), Error>;
```

`CreateOptions` gains `on: Option<String>` (`create_session_with`). Sending `on` to a daemon
without `hosts` → `Error::Rpc(HOSTS_UNSUPPORTED)` without a request.

## Behaviour changes

- Supervisor backoff: 250 ms, then 1 s doubling to 120 s; reset on success; `next_in` published.
- Prompts: askpass consults the policy. `Initial` becomes `Never` after the first successful
  connection. Under `Never`, a password prompt is answered from the cache once per attempt and
  every other prompt is refused; the refused kind is recorded and the attempt fails with
  `Error::SignIn(kind)`. `SignIn` stops the supervisor until `retry_now`.
- `Unattended`: `ssh -o BatchMode=yes`, no `SSH_ASKPASS*`, `SSH_AUTH_SOCK` removed from the
  child's environment. WSL/local transports ignore policies (they never prompt).
- Bootstrap install source: the host bundle directory as today; when it has no file for the
  reported platform and that platform equals this binary's, `current_exe()` is streamed.
