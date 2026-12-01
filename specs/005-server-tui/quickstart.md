# Quickstart: validating spec 005 (Divider TUI)

Details: [TUI contract](contracts/tui.md), [CLI](contracts/cli.md), [layout RPC](contracts/layout-rpc.md),
[themes](contracts/themes.md), [data model](data-model.md).

## 1. Artifacts

`artifacts/002/` (rebuilt for this spec): `divider.exe` (Windows client, now with the TUI),
`divider-{linux,macos}-*` (clients and host binaries), `divider-hosts/<platform>/divider`,
`SHA256SUMS`. Copy `divider.exe` **and** `divider-hosts\` into one folder on Windows. Colour
schemes: `assets/themes/` in the repository.

Rebuild (VPS, after `. scripts/dev-env.sh`) — as spec 002, but Windows through `scripts/xwin.sh`
(the CLI now links libghostty-vt on Windows too):

```sh
cargo zigbuild --release -p divider-cli --target aarch64-unknown-linux-musl
cargo zigbuild --release -p divider-cli --target x86_64-unknown-linux-musl
scripts/xwin.sh build --release -p divider-cli
MACOSX_DEPLOYMENT_TARGET=13.0 cargo zigbuild --release -p divider-cli --target aarch64-apple-darwin
MACOSX_DEPLOYMENT_TARGET=13.0 cargo zigbuild --release -p divider-cli --target x86_64-apple-darwin
```

## 2. Automated checks (VPS)

```sh
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli
cargo test -p divider-desktop --no-default-features
cargo test -p divider-cli --test tui -- --ignored --nocapture   # SC-001/SC-002 numbers
```

## 3. Owner: the TUI on the VPS over SSH from Windows Terminal

1. Apply the colour scheme (optional, US4): open Windows Terminal settings → *Open JSON file*,
   paste both objects from `assets/themes/windows-terminal.json` into `"schemes"`, set the VPS
   profile's `"colorScheme": "Obserwatorium Night"`, and `"useAcrylic": true, "opacity": 80`.
2. `ssh vps`, then `~/.divider/bin/*/divider tui` (or `divider tui` if it is on `PATH`; any
   `divider connect vps` from the desktop or CLI installs it).
3. Expected first screen: hint bar at the bottom starting `^B prefix`, ending `^B q quit`; the
   terminal's acrylic shows behind everything.
4. Click `+` (or `Ctrl+B c`) → a shell; type `htop` → live. `Ctrl+B v` → a second shell to the
   right; click between them to switch; drag the border to resize. `Ctrl+B c` → a second tab;
   start `claude` there.
5. Quit with `Ctrl+B q`. `divider list local` (or `divider list --host local`) still shows the
   sessions running. `divider tui` again → the same tabs and splits, same sessions (SC-005).
6. Status (US2): in Claude Code ask for something needing permission. Within a moment the sidebar
   row shows `◆` in red-light and the tab bar `◆ 1`; `Ctrl+B i` lists it; Enter opens it in the
   focused pane. A finished agent shows `✓` until its pane is focused, then `○`.
7. Small screen: shrink the window under 100 columns → the sidebar disappears, one pane shows,
   `1/2` chip switches panes, `◆ n` chip opens the inbox.
8. Scrollback/copy (US5): `seq 1 2000` in a shell, wheel up → history, any key → live. Drag over a
   few lines → paste in Notepad (OSC 52). Keyboard: `Ctrl+B [`, `v`, move, `y`.
9. Prefix pass-through: in a pane run `tmux` or `cat -v`, press `Ctrl+B Ctrl+B` → `^B` arrives.
10. Edge: from another SSH window `divider kill local <name>` → the pane says `ended`, the row goes.

## 4. Owner: `divider tui --host vps` from Windows

1. In Windows Terminal (PowerShell): `.\divider.exe tui --host vps`. Password/2FA prompts, if any,
   appear inside the TUI's bottom line.
2. Same steps 3–8 as above. Pull the network (disable Wi-Fi 10 s): tab bar shows
   `reconnecting (n)`, panes keep their screen; reconnecting resumes without gaps.
3. Run `.\divider.exe tui --host vps` on another machine (or WSL: `divider tui --host vps`) → the
   same layout (FR-010).
4. `--host` everywhere: `.\divider.exe list --host vps`, `.\divider.exe attach --host vps <name>`
   work like the positional forms.

## 5. Prefix change

`%APPDATA%\divider\tui.toml` (Windows) or `~/.config/divider/tui.toml`:

```toml
prefix = "ctrl+a"
theme = "auto"   # or "night" / "dawn"
```

The hint bar then shows `^A`. `--prefix ctrl+a` does the same for one run.
