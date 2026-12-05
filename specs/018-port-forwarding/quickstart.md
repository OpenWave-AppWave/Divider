# Quickstart: Port Forwarding

Contracts: [protocol](contracts/protocol.md), [detection](contracts/detection.md),
[client-api](contracts/client-api.md), [cli](contracts/cli.md), [desktop](contracts/desktop.md),
[tui](contracts/tui.md).

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto ports                       # PortInfo/params serde, defaults, codes
cargo test -p divider-core ports                        # procfs fixtures, attribution with real children, URL scanner, eligibility (fake clock), back-off, port.connect (half-close, refusals, targets), handover state with ports
cargo test -p divider-core handover                     # Header.ports round trip; absent field from an older build
cargo test -p divider-client ports                      # bind rules, forwarder reconcile, reconnect waits, cap, Local/Wsl kinds, unsupported daemon
cargo test -p divider-desktop ports                     # notification texts, grouping, Open only on click (SC-002), Ports view rows, settings/layout
cargo test -p divider-cli tui                           # insta: ports list, chip, prefix hint
cargo test -p divider-cli --test e2e ports              # throwaway sshd: divider ports / forward, mapping, handover with a forward open (SC-004)
cargo test -p divider-cli --test local ports            # local host: no listener for Local, --host local refused
cargo test -p divider-cli --test e2e -- --ignored ports # long: 100 MB through a forward while a terminal echoes (SC-006); 200 listeners scan cost (SC-003)
scripts/xwin.sh clippy                                  # Windows build of everything above
```

The e2e test starts a session running `python3 -m http.server 8765 --bind 127.0.0.1` and another
running `python3 -m http.server 8766 --bind ::1`, then a session printing
`Local: http://localhost:\e[1m8767\e[22m/app` without listening; it checks `divider ports --host
<sshd>` (8765/8766 attributed to their sessions with `python3`, 8767 announced), runs `divider
forward --host <sshd> 8765 8766` and fetches both through `localhost`, takes local 8765 first so
the forward prints the mapping, then triggers a handover (second build) and fetches again with the
same local ports within 5 s; a `setsid nohup` server keeps its session through the environment
marker; a root-like foreign listener is simulated by a fixture scan source.

## 2. Owner — Windows 11 PC, desktop, sessions on the VPS (primary)

Prepare: the new desktop build and `divider.exe` from `artifacts/018/`; in the desktop connect
the VPS. On the VPS, Python 3 is enough; Node.js is needed for rows 4–5 only.

| # | Do | Expect |
|---|---|---|
| 1 | In a VPS session (shell): `python3 -m http.server 8000` | Within ~3 s a notification "Port 8000 forwarded — python3 in <session> on vps · localhost:8000" with **Open**. No browser opens by itself (wait 30 s to be sure). The status line shows `· 1 port`. |
| 2 | Click **Open** | The browser shows the VPS directory listing at `http://localhost:8000/`. |
| 3 | Ctrl+C the server | Within ~2 s the port disappears from the status line and Ports view; `http://localhost:8000/` no longer loads. |
| 4 | (Node) Ask an agent, or run in a session: `npm create vite@latest demo -- --template vanilla && cd demo && npm install && npm run dev` | As soon as Vite prints `Local: http://localhost:5173/`, a notification appears (within ~1 s). **Open** loads the Vite page. |
| 5 | Edit `demo/main.js` on the VPS (e.g. change the heading) | The open page updates by itself (hot reload over a WebSocket through the forward). |
| 6 | Ctrl+Shift+K → "Ports…" | The Ports view lists `localhost:5173` with the session's mark and name, `node <pid>`, `forwarded`; buttons Open / Copy URL / Stop. "Other listeners (n)" lists e.g. sshd/22, databases, Docker ports with reasons. |
| 7 | On the PC, start something on 5173 first: in PowerShell `python -m http.server 5173` (or any app), then restart Vite on the VPS | The notification and Ports view read `localhost:5174 → 5173`; Open loads Vite (not your local server). In PowerShell, `curl http://localhost:5173/` still reaches your local server. Note the result: it checks Windows bind behaviour (plan risk 1). |
| 8 | Ports view → Copy URL, paste in the browser | Loads. Then **Stop**: the page stops loading; the row stays as `stopped`; restart Vite → it is forwarded again (new process). |
| 9 | Footer "Forward a port…": `22` | `localhost:22 → 22` (or `8022 → 22` if your PC uses 22); `ssh -p <local> localhost` on the PC reaches the VPS sshd. Restart the desktop: the manual forward is back. Stop it. |
| 10 | Unplug the network / disable Wi-Fi for ~30 s with Vite forwarded, then reconnect | The row reads `waiting for vps` meanwhile; after reconnect, reload the page: it loads at the same `localhost:5173`; no new notification. |
| 11 | Install the next build (`artifacts/018b/`, a handover per spec 009 quickstart) and reconnect | Same as row 10: same local port, no notification, page reloads fine; Vite's own reconnect banner may flash. |
| 12 | In a session: `docker run --rm -p 8088:80 nginx` (if Docker is installed) | Not forwarded, no notification; Ports view → Other listeners shows `8088 · another user`. Forward it by hand → nginx page. |
| 13 | In a session: `cargo test` or `npm test` of a project whose tests start servers on random ports | No notifications. |
| 14 | Palette → "Turn off automatic port forwarding"; start `python3 -m http.server 8001` | Listed as `not forwarded`, no notification; "Forward" works by hand. Stop that manual forward, then turn automatic forwarding back on: 8001 is forwarded without a notification (your own action; it shows in the Ports view). |
| 15 | Open the pane of the Vite session | Its header shows `localhost:5173`; clicking opens the browser. |
| 16 | On **This computer** (local host) in a session: `python -m http.server 8002` | Notification "Port 8002 opened … on this computer"; Open works; no second listener (the Ports view says `on this computer`). |
| 17 | In a **WSL** host session: `python3 -m http.server 8003` | Ports view shows `reachable directly` when WSL's localhost forwarding serves it (default), otherwise `forwarded`. Open works either way. |

## 3. Owner — laptop: TUI over SSH + `divider forward`

| # | Do | Expect |
|---|---|---|
| 1 | `ssh vps`, `divider tui`; with Vite running in a session press Ctrl+B then **P** | The ports list shows 5173 with the session's mark and name, `node <pid>`, the URL and the hint `Forward from your computer: divider forward --host vps 5173`. |
| 2 | Enter on the row; then reopen and press `y` | The Vite session opens; `y` copies the URL (paste it somewhere to check). |
| 3 | On the laptop: `divider ports --host vps`, then `divider ports --host vps --all`, then `divider ports --host vps \| cat` | Table of session ports; `--all` adds other listeners with notes; piped output is JSON. |
| 4 | `divider forward --host vps 5173` | Prints `forwarding localhost:5173 → vps:5173`; the browser on the laptop loads Vite. Ctrl+C → exit 0, page stops loading. |
| 5 | `divider forward --host vps --auto`, then start/stop `python3 -m http.server 8000` on the VPS | Lines `+ localhost:8000 → vps:8000  python3 in …` and `- vps:8000 closed`. |
| 6 | Start any local server on a port, e.g. `python -m http.server 9000`, then `divider forward --host vps 5173:9000` | Exit 1 `local port 9000 is not available: …`. |

## 4. Owner — Mac as a host (laptop)

From the PC desktop connect the Mac host; in a Mac session run `python3 -m http.server 8000`.
Expect the notification within ~4 s (2 s polling), attribution `python3` and the session, and
Open working. Run `divider ports --host mac --all`: other listeners (AirPlay receiver on
5000/7000, etc.) are listed as `outside` or `another user`.

## 5. What to report back

For each row: ok / not ok with a screenshot or the printed text. Especially rows 7 (Windows bind
behaviour), 10–11 (continuity), 12–13 (noise) and section 4 (macOS).
