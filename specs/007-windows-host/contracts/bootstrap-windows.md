# Contract: Windows bootstrap (SSH) and the native local install

Spec 002's conversation (`specs/002-daemon-ssh-reattach/contracts/bootstrap.md`) with the
differences below. Unix hosts are unchanged.

## Which bootstrap runs (SSH)

1. Unless this client already knows the host is Windows, run spec 002's `ssh … -- <host> sh -s`.
2. Switch to the Windows bootstrap, once, on a new `ssh` process, when:
   - the stream ended before `DIVIDER1 HELLO` and `ssh` exited with a code other than 255, or
   - the HELLO's `os` starts with `MINGW`, `MSYS` or `CYGWIN` (the first `ssh` is killed).
3. A successful Windows bootstrap marks the host as Windows for this `Client` (reconnects skip
   step 1). If the Windows bootstrap also fails, the first attempt's error is returned.

## Command

```
ssh -T [spec 002 options] -- <host> powershell -NoLogo -NoProfile -NonInteractive -InputFormat None -ExecutionPolicy Bypass -EncodedCommand <B64>
```

`<B64>` = base64 (standard alphabet, padded) of the UTF-16LE bytes of
`crates/divider-client/src/bootstrap.ps1` with comment lines (`#…`) and leading/trailing
whitespace removed, lines joined by `\n`. The whole remote command is at most 8191 characters
(cmd.exe's limit; a unit test enforces ≤ 8000). The client writes nothing before step 2.

## Conversation

| # | script → client | client → script |
|---|---|---|
| 1 | `DIVIDER1 HELLO Windows <arch> no no` (`<arch>` = `PROCESSOR_ARCHITEW6432`, else `PROCESSOR_ARCHITECTURE`) | |
| 2 | | `<version>-<sha16> <size> <sha256> files divider.exe:<n>,conpty.dll:<n>,OpenConsole.exe:<n>\n` |
| 3a | `DIVIDER1 PRESENT` (every listed file exists in `%USERPROFILE%\.divider\bin\<id>\`) | |
| 3b | `DIVIDER1 SEND` | exactly `<size>` bytes: the files concatenated in the listed order |
| 3c | `DIVIDER1 INSTALLED` or `DIVIDER1 ERROR <message>` | |
| 4 | (no linger step on Windows) | |
| 5 | starts `<id>\divider.exe proxy --stdio` (inherits the script's stdio, working directory `%USERPROFILE%`) → `DIVIDER1 PROXY` or `DIVIDER1 ERROR <message>` | |

Request validation (script): exactly 5 fields, field 4 is `files`, id and file names match
`^[0-9A-Za-z][0-9A-Za-z._-]*$`, sizes are integers that sum to `<size>`; otherwise `DIVIDER1 ERROR
bad install request`. Install: temp directory `%USERPROFILE%\.divider\bin\.tmp.<pid>` (siblings
older than 10 minutes are removed first), files written as they arrive, SHA-256 over the whole
payload, then the directory is renamed to `<id>`; if that fails because a concurrent installer
won, its directory is accepted when `divider.exe` exists there. Errors: `transfer incomplete: <got>
of <size> bytes (disk full?)`, `checksum mismatch`, `cannot install <path>`, or the PowerShell
exception message (one line). Exit code: the proxy's.

## Platforms and bundles (client)

- HELLO `Windows AMD64|x86_64` → `windows-x86_64`; `Windows ARM64|aarch64` → `windows-aarch64`.
- Bundle lookup for `windows-*`: `<host-binaries>/<platform>/`, else `divider-hosts/<platform>/`
  next to the client; for this machine's own platform also the directory of a sibling
  `divider.exe`, else of the client itself when it is `divider.exe`. A directory counts only if it
  holds `divider.exe`, `conpty.dll` and `OpenConsole.exe`.
- `windows-aarch64` without a bundle → the `windows-x86_64` bundle (`ConnectReport.platform` names
  the bundle actually sent).

## Native local install (`local` on Windows)

1. Bundle for this machine's platform (rules above). Error when absent: `no host binary for
   windows-x86_64: looked for …` (each candidate, noting a missing ConPTY file).
2. If `%USERPROFILE%\.divider\bin\<id>\divider.exe` is missing: write the parts into
   `bin\.tmp.<pid>-<n>\`, rename to `bin\<id>\` (a concurrent winner is accepted). `transferred` =
   this step ran.
3. Spawn `bin\<id>\divider.exe proxy --stdio` (`CREATE_NO_WINDOW`, `DIVIDER_LOCAL_HOST=1`, cwd
   `%USERPROFILE%`, piped stdio) and read marker lines until `DIVIDER1 PROXY` (30 s limit, else
   "local: the daemon did not answer within 30 s"); `DIVIDER1 ERROR <m>` → `bootstrap: <m>`.
4. `ConnectReport { platform, install_id, transferred, kills_at_logout: false, linger_enabled:
   false }`.

## Daemon start (`divider proxy --stdio`, Windows host)

Connect to the endpoint (endpoint.md); on failure run `divider daemon` (which detaches, endpoint.md)
and retry for 10 s. Timeout message: "the daemon did not start within 10 s (<error>); see <log>.
If Windows Security quarantined divider.exe, restore it and allow it". The daemon starts without
the `STARTER_ENV` variables of spec 006.
