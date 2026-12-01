# Contract: Grants across a daemon handover (spec 009)

Spec 009 owns the handover (`specs/009-protocol-v2-handover/contracts/handover.md`, published
2026-12-01): the old daemon A re-executes itself as the new build B (same pid). PTY masters,
listeners and locks pass by inheritance (close-on-exec cleared just before the exec); the rest of
the state passes in an anonymous memory file whose header is JSON. B's
`divider daemon --check-handover <fd>` must parse the whole state (exit 0) before A execs; any
failure before the exec thaws A and it keeps serving. This contract lists what 010 adds. T003
re-reads 009 at implementation time and adjusts this file if 009 changed.

## 009 contract points used (re-checked against 009 as merged, T003)

| # | 009 provides | 010 uses / adds |
|---|---|---|
| P1 | `HelloParams/HelloResult.capabilities: Vec<String>`, constants `capability::{STREAMS, HANDOVER, INSTANCES}` | adds `capability::VAULT = "vault"`; clients gate `grants` on it |
| P2 | `daemon.handover {exe, instance}` from the new build's proxy P; A refuses with `HANDOVER_REFUSED` (11) | adds optional `capabilities: [..]` (P's own build); A refuses when ≥ 1 grant is live and `vault` is not listed — P then starts B, which relays A (009 instances.md), so sessions and keys stay in A (FR-026) |
| P3 | prepare step 6.1 = `Phase::Paused` (no accept, no frame processing); 6.2 `freeze_all` (5 s); failure → `thaw_all` + `Phase::Running` | vault prepare runs right after the pause, before the freeze (below); vault resume in the same failure path (and after a failed exec) |
| P4 | state in an anonymous memory file: Linux `memfd_create`; macOS `shm_open` with a random name, unlinked at once (009 implementation decision 7); both written/read through `ftruncate` + `mmap` | the vault part rides 009's memory file on both platforms; no separate shm object |
| P5 | `Header::fds()` is the single list of inherited descriptors: close-on-exec cleared before the exec (7.4), set again on resume (8.1) | `Header::fds()` also returns the vault's fds: per-session proxy listeners and surviving tunnel socket pairs |
| P6 | `--check-handover` decodes the header, restores every terminal from its snapshot and checks ring positions; the checker inherits only the memory file, so descriptors are not checked there | also decodes the `vault` field (format, CA key and certificate parse, grants re-validated, every listed fd number distinct and non-negative); B checks each vault fd with `fstat` at restore and drops (logs) a proxy or tunnel whose fd is not a socket |
| P7 | ids unchanged; next id continues | grants keep their session ids |
| P8 | no handover on Windows; a new daemon relays the old one (instances.md); `session.create` always local; a `parent` naming a relayed session is refused | grants never cross daemons; `vault.grants`/`vault.revoke` are added to the relay's forwarding table for relayed instances that negotiated `vault` (ids mapped, rows merged) so keys held by an old daemon stay visible and revocable |
| P9 | error codes 10–12 | 010 uses 20–22 |

## Header field `vault` (format 1)

Optional field of 009's header JSON (`#[serde(default)]`), absent when the daemon holds no grants
and no CA. The memory file is `memfd_create` (Linux) or an unlinked `shm_open` object (macOS), so
values never touch a disk.

```json
{
  "format": 1,
  "ca": { "key_der": "<base64>", "cert_der": "<base64>" },
  "grants": [
    { "id": 4, "item": "b2a0…", "version": 3, "name": "OpenAI", "env": "OPENAI_API_KEY",
      "mode": "hidden", "value": "sk-proj-…", "placeholder": "sk-proj-Q2…",
      "project": "/home/kc/code/shop", "hosts": ["api.openai.com"], "methods": null,
      "header": null, "sessions": { "7": "owner", "9": "inherited" },
      "uses": 12, "last_use_ms": 1764551000000, "granted_ms": 1764550900000 }
  ],
  "proxies": [ { "session": 7, "listener_fd": 31 }, { "session": 9, "listener_fd": 32 } ],
  "tunnels": [ { "session": 7, "client_fd": 40, "upstream_fd": 41 } ]
}
```

Env-mode grants are included (listings and revoke keep working; their values are already in the
session processes). Leaf certificates are not carried (re-minted). The serialized buffer is
zeroized after writing (A) and after parsing (B); the exec discards A's address space.

## Sequence (vault steps inside 009's)

1. **Request (009 step 5)**: grants live and `vault` ∉ `capabilities` → `HANDOVER_REFUSED`
   "keys are in use and build <instance> cannot take them"; audit `veto`.
2. **Prepare (009 step 6.1)**: stop `accept` on every proxy listener (connections wait in the
   backlog); tunnels stop reading, flush what they already read, and park their two sockets;
   inspected connections finish the request in progress for up to 2 s, then are closed (the
   program sees a connection error; TLS state cannot move).
3. **State (009 step 6.3)**: write the `vault` field into 009's header.
4. **Check (009 step 6.4)**: B decodes and validates it (fds are checked at restore, P6).
5. **Abort** (any failure up to the exec, 009 thaw): listeners accept again, parked tunnels resume.
6. **Commit (009 steps 7.4–7.5)**: vault fds join the close-on-exec clearing; exec.
7. **Restore (009 step 8, after sessions)**: `harden()` first (exec reset the dumpable flag),
   restore CA, grants and counters, serve listeners, resume tunnels, verify the CA's public PEM
   files exist (rewrite if missing — public data), audit `handover` with `count` = grants.

## Acceptance (tests in T033, T035, T036)

- Hidden keys work after the handover with the same placeholders and ports; `SessionInfo.keys`
  and `vault.grants` unchanged (counters preserved).
- A tunnel carrying a continuous download during the handover delivers every byte in order.
- No file under `$HOME`, `/tmp` or the run directory gains a value or placeholder during the
  handover (byte search of every file modified during the test).
- A proxy whose `daemon.handover` lacks `vault` while grants are live → refused; sessions and
  keys stay in the old daemon and keep working.
