# Divider — stack: skille i paczki

Stan: 2026-11-30. Wersje i pobrania z crates.io / skills.sh z tego dnia. Zasada (konstytucja III):
nowa zależność trafia do kodu dopiero, gdy feature jej potrzebuje, z uzasadnieniem w `plan.md`.

## Narzędzia workflow

| Narzędzie | Wersja | Rola |
|---|---|---|
| Spec Kit (`specify`) | 1.4.5 | SDD; integracje `claude` (domyślna) + `omp`; rozszerzenia `git`, `agent-context` |
| Ponytail | 5.x (skills) | reguły „najmniejsza kompletna zmiana”, `/ponytail-review`, `/ponytail-audit` |
| skills CLI (`npx skills`) | — | instalacja i przypinanie skilli (`skills-lock.json`) |

## Skille

Zainstalowane w projekcie (`.claude/skills`, czytane przez Claude Code i omp):

| Skill | Źródło | Instalacje | Po co |
|---|---|---|---|
| `speckit-*` (15) | github/spec-kit | — | flow SDD, gałęzie, kontekst agenta |
| `ponytail` + `-review/-audit/-debt/-gain/-help` | DietrichGebert/ponytail (~200k★) | — | minimalizm, review, audyt |
| `gpui-kit`, `gpui-kit-design-guides` | longbridge/gpui-kit (oficjalne) | 2K / 1.8K | normatywne Coding i Design Guides GPUI Kit |
| `rust-best-practices` | apollographql/skills | 24.8K | idiomy Rust |

Kandydaci (niezainstalowane, czekają na decyzję):

| Skill | Instalacje | Uwagi |
|---|---|---|
| `wshobson/agents@rust-async-patterns` | 22.8K | tokio/async — przyda się w daemonie |
| `affaan-m/ecc@rust-testing` | 15.2K | wzorce testów Rust |
| `blacktop/dotfiles@ratatui-tui` | 1K | z czyichś dotfiles — niska wiarygodność; lepiej docs ratatui |
| skille tokio (`geoffjay/...`) | < 150 | za mało instalacji — pomijamy |

Globalnie (użytkownik) są już m.in. `security-review`, `differential-review`, `semgrep`.

## Paczki (Rust)

| Obszar | Wybór | Wersja | Alternatywa / uwagi |
|---|---|---|---|
| Desktop UI | `gpui-kit` | 0.11.0 | zawiera GPUI (`gpui-pre`), komponenty, dock, edytor kodu; `gpui-shell` dla pluginów JS (M0 API, experimental) |
| Emulacja terminala | `libghostty-vt` (uzaaft/libghostty-rs) | 0.2.2 | `ghostty-vt` 0.9.0+ghostty-vt.1.0.1 (z oficjalnego release'u libghostty 1.0); fallback `alacritty_terminal` 0.26 (Zed). **Do rozstrzygnięcia w M0**: build na Windows (Zig?) i czy API wystawia OSC 7501 |
| PTY | `portable-pty` | 0.9.0 | z WezTerm; ConPTY na Windows, Unix PTY gdzie indziej |
| Async | `tokio` | 1.54.1 | — |
| Lokalny IPC | `interprocess` | 2.4.10 | unix socket + Windows named pipes jednym API |
| TUI | `ratatui` + `crossterm` | 0.30.2 / 0.29.0 | — |
| Serializacja | `serde` + `serde_json` | 1.0.154 | ramki JSON-RPC piszemy sami (kilkadziesiąt linii); `jsonrpsee` 0.26 to framework HTTP/WS — za ciężki na stdio |
| Typy dla pluginów | `ts-rs` lub `schemars` | 12.0.1 / 1.2.3 | decyzja przy pierwszym pluginie |
| ACP | `agent-client-protocol` | 5.6.1 | oficjalne typy protokołu |
| Git | `gix` | 0.91.0 | czysty Rust (statyczny musl bez libgit2); operacje typu worktree/PR mogą iść przez CLI `git`/`gh` |
| Pliki | `notify`, `ignore` | 9.0.0 / 0.4.35 | watcher; walker respektujący `.gitignore` |
| Pluginy w daemonie | `rquickjs` | 0.15.0 | QuickJS, ten sam silnik co `gpui-shell` |
| Porty | `listeners` | 0.6.1 | albo parsowanie `/proc/net/tcp` (Linux-only daemon) — ponytail wybierze prostsze |
| SSH | systemowy `ssh` | — | listę hostów z `~/.ssh/config`, rozwiązaną konfigurację z `ssh -G <host>`; bez `russh`/`openssh` crate na start |
| CLI | `clap` | 4.6.10 | — |
| Błędy / logi | `anyhow`, `thiserror`, `tracing` | 1.0.105 / 2.0.21 / 0.1.44 | — |
| Testy | `insta`, `cargo-nextest` | 1.49.0 | snapshoty TUI i protokołu |
| Release | `cargo-dist` | 0.34.0 | instalatory + binarki musl/Windows/macOS |
| Licencje | `cargo-deny` | — | wymuszenie zgodności z Apache-2.0 |
| OSC 7501 | własny parser | — | `osc7501` 0.1.0 to WIP z 12 pobraniami; najpierw sprawdzić, czy libghostty-vt już to parsuje |
