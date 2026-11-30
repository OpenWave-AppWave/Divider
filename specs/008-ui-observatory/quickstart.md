# Quickstart: Desktop UI Redesign — "Obserwatorium"

## 1. On the dev server (Linux, no window)

```sh
. scripts/dev-env.sh
cargo fmt --check
cargo clippy -p divider-desktop --no-default-features --all-targets -- -D warnings
cargo test -p divider-desktop --no-default-features      # tokens, glass, ANSI, roster, demo, settings
scripts/xwin.sh clippy -p divider-desktop -- -D warnings  # GPUI code for Windows
```

Release build for the owner:

```sh
scripts/xwin.sh build --release -p divider-desktop
cp .dev/target/x86_64-pc-windows-msvc/release/divider-desktop.exe artifacts/001/
```

Fonts are embedded in the exe; nothing else ships with it.

## 2. Owner capture procedure (Windows 11, ~2 minutes)

Preparation: Windows Settings → Personalization → Colors → *Transparency effects* **on**, *Choose
your mode* **Dark**. Use your normal wallpaper. Windows+Shift+S → Window snip captures one window.

Start: `divider-desktop.exe --demo` (from a terminal or a shortcut with the flag). The window opens
at 1440 × 900 with 30 demo sessions; nothing connects anywhere.

Capture these, in order (file names in brackets):

| # | State | How to get there | Capture |
|---|---|---|---|
| 1 | Night, glass | as started | `01-night-glass.png` |
| 2 | Night, palette | press **Ctrl+Shift+K**; type nothing | `02-night-palette.png`, then **Esc** |
| 3 | Night, palette filtered | **Ctrl+Shift+K**, type `api`, | `03-night-palette-filter.png`, then **Esc** |
| 4 | Night, other row | click **codex · docs-site** (second needs-you row) | `04-night-blocked-selected.png` |
| 5 | Night, done seen | click **claude · release-notes** (Done), wait 2 s | `05-night-done-seen.png` |
| 6 | Night, solid | press **F3** | `06-night-solid.png`, press **F3** again |
| 7 | Dawn, glass | press **F2** | `07-dawn-glass.png` |
| 8 | Dawn, palette | **Ctrl+Shift+K** | `08-dawn-palette.png`, then **Esc** |
| 9 | Dawn, solid | **F3** | `09-dawn-solid.png`, **F3** again, **F2** back to night |
| 10 | Empty state | **F4** | `10-night-empty.png`, **F4** again |
| 11 | Settings | click the gear in the title bar, drag the slider to 70 % | `11-night-opacity-70.png` |
| 12 | Settings max | drag to 100 % | `12-night-opacity-100.png`, set back to 85 % |
| 13 | Bright wallpaper | switch to a bright wallpaper (or drag the window over a white page) | `13-night-bright-wallpaper.png` |
| 14 | Real OS dawn | Windows mode **Light** (the app follows live without F2) | `14-os-light.png` |
| 15 | Transparency off | Windows *Transparency effects* **off** | `15-transparency-off.png` |
| 16 | Dock | transparency back on; click three sidebar rows, press **Alt+Shift+=** and **Alt+Shift+-**, drag one card's header onto another card's left edge, drag a divider | `16-dock.png`; also check **Alt+arrows** move focus, **Ctrl+Shift+W** closes, **Ctrl+K** in a terminal kills the line |

Also note: does the taskbar entry read `(2) Divider — 2 need you`? Does the tracking arc move on
working rows (and stop with Settings → Accessibility → Animation effects off)?

Send the 15 PNGs with the notes. The integrator runs the impeccable finish review on them against
the direction contract and the approved mocks.

## 3. Owner checks in normal use

1. `divider-desktop.exe` without flags: the PowerShell pane (not persistent) appears as an Idle row
   and a tab; **Hosts…** (network icon) → connect `vps` → its sessions appear grouped by state.
2. An agent on vps asks a question → its row jumps to Needs you with the red-light diamond and the
   question; the window title counts it.
3. Click it → the pane opens attached to that session; answer; the row returns to Working.
4. `--bench` still runs (spec 001 quickstart); the frame budget gates must pass as before.
