# Terminal colour schemes: Obserwatorium

Divider's look (`DESIGN.md`) for the terminal the TUI runs in, night (dark) and dawn (light). The
TUI never paints a background, so the terminal's own background, opacity and blur show through;
these schemes make that background and the ANSI colours match the desktop app.

The files are generated from `crates/divider-desktop/src/palette.rs` (tokens and the ANSI-16
palette) and checked by a test; do not edit them by hand — change the palette and run
`DIVIDER_WRITE_THEMES=1 cargo test -p divider-desktop --no-default-features shipped_terminal_themes`.

| Terminal | File | How to use |
|---|---|---|
| Windows Terminal | `windows-terminal.json` | Settings → *Open JSON file*; paste both objects into the `"schemes"` array; in the profile you use for SSH set `"colorScheme": "Obserwatorium Night"` (or Dawn). For the glass look add `"useAcrylic": true, "opacity": 80`. |
| Ghostty | `ghostty/obserwatorium-night`, `ghostty/obserwatorium-dawn` | Copy into `~/.config/ghostty/themes/`; in the config `theme = obserwatorium-night`, or follow the system with `theme = dark:obserwatorium-night,light:obserwatorium-dawn`. Blur: `background-opacity = 0.85`, `background-blur = true`. |
| WezTerm | `wezterm/obserwatorium-night.toml`, `wezterm/obserwatorium-dawn.toml` | Copy into `~/.config/wezterm/colors/`; `config.color_scheme = "Obserwatorium Night"`; glass: `config.window_background_opacity = 0.85` (plus `macos_window_background_blur` / `win32_system_backdrop = "Acrylic"`). |

Slots: background = content tint, foreground = terminal text, cursor = text, selection = content
mixed 22 % toward text, ANSI 0–15 = Divider's terminal palette (kept apart from the status colours
red-light, done and error, which only Divider's marks use).
