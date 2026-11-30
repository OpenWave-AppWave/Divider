# Contract: SSH bootstrap conversation

The client runs, once per host connection:

```
ssh -T -o ServerAliveInterval=15 -o ServerAliveCountMax=3 [extra args, e.g. -F file] -- <host> sh -s
```

with `SSH_ASKPASS=<client binary>`, `SSH_ASKPASS_REQUIRE=force`, `DIVIDER_ASKPASS=127.0.0.1:<port>`,
`DIVIDER_ASKPASS_TOKEN=<hex>` (Windows: `CREATE_NO_WINDOW`). It writes the script
(`crates/divider-client/src/bootstrap.sh`) to stdin and then follows the lockstep below. Lines on
stdout not starting with `DIVIDER1 ` are ignored. The client never writes before the script asks.

| # | script → client (stdout) | client → script (stdin) |
|---|---|---|
| 1 | `DIVIDER1 HELLO <uname -s> <uname -m> <kill_user_processes yes/no> <linger yes/no>` | |
| 2 | | `<version>-<sha16> <size> <sha256>\n` (or the client stops: unsupported platform / no binary) |
| 3a | `DIVIDER1 PRESENT` (already installed) | |
| 3b | `DIVIDER1 SEND` | exactly `<size>` bytes of the binary |
| 3c | `DIVIDER1 INSTALLED` or `DIVIDER1 ERROR <message>` | |
| 4 | `DIVIDER1 ASK-LINGER` (only if kill-on-logout and no linger) | `yes\n` or `no\n` (owner's answer) |
| 4b | `DIVIDER1 LINGER on` / `DIVIDER1 LINGER failed` | |
| 5 | `exec divider proxy --stdio` → `DIVIDER1 PROXY` or `DIVIDER1 ERROR <message>` | |
| 6 | binary protocol (protocol.md) | |

Install rules: temp file `~/.divider/bin/.tmp.<pid>` (trap removes it on exit/HUP/INT/TERM; files
older than 10 minutes are swept), size check, sha256 (`sha256sum` or `shasum -a 256`), `chmod 755`,
`mv -f` into `~/.divider/bin/<version>-<sha16>/divider`. Concurrent installers rename identical
files; the last rename wins and every reader sees a complete file. An existing executable at that
path is never re-sent.

Host binaries on the client: `--host-binaries <dir>` or `divider-hosts/` next to the client binary,
holding `<platform>/divider` for `linux-x86_64`, `linux-aarch64`, `macos-aarch64`, `macos-x86_64`;
the client's own binary serves its own platform.
