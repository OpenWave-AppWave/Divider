# Divider

A remote-first, agent-first workspace. Connect to your servers over plain SSH and run Claude
Code, Codex, omp or any other coding agent there. From one app you can browse and edit files,
review what the agents changed, search past sessions and forward ports. Sessions live in a small
daemon on each machine, so agents keep working when your laptop sleeps or the connection drops.

> **Status: preview.** The daemon, CLI and TUI are covered by automated tests on Linux. The
> native desktop app (GPUI) is cross-built for Windows from Linux and is in its first rounds of
> real-use testing, so expect rough edges. macOS desktop builds are not verified yet.

## What it does

- **Sessions that survive disconnects.** `dividerd` owns the terminals, agents, files and git on
  each host: a server over SSH, this computer, WSL, or native Windows. Reattach from any client
  and the screen comes back as it was. Daemon upgrades hand live sessions over without killing
  them.
- **Agent awareness.** Each session shows what its agent is doing (working, waiting for you,
  done). Agents can drive other sessions through the CLI (`divider --skill` prints their manual).
- **Native desktop** (Windows first, then macOS and Linux) with tabs, splits and a dock:
  - a hosts list built from `~/.ssh/config`; one click installs Divider on a host;
  - a file explorer, quick open, search, and resumable transfers, including drag-out to Explorer;
  - an editor with language servers running on the host;
  - previews for images, Markdown, HTML, CSV, PDF and media;
  - per-turn diffs of agent changes, with revert;
  - port forwarding with "Open" notifications;
  - history search;
  - tasks started from Jira or GitHub issues;
  - multiple windows, tear-off cards, and a quake-style drop-down (Ctrl+`).
- **TUI** for the same workspace inside any terminal on the server (`divider tui`).
- **Key vault.** API keys reach agents without being written to disk or shown to them (hidden
  mode).
- **History.** Session output and Claude/Codex/omp transcripts are indexed on the host, with
  secrets redacted. Search them with `divider search` or Ctrl+Shift+H.
- **Usage.** Subscription limits (5 h / weekly) and per-session token cost.
- **Signed auto-updates.** The launcher keeps the previous version and rolls back if a new one
  fails to start.

Nothing listens on the network. Everything goes through your system OpenSSH (`~/.ssh/config`,
agents, ProxyJump and 2FA all work), and forwarded ports bind to localhost only.

## Install

**Windows** (desktop app; Windows 10/11, no admin rights), in PowerShell:

```powershell
irm https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.ps1 | iex
```

It installs into `%LOCALAPPDATA%\Divider` and adds Divider to the Start menu. The app updates
itself from GitHub Releases (Updates… in the app).

**Linux and macOS** (CLI, daemon and TUI):

```sh
curl -fsSL https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.sh | sh
```

It installs into `~/.divider/bin` and links `~/.local/bin/divider` (and `dv`); `divider update`
keeps it current. Set `DIVIDER_CHANNEL=stable` or `preview` to pick a channel: by default the
newest stable release, or the newest preview while there is no stable one.

Or download `Divider-<version>-windows-x86_64.zip` from
[Releases](https://github.com/OpenWave-AppWave/Divider/releases) and unpack it into
`%LOCALAPPDATA%\Divider`. Windows SmartScreen asks once for files downloaded with a browser
(the binaries are not code-signed); the PowerShell line above does not trigger it.

**How releases are verified.** Every release has a `manifest.json` that lists each file with its
size and SHA-256, signed with the Divider release key (`manifest.json.minisig`, minisign). The
app, `divider update` and both install scripts check that signature against the public keys built
into them, then every file against the list; anything that does not match is not installed.

**Uninstall.** Windows: close Divider, delete `%LOCALAPPDATA%\Divider` and the Start menu
shortcut (settings stay in `%APPDATA%\Divider`). Linux/macOS:
`rm -rf ~/.divider/bin ~/.local/bin/divider ~/.local/bin/dv` (session state in `~/.divider` stays
unless you remove it).

## Quick start (CLI)

```sh
divider hosts                                  # hosts from ~/.ssh/config, plus local and WSL
divider connect myserver                       # installs the daemon there if needed
divider new myserver                           # a shell that survives disconnects
divider run --host myserver --bg --name fix -- claude
divider tui --host myserver                    # full-screen workspace
divider status                                 # what every agent is doing
divider search --host myserver "connection refused"
```

`HOST` is `local`, `wsl:<distro>`, or an SSH host. Inside a Divider session it can be omitted.
`divider <command> --help` documents each command.

## Building

Rust stable ≥ 1.96 (required by `ghostty-vt`).

```sh
. scripts/dev-env.sh                      # keeps build output, caches and tools under .dev/
cargo build --release -p divider-cli      # `divider`: daemon, CLI and TUI in one binary
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli
```

- **Windows desktop from Linux:** `scripts/xwin.sh build --release -p divider-desktop`. It needs
  Zig 0.17 and `cargo-xwin`; see `CLAUDE.md` › Toolchain.
- **Static Linux host binaries:** `cargo zigbuild --target {aarch64,x86_64}-unknown-linux-musl`.
- **Releases** are built by `.github/workflows/release.yml` when a `v*` tag is pushed (version
  `v<x.y.z>` or `v<x.y.z>-preview.<commit count>`, checked by `scripts/release.sh tag-version`).
- **All targets plus a signed folder feed on one machine:** `scripts/release.sh`.

## Layout

```
crates/
  divider-proto      wire protocol (JSON-RPC + multiplexed streams)
  divider-core       the daemon: sessions, PTYs, files, git, LSP, ports, history, tasks
  divider-client     connection, SSH bootstrap, reconnect, client APIs
  divider-cli        `divider`: CLI, TUI, daemon entry point
  divider-desktop    native GPUI desktop app
  divider-launcher   `Divider.exe`: picks the installed version, rolls back on failure
  divider-tracker    Jira / GitHub issue access for tasks
vendor/              locally patched third-party crates (see vendor/README.md)
specs/NNN-*/         feature specs, plans and tasks (Spec Kit)
docs/                architecture decisions and research (decisions.md is in Polish)
```

## Contributing

Development is spec-driven: [Spec Kit](https://github.com/github/spec-kit) for features, the
[Ponytail](https://github.com/DietrichGebert/ponytail) rules for minimal changes. Start with
`CLAUDE.md` and `.specify/memory/constitution.md`. The visual system is described in `DESIGN.md`.

## License

Apache-2.0, see [`LICENSE`](LICENSE). Vendored crates keep their upstream licences. Agent
skills under `.claude/skills` come from other projects; see
[`.claude/skills/THIRD-PARTY.md`](.claude/skills/THIRD-PARTY.md).

Built on [libghostty](https://github.com/ghostty-org/ghostty) (terminal emulation),
[GPUI](https://github.com/zed-industries/zed) and [gpui-kit](https://github.com/longbridge/gpui-kit).
