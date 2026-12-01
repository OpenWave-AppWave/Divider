# Contract: Grants across a daemon handover (spec 009)

Spec 009 owns the handover mechanism. This contract states what the vault contributes and what it
assumes from 009 (research A1–A8). Status on 2026-12-01: 009 documents not yet published; T003
re-checks every point below against `specs/009-protocol-v2-handover/contracts/` and updates this
file before implementation.

## Assumed 009 interface (what the vault calls or is called by)

| # | Assumed by 010 | Used for |
|---|---|---|
| A1 | `hello` result has a capability list; daemons add strings to it | the vault adds `vault` |
| A2 | handover state = named, versioned sections; the target lists the sections it accepts before the old daemon commits; any subsystem may veto | section `vault/1`; veto when grants exist and the target lacks `vault/1` |
| A3 | the state travels over a socket, pipe or inherited descriptor, never a file path | secrets stay memory to memory |
| A4 | a section may attach descriptors that arrive open in the new daemon | proxy listeners |
| A5 | bounded `prepare` before sessions freeze, `resume` on abort | drain proxied connections ≤ 10 s |
| A6 | session ids are kept (or 009 supplies old→new ids) | grants are keyed by session id |
| A7 | handover only on Linux/macOS | Windows hosts: nothing to do |
| A8 | a relaying new daemon never forwards `grants` to an instance without `vault` | capability gating per owning daemon |

If 009 chooses exec-in-place (same process image replaced), A3/A4 are satisfied by an inherited
descriptor holding the serialized state and by clearing close-on-exec on the listeners for the
exec only; the new image calls `prctl(PR_SET_DUMPABLE, 0)` again before reading the state
(research R9).

## Section `vault/1`

Serialized with `serde_json` into a buffer that is zeroized after sending (old daemon) and after
parsing (new daemon). Never written to a file.

```json
{
  "ca": { "key_der": "<base64>", "cert_der": "<base64>" },
  "grants": [
    { "id": 4, "item": "b2a0…", "version": 3, "name": "OpenAI", "env": "OPENAI_API_KEY",
      "mode": "hidden", "value": "sk-proj-…", "placeholder": "sk-proj-Q2…",
      "project": "/home/kc/code/shop", "hosts": ["api.openai.com"], "methods": null,
      "header": null, "sessions": { "7": "owner", "9": "inherited" },
      "uses": 12, "last_use_ms": 1764551000000, "granted_ms": 1764550900000 }
  ],
  "proxies": [ { "session": 7, "fd": 0 }, { "session": 9, "fd": 1 } ]
}
```

`fd` indexes the descriptors attached to the section (A4). Env-mode grants are included (so
listings and revoke keep working) — their values are already in the session processes.

## Sequence

1. 009 negotiates; target lists accepted sections. No `vault/1` and ≥ 1 grant → vault vetoes
   (audit `veto`), handover does not start, old daemon continues (FR-026, US4 scenario 2).
2. 009 calls `prepare`: proxy drains (contracts/proxy.md, ≤ 10 s).
3. 009 collects sections: the vault serializes `vault/1` and attaches listener descriptors.
4. Abort at any point → `resume`: listeners accept again; nothing was lost.
5. Commit: the old daemon zeroizes its copies; the new daemon restores the CA, grants and
   listeners, starts serving, checks the PEM files for the CA fingerprint exist (rewrites them if
   missing — public data), audits `handover` with `count` = grants.

## Acceptance (tests in T033, T035, T036)

- Hidden keys work after handover with the same placeholders and ports; `SessionInfo.keys` and
  `vault.grants` unchanged (use counters preserved).
- During the handover no file under `$HOME` or `/tmp` gains a value or placeholder (byte search of
  every file modified during the test).
- Target without `vault/1` → veto, sessions and keys stay with the old daemon.
