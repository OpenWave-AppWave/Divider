# Contract: Port detection and eligibility (daemon)

Implements FR-001–FR-007, FR-027, FR-028 in `crates/divider-core/src/ports/`. One place per
platform concern (constitution VII): `scan/{linux,macos,windows}.rs` produce sockets,
`attribution.rs` maps them to sessions, `url.rs` scans output, `mod.rs` owns the table, the
rules below and publication.

## Scan

| Platform | Source | Interval while watched | Socket identity |
|---|---|---|---|
| Linux | `/proc/net/tcp`, `/proc/net/tcp6`, state `0A` | 1 s | inode |
| macOS | `listeners::get_all()` (0.6), TCP only | 2 s | (pid, address, port) |
| Windows | `GetExtendedTcpTable(TCP_TABLE_OWNER_PID_LISTENER)`, `AF_INET` + `AF_INET6` | 1 s | (pid, address, port) |

- A scan taking > 50 ms doubles the interval (max 5 s); a scan ≤ 50 ms at a raised interval
  halves it (min the platform value).
- Polling runs only while `ports` has subscribers; `ports.list` without one triggers one scan.
- A failing scan keeps the previous table, sets `last_error`, logs once per distinct reason and
  is retried at the next tick; snapshots carry `error`.

## Attribution (only for sockets not seen before)

| Step | Linux | macOS | Windows |
|---|---|---|---|
| Foreign | socket `uid` ≠ daemon uid | process uid ≠ daemon uid | `OpenProcess(QUERY_LIMITED_INFORMATION)` fails |
| Find pid | walk own-uid `/proc/<pid>/fd` (newest pid first) for `socket:[inode]`; stop when all new inodes found | from the scan | from the scan |
| 1. session leader | `getsid(pid)` = a session program's pid | same | `IsProcessInJob` with each session's job |
| 2. parent chain | `/proc/<pid>/stat` ppid, up to pid 1 | `proc_pidinfo(PROC_PIDTBSDINFO).pbi_ppid` | Toolhelp ppid with creation-time check |
| 3. environment marker | `/proc/<pid>/environ`: `DIVIDER_SESSION` + `DIVIDER_SOCKET` | — | — |
| Name | `/proc/<pid>/comm` | from the scan | `QueryFullProcessImageNameW` stem |

Environment marker rule: `DIVIDER_SOCKET` equal to one of this daemon's endpoints (own or
inherited at a handover) and `DIVIDER_SESSION` an existing session → that session. Equal to the
endpoint of a relayed instance (009 `relays`, by instance directory) → the relay's local id for
that foreign id, if listed. Otherwise `Outside`. Only these two variables are kept; the buffer is
dropped immediately; nothing from it is logged.

Session programs' pids come from `Session.pid` (restored at a handover). A session whose program
exited no longer matches step 1/2; step 3 still finds its descendants only while the session
exists.

Excluded before attribution: sockets owned by the daemon's own pid (spec 010 per-session key
proxies on `127.0.0.1:<ephemeral>`, carried across a handover with the same pid). They never
enter the table, and `port.connect` refuses a port whose only listeners are the daemon's.
On Linux the daemon's own socket inodes are known from `/proc/self/fd`, read on each scan that
finds new inodes; on macOS/Windows the scan reports the pid directly.

## URL hints

Scanner per session on every output chunk (after OSC 7501 probe removal, spec 003):

1. Escape skipper: `ESC [` … final byte 0x40–0x7E (CSI); `ESC ]`, `ESC P`, `ESC _`, `ESC ^`, `ESC X`
   … BEL or `ESC \` (strings); other `ESC x` two-byte sequences; C0 controls except `\n` dropped;
   `\r` resets nothing (progress lines keep accumulating until `\n`).
2. Printable bytes append to `line` (≤ 2,048; excess ignored until `\n`).
3. At `\n`: if `line` contains `://`, find each `http://`/`https://`; parse host (`[…]` for IPv6,
   else up to `:`/`/`), require `:` and 1–5 digits (1–65535), path up to whitespace, `"'<>` or end;
   strip trailing `.,;:)]`.
4. Accept hosts: `localhost`, `*.localhost`, `127.0.0.0/8`, `0.0.0.0`, `::1`, `::`, the host name
   from `gethostname` and its first label (ASCII case-insensitive).
5. Normalise to `<scheme>://localhost:<port><path>[?query]` (fragment dropped, ≤ 512 bytes) and
   record `UrlHint` (newest per port per session, ≤ 16 per session).

Examples (tests): `  ➜  Local:   http://localhost:\e[1m5173\e[22m/` → 5173 `/`;
`Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ...` → 8000 `/`;
`ready - started server on [::]:3000, url: http://localhost:3000` → 3000;
`http://vps-1:8080/admin.` (host name `vps-1`) → 8080 `/admin`;
`https://example.com:8443/` → ignored; `http://localhost/` → ignored;
`http://127.0.0.1:99999` → ignored.

## Entries and eligibility

- Port present in scan → `state: listening`, `addresses` from all its listeners.
- Hint for a port absent from the table → an immediate scan runs (when the poller runs; at most
  one extra scan per 250 ms); still absent → `state: announced`, `announced_at` = hint time;
  removed (`ports.removed`) 60 s later unless a listener appears. A repeated hint refreshes it.
- Session: first `Session(_)` listener by `first_seen_ms` (`attribution: process`); else the
  newest hint's session for the port, if that session exists (`attribution: url`); else none.
- `url`: newest hint of the chosen session for the port, else newest hint of any session.
- `auto` / `reason` (first matching row):

| Condition | `auto` | `reason` |
|---|---|---|
| attribution `url` or `state: announced` | true | — |
| attribution `process`, port in the ephemeral range | false | `ephemeral` |
| attribution `process`, now − `since_ms` < 2 s | false | `new` |
| attribution `process` | true | — |
| owner `Outside` | false | `outside` |
| otherwise | false | `foreign` |

A `new` port is re-evaluated on the first scan at least 2 s after `since_ms` and published as
`changed` when it becomes eligible.

## Limits

- Table: at most 4,096 ports (excess ignored and logged once).
- Hints: 16 per session; scanner line 2 KiB.
- Process lookup per scan: at most 64 new sockets attributed (rest next tick, `pid` absent
  meanwhile with `reason: new`).

## Tests (Linux real, others on fixtures)

Parser fixtures of `/proc/net/tcp{,6}` (IPv4 endianness, v4-mapped v6, non-LISTEN skipped);
attribution with real child processes (leader, grandchild in its own `setsid`, daemonised via
double fork keeping env, other-session process → outside); URL scanner table above plus split
chunks (escape sequence cut across chunks, URL cut across chunks); eligibility table with a fake
clock; ephemeral range parsing; scan back-off with a fake slow source; macOS/Windows parsing of
captured samples behind `cfg` (compile + clippy via xwin for Windows).
