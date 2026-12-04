# Quickstart: Hosts, Attaching Existing Sessions, Cross-Host Helpers

Contracts: [ssh-config](contracts/ssh-config.md), [hosts](contracts/hosts.md),
[rpc](contracts/rpc.md), [cli](contracts/cli.md), [desktop](contracts/desktop.md),
[tui](contracts/tui.md), [client-api](contracts/client-api.md).

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-client sshconfig problem policy        # parser fixture, failure table, prompt policy with a fake ssh
cargo test -p divider-core hostlink                          # two in-process daemons, fake dial: run --on, reports, parent end, link loss
cargo test -p divider-cli --test e2e hosts                   # two homes on the throwaway sshd: real ssh link A → B
cargo test -p divider-cli tui                                # insta snapshots: attach picker, host states
cargo test -p divider-desktop hosts                          # headless: Hosts view, picker, startup policy, badges, dedupe
scripts/xwin.sh clippy                                       # Windows build of everything above
```

The e2e test (`hosts`): homes `a` and `b` on the throwaway sshd; `a`'s `~/.ssh/config` gets
`Host b` copied from the sshd config. A client connects to `a`, starts an agent-like session S,
then inside S runs `divider run --on b --bg --name h -- sh -c 'sleep 1; printf done'` and checks:
`divider list` on `a` shows `└ h · on b`; `b`'s list shows `h` with `origin` `…/<S id> …`; the report
`<divider from="… h" host="b" state="exited:0">` reaches S; `read`/`send`/`wait` on `h` work through
`a`; killing S kills `h` on `b` within 5 s; an `--outlive-parent` helper survives; with the link's
`ssh` killed for 60 s while a helper finishes, the helper's pid is unchanged and exactly one report
arrives after the link returns (SC-005, SC-006). `--key` with `--on` exits 2 and nothing reaches `b`.

## 2. Owner — Windows 11 PC (desktop, primary)

Prepare `%USERPROFILE%\.ssh\config` (keep your own hosts; add these test aliases at the end):

```text
Include config.d/*
Host pwtest
  HostName <your VPS address>
  User <you>
  PubkeyAuthentication no
  PreferredAuthentications password,keyboard-interactive
Host offtest
  HostName 10.255.255.1
  ConnectTimeout 5
Host keytest
  HostName <your VPS address>
  User <you>
  HostKeyAlias github.com
```

and `%USERPROFILE%\.ssh\config.d\vps.conf` with your VPS alias (move it there for the test).
`keytest` assumes `github.com` is in your `known_hosts` (it makes ssh compare the VPS key with
GitHub's → "host key changed"); skip it otherwise.

1. Open the desktop → "Hosts…": This computer, your WSL distros, then the VPS alias (from
   `config.d`), `pwtest`, `offtest`, `keytest`; each SSH row shows `user@address` under the name.
   Nothing connects yet.
2. Pin the VPS, `pwtest`, `offtest`, `keytest`. Restart the app. Expect: no dialog at all; within
   30 s: VPS connected, `pwtest` "Sign in needed (password)", `offtest` "Offline · next try in …"
   (the time grows up to 2 min), `keytest` × "host key changed" with "Copy fix" →
   `ssh-keygen -R …` (do not run it). Status line: `… · 1 offline · 1 sign-in needed · 1 error`.
3. `pwtest` → "Sign in": the password dialog appears once; after it the host connects. Disconnect
   Wi-Fi for a minute: it shows "Reconnecting · next try in …" and comes back by itself without a
   dialog.
4. VPS → "Attach…": every session with its mark; click one → pane; click it again → the same pane
   is focused. "Open all detached" opens the rest.
5. Unpin `offtest`; restart: it is listed but not connected.
6. Cross-host helper from this computer: open "New terminal" on This computer (PowerShell) and run
   `divider run --on <vps alias> --bg --name probe -- sh -c "sleep 5; echo hi"`; then
   `divider list` (shows `└ probe · on <vps>`) and `divider wait probe` (exits 11 with code 0
   after ~5 s). Close that terminal's session (`divider kill <its id>` from another one): `probe`
   is gone from `divider list <vps alias>` within 5 s (if it had not finished).
7. In the same session: `divider run --on pwtest -- true` → exit 12 with `sign in needed
   (password)` and `fix (run on this computer): ssh pwtest` — no dialog.

## 3. Owner — VPS (TUI and agents)

1. `divider hosts` → your server aliases with targets; `divider hosts | jq .` → JSON.
2. `divider tui` → `Ctrl+B a`: hosts from the VPS's own ssh config with their states; pick one
   reachable from the VPS (or `local`) → its sessions → Enter opens one in a pane. A host needing a
   password shows `on <vps> run: ssh <alias>` instead of a prompt.
3. If the VPS can reach another server with its own key (`ssh <other> true` works without a
   prompt): in a Claude Code session ask "run the tests on <other> as a helper with divider run
   --on"; the report arrives in Claude Code's input with `host="<other>"`.

## 4. Owner — Mac (laptop)

1. With an `Include` in `~/.ssh/config`, open the desktop Hosts view: included hosts present.
2. From a session on This computer: `divider run --on <vps alias> --bg -- uptime`, then
   `divider read <id>`; close the laptop lid for a minute and reopen: the helper on the VPS kept
   running; `divider list` shows it reachable again after reconnect.
