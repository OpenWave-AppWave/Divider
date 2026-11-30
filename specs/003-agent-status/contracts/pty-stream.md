# Contract: what the daemon does with a session's PTY output

Extends `specs/002-daemon-ssh-reattach/contracts/protocol.md` (Output/Snapshot frames).

## Output stream and positions

The *output stream* of a session is the program's PTY output with every OSC 7501 capability probe
(`ESC ] 7501 ; ? ST`, ST = `ESC \` or BEL) removed. Output positions (`seq`, `SessionInfo.seq`),
the resume ring, the server emulator, snapshots and replays all refer to this stream, so exact
resume (spec 002 SC-001) holds for it byte for byte.

A chunk that ends with a possible probe prefix (≤ 10 bytes, at most `ESC ] 7501 ; ? ESC`, starting
outside any other sequence) is held back until the next chunk, at most 20 ms, or EOF; then it is
released unchanged.

## Probe answer

For every probe found, the daemon writes to the PTY, before feeding that chunk to its emulator:

```
ESC ] 7501 ; ? : states=idle,working,done,blocked,error : kinds=permission,question,auth ESC \
```

This precedes the daemon emulator's answer to a following `CSI c` (no client attached) and any
attached client's answer (they never see the probe). Exactly one answer per probe reaches the
program, with any number of clients.

## Scanned, passed through unchanged

| Sequence | Effect on status |
|---|---|
| `OSC 7501 ; k=v(:k=v)* ST` | program report (rev 0.4 rules, data-model.md) |
| `OSC 133 ; A …` | prompt: drop working/blocked |
| `ESC c` (RIS) | clear all status |

Sequences inside DCS/SOS/PM/APC strings are not interpreted. OSC bodies longer than 4096 bytes are
not interpreted. Nothing else in the stream is changed.

## Session environment

Every session's program starts with `TERM=xterm-256color`, `COLORTERM=truecolor`,
`TERM_PROGRAM=ghostty`, `TERM_PROGRAM_VERSION=<libghostty-vt version>`, `DIVIDER_SESSION=<id>`,
`DIVIDER_SOCKET=<daemon socket path>`; with hooks enabled also the variables in claude-hooks.md.
