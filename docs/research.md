# Divider — research i notatki (2026-11-30)

> Cel: zastąpić workflow „VS Code Remote-SSH tylko po to, żeby mieć terminal + explorer plików + odpalić OMP/Claude Code na VPS”.
> Divider = remote-first, agent-first workspace: świetny GUI **i** TUI, prosty SSH, dowolny agent CLI / provider.

---

## 1. Krajobraz (stan na listopad 2026)

### 1.1 Herdr (najbliższy punkt odniesienia)
Źródła: https://herdr.dev, https://herdr.dev/tui/, https://herdr.dev/core/, https://github.com/herdrdev/herdr

- **Trzy produkty, Apache-2.0**:
  - **Herdr TUI** (Rust, ~53k★) — multiplekser terminali dla agentów, własny serwer w tle, `herdr machine add` po SSH.
  - **herdr-core** — osobny runtime terminali; CLI `hc` (`hc run --bg`, `hc send`, `hc wait`, `hc read`, `hc attach`, `hc machine add`), API jako **OpenRPC** (`hc schema`) ze streamami/eventami → „zbuduj własnego klienta”.
  - **Herdr app** — natywna apka desktop + iOS/Android na herdr-core.
- Kluczowe idee warte skopiowania:
  - Terminale żyją w daemonie, nie w oknie → zamknięcie klienta/utrata SSH nic nie zabija.
  - **Status agenta**: working / blocked / done / idle. Najpierw heurystyki (TOML „detection manifests” per agent, regexy na tytuł OSC i ekran — dla Claude Code 10 zmian w 3 miesiące), teraz **OSC 7501**.
  - **Agent-native**: agenci sterują narzędziem przez CLI/socket (spawn helpera, `send`, `wait` aż ten drugi naprawdę się zablokuje), skill `hc --skill`.
  - **Customizacja przez agenta**: cała konfiguracja jako pliki w `~/.config/herdr-app` (`settings.json`, `keys.json`, `layouts/`, `mods/*.js`, `themes/`) + `AGENTS.md`, który tłumaczy agentowi, co może zmieniać. „576 modów”.
  - Mobile: inbox „needs you / done / working / idle”, terminal na telefonie, połączenie bezpośrednie (SSH/Tailscale), bez konta.
  - Server-side emulacja VT przez crate `ghostty-vt` (libghostty) → stan ekranu odtwarzalny po reattach.
- Słabe strony / luka dla Divider:
  - Brak explorera plików, edytora, diff review, panelu git, port-forwardingu — czyli dokładnie tego, po co otwierasz VS Code.
  - TUI ma stromą krzywą skrótów (recenzja cloudroom.dev).
  - TUI i app nie współdzielą agentów (dwa różne serwery).
  - Po reboocie app nie wznawia agentów (TUI częściowo tak, przez resume sesji).

### 1.2 OMP (oh-my-pi)
Źródła: https://github.com/can1357/oh-my-pi, https://omp.sh

To jest **harness** (pętla agenta + narzędzia), Divider ma być **hostem/control plane**. Co ważne dla integracji:
- **4 wejścia**: TUI, `omp -p` (one-shot), **SDK** (`@oh-my-pi/pi-coding-agent`: `createAgentSession`, typowane eventy), **RPC** `omp --mode rpc` / `rpc-ui` (NDJSON po stdio, `extension_ui_request` dla dialogów), **ACP** `omp acp` (fs/terminal/permission routowane przez klienta).
- 60+ providerów, role modeli (default/smol/slow/plan/advisor…), fallback chains, OAuth do subskrypcji (Anthropic, Codex, Copilot, Cursor…), `models.yml` dla custom OpenAI-compatible.
- Wzorce do przeniesienia do Divider jako „best practices”: subagenci w izolowanych worktree (`omp-iso`: APFS/btrfs/reflink/overlayfs), advisor (drugi model czyta każdy turn), `/review` z P0–P3, hashline edits, TTSR (reguły wstrzykiwane przy regex-match), pamięć projektu, `/collab` (link do live sesji, E2E), checkpoint/rewind, odczyt `AGENTS.md`/`CLAUDE.md`/`.claude`/`.codex`/`opencode.json`.

### 1.3 Pozostałe orchestratory (wybór)
Źródła: https://www.cloudroom.dev/blog/open-source-agent-orchestrators, https://github.com/pingdotgg/t3code

| Narzędzie | Forma | Co robi dobrze | Lekcja dla Divider |
|---|---|---|---|
| **T3 Code** (MIT, ~28k★) | serwer Node + web/desktop/mobile | serwer w środowisku z kodem, klienci przez RPC; adaptery providerów za capabilities; event-sourcing + outbox; **checkpointy jako ukryte git refs**; import historii Claude/Codex | Najlepsza referencyjna architektura „server owns workspace” |
| **Emdash** (Apache-2.0) | desktop | worktree per task, in-app browser, diff/PR/CI review, import issues (Linear/Jira/GH), remote SSH, `.emdashrc` setup scripts | per-task setup środowiska |
| **Agent Orchestrator** | desktop + daemon | pętla PR: failed CI + review comments wracają do agenta-autora | „closing the loop” |
| **Paseo** (Apache-2.0) | desktop + mobile | 40+ agentów (w tym OMP), pluginy (panele, slash, motywy, providerzy), TS SDK, MCP, triggery GH/Slack/Discord | ekosystem pluginów |
| **Claude Squad** (AGPL) | TUI na tmux | minimalizm, worktree per sesja | baseline TUI |
| **cmux** | natywna macOS na Ghostty | rendering, `cmux notify` | jakość terminala |
| **Nimbalyst** | desktop | markdown/diagramy/kanban obok sesji | „workspace” wokół agentów |
| **Conductor / Superset** | desktop (zamknięte / ELv2) | UX worktree + review | — |
| **Zed** | edytor natywny (GPUI) | remote dev: UI lokalnie, LSP/terminale/zadania na serwerze; agenci przez ACP | model remote bez lagów |
| **VS Code Remote-SSH** | edytor + server | auto-instalacja serwera na hoście, port forwarding, explorer | to jest benchmark do pobicia |

---

## 2. Kluczowe protokoły i klocki

- **OSC 7501 — Program Status Protocol** (Mitchell Hashimoto, 6.10.2026): `ESC ] 7501 ; state=blocked:kind=permission:app=claude-code:msg=<base64> ESC \`. Stany: idle/working/done/blocked/error, hierarchiczne id, `progress`. Działa przez PTY, więc **też przez SSH i kontenery**. Zaimplementowane w libghostty, herdr app, Solo, Paneflow… Divider: parsować natywnie + fallback heurystyczny dla starszych agentów + hooki (Claude Code hooks, Codex notify).
  https://mitchellh.com/writing/program-status-osc7501
- **ACP — Agent Client Protocol** (Zed): JSON-RPC po stdio; agent prosi klienta o `fs/read_text_file`, `terminal/create`, `session/request_permission`. Rejestr ACP od 01.2026. Obsługiwane m.in. Claude (adapter SDK), Codex, Gemini CLI, OMP. → strukturalny widok czatu, diffy, prompty uprawnień w GUI bez scrapowania terminala.
  https://agentclientprotocol.com
- **codex app-server** (JSON-RPC po stdio — tego używa T3 Code), **Claude Agent SDK**, **omp RPC/SDK** — alternatywy natywne dla ACP.
- **libghostty-vt 1.0** (6.11.2026, stabilne C ABI, MIT) — parser/stan terminala do linkowania (serwer: odtwarzanie ekranu; desktop natywny). JetBrains już na nim.
  https://mitchellh.com/writing/libghostty-1-0
- **ghostty-web** (coder, ~400 KB WASM, API kompatybilne z xterm.js) / **xterm.js** (WebGL) / **wterm** (Vercel, DOM, natywne zaznaczanie) — terminal w webview.
- **MCP** — konfiguracja serwerów wspólna dla wszystkich agentów (Divider może synchronizować `.mcp.json`).

---

## 3. Proponowana architektura (szkic do dyskusji)

```mermaid
flowchart LR
  subgraph Klienci
    GUI[Divider Desktop<br/>Tauri/Electron + web UI]
    TUI[Divider TUI<br/>ratatui]
    WEB[Web / mobile<br/>ten sam web UI]
    CLI[dv CLI<br/>dla ludzi i agentów]
  end
  subgraph VPS["Każdy serwer (VPS)"]
    CORE[dividerd<br/>Rust, 1 binarka]
    PTY[PTY + libghostty-vt<br/>scrollback, OSC 7501]
    FS[pliki, watcher, search]
    GIT[git, worktrees, checkpointy]
    AG[adaptery agentów<br/>terminal / ACP / RPC]
    PORTS[detekcja portów]
    CORE --- PTY & FS & GIT & AG & PORTS
  end
  GUI -- SSH channel, JSON-RPC + binarne ramki PTY --> CORE
  TUI -- SSH / lokalny socket --> CORE
  WEB -- tunel / Tailscale --> CORE
  CLI --> CORE
```

Zasady:
1. **Serwer jest właścicielem workspace'u** (jak T3 Code / Zed / VS Code Server): procesy, PTY, pliki, git, stan agentów żyją na VPS. Klienci są cienkimi widokami → reconnect bez straty, telefon = pełnoprawny klient.
2. **Bootstrap jak VS Code Remote-SSH**: klient łączy się po SSH (czyta `~/.ssh/config`, agent, ProxyJump), wykrywa arch (x86_64/aarch64), wgrywa statyczną binarkę `dividerd` (musl) do `~/.divider/`, uruchamia ją i rozmawia przez stdio kanału SSH. **Zero otwartych portów**.
3. **Jeden protokół, wiele klientów**: JSON-RPC 2.0 + schemat (OpenRPC/TypeScript types generowane z Rust), subskrypcje stanu; dane PTY jako osobne binarne strumienie z numerami sekwencji (resume po zerwaniu).
4. **Dwa tryby agenta**:
   - *Terminal* — dowolne CLI (Claude Code, Codex, OMP, opencode, Gemini…) w prawdziwym PTY; status z OSC 7501 → hooki → heurystyki.
   - *Strukturalny* — ACP / codex app-server / omp RPC → natywne karty narzędzi, diff przed zapisem, permission prompts, wątki, koszty.
5. **Divider nie jest harnessem** — nie robi własnej pętli LLM; „providerzy” = agenci CLI zalogowani na Twoje subskrypcje/klucze. (Ewentualnie OMP jako domyślny „wbudowany” harness, bo ma SDK/RPC i 60+ providerów.)
6. **Konfiguracja jako pliki + AGENTS.md** (wzorzec herdr-app) → agent może przerobić Divider na żądanie; motywy, keybindy, layouty, pluginy.

### Stack — opcje
| Warstwa | Rekomendacja | Alternatywy | Ryzyko |
|---|---|---|---|
| Daemon | Rust + tokio, `portable-pty`, `libghostty-vt`, `gix`, `notify`, `ignore`/ripgrep | Go; reuse **herdr-core** (Apache-2.0, OpenRPC) | własny core = najwięcej pracy |
| SSH | systemowy `ssh` (pełna zgodność z config, 2FA, agent) + `russh` jako fallback | tylko russh | russh nie obsługuje wszystkiego z `ssh_config` |
| Desktop | **Tauri v2** (Rust wspólny z core, mała binarka) + React/Solid | **Electron** (spójny Chromium: T3, Emdash, VS Code); **GPUI** (Zed, najszybszy, najtrudniejszy) | WebKitGTK na Linuksie bywa wolny dla WebGL terminali — trzeba zbenchmarkować przed decyzją |
| Terminal w GUI | ghostty-web lub xterm.js (WebGL) | wterm | — |
| Edytor/diff | CodeMirror 6 (lekki) lub Monaco (VS Code feel, gotowy diff editor) | — | Monaco ciężki, LSP to osobny temat |
| TUI | ratatui, ten sam klient-crate co desktop | — | — |
| Pluginy | GUI: JS/TS modules; core: WASM (wasmtime) lub zwykłe procesy + RPC | Lua | sandboxing pluginów |

---

## 4. Funkcje / best practices do wbudowania

**Must-have (to, za co dziś płacisz VS Code'em):**
- Lista serwerów z `~/.ssh/config`, jedno kliknięcie → workspace na VPS.
- Explorer plików (drzewo, fuzzy find, podgląd, szybka edycja, drag&drop upload/download).
- Terminale + agenci w zakładkach/splitach, przetrwają rozłączenie.
- **Auto port forwarding** (wykrywanie `localhost:5173` w outputcie / `ss -ltn`) + podgląd w przeglądarce.
- Diff review zmian agenta (per tura, per worktree), stage/commit/push.

**Agent-first:**
- Inbox statusów (OSC 7501), powiadomienia desktop/push/dźwięk, licznik czasu pracy agenta.
- **Worktree per task** (+ setup script per repo jak `.emdashrc`), checkpointy jako ukryte git refs, rollback.
- Agenci sterują Dividerem (`dv run --bg codex "review…"`, `dv send`, `dv wait`) + skill/AGENTS.md dla agentów.
- Review drugim modelem (advisor/reviewer), pętla CI/PR → agent.
- Zarządzanie kontekstem: edycja `AGENTS.md`/`CLAUDE.md`, skills, MCP — jedna konfiguracja, synchronizowana do formatów każdego agenta.
- Usage/limity (5h/tydzień w subskrypcjach, koszty API), historia sesji, resume po reboocie (`claude --resume`, `codex resume`, `omp --resume`).
- Sandbox/uprawnienia (bubblewrap/kontener per task), ochrona sekretów.
- Udostępnianie sesji (read-only link, jak `/collab`).

---

## 5. Ryzyka do pilnowania
- **Scope creep**: „GUI + TUI + mobile + edytor + orchestrator” to kilka produktów. Potrzebny wąski MVP.
- **ToS subskrypcji**: używanie OAuth subskrypcji Claude/ChatGPT poza oficjalnymi CLI może łamać regulaminy — bezpieczniej uruchamiać oficjalne CLI (tryb terminalowy / ich SDK) niż proxować tokeny. [do weryfikacji przed implementacją]
- **Heurystyki statusu** łamią się co release agenta → stawiać na OSC 7501 + hooki.
- **Renderowanie terminala w webview** (zwłaszcza Linux/WebKitGTK) — prototyp + benchmark przed wyborem Tauri vs Electron.
- **Konkurencja**: herdr ma ~50k★ i szybko dodaje funkcje → wyróżnik Divider musi być wyraźny (remote IDE-lite + agenci, a nie kolejny multiplekser).

---

## 6. Decyzje
Odpowiedzi na pytania i ADR: `docs/decisions.md`.
