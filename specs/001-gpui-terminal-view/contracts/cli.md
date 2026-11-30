# Contract: command lines

## `divider-desktop.exe` (Windows, feature `gui`)

```text
divider-desktop [--opaque] [--replay <file>]...
divider-desktop --bench [--workloads <dir>] [--out <dir>] [--only <id>[,<id>...]]
                [--wt-dump-secs <seconds>] [--opaque]
divider-desktop --help | --version
```

| Flag | Meaning |
|---|---|
| (none) | One workspace with one local shell pane (pwsh if on PATH, else Windows PowerShell). |
| `--replay <file>` | Open a pane replaying a workload file (`.vt` raw or `.cast` asciicast v2) instead of the local shell; repeatable (one pane each, split in the dock). |
| `--opaque` | Force the opaque fallback (no Acrylic), e.g. to compare glass cost. |
| `--remote <ssh-host>` | Open one remote pane on that host at start (a new session through spec 002's client; `divider-hosts\` must sit next to the exe). With `--bench`, also run the SC-003 `echo_latency` scenario on it. Given once. |
| `--bench` | Run the benchmark suite unattended, write the report, exit. |
| `--workloads <dir>` | Workload directory holding `manifest.json`. Default: `workloads` next to the exe. |
| `--out <dir>` | Report directory. Default: `bench-results` next to the exe (created). |
| `--only <ids>` | Run only these scenario ids (comma-separated), for re-runs. |
| `--wt-dump-secs <s>` | Windows Terminal's time for the same 100 MB dump; makes SC-002 automated (≤ 1.5×). |

Unknown flags or missing values: a message box with the usage (the exe has no console) and
exit code 2.

Exit codes in `--bench` mode: `0` all automated gates passed; `1` at least one gate failed;
`2` the benchmark could not run (bad arguments, missing/corrupt workloads, report I/O error).
Normal mode exits 0 when the window closes.

The exe is a Windows GUI-subsystem program (no console window); `--bench` reports through
files only.

## `divider-workloads` (build host, no GUI)

```text
divider-workloads <out-dir> [--with-dump]
```

Writes every shipped workload file and `manifest.json` into `<out-dir>`; `--with-dump` also
writes the 100 MB dump (normally regenerated on the PC). Exit 0 on success, 2 on I/O error or
bad arguments.
