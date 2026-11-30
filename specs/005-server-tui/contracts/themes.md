# Contract: shipped terminal colour schemes

Location: `assets/themes/` (documented in `assets/themes/README.md`).

| File | Terminal | How to apply |
|---|---|---|
| `windows-terminal.json` | Windows Terminal | copy both objects into `schemes` of `settings.json`, pick `Obserwatorium Night` (or Dawn) as the profile's colour scheme; acrylic/opacity in the profile |
| `ghostty/obserwatorium-night`, `ghostty/obserwatorium-dawn` | Ghostty | copy to `~/.config/ghostty/themes/`, `theme = obserwatorium-night` (or `theme = dark:obserwatorium-night,light:obserwatorium-dawn`) |
| `wezterm/obserwatorium-night.toml`, `wezterm/obserwatorium-dawn.toml` | WezTerm | copy to `~/.config/wezterm/colors/`, `config.color_scheme = "Obserwatorium Night"` |

## Values (both modes, from `crates/divider-desktop/src/palette.rs`)

| Slot | Value |
|---|---|
| background | `content` token |
| foreground | `terminal_fg` token |
| cursor | `text` token |
| selection background | `content` mixed 22 % toward `text` (OKLab) |
| selection foreground | `text` token |
| ANSI 0–15 | `palette::ansi16(mode)` |

A desktop host test (`palette::tests::shipped_terminal_themes_match_the_palette`) regenerates every
file from the palette and fails on any difference; `DIVIDER_WRITE_THEMES=1 cargo test -p
divider-desktop --no-default-features shipped_terminal_themes` rewrites them.
