# Contract: Protocol additions (capability `history`)

Extends spec 009 `contracts/protocol-v2.md`, `streams.md`, `handover.md`, `instances.md` and spec
004 `contracts/rpc.md`. Types: data-model.md "Wire". `PROTOCOL_VERSION` is not bumped (009
versioning rule).

## Capability

`history` — announced by every 019 daemon on every platform, together with `streams`. A client
uses anything below only when both `history` and `streams` are negotiated; otherwise
`divider-client` fails with `HISTORY_UNSUPPORTED` (90, client-side) without sending anything.

## Stream kind `history.search` (client opens)

`StreamOpen { window, kind: "history.search", params: SearchParams }`. The client sends no data;
it sends END right after the daemon's first credit (or never — the daemon does not wait for it).

### Refusals (`StreamClose REFUSED`, before any credit; message shown as is)

| Condition | Message |
|---|---|
| params do not parse / field out of range (data-model.md SearchParams) | `bad search: <detail>` |
| query shorter than 3 characters | `type at least 3 characters` |
| `filters.source` unknown | `no such history: <id>` |

### Results

1. Accept: `StreamCredit { grant = 009 DEFAULT_WINDOW }`.
2. Daemon sends NDJSON (UTF-8, one JSON object per `\n`-terminated line; a line ≤ 64 KiB; lines
   may span StreamData frames) in this order:
   - live-screen hits first (research R10 step 2), then index hits newest first;
   - before a source's first hit: `{"source": SourceInfo}`;
   - each hit: `{"hit": Hit}`;
   - last: `{"end": SearchEnd}`.
3. Then END. The daemon stops early at `limit` hits (`more: true`).
4. Errors after acceptance (index I/O error mid-search, 30 s budget exceeded): an `{"end": …}` line
   with `note` and the hits so far, then END — never a bare ERROR unless the stream itself breaks.
5. Client CANCEL, or the connection ending: the daemon stops all work for this search within
   200 ms (SC-007); nothing more is sent.

Priority: StreamData/END at `Bulk` (009) — terminal output always goes first.

### What a search covers (per answering daemon)

- every journal and transcript in the shared index of this host user and elevation (whichever
  daemon indexed it);
- the unrecorded text (unjournaled history rows + screen) of this daemon's own live sessions with
  `record = true`; sessions with `record = false` contribute nothing, ever;
- `live_session` in SourceInfo is set for own live sessions and for relayed sessions of another
  local daemon (009 instances, id mapped); cross-host sessions (011 links) are not searched through
  the link.

## Methods

| Method | Params → Result | Errors |
|---|---|---|
| `history.state` | `{}` → HistoryState | — |
| `history.read` | `{source, from, count}` → `{source, lines, marks, more_before, more_after}` | `NO_SUCH_SOURCE` (93) when the source is unknown/expired or `from` is beyond `last_pos`; `from` below `first_pos` is clamped to `first_pos` |
| `history.locate` | `{session, line}` → `{rows_from_end, seq}` | `NO_SUCH_SESSION` (2), `LINE_GONE` (94) — also when the session's recording cursor was pruned while recording was off |
| `history.forget` | `{source}` or `{session}` → `{source, bytes}` | `NO_SUCH_SOURCE` (93) (transcript ids too: transcripts cannot be forgotten — message "transcripts belong to the agent; Divider never deletes them") |
| `session.record` | `{session, record}` → `{session, record}` | `NO_SUCH_SESSION` (2), `EXITED` (7), `HISTORY_OFF` (92) |

`history.forget` on a live session (by `session`, or by the `source` of a live journal): the owning
daemon flushes, deletes the journal folder and its index rows, and keeps recording (when `record`
is true) into a new journal from the terminal cursor's line on (text already on screen is not
recorded again — research R2); numbering continues from `next_line` and the new journal starts
with a `gap not_recording` mark. A live session owned by another local
daemon is forwarded to that daemon (relay table below); an ended journal is deleted by whichever
daemon answers (shared store). Transcript ids are refused with `NO_SUCH_SOURCE` and the message
in the table.

`session.record` takes effect at the next byte of output (research R2 toggle rules); the new value
appears in `SessionInfo.record` of `session.list` and status snapshots (no new notification).

## `session.create` option `record`

`CreateOptions.record` (data-model.md). Helpers: `record` absent → parent's current value.
Validation: boolean only. A daemon without `history` never receives it (client gate).

## Relay forwarding (extends 009 instances.md "Forwarding")

| Request on a relayed session | Forwarded as |
|---|---|
| `history.locate {session}`, `session.record {session}`, `history.forget {session}` | Same method to the owning daemon with its id; result ids mapped back. Owning daemon lacks `history` → `HISTORY_UNSUPPORTED`-mapped error `METHOD_NOT_FOUND` with message "<name> belongs to an older Divider (<instance>) without history". |

`history.search`, `history.read`, `history.state`, `history.forget {source}` are answered locally
(the store is shared by all daemons of the user and elevation).

## Handover (extends 009 handover.md "Guarantees")

| Item | Rule |
|---|---|
| Journal lines | Flushed at freeze (step 6.2); none lost or duplicated; numbering continues in B (`SessionState.history.next_line`). |
| Recording state | In `SessionState.history.record` and `SessionInfo.record`. |
| Index | Indexer commits and closes before the freeze completes; `index.lock` released at step 7.4 (not inherited); B re-takes it at resume (or another daemon does). |
| `history.search` streams | Cancelled with A's connections; the client re-runs each open search once after reconnecting with the same lineage. |
| Thaw (refused/failed) | Journals continue in A; indexer reopens. |
| `--check-handover` | Decodes `SessionState.history` (absent allowed). |

## Compatibility

- Protocol-1 connections and v2 connections without `history`: nothing changes, except
  `SessionInfo.record` inside results, which decoders ignore.
- A 019 client against an older daemon: shows the host as "older Divider: no history"; does not
  send `record` in `session.create`.
- An older client against a 019 daemon: sessions are recorded per the host setting; the owner can
  still turn recording off from a newer client or the host's CLI.
