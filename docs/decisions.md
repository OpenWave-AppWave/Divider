# Divider — decyzje (ADR) i plan

Stan: 2026-11-30. Kontekst i źródła: `docs/research.md`.

## Odpowiedzi właściciela (runda 1)

| # | Temat | Decyzja |
|---|---|---|
| 1 | Relacja do herdr | Budujemy własny core od zera |
| 2 | OMP | OMP jako jeden z wielu agentów (nie wbudowany harness) |
| 3 | Platformy desktop | Linux, macOS, Windows |
| 4 | Technologia GUI | „najlżejsze i najlepsze” → ADR-004 |
| 5 | Daemon na VPS | Tak; agent ma chodzić po rozłączeniu |
| 6 | Explorer/edytor | Wszystko: drzewo + podgląd + diff + edycja + LSP |
| 7 | Widok agenta | Oba: terminal i strukturalny |
| 8 | Providerzy | Wszystko: subskrypcje, API, lokalne |
| 9 | Praca równoległa | Wszystko: worktree, inbox, kanban, PR+CI, review drugim modelem |
| 10 | TUI | Działa na VPS, uproszczony GUI (jak herdr) |
| 11 | Customizacja | Pliki + AGENTS.md; język pluginów → ADR-007 |
| 12 | Porty | Auto-forwarding + podgląd |
| 13 | SSH | Zwykły OpenSSH; dużo serwerów i agentów |
| 14 | Bezpieczeństwo | Pełne uprawnienia agentów; współpraca możliwa |
| 15 | Trwałość | Wznawianie po reboocie + push na telefon |
| 16 | Zespół | Właściciel + agenci; forki społeczności |

## Odpowiedzi właściciela (runda 2)

| # | Temat | Decyzja |
|---|---|---|
| 1 | GUI | GPUI zaakceptowane (ADR-004) |
| 2 | Licencja | Apache-2.0 (ADR-010) |
| 3 | Główny system lokalny | Windows → spike M0 i desktop najpierw na Windows |
| 4 | Start M0 | Tak, poprzedzony inicjalizacją repo i workflow (ADR-011) |
| 5 | Repo | Na razie tylko lokalnie na tym VPS, bez zdalnego repo na GitHubie |
| 6 | Design | Glass design + unikatowa kolorystyka w GUI, TUI i CLI → ADR-013 |

## Odpowiedzi właściciela (runda 3)

| # | Temat | Decyzja |
|---|---|---|
| A1 | Paleta | **Pryzmat** — statusy agentów to pasma widma (`DESIGN.md`) |
| A2 | Materiał Windows 11 | **Acrylic**; łatamy GPUI lokalnie (zed#67282), **bez PR do Zeda** |
| A3 | Tryby | Ciemny i jasny, automatycznie według systemu |
| A4 | Tło TUI/CLI | Przezroczyste + motywy dla Windows Terminal, Ghostty, WezTerm |
| A5 | Czcionki | Do mnie — propozycja: Instrument Sans + Monaspace Neon (do potwierdzenia) |
| B1 | Build Windows | `.exe` z VPS przez `cargo-xwin`, właściciel pobiera |
| B2 | M0 | Dwa spec'e równolegle: 001 terminal GPUI, 002 daemon + SSH |
| B3 | Host testowy | Ten VPS (aarch64) |
| B4 | Skille | Dodane `rust-async-patterns`, `rust-testing` |
| B5 | Ponytail | `full` |

## Odpowiedzi właściciela (runda 4 — przed spec'ami M0)

| # | Temat | Decyzja |
|---|---|---|
| 1 | Lokalne powłoki Windows | Też w 001, jako drugorzędny smoke test (poza bramką wydajności) |
| 2 | Specyfikacja PC | Nie podana — budżet klatki na sztywno pod 144 Hz (6,9 ms / P95 13,9 ms) |
| 3 | Shadery GPUI | Kompilacja przy starcie (`D3DCompile`, `d3dcompiler_47.dll`); cały build z VPS |
| 4 | Silnik terminala | `ghostty-vt` 0.9 (gpui-cn) w GUI i w daemonie; vendoring, jeśli upstream stanie |
| 5 | Bramka 001 | Stałe progi + nie gorzej niż 1.5× Windows Terminal (`cat` 100 MB) |
| 6 | Emulator w daemonie | Od razu: snapshot ekranu przy ponownym podpięciu |
| 7 | `KillUserProcesses=yes` | Bootstrap wykrywa i pyta o `loginctl enable-linger` |
| 8 | Wersje daemona | Klient przynosi dokładnie swoją wersję (`~/.divider/bin/<wersja>-<sha>`) |
| 9 | Hasło / 2FA | Klucze + ssh-agent; hasło tylko w pamięci, dopóki aplikacja działa |
| 10 | Historia po podpięciu | Ekran + 10 000 linii |
| 11 | Systemy serwerów w M0 | Linux (x86_64, aarch64) i macOS — test na Macu (laptop) właściciela |

## Odpowiedzi właściciela (runda 5 — przed spec'ami M1)

| # | Temat | Decyzja |
|---|---|---|
| 1 | Podział M1 | 003 statusy agentów (najpierw), potem 004 CLI dla agentów + skill i 005 TUI |
| 2 | Źródła statusu | OSC 7501 → hooki (Claude Code) → odczyt ekranu jako ostatni fallback, oznaczony „domniemany” |
| 3 | Hooki w `run claude` | Tak: `--settings` tylko dla sesji, bez ruszania plików użytkownika |
| 4 | Raporty pomocników do agenta-rodzica | Domyślnie włączone, ochrona szkicu, ramka „raport pomocnika”; da się wyłączyć |
| 5 | Pomocnicy a rodzic | Kończą się z rodzicem; `--outlive-parent` wyłącza |
| 6 | Nazwa komendy | `divider` + alias `dv` instalowany tylko, gdy nazwa wolna (kolizja z darrenburns/dv) |
| 7 | Prefiks TUI | `Ctrl+B`, konfigurowalny, stały pasek podpowiedzi |
| 8 | Gdzie TUI | Na serwerze i z laptopa przez SSH (`divider tui --host`) |
| 9 | `run --on <host>` | W M2 |

Research M1 (hc/herdr-core, OSC 7501 rev 0.4, hooki, TUI herdr, skille, nazwa): `docs/research-m1.md`.

## Odpowiedzi właściciela (runda 6 — lokalny host)

Wymaganie: Divider działa nie tylko na serwerach, ale też na samym komputerze właściciela.

| # | Temat | Decyzja |
|---|---|---|
| 1 | „Lokalnie” na Windows | Natywny Windows **i** dystrybucje WSL jako lokalne hosty (przez `wsl.exe`, bez sshd) |
| 2 | Trwałość lokalnych sesji | Tak: lokalny daemon w tle, zamknięcie okna nie zatrzymuje agentów (bez autostartu przy logowaniu) |
| 3 | Kolejność | Spec 006 „lokalny host” zaraz po 003, przed 004 i 005 |
| 4 | Lokalny macOS/Linux | W tym samym spec'u (daemon lokalnie, klient bez SSH) |
| 5 | Desktop | „Ten komputer” jako host na górze listy; lokalne panele = trwałe sesje daemona; jednorazowe panele ConPTY usuwamy |

Konstytucja 1.1.0: zasada VII „Every Machine Is a Host”.

## Odpowiedzi właściciela (runda 7 — szczegóły lokalnego hosta)

| # | Temat | Decyzja |
|---|---|---|
| 1 | Gdzie dziś działają agenci | Nie na PC (VS Code → VPS → herdr) → kolejność wg ryzyka: lokalny Unix → WSL → natywny Windows |
| 2 | WSL po zamknięciu okna | Ukryty proces „keeper” `wsl.exe` uruchamiany przez daemona, bez zmian w `.wslconfig` |
| 3 | ConPTY na natywnym Windows | Dołączona para `conpty.dll` + `OpenConsole.exe` 1.25 (Microsoft.Windows.Console.ConPTY) |
| 4 | Windows jako host po SSH + sesje admina | W zakresie (spec 007); sesje z podwyższonymi uprawnieniami oddzielone od zwykłych |

Podział: **006** — „Ten komputer”: lokalny macOS/Linux + dystrybucje WSL + desktop (host lokalny na górze listy, koniec jednorazowych paneli ConPTY). **007** — natywny daemon Windows (lokalnie i jako host SSH). Kolejność realizacji: 003 → 006 → 004 → 005 → 007 (natywny Windows na końcu, bo właściciel nie uruchamia dziś agentów na PC, a 004/005 są najbliżej jego obecnej pracy z herdr). Research: `docs/research-local-host.md`.

Uwaga z testów: wygląd desktopu (spec 001) do przeróbki w osobnym przebiegu designu — patrz runda 8.

## Odpowiedzi właściciela (runda 8 — kierunek wizualny)

Metoda: skill `impeccable` (PRODUCT.md, 7 kierunków ze świata użytkownika, losowanie `concept-seed`, wyzwania z katalogu), research `docs/research-ui.md`, wzorce właściciela: Stencil Tern i herdr app.

| # | Temat | Decyzja |
|---|---|---|
| 1 | Pierwszy widok | Sidebar z hostami i agentami („czeka na Ciebie” na górze) + terminal ostatniego agenta |
| 2 | Ilość szkła | Po zobaczeniu szkiców: **więcej szkła i przezroczystości** niż „subtelnie”, przy zachowaniu ostrego tekstu |
| 3 | Nie chcemy | Neonów, tęczy przy wielu agentach, grubej chrome, mętnego szkła |
| 4 | Kierunek | **„Obserwatorium nocą”**: nocny granat jako cienki tint szkła, tekst jak światło gwiazd, jedyny ciepły kolor (czerwone światło) = czeka na Ciebie; stan po kształcie; jasność nazw = świeżość. Kontrakt kierunku: `.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md` |

`DESIGN.md` v0 (Pryzmat) jest zastąpiony; nowy `DESIGN.md` powstanie z gotowego wyglądu (spec 008). Kolejność realizacji: 003 ✓ → 006 → **008 redesign UI** → 004 → 005 → 007 (TUI w 005 dostaje już nową paletę).

## Odpowiedzi właściciela (runda 9 — M2, zastępstwo VS Code)

Research: `docs/research-m2.md`. Właściciel testuje M0/M1 równolegle; M2 bez czekania na jego zrzuty.

| # | Temat | Decyzja |
|---|---|---|
| 1 | Pliki ignorowane | Widoczne, przyciemnione, ładowane po rozwinięciu; poza szybkim wyszukiwaniem |
| 2 | Edytor | **Główny edytor już w M2, z LSP** (serwery języka uruchamiane przez daemon na hoście) |
| 3 | Diffy agentów | Zmiany od HEAD **oraz od razu zmiany każdej tury** (checkpointy w ukrytych refach git) |
| 4 | Porty | Auto-przekierowanie portów procesów z sesji Dividera i adresów z wyjścia; powiadomienie „Otwórz”, bez samoczynnej przeglądarki |
| 5 | Łączenie przy starcie | Tylko przypięte i ostatnio używane hosty; nigdy pytań o hasło w tle |
| 6 | Transfery | Upload przeciąganiem do okna, download „Pobierz do…”, **przeciąganie z okna do Eksploratora Windows już w M2** (łatka GPUI) |
| 7 | Aktualizacja a agenci | **Przekazanie sesji do nowego daemona bez przerywania** (Linux/macOS); na Windows nowy klient pokazuje sesje starej wersji |
| 8 | `run --on B` | Daemon na A łączy się z B po SSH własną konfiguracją i kluczami |

Podział M2 i kolejność (wspólny katalog `target`, więc po kolei): **009** protokół v2 — strumienie bajtów, priorytet Bulk, przekazanie sesji między wersjami daemona → **010** vault kluczy (runda 10) → **011** hosty (Include, `ssh -G`, przypinanie, stany), podpinanie istniejących sesji, `run --on` → **012** pliki: API plików w daemonie, eksplorator, Ctrl+P, wyszukiwanie, transfery (w tym przeciąganie na zewnątrz) → **013** edytor główny z LSP przez daemon → **014** zmiany agentów: diffy od HEAD i per tura → **015** porty.

## Odpowiedzi właściciela (runda 10 — vault kluczy)

Research: `docs/research-vault.md`. Twarde ograniczenie przyjęte do wiadomości: wartość w środowisku procesu agent może wypisać; prawdziwe ukrycie daje tylko podmiana tokenu w wychodzącym HTTPS.

| # | Temat | Decyzja |
|---|---|---|
| 1 | Domyślny tryb | **Ukryty**: agent dostaje fałszywy token, daemon podmienia go na prawdziwy w HTTPS tylko do dozwolonych domen; tryb „zmienna środowiskowa” per klucz z etykietą „agent widzi” |
| 2 | Gdzie vault | Główny na komputerze właściciela (aplikacja); opcjonalny vault na hoście odblokowywany hasłem (praca tylko z TUI) |
| 3 | Odblokowanie | **Zawsze hasło główne** (bez Windows Hello) |
| 4 | Przydział | **Ręcznie**: właściciel wybiera klucze dla każdej sesji |
| 5 | Pomocnicy | Dziedziczą tylko klucze ukryte i tylko z tego samego projektu |
| 6 | Projekt | **Folder repozytorium na danym hoście** |
| 7 | Serwer zespołowy (później) | Szyfrowanie end-to-end; format v1 od razu pod odbiorców age/X25519 |
| 8 | Import | Pliki `.env` |

Zmienia zasadę spec'u 002 „nic z poświadczeń na dysku klienta”: zaszyfrowany vault na komputerze właściciela jest świadomym wyjątkiem.

## Odpowiedzi właściciela (runda 11 — zrzuty, limity, issue, historia, aktualizacje)

Research: `docs/research-extras.md`.

| # | Temat | Decyzja |
|---|---|---|
| 1 | Zrzuty: klawisze | Ctrl+V / Alt+V z obrazkiem w schowku przechwytywane (tekst bez zmian), wyłączalne; plus Ctrl+Shift+V, prawy klik, przeciągnięcie pliku. Plik trafia na host (`~/.divider/paste/`, poza repo), agent dostaje ścieżkę. TUI: `divider paste` uruchamiane na PC |
| 2 | Zrzuty: retencja | 24 h oraz 1 h po końcu sesji, max 512 MB na host |
| 3 | Limity: koszt | **Zawsze pokazuj też dolary** (przy subskrypcji oznaczone jako szacunek wg cennika API) |
| 4 | Limity: linia statusu Claude | Divider wpina się przed linią statusu właściciela i ją zachowuje (wyłączalne); nigdy nieoficjalny endpoint Anthropic |
| 5 | Limity: alerty | **Bez alertów**, tylko licznik |
| 6 | Zadanie z issue: tracker | Jira, potem GitHub (`gh`), Linear później |
| 7 | Zadanie z issue: odpisywanie | **Automatycznie** (komentarz / przejście statusu po skończeniu pracy agenta) |
| 8 | Historia | Tekst sesji Dividera (30 dni / 2 GB, „nie zapisuj” per sesja) + transkrypty Claude/Codex/omp; indeks tylko na hoście |
| 9 | Aktualizacje: źródło | **Na razie z folderu / ręcznie**; format feedu od razu docelowy (manifest podpisany ed25519), serwer HTTPS później |
| 10 | Aktualizacje: instalacja | Pobieranie w tle, pytanie o restart, bez wymuszania; kanały stable + preview |
| 11 | Podpis kodu | Na razie tylko nasz podpis ed25519; certyfikat Windows/Apple przy udostępnieniu innym |

Kolejność spec'ów po 011: **012** wklejanie zrzutów → **013** automatyczne aktualizacje → **014** licznik limitów → **015** pliki (API, eksplorator, Ctrl+P, transfery) → **016** edytor z LSP → **017** zmiany agentów (diffy, checkpointy tur) → **018** porty → **019** wyszukiwanie w historii → **020** zadanie z issue + worktree na zadanie (ADR-008). Ta numeracja zastępuje podział z rundy 9 dla spec'ów od 012 w górę.

**Tempo (2026-12-04, decyzja właściciela):** wydania (`scripts/release.sh`, odświeżenie `artifacts/`) i długie testy (100 cykli SSH/lokalnie, 20 instalacji, łańcuch przekazań) tylko po spec'ach 016 i 020 albo na prośbę. Każdy spec nadal kończy się czystym `fmt`, clippy (Linux + Windows) i pełnym `cargo test`.

## Odpowiedzi właściciela (runda 12 — zarządzanie oknem, spec 021)

Stan przed: jedno okno z własnym paskiem tytułu (gpui-kit), zawsze 1440×900 na środku, bez pamięci rozmiaru i pozycji. Właścicielowi przeszkadza wszystko z listy: brak pamięci, za duże / poza ekranem (DPI, laptop), pasek tytułu (przeciąganie, przyciski, dwuklik), brak przyciągania Windows, kilka monitorów, tylko jedno okno.

| # | Temat | Decyzja |
|---|---|---|
| 1 | Start | Przywróć stan z zamknięcia (rozmiar, pozycja, monitor, maksymalizacja); gdy monitora brak, okno na głównym, zawsze w granicach ekranu |
| 2 | Wiele okien | Nowe okno (Ctrl+Shift+N), każde pamięta swój układ; **wyciąganie** kart (tab z panelami) i pojedynczych kart (edytor, diff, eksplorator) do osobnego okna i z powrotem do innego okna |
| 3 | Pasek tytułu | Własny, zintegrowany (jak Windows Terminal), z natywnym zachowaniem Windows: przyciąganie, dwuklik, Alt+Spacja, układy przyciągania |
| 4 | Zamknięcie | X zamyka aplikację; sesje i agenci żyją w daemonie (bez zasobnika, bez autostartu) |
| 5 | Quake | Cały workspace Dividera jako okno wysuwane z góry ekranu, globalny skrót **Ctrl+`** |
| 6 | Dodatki | F11 pełny ekran; tryb skupienia (ukrywa pasek boczny i linię statusu); bez „zawsze na wierzchu” |
| 7 | Kolejność | Najpierw 020 i wydanie; spec 021 pisany równolegle, implementacja zaraz po wydaniu |

Doprecyzowanie po dokumentacji 021 (decyzje właściciela): × zamyka tylko swoje okno, ostatnie kończy aplikację; wyciągnąć można pojedynczą kartę albo całą kartę z podziałami; okno quake nie chowa się samo po utracie fokusu; Ctrl+` oddawany tylko VS Code; pliki edytora otwierają się ponownie po restarcie (świeża treść z hosta, bez niezapisanych zmian; zmienia ADR-029); Alt+Spacja otwiera systemowe menu okna (nie trafia do terminala).

## Odpowiedzi właściciela (runda 13 — panele i podgląd plików)

Po pierwszym uruchomieniu 225 na Windows 10: nie da się zamknąć panelu ani karty (panel ma tylko Ctrl+Shift+W, który w terminalu trafia do programu), brak zmiany rozmiaru, brak podglądu zdjęć i filmów.

| # | Temat | Decyzja |
|---|---|---|
| 1 | Kiedy | **Panele teraz, przed wydaniem po 020** (poprawka bez pełnego Spec Kit, jeden moduł desktopu); podgląd plików jako spec **022** zaraz po wydaniu; okna (runda 12) w 021 |
| 2 | Zamykanie | × w nagłówku panelu i na karcie, środkowy klik na karcie, Ctrl+Shift+W działa też z fokusem w terminalu |
| 3 | Rozmiar | Myszą: granica podświetla się po najechaniu (akcent, kursor ↔, obszar ok. 6 px), dwuklik wyrównuje; klawiatura: Alt+Shift+strzałki (jak Windows Terminal) |
| 4 | Powiększenie | Ctrl+Shift+Enter, dwuklik na nagłówku panelu, ikona w nagłówku |
| 5 | Przenoszenie | Przeciąganie nagłówka z podglądem strefy (lewo/prawo/góra/dół/środek jako karta); Ctrl+Alt+strzałki zamienia z sąsiadem |
| 6 | Pasek boczny i eksplorator | Zmiana szerokości i zwijanie |
| 7 | Podgląd plików (022) | Zdjęcia (png, jpg, gif z animacją, webp, svg, ico; przybliżanie, rozmiar w px), filmy, dźwięk, PDF, Markdown obok edytora, HTML **z przełącznikiem strona / kod**, CSV jako tabela |
| 8 | Filmy | Karta z klatką podglądu i informacjami (czas, rozdzielczość, kodek) + „Odtwórz”: pobranie w tle i systemowy odtwarzacz; bez odtwarzacza w GPUI |

Doprecyzowanie po dokumentacji 022 (decyzje właściciela): HTML „Strona” = uproszczony widok w Dividerze, a „Otwórz w przeglądarce” uruchamia mały serwer statyczny na hoście (tylko 127.0.0.1, katalog pliku) i przekierowany port ze spec'u 018 — działają CSS, JS i względne ścieżki; obrazki z internetu w podglądzie Markdown wczytują się zawsze; „Odtwórz” do 4 GiB, z pytaniem powyżej 500 MB.

## Odpowiedzi właściciela (runda 14 — GitHub, wydania, aktualizacje; spec 023)

Repozytorium publiczne: `https://github.com/OpenWave-AppWave/Divider` (Apache-2.0, README po angielsku). Zmienia zasadę „repo tylko lokalnie”: `main` jest wypychany na GitHub.

| # | Temat | Decyzja |
|---|---|---|
| 1 | Widoczność | Publiczne — aktualizacje i instalacja bez logowania |
| 2 | Źródło aktualizacji | **GitHub Releases**: każde wydanie = release z zipami, binarkami i podpisanym `manifest.json`; preview = pre-release, stable = release; folder zostaje jako opcja |
| 3 | Kto buduje | **GitHub Actions** po tagu `v*`: natywne buildy Windows, macOS, Linux; klucz podpisu minisign w GitHub Secrets |
| 4 | Sprawdzanie | Przy starcie i co 6 h, pobieranie w tle, pytanie o restart (jak w 013) |
| 5 | Instalacja | Zip w Releases + `irm …/install.ps1 \| iex` (Windows, `%LOCALAPPDATA%\Divider`, skrót w menu Start) + `curl …/install.sh \| sh` (CLI/TUI Linux i macOS); bez winget i MSI |
| 6 | Daemony | Bez zmian: aplikacja przesyła swoją wersję daemona przez SSH |

---

## ADR-001 — Serwer jest właścicielem workspace'u
Na każdym hoście działa `dividerd`: PTY, procesy agentów, pliki, git, worktree, LSP, porty, stan sesji. Klienci (desktop, TUI, `dv`) są cienkimi widokami jednego protokołu. Rozłączenie klienta niczego nie zabija. Ten sam model co VS Code Server, Zed remote i T3 Code.

## ADR-002 — Transport: systemowy OpenSSH, zero otwartych portów
- Klient woła systemowe `ssh` (pełne `~/.ssh/config`, ssh-agent, ProxyJump, 2FA). **Jeden długo żyjący proces `ssh` na host** niesie cały zmultipleksowany protokół (terminale, pliki, port forwarding). Nie polegamy na `ControlMaster` — Win32-OpenSSH go nie obsługuje (PowerShell/Win32-OpenSSH#1328; ten sam błąd wywraca Hermes i XPipe na Windows), a jedno połączenie oznacza też jedno pytanie o hasło/2FA (por. opencode#51182: 4 prompty).
- Bootstrap na tym samym połączeniu (bez scp, bo bez ControlMaster): `ssh -T host sh -s` ze skryptem na stdin → skrypt zgłasza `uname -sm` i zainstalowaną wersję/sha → klient w razie potrzeby wysyła binarkę strumieniem → `sha256` + `mv` atomowo do `~/.divider/bin/<wersja>-<sha>/` → `exec divider proxy --stdio`. Proxy łączy stdio z unix socketem daemona.
- Daemon: double fork + `setsid`, ignoruje SIGHUP, `flock` na `~/.divider/run/daemon.lock`, socket `~/.divider/run/d.sock` (nie w `$XDG_RUNTIME_DIR` — logind czyści go przy wylogowaniu). `systemd-run --user` tylko gdy linger jest włączony (bez lingera user manager ginie ~10 s po ostatniej sesji). Gdy `KillUserProcesses=yes` i brak lingera — pytamy o `loginctl enable-linger`.
- Windows: `ssh.exe` z rurami stdio; hasło/2FA/klucz hosta przez `SSH_ASKPASS` + `SSH_ASKPASS_REQUIRE=force` wskazujące na Dividera (wzorzec Zed). Keepalive: `ServerAliveInterval=15` + ping aplikacyjny.
- Sesja SSH umiera → umiera tylko proxy, daemon i agenci żyją dalej.
- Port forwarding idzie przez nasz protokół (daemon łączy się z `localhost:<port>` na serwerze, klient nasłuchuje lokalnie), a nie przez `ssh -L`, więc nie wymaga nowych połączeń SSH.

## ADR-003 — Protokół
- Ramki binarne z prefiksem długości: `u32 len | u8 kind | u32 channel | payload`; rodzaje: kontrola (JSON-RPC 2.0), wyjście PTY (`u64 seq` + bajty), wejście, ack/kredyt, ping. Schemat w crate `divider-proto` (Rust jako źródło prawdy, generowane `.d.ts` dla pluginów).
- Wyjście PTY numerowane (`seq` = licznik bajtów) + bufor pierścieniowy; po zerwaniu klient podaje ostatni `seq` i dostaje brakujące bajty albo — gdy wypadły z bufora — snapshot ekranu z emulatora, oznaczony `seq`. Czytnik PTY nigdy nie czeka na klienta (okno kredytu na subskrybenta).
- Skalowanie na wiele agentów: klient subskrybuje pełny output tylko widocznych terminali; reszta wysyła wyłącznie status (OSC 7501) i metadane. Stan ekranu po reattach odtwarza serwerowy `libghostty-vt`, nie replay całego logu.
- Wersjonowanie: klient przynosi pasującą wersję daemona; daemon z nowszą wersją przejmuje PTY starego (przekazanie fd przez `SCM_RIGHTS`), więc aktualizacja nie zabija agentów. Do zrobienia w późniejszym milestone, ale protokół musi to od początku przewidywać.

## ADR-004 — GUI: GPUI + GPUI Kit (natywny Rust) — zaakceptowane
Porównanie pod kątem „najlżejsze i najlepsze”:

| | GPUI + GPUI Kit | Tauri 2 (wry) | Tauri 3 + CEF | Electron |
|---|---|---|---|---|
| Rendering | natywny GPU (jak Zed), cel 120 Hz | systemowy webview; Linux = WebKitGTK (limit 60 fps na GTK3, problemy z NVIDIA/WebGL) | spójny Chromium | spójny Chromium |
| Rozmiar / RAM | ~13 MiB binarki bez runtime'u JS, ~26 MiB / 81 MiB RSS z QuickJS (pomiary GPUI Kit, M3) | mały | duży (własny Chromium), wersja alpha | duży, ~150 MB+ RAM |
| Język | Rust — ten sam co daemon i TUI | Rust + TS | Rust + TS | TS |
| Gotowe klocki | dock layout, virtual lists, edytor kodu (tree-sitter, diagnostyka, completion, 200k linii), markdown, wtyczki JS (`gpui-shell`) | cały ekosystem web (Monaco, xterm.js) | j.w. | j.w. |
| Ryzyko | API GPUI się zmienia (przypięty `gpui-pre`); widok terminala trzeba napisać samemu; `gpui-shell` w stadium M0; agenci słabiej znają GPUI niż React | jakość na Linuksie | alpha | waga |

**Decyzja:** GPUI + GPUI Kit. Jest najlżejsze, najszybsze i daje jeden język (Rust) w daemonie, TUI i desktopie, z współdzielonym crate'em klienta. Web/mobile klient nie jest wymagany (pkt 3), więc tracimy mało.
**Bramka (spike M0):** widok terminala w GPUI renderujący komórki z `libghostty-vt`; test throughputu (`cat` dużego pliku, TUI Claude Code/OMP, 20 jednoczesnych paneli) **najpierw na Windows** (główny system właściciela), potem Linux (X11 + Wayland) i macOS. Jeśli spike nie przejdzie → fallback Tauri 3 + CEF z ghostty-web.

## ADR-005 — TUI na VPS
`divider tui` (ratatui) łączy się lokalnie z daemonem przez unix socket. Uproszczona wersja GUI w stylu herdr: sidebar z serwerami/workspace'ami/agentami i ich statusem, zakładki i splity terminali, inbox, prosty podgląd plików i diffów, mysz + skróty z prefiksem. Ten sam `divider-client` co desktop. Działa także jako klient zdalny (`divider tui --host vps`).

## ADR-006 — Agenci: dwa tryby, Divider nie jest harnessem
- **Terminal:** dowolne CLI (Claude Code, Codex, OMP, opencode, Gemini, Cursor, Amp…) w prawdziwym PTY. Kolejność źródeł statusu: OSC 7501 → hooki agenta (Claude Code hooks, Codex notify) → heurystyki w plikach TOML (manifesty per agent, aktualizowalne bez release'u).
- **Strukturalny:** ACP (Claude przez adapter, Codex, Gemini, OMP), `codex app-server`, `omp --mode rpc-ui`. Natywne karty narzędzi, diff przed zapisem, prompty uprawnień (domyślnie auto-allow, pkt 14), wątki, koszty.
- **Providerzy (pkt 8):** Divider nie proxuje tokenów. Logowania (`claude login`, `codex login`, `omp /login`) robi agent na serwerze; Divider daje UI do tego, sejf zmiennych środowiskowych/kluczy per host i profile agentów (komenda, model, flagi, env). Modele lokalne i API przez OMP/opencode (`models.yml`). Ryzyko ToS subskrypcji omijamy, bo zawsze uruchamiamy oficjalne CLI.
- Resume po reboocie: profil agenta zawiera komendę resume (`claude --resume <id>`, `codex resume`, `omp --resume`); daemon zapisuje layout i ID sesji.

## ADR-007 — Customizacja i pluginy: TypeScript + pliki konfiguracyjne
- **Konfiguracja deklaratywna:** `~/.config/divider/` (`settings.toml`, `keys.toml`, `themes/`, `layouts/`, `agents/*.toml`) + `AGENTS.md`, który opisuje agentowi, co i jak może zmieniać (wzorzec herdr-app). Projektowo: `.divider/` w repo (setup script worktree, porty, agenci).
- **Pluginy: TypeScript** (kompilowany do JS):
  - GUI: panele i widoki przez `gpui-shell` (QuickJS, capabilities domyślnie puste, hot reload, generowane `.d.ts`).
  - Daemon: hooki i automatyzacje (np. „po zakończeniu agenta odpal review”) w osadzonym QuickJS (`rquickjs`) z tym samym modelem capabilities.
  - Dlaczego TS: agenci piszą go najlepiej, typy z `divider-proto` dają autouzupełnianie i walidację, jeden język pluginów po obu stronach. Lua odrzucona (gorsza biegłość modeli, druga konwencja). WASM ewentualnie później dla ciężkich pluginów w dowolnym języku.

## ADR-008 — Git i praca równoległa
Worktree na zadanie (+ `.divider/setup.sh`), checkpointy jako ukryte git refs (`refs/divider/checkpoints/*`, bez commitów na gałęzi użytkownika), diff review per tura i per zadanie, commit/push/PR (`gh`/API), pętla CI i review comments → agent-autor, review drugim modelem (osobny agent na diffie), kanban zadań (Todo / Working / Needs you / Review / Done) na bazie stanów OSC 7501.

## ADR-009 — Współpraca
Wiele klientów może jednocześnie podłączyć się do tego samego daemona i sesji (dostęp = dostęp SSH do hosta). Później: link tylko do odczytu lub do odczytu i zapisu przez relay z szyfrowaniem E2E (wzorzec `/collab` z OMP).

## ADR-010 — Licencja i repo
Licencja: **Apache-2.0** (zatwierdzone; ochrona patentowa, zgodna z ekosystemem herdr/GPUI Kit, przyjazna forkom). Monorepo Cargo workspace (docelowo; crate'y powstają dopiero, gdy feature ich potrzebuje):

```
crates/
  divider-proto     # typy protokołu, JSON-RPC, generowanie .d.ts
  divider-vt        # bindingi libghostty-vt
  divider-core      # dividerd: sesje, PTY, fs, git, agenci, porty, LSP proxy
  divider-client    # połączenia, SSH bootstrap, reconnect, stan wielu hostów
  divider-cli       # binarka `divider` (daemon | proxy | tui | dv-komendy), statyczna musl
  divider-tui       # ratatui
  divider-desktop   # GPUI Kit
plugins/            # przykładowe pluginy TS
docs/
```
Dwa artefakty: `divider` (headless, na serwery, również CLI/TUI) i `Divider` (desktop).

## ADR-011 — Workflow: Spec Kit + Ponytail
- **Spec Kit 1.4.5** (`specify init --integration claude`, dodatkowo integracja `omp`; rozszerzenia `git` — gałęzie `NNN-slug`, Conventional Commits — i `agent-context` — sekcja w `AGENTS.md`).
- **Duży feature** (nowa funkcja, zmiana protokołu, nowy crate/moduł, nowa zależność, > ~1 dzień) → pełny flow: specify → clarify → plan → tasks → analyze → implement. **Mała zmiana** → po prostu zmiana.
- **Przed każdym kodowaniem:** research → szukanie skilli i paczek → co najmniej 3 pytania do właściciela.
- **Ponytail 5** (MIT) zainstalowany jako skille projektu; jego reguły są wpisane w konstytucję (zasada III) i `AGENTS.md`, więc działają też w agentach bez pluginu.
- Źródło prawdy: `.specify/memory/constitution.md` (v1.0.0). `AGENTS.md` = przewodnik runtime, `CLAUDE.md` importuje `AGENTS.md`.

## ADR-012 — Skille i paczki
Inwentarz i uzasadnienia: `docs/stack.md`. Skille są przypięte w `skills-lock.json` i commitowane w `.claude/skills`, żeby forki dostały to samo środowisko.

## ADR-013 — Glass design „Pryzmat”
System wizualny: `DESIGN.md` (paleta Pryzmat, Acrylic na Windows 11, ciemny/jasny według systemu, przezroczyste tło TUI). Ustalenia techniczne z researchu (2026-11-30):
- **GPUI ma tylko szkło na poziomie okna** (`WindowBackgroundAppearance`): macOS — `NSVisualEffectView`; Windows 11 — `MicaBackdrop`/`MicaAltBackdrop` działają przez oficjalne `DWMWA_SYSTEMBACKDROP_TYPE`, ale `Blurred` (Acrylic, prawdziwie przezroczyste) **znika po pierwszej klatce** — GPUI używa starego `SetWindowCompositionAttribute` (zed#67282, otwarte; poprawka ~10 linii: `DWMSBT_TRANSIENTWINDOW = 3`).
- **Łatka Acrylic:** trzymamy ją lokalnie (`[patch.crates-io]` na zvendorowaną kopię crate'a GPUI z backendem Windows), bez PR do Zeda. Dokładny crate i sposób vendoringu ustala spec 001.
- **Linux:** Wayland blur szedł przez protokół KDE, usunięty w Plasma 6.7; nowy `ext-background-effect-v1` czeka w PR-ach Zed (#59842, #53746). X11 — zależnie od kompozytora. Potrzebny fallback bez blur.
- **Brak backdrop blur per element** (GPUI renderuje w jednym przebiegu; jest tylko eksperymentalny fork BumpyClock/gpui). Wniosek: jedna tafla szkła (blur okna), a panele to półprzezroczyste, tonowane warstwy nad nią + krawędzie, poświata, cień. Zero renderowania offscreen, więc też lekko (zasada VI).
- **Czytelność:** panele terminala i edytora mają wyższe krycie (konfigurowalne), bo tekst na szkle traci kontrast; minimum WCAG AA dla tekstu.
- **TUI/CLI:** terminal nie potrafi sam rozmywać. Szkło w TUI = przezroczyste tło (nie malujemy tła, więc działa blur/akryl terminala: Windows Terminal, Ghostty, WezTerm) + truecolor z paletą Divider + zaokrąglone ramki; dostarczamy gotowe motywy dla tych terminali. Fallback 256 kolorów.

## ADR-014 — Status agentów należy do daemona (spec 003)
`dividerd` sam skanuje wyjście każdej sesji: odpowiada na sondę OSC 7501 (przed DA1, niezależnie od liczby klientów) i usuwa ją ze strumienia widzianego przez klientów (`seq` liczy strumień bez sond), trzyma rekordy OSC 7501 (rev 0.4), łączy je z hookami Claude Code (`--settings` tylko dla sesji: wrapper `claude` na `PATH`, eksportowana funkcja basha, wstrzyknięcie argv) i z regułami ekranu TOML (oznaczone „domniemany”). Wygrywa najświeższe źródło. Klienci dostają status w `session.list` i przez `status.subscribe` (snapshot, potem zmiany). Zmiana protokołu addytywna, wersja zostaje 1. Szczegóły: `specs/003-agent-status/`.

## ADR-015 — Ten komputer jako host: jeden transport komendy (spec 006)
Każdy host osiąga się tak samo: klient uruchamia proces potomny, którego stdio to `sh -s`, wysyła `bootstrap.sh`, a po `DIVIDER1 PROXY` mówi protokołem ramek. Trzy komendy: `ssh … host sh -s` (bez zmian), `sh -s` lokalnie (macOS/Linux) i `wsl.exe --distribution <D> --cd ~ --exec sh -s` (WSL). Lokalny host dostaje więc instalację dokładnej wersji, instancję per wersja, blokadę i raport utraconych sesji ze spec 002 bez nowego kodu po stronie hosta. Adresy: `local`, `wsl:<nazwa>`, nazwy SSH (`ssh:<nazwa>` wymusza SSH); `Client::connect` rozpoznaje je sam. Lokalnie uruchomiony daemon dostaje własny `systemd-run --user --scope`, gdy menedżer użytkownika jest osiągalny, i nie dziedziczy zmiennych terminala, który go uruchomił. WSL: binarka kopiowana przez `/mnt` (`wslpath -u`, sprawdzana sha256), inaczej strumień; dystrybucję trzyma przy życiu ukryty `wsl.exe … divider keep` (flagi breakaway nadaje klient Windows, o czasie życia decyduje proces w dystrybucji: działa, dopóki są uruchomione sesje + 30 s), bez zmian w `.wslconfig`. CLI: host opcjonalny, w sesji domyślnie jej daemon (`DIVIDER_SOCKET`). Desktop: „Ten komputer” na górze listy; na macOS/Linux lokalne panele to sesje daemona, na Windows panel PowerShell zostaje (oznaczony jako nietrwały) do spec 007. Szczegóły: `specs/006-local-host/`.

## ADR-016 — Wygląd „Obserwatorium” zastępuje paletę Pryzmat (spec 008)
Kierunek z rundy 8 zbudowany w desktopie: nocny granat jako cienki tint na Acrylicu (pasek tytułu 18 %, sidebar 30 %, terminal 85 % z suwakiem 70–100 %, nakładki 97 %), tekst jak światło gwiazd, jedyny ciepły kolor (czerwone światło) = „czeka na Ciebie”, stan po kształcie (romb, łuk śledzący, ✓, ×, pierścień, pierścień przerywany), jasność nazw = świeżość. Tokeny z zatwierdzonych makiet, opisane w OKLCH; kontrast każdego tekstu na każdej powierzchni testowany na hoście w najgorszym przypadku (materiał systemowy na białej i czarnej tapecie). Osobna paleta ANSI-16 dla terminali (nie dzieli kolorów ze statusem) + minimalny kontrast komórek 3:1. Fonty: Geist i Geist Mono (OFL), wbudowane. Sidebar grupuje sesje obserwowanych hostów (spec 003 `status.subscribe`) bez automatycznego łączenia z każdym hostem z `~/.ssh/config`. Odznaka na pasku zadań = tytuł okna z liczbą. Weryfikacja: tryb `--demo` i zrzuty właściciela (serwer nie renderuje GPUI). ADR-013 nadal obowiązuje w części technicznej (jedna tafla szkła, łatka Acrylic, przezroczyste tło TUI); jego paleta jest zastąpiona. Szczegóły: `DESIGN.md`, `specs/008-ui-observatory/`.

## ADR-017 — CLI dla agentów (spec 004)
`divider` (alias `dv`, tylko gdy nazwa wolna; oba pierwsze w PATH każdej sesji, dowiązania w `~/.local/bin` tylko gdy ten katalog już jest w PATH) to powierzchnia, której używają i właściciel, i agenci: `run` (pierwszy plan z kodem wyjścia, 124 po `--timeout`; `--bg` zwraca adres; `--task` doręcza pierwsze zadanie dokładnie raz, gdy agent jest gotowy), `send` (jedno wklejenie + Enter, odmowa przy `blocked` bez `--force` — kod 9, czeka do 60 s na szkic właściciela), `keys`/`interrupt`, `wait` (wraca przy zatrzymaniu, wyjściu lub zadanym tekście; kody 0/9/10/11/124), `read` (czysty tekst, flaga niepełnej historii). Sesja uruchomiona z wnętrza innej jest jej pomocnikiem i kończy się z rodzicem (chyba że `--outlive-parent`); raport `<divider from="…">…</divider>` trafia do wejścia rodzica tylko, gdy jest bezczynnym agentem (nigdy do powłoki), wyłączalny `--no-report`/ustawieniem. `DIVIDER_SESSION` to adres sesji i znacznik „działa pod Dividerem”. `divider --skill` (< 8 KB, każda komenda sprawdzana testem; tekst w `divider-proto`); w sesjach Claude Code dostaje skill tylko dla sesji (`--plugin-dir`), trwale przez `divider skill install`. Wyjście JSON, gdy stdout nie jest terminalem (poza `read` i `run` na pierwszym planie, które zostają tekstem dla czytelności agentów). Przy okazji: skaner statusów (spec 003) przyspieszony do ~3,4 % kosztu emulatora (cel < 5 %).

## ADR-018 — TUI (spec 005)
`divider tui [--host HOST]` to moduł `divider-cli` (jedna binarka na serwerach), nie osobny crate. Ratatui 0.30 + crossterm; w każdym *widocznym* panelu kliencki `ghostty-vt` zasilany zdarzeniami attach (ten sam silnik co daemon i desktop), klawisze/mysz/wklejanie kodowane enkoderami libghostty według trybów programu; tło nigdy nie malowane. Przestrzenie per projekt z `SessionInfo.project` (korzeń repo liczony przez daemona), zakładki ze splitami, sidebar ze znakami statusu, goto/inbox, prefiks Ctrl+B (konfigurowalny) i zawsze widoczny pasek podpowiedzi. Układ zapisywany na hoście przez addytywne `layout.get`/`layout.set` (nieprzezroczysty JSON per klucz w `~/.divider/state/`), więc wraca z każdej maszyny. Kopiowanie przez OSC 52. Schematy kolorów terminali w `assets/themes/` generowane z `palette.rs`. Wszystkie komendy przyjmują `--host` (forma pozycyjna zostaje). Szczegóły: `specs/005-server-tui/`.

## ADR-019 — Natywny host Windows (spec 007)
`dividerd` i `divider proxy` działają natywnie na Windows 11 (x64, arm64) z tym samym protokołem, instancją per wersja i blokadą (`File::try_lock`). Każda różnica platform ma jedno miejsce w `divider-core`: `ipc` (endpoint: na Windows named pipe `\\.\pipe\divider-<SID>-<instancja>[-admin]` z jawnym SDDL — tylko użytkownik i SYSTEM, `first_pipe_instance`, odrzucanie zdalnych klientów; klient sprawdza, że serwer potoku to ten sam użytkownik i ten sam poziom uprawnień), `daemon` (odpięcie: double fork na Unix; na Windows ponowne uruchomienie z `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`, bez dziedziczenia uchwytów stdio), `session::terminator` (drzewo procesów: `killpg` albo job object z kill-on-close), `status::fg` i `conpty`. Dołączamy ConPTY **1.25.261109001** (`conpty.dll` + `OpenConsole.exe`, MIT), sprawdzane SHA-256 obok binarki — brak lub uszkodzenie = odmowa startu sesji zamiast cichego powrotu do `conhost.exe`; pliki nie są w gicie (`scripts/conpty.sh` pobiera przypiętą paczkę). Daemon z uprawnieniami administratora to osobna instancja (własny potok z etykietą High integrity, katalog run, log); niepodniesiony klient go nie widzi, podniesiony widzi host „This computer (administrator)”. `local` na Windows instaluje paczkę (binarka + ConPTY) natywnie w `%USERPROFILE%\.divider\bin\<wersja>-<sha16>\` i uruchamia jej `proxy --stdio`. Host SSH z Windows: klient próbuje `sh -s`, a gdy zdalna powłoka nie umie go uruchomić (cmd/PowerShell, albo Git Bash zgłasza MINGW), ten sam protokół idzie przez `powershell … -EncodedCommand` (działa z cmd i PowerShell jako domyślną powłoką Win32-OpenSSH); paczka leci jednym SEND z polem `files`. Jednorazowy panel PowerShell w desktopie i cały lokalny stos pty usunięte. Hooki Claude Code na Windows: argv (`claude.exe`), eksportowana funkcja basha (Git Bash) i sesyjna funkcja PowerShell. Protokół: addytywne `HelloResult.elevated`, wersja 1. Szczegóły i decyzje podjęte pod nieobecność właściciela: `specs/007-windows-host/research.md`.

## ADR-020 — Protokół v2 i przekazanie sesji między wersjami daemona (spec 009)
- **Protokół v2** (`PROTOCOL_VERSION = 2`, `MIN_PROTOCOL = 1`): `hello` wymienia `capabilities` (używane tylko wspólne; nieznane ignorowane) i zwraca `lineage`. Daemon obsługuje klientów protokołu 1 bez zmian (nigdy nie wysyła im ramek ≥ 8); nowy klient wobec daemona v1 powtarza `hello` z protokołem 1. Nowa funkcja = nowa nazwa capability; podbicie wersji tylko, gdy capability nie wystarcza.
- **Strumienie bajtów** (capability `streams`): ramki 8 StreamOpen / 9 StreamData (≤ 64 KiB) / 10 StreamCredit / 11 StreamClose (END, CANCEL, ERROR, REFUSED), okno kredytu na strumień 256 KiB–1 MiB, nowy najniższy priorytet `Bulk` pod wyjściem terminali w tle, anulowanie z obu stron, zerwane połączenie anuluje wszystko. Spec 009 nie dodaje produkcyjnych rodzajów strumieni (pierwszy: `paste.put` w 012 — podzbiór uploadu z 015; potem 015 pliki, 018 porty).
- **Przekazanie (Linux/macOS)**: zamiast `SCM_RIGHTS` z ADR-003 stary proces daemona robi `execve` nowej, zainstalowanej wersji (`daemon --resume <fd>`). Programy pozostają jego dziećmi (kody wyjścia, `waitpid`, grupy procesów bez zmian); mastery PTY, gniazda i blokady przechodzą przez dziedziczenie, stan sesji (snapshot emulatora, bufor ring, statusy, drzewo pomocników) przez anonimowy plik w pamięci (`memfd`/`shm_open`). Przed `exec` nowa wersja sprawdza stan w procesie potomnym (`--check-handover`); błąd do tej chwili = stary daemon działa dalej. Wyzwala proxy nowej wersji pod blokadą `run/start.lock`, gdy jego daemon nie działa, a działający nie jest nowszy (semver; równe wersje dozwolone). Nowy daemon obsługuje też stare endpointy i trzyma ich blokady, więc stare CLI/hooki w sesjach i stare klienty trafiają do niego; klienci rozpoznają te same sesje po `lineage`. Czekające `send`/`wait` dostają kod `HANDOVER` i biblioteka klienta ponawia je po połączeniu.
- **Windows i daemony bez przekazania** (pre-009, odmowa, nowszy): daemon pokazuje sesje innych działających daemonów tego samego użytkownika i poziomu uprawnień przez własny protokół (relay; `SessionInfo.instance`, własne id, przekazywanie attach/wejścia/ack/statusów i RPC); nowe sesje zawsze lokalnie. Szczegóły: `specs/009-protocol-v2-handover/`.

## ADR-021 — Sejf kluczy i ukryte klucze w sesjach (spec 010)
- **Sejf po stronie klienta** (wyjątek od spec 002 / konstytucji I zaakceptowany przez właściciela w rundzie 10): plik `vault.json` (`~/.config/divider`, `%APPDATA%\Divider`) z tożsamością age X25519 zaszyfrowaną hasłem (scrypt 2^18) i jednym blobem age na projekt; otwierają go tylko programy klienckie (desktop, CLI, TUI), nigdy daemon. Na serwerze bez desktopu „sejf hosta” to ten sam plik po stronie serwera (`divider vault …`). Hasło tylko z terminala (bez flagi, zmiennej, stdin).
- **Klucz odzyskiwania** = tożsamość age w formie Bech32 (`AGE-SECRET-KEY-1…`, suma kontrolna), pokazywana w grupach po 6, potwierdzana trzema losowymi grupami; odzyskanie = klucz + plik (lub kopia) → nowe hasło. Wymiana re-szyfruje wszystkie projekty; starsze kopie otwiera stary klucz.
- **Tryb ukryty**: sesja dostaje placeholder; daemon uruchamia dla sesji proxy CONNECT na 127.0.0.1, terminuje TLS tylko dla dozwolonych domen klucza (liść z CA daemona trzymanego w pamięci, ważnego 10 lat), wstawia prawdziwą wartość w nagłówki HTTPS, odmawia (403 `x-divider-refused`) przy złej domenie/metodzie/nagłówku, czyści echo z odpowiedzi; reszta ruchu to ślepy tunel. Upstream weryfikowany korzeniami hosta, nigdy CA Dividera. Tryb env: wartość w środowisku, zawsze z etykietą „agent can read this”.
- **Granty** to kopie z chwili startu sesji (`session.create` `grants`, capability `vault`), dziedziczone przez pomocników z tego samego projektu, odwoływalne (`vault.revoke`), z dziennikami audytu bez wartości po obu stronach; przechodzą przekazanie 009 przez plik w pamięci (odmowa przekazania wersji bez `vault`, gdy granty żyją).
- **Uczciwe granice**: tylko nagłówki HTTPS, HTTP/1.1; narzędzia ignorujące proxy, przypinające certyfikaty lub gRPC nie uwierzytelnią się (klucz nie wycieka); Divider nie chroni przed innymi programami tego samego użytkownika. Szczegóły: `specs/010-key-vault/`.

## ADR-022 — Hosty, podpinanie sesji i pomocnicy na innych hostach (spec 011)
Lista hostów: „Ten komputer”, dystrybucje WSL i aliasy z `~/.ssh/config` czytane własnym małym parserem (`Include` z globami, `~`, `${VAR}`, ścieżki względem `~/.ssh`, głębokość 16, cykle pomijane; wzorce i `Match` nie są hostami), cel efektywny (`user@host:port via jump`) z `ssh -G` (3 s, w tle; nie uruchamiany, gdy konfiguracja używa `Match exec`). Każda porażka połączenia przechodzi przez jeden klasyfikator w `divider-client` (offline / trzeba się zalogować / błąd, z jedną komendą naprawczą), a każde połączenie ma politykę pytań: CLI `Always`, akcje właściciela w desktopie i TUI `Initial` (pyta tylko pierwsza próba), tło `Never` (tylko hasło zapamiętane w pamięci, inaczej stan „trzeba się zalogować” i koniec ponowień), daemony `Unattended` (`BatchMode=yes`, bez askpass, bez przekazanego agenta SSH). Ponowienia: 250 ms, potem od 1 s podwajane do 2 min. Desktop przy starcie łączy się tylko z tym komputerem, hostami przypiętymi i używanymi w ostatnich 14 dniach (≤ 10); `hosts.json` trzyma przypięcia, ostatnie użycie i listę sesji z ostatniego połączenia (pokazywaną przyciemnioną, nigdy ze starym znakiem statusu). Hosty nie używają czerwonego światła. Picker sesji per host w desktopie korzysta z komponentu palety. Daemony dostają **łącza hostów**: relay ze spec 009 po strumieniu, który `divider-cli` zestawia transportem `divider-client` (rdzeń daemona nie zna SSH). Z łączy korzysta picker w TUI i `divider run/new --on HOST`: rodzic na A, sesja na B zmapowana na lokalny id A, raporty pomocnika z atrybutem `host`, koniec z rodzicem (ponawiany, gdy B jest nieosiągalny), utrata łącza nie przerywa pomocnika, rekordy przechodzą przez przekazanie daemona (opcjonalne pole `hosts` stanu ze spec 009). Klucze z vaultu (spec 010) nigdy nie idą przez łącze: pomocnik na innym hoście nie dziedziczy kluczy (inny projekt), `--key` razem z `--on` jest odrzucane. Szczegóły: `specs/011-hosts-attach/`.

## ADR-023 — Wklejanie zrzutów i plików do agentów (spec 012)
Obrazek ze schowka albo upuszczony plik klient wysyła strumieniem bajtów spec'u 009 (rodzaj `paste.put`, priorytet Bulk, za capability `paste`) do daemona, który jest właścicielem sesji (relay 009/011 przekazuje strumień dalej); daemon zapisuje go do pliku tymczasowego, sprawdza rozmiar, sha256 i sygnaturę obrazka, przenosi do `~/.divider/paste/<lineage>-<sesja>/` (poza każdym repozytorium; Unix 0700/0600, odmowa przy dowiązaniu symbolicznym lub cudzym właścicielu; nazwa `<czas UTC>-<sha8>[-<nazwa>]`) i odpowiada ścieżką oraz tekstem do wklejenia, dobranym w jednym miejscu (`paste/text.rs`) do agenta z spec'u 003 (omp: `@ścieżka`, reszta: ścieżka; cudzysłowy tylko gdy trzeba; spacja na końcu; jeden plik = jedno wklejenie). Wklejenie bez Entera to nowa metoda `session.paste` (bez czekania na gotowość i szkic, nigdy między wklejeniem a Enterem `send`). Limity: obrazki 20 MiB, pliki 100 MiB; BMP/TIFF → PNG po stronie klienta, bez skalowania. Retencja stała: 24 h od wgrania, 1 h po końcu sesji (znacznik `.ended` na dysku), łącznie 512 MiB na host (najstarsze pierwsze); sprzątanie przy starcie i co 10 min, każdy daemon tylko swoje sesje, wiek i limit dla całego folderu. Desktop przejmuje Ctrl+V/Alt+V tylko przy obrazku lub plikach bez tekstu (ustawienie `image_paste_keys`), TUI pokazuje podpowiedź, a `divider paste` uruchamiane na PC obsługuje TUI. `upload.rs` (odbiór → weryfikacja → rename) i kształt odpowiedzi są wspólne z przyszłym uploadem spec'u 015. Szczegóły: `specs/012-screenshot-paste/`.

## ADR-024 — Automatyczne aktualizacje (spec 013)
- **Feed**: statyczne pliki, na kanał (`stable`, `preview`) jeden `manifest.json` (format 1: wersja, commit, data, `protocol`/`min_protocol`, notatki, pakiety `desktop`/`host` per platforma jako lista plików z rozmiarem i SHA-256, URL-e względne wobec manifestu albo absolutne) + `manifest.json.minisig`. Źródło ustawia właściciel: folder, `file://` albo `http(s)://` (systemowy `curl`); domyślnie brak, więc nic nie jest sprawdzane. Serwer HTTPS później, bez zmiany formatu. Stable trafia też do preview; zmiana kanału nigdy nie instaluje starszej wersji.
- **Zaufanie**: tylko podpis minisign (Ed25519, prehashed) jednym z dwóch kluczy publicznych wbudowanych w `divider-client` (główny + zapasowy offline do rotacji); każdy plik sprawdzany rozmiarem i SHA-256 przed użyciem; ścieżki instalacji tylko z prostych nazw. Klucze prywatne poza repo (`~/.config/divider-release/`; zapasowy u właściciela offline). Bez podpisu kodu Windows/Apple (runda 11 #11).
- **Desktop (Windows)**: instalacja per użytkownik bez admina: mały launcher `Divider.exe` (crate `divider-launcher`, tylko std) + foldery `app-<wersja>-<sha16>\` obok siebie + jednolinijkowe `current`/`previous`/`trial`/`failed` zapisywane atomowo. Pobieranie w tle co 6 h, po weryfikacji nowa wersja staje się `current` i pojawia się „Restart to update”; nigdy restartu bez właściciela. Pierwsze uruchomienie nowej wersji: launcher czeka 30 s na pierwszą klatkę okna; crash, wyjście albo zawieszenie → powrót do poprzedniej wersji, komunikat, ta wersja nie wraca. Restart zapisuje `restart.json` i otwiera te same panele (jako zakładki). Pierwsza instalacja: zip z feedu.
- **Hosty**: bez nowej ścieżki — klient przynosi swoją wersję przy połączeniu, spec 009 przekazuje sesje (Linux/macOS) albo pokazuje sesje starego daemona (Windows); daemony nigdy nie pobierają aktualizacji. Sprzątanie (`divider_core::prune`) zostawia wersje w użyciu (żywy pid, odpowiadający endpoint — także przekazany — albo zmiana w ostatnich 10 min) i dwie najnowsze. Nowa capability `retire`: nowszy daemon prosi starszy, pusty i bez klientów daemon o zakończenie (rozwiązuje ryzyko 009 „starsze daemony nigdy się nie kończą”).
- **CLI/TUI**: `divider update [--check] [--channel] [--from]` instaluje obok, łączy się raz (przekazanie), przepina `~/.local/bin`, sprząta; kod wyjścia 50 przy odrzuconej weryfikacji (zakres 013: 50–59). TUI pokazuje dostępną wersję z zapamiętanego sprawdzenia.
- **Wydania**: `scripts/release.sh` (build wszystkich targetów, manifest przez `python3`, podpis `rsign`/`minisign`, lustro stable → preview, zip, sprzątanie feedu; `keygen`). Wersja: jeden `divider_proto::VERSION` (nadpisanie `DIVIDER_VERSION`), preview = `<wersja>-preview.<liczba commitów>`. Szczegóły: `specs/013-auto-update/`.

## ADR-025 — Licznik limitów i zużycia (spec 014)
Daemon zbiera tylko to, co agenci sami udostępniają: wejście linii statusu Claude Code (`rate_limits` 5h/7d, `cost`, `transcript_path`) przez komendę `divider hook claude-statusline` dopisaną do sesyjnego `--settings` ze spec'u 003 — komenda uruchamia linię statusu właściciela (ustawienia projektu i użytkownika) z tym samym wejściem i oddaje jej wyjście bez zmian; wyłącznik `[usage] claude_statusline` (osobny plik ustawień bez `statusLine`). Tokeny z transkryptów Claude (z subagentami, deduplikacja `message.id:requestId`), rolloutów Codex, logów omp i czatów Gemini (tylko nowy format JSONL, sesja rozpoznana po `projectHash` = sha256 katalogu), czytanych przyrostowo. Limity Codex z `token_count` w rolloucie (okna klasyfikowane po `window_minutes`, `premium` z pustymi oknami pomijane). Tylko gdy ktoś patrzy i najwyżej raz na 5 min na katalog konta: `codex app-server` (`account/read`, `account/rateLimits/read`) i `omp usage --json --provider <P>` dla dostawców innych niż Anthropic; wartości Anthropic z omp tylko z lokalnej historii (`omp usage --history`), bo żywy odczyt omp dla Anthropic woła nieoficjalny endpoint. Tożsamość Claude z `claude auth status --json` (oficjalne CLI, bez tokenów). Programy sond: plik wykonywalny ostatnio widzianego procesu agenta, potem `PATH` daemona, potem `~/.local/bin`. **Nigdy**: nieoficjalne endpointy Anthropic, pliki poświadczeń (`.credentials.json`, `~/.claude.json`, `auth.json`, pęki kluczy), zapisywanie tokenów. Konto ma niejawny klucz `ak_<hex16>` (sha256 z dostawcy, organizacji i e-maila); klient łączy konta z wielu hostów po kluczu — każde okno z najświeższego odczytu, nigdy nie sumuje. Dolary zawsze obok tokenów: koszt podany przez agenta albo tokeny × cennik TOML (wbudowany, nadpisywalny), zawsze „≈”, przy subskrypcji lub nieznanym rozliczeniu „wg cennika API”. Protokół: zdolność `usage`, `status.subscribe {usage: true}` → `usage.snapshot`/`usage.changed` (≤ 1/s) obok statusu, `usage.get`, `usage.report`, kod 60; gdy konto znika (przekluczenie konta tymczasowego po poznaniu tożsamości, wygaśnięcie po 8 dniach), następne wysłanie to pełny `usage.snapshot` zamiast `usage.changed` — bez zmiany protokołu; relay instancji przekazuje zużycie sesji. Odczyty kont w `~/.divider/state/usage.json` (bez sekretów) przeżywają restart i przekazanie. Desktop: blok „Limity” na dole sidebaru, tekst zużycia w drugiej linii wiersza sesji i komenda palety „Show usage” (okno tylko do odczytu); TUI: stopka sidebaru i tytuł panelu; CLI: `divider usage [--json] [--host]` (w podręczniku agenta). Bez alertów i bez kolorów progów (jedyny ciepły kolor = „czeka na Ciebie”). Szczegóły: `specs/014-usage-limits/`.

## ADR-026 — Pliki na hoście: API daemona, eksplorator, transfery (spec 015)
- **Daemon jest właścicielem plików** (ADR-001, research M2 Q1): capability `files` (wymaga `streams`). RPC dla operacji ograniczonych: `fs.info`, `fs.list` (jeden folder na wywołanie, strony po 5 000, foldery najpierw), `fs.stat`, `fs.watch`/`fs.unwatch` + powiadomienie `fs.changed`, `fs.create`, `fs.rename`, `fs.move`, `fs.delete` (trwałe, z potwierdzeniem w UI; nigdy katalog domowy ani korzeń systemu plików), `fs.find`. Rodzaje strumieni 009 dla danych nieograniczonych: `fs.read` (plik albo folder jako tar), `fs.write` (warunkowy zapis/upload albo folder jako tar), `fs.search` (linie JSON). Metody `fs.*` działają tylko po wynegocjowaniu `files`; rodzaje strumieni są rejestrowane dla całego daemona (009) i nie są bramkowane per połączenie — capability to sygnał zgodności, nie granica uprawnień. Kody błędów 70–79 (`FILES_UNSUPPORTED`, `NOT_FOUND`, `EXISTS`, `CONFLICT`, `PERMISSION_DENIED`, `WRONG_KIND`, `NO_SPACE`, `INVALID_PATH`, `BUSY`, `IO_ERROR`), szczegóły w istniejącym (od 010) opcjonalnym polu `RpcError.data`; komunikaty zamknięcia strumieni `fs.*` niosą ten sam obiekt błędu.
- **Ścieżki**: wyłącznie bezwzględne ścieżki hosta albo `~`; bez `.`/`..`; tworzenie i zmiana nazwy przyjmują folder + *nazwę*, wyniki zawsze bezwzględne. Klient skleja folder + nazwę tylko separatorem hosta (`join_remote`: `\` na hostach Windows, `/` poza nimi i pod `~`) dla celów uploadu i sprawdzania konfliktów; daemon i tak waliduje każdą ścieżkę. Reguły Windows (litery dysków, UNC, wielkość liter bez znaczenia z zachowaniem, nazwy zastrzeżone, „ten sam plik” po tożsamości pliku) w jednym module `divider-core::fs`.
- **Ignorowane** (runda 9 #1): wpis jest `ignored`, gdy filtry gita (`.gitignore` na każdym poziomie, `info/exclude`, globalny excludes, `.ignore`) go odrzucają; `.git` zawsze; pliki ukryte nie są „ignorowane”. Pokazywane przyciemnione (kolor progu jasności z DESIGN.md), ładowane po rozwinięciu, poza szybkim wyszukiwaniem.
- **Wersje plików (etag)**: `(dev, inode, rozmiar, mtime_ns)` + 16 hex SHA-256 treści (pliki ≤ 16 MiB), z regułą „racy” gita (mtime młodszy niż 2 s → porównanie hasha). Zapis z `if_match` (wersja / `*` / tylko utworzenie) sprawdzany przed danymi i tuż przed podmianą; ta sama treść = zgodność. Zapis atomowy: plik tymczasowy (`O_EXCL|O_NOFOLLOW`), fsync, `rename` (Windows `ReplaceFileW`), zachowane uprawnienia/atrybuty, dowiązania symboliczne zachowane (podmieniany cel), twarde dowiązania nadpisywane w miejscu; tworzenie przez rename bez nadpisania.
- **Obserwowanie**: `notify` bez osobnego debouncera — nierekurencyjnie tylko rozwinięte foldery i otwarte pliki, paczki co 100 ms „ta ścieżka się zmieniła”, przepełnienie kolejki → `rescan` (klient czyta wszystko ponownie); limit 4 096 ścieżek na daemona. **Indeks ścieżek** w pamięci daemona per korzeń (≤ 300 000 plików, ≤ 4 indeksy, odświeżanie w tle po 10 s, zrzucany po 10 min), dopasowanie `nucleo-matcher`; **wyszukiwanie** `grep-searcher` jako strumień z limitami i anulowaniem.
- **Transfery**: upload = rozmiar + SHA-256 z góry, plik tymczasowy, weryfikacja, atomowe zatwierdzenie; wznawianie przez deterministyczne `upload_id` (części w `~/.divider/upload/`, sprzątane po 24 h); download wznawiany od offsetu z `if_match`, plik zmieniony w trakcie = błąd, nie mieszanka; foldery jako tar w obie strony, rozpakowywane tylko jako zwykłe pliki i foldery (bez linków, `..`, ścieżek bezwzględnych), nigdy nie zastępowane ani scalane; rezerwa 64 MiB wolnego miejsca. `paste.put` (012) zostaje bez zmian na drucie (łącznie z podmianą przez `rename`) i działa na tym samym rdzeniu (`upload.rs`).
- **Desktop**: karta eksploratora jako zwykła karta obok sidebara, poza dockiem paneli (leniwe `Tree` z gpui-kit, podąża za projektem fokusowanej sesji, „Otwórz folder…” przypina), karta pliku tylko do odczytu w docku (zalążek edytora 016), Ctrl+P poza terminalem + Ctrl+Shift+P wszędzie, Ctrl+Shift+F, Ctrl+Shift+E. **Przeciąganie na zewnątrz** (runda 9 #6): trzecia lokalna łatka `gpui-pre-windows` — kopia pobierana do `%TEMP%\Divider\drag\` od początku przeciągania, `SHDoDragDrop` poza dyspozytorem zdarzeń GPUI, opóźnione wydanie `CF_HDROP` przez `IDataObjectAsyncCapability`, gdy Explorer to obsługuje (inaczej odmowa po 1 s i komunikat „Download to…”); jedynym łącznikiem łatki z aplikacją są pliki-znaczniki obok kopii (`.pending`/`.failed` od aplikacji, `.late` od łatki); limit 256 MiB. Zachowanie w Windows potwierdza właściciel (bramka 016).
- **TUI i CLI**: `^B f` — wybór pliku i `$EDITOR` w nowej karcie; `divider files ls|get|put` (poza podręcznikiem agentów).
- **Przekazanie (009)**: obserwacje, indeksy i wyszukiwania nie przechodzą — klienci odnawiają `fs.watch` i czytają ponownie, indeks buduje się przy następnym użyciu, wyszukiwanie desktop powtarza raz, transfery wznawiają się; stan przekazania bez zmian. Relay instancji (009) i łącza hostów (011) nie przekazują `fs.*`: pliki należą do hosta. Szczegóły i decyzje podjęte pod nieobecność właściciela: `specs/015-remote-files/research.md`.

## ADR-029 — Edytor główny i serwery języka na hoście (spec 016)
- **Serwery języka należą do hosta** (runda 9 #2, ADR-001): capability `lsp` (wymaga `streams` i `files`). RPC: `lsp.resolve` (język, serwer, korzeń — bez uruchamiania), `lsp.list`, `lsp.stop`, `lsp.lines` (tekst linii do list referencji). Ruch jednego klienta z jednym serwerem = jeden strumień 009 rodzaju `lsp` z LSP 3.17 jako liniami JSON; dane tego rodzaju idą z priorytetem `Background` (nad transferami `Bulk`, pod widocznymi terminalami) — addytywna reguła 009: rodzaj strumienia może zadeklarować priorytet danych. Kody 100–105 (`LSP_UNSUPPORTED`, `LSP_NO_SERVER`, `LSP_START_FAILED`, `LSP_SERVER_EXITED`, `LSP_LIMIT`, `LSP_DISABLED`), 106–109 zarezerwowane.
- **Daemon multipleksuje**: jeden proces na (serwer, korzeń) dla wszystkich klientów hosta, inicjalizowany raz stałym zestawem możliwości klienta (pozycje utf-32/utf-16, bez snippetów, bez obserwowania plików przez klienta, bez operacji na plikach w edycjach, diagnostyka push i pull). Daemon przepisuje id żądań, przepuszcza tylko listę dozwolonych metod, sam odpowiada na żądania serwera niewymagające człowieka (w tym `workspace/diagnostic/refresh`, przekazywane klientom jako `$/divider/diagnosticRefresh`), `workspace/applyEdit` kieruje do klienta, który wywołał komendę, a diagnostykę push i postęp trzyma w pamięci i odtwarza nowym klientom; diagnostykę pull (`textDocument/diagnostic`) desktop pobiera sam 300 ms po zmianie i łączy z push (TypeScript 7 publikuje wyłącznie przez pull, rust-analyzer swoją diagnostykę też). Dokumenty bez tekstu po stronie daemona: serwer podąża za klientem, który edytował ostatni, drugi wysyła pełny tekst przy następnej zmianie; wersje nadaje daemon.
- **Ścieżki i URI**: jeden kanoniczny koder `file://` w `divider-proto` (Unix, Windows z literą dysku, UNC); daemon przepisuje URI z serwera (realpath, warianty Windows) na ścieżki, których używa klient — lokalizacja zawsze trafia w otwartą kartę.
- **Wykrywanie i korzenie**: jedna tabela języków (id, nazwy plików, gramatyka tree-sitter, komentarz, serwery, markery) w `divider-proto`; serwer = pierwsza komenda znaleziona na PATH powłoki logowania właściciela na hoście (`$SHELL -l -i -c` z markerem, 10 s, fallback), nigdy binarki z repozytorium (`node_modules/.bin`); nadpisania w `settings.toml [lsp]` na hoście. Korzeń = najbardziej zewnętrzny folder z markerem serwera w obrębie repozytorium, inaczej repozytorium, inaczej folder pliku; nigdy katalog domowy. Pliki bibliotek otwarte z „przejdź do definicji” zostają przy serwerze, który je wskazał.
- **Cykl życia**: start przy pierwszym użyciu (inicjalizacja ≤ 60 s), restart po awarii (≤ 3 razy w 5 min), zatrzymanie po 10 min bez klientów, limit 8 serwerów, łagodne `shutdown`/`exit`, potem zabicie grupy procesów (Unix) / job object (Windows); logi stderr serwera w `~/.divider/log/lsp/` (≤ 2 MiB na serwer). Serwery same obserwują pliki (gopls z `fileWatcher: "fsnotify"`). **Przekazanie (009)**: serwery zatrzymywane w kroku zatwierdzenia, tuż przed `execv`; stan przekazania bez zmian; klienci po ponownym połączeniu otwierają strumienie i wysyłają dokumenty (także niezapisane zmiany). Relay instancji i łącza hostów nie przekazują `lsp`.
- **Edytor (desktop)**: karta pliku z 015 staje się kartą edytora z kartami plików w środku (jedyny wyjątek od zasady 008 „bez paska kart w karcie”) i kartą podglądu; edytor gpui-kit z naszymi dostawcami LSP; zapis warunkowy przez `fs.write` z etagiem, zachowane końce linii i BOM; zmiana na dysku: czysty bufor przeładowuje się sam (z cofaniem), zmieniony pokazuje od razu pasek Porównaj / Wczytaj z dysku / Nadpisz na dysku; edycje wielu plików (zmiana nazwy, poprawki) zapisują pliki nieotwarte warunkowo i pomijają te zmienione w międzyczasie. Problemy jako trzeci widok karty eksploratora; referencje i wiele definicji w nakładce wyboru (nie w widoku wyszukiwania). Limity edycji 4 MiB / 50 000 linii / 20 000 znaków w linii, większe pliki do 64 MiB w widoku tylko do odczytu, binarne i większe — podsumowanie z 015. Klawisze jak w VS Code tylko w fokusie edytora (kontekst `Editor`); skróty 008/015 zostają, na macOS edytor zabiera Cmd+D, Cmd+W i Cmd+Alt+strzałki. CLI: `divider lsp ls|stop`; TUI bez zmian.
- Bez przywracania kart po restarcie, odzyskiwania niezapisanego tekstu po awarii, snippetów, podpowiedzi sygnatur, inlay hints, konspektu i edytora scalania. Znane ograniczenia: zmiana nazwy w oknie dialogowym zamiast popovera przy symbolu, brak `additionalTextEdits` (auto-importów) przy podpowiedziach (gpui-kit 0.11 nie ma haka na akceptację), widok dużych plików bez opóźnienia przeładowań, „Open in terminal editor” tylko na hostach Unix. Szczegóły i decyzje podjęte pod nieobecność właściciela: `specs/016-editor-lsp/research.md`.
- **Zmiana (spec 021, decyzja właściciela po dokumentacji 021)**: karty edytora **wracają** po restarcie razem z układem okna — pliki otwierają się ponownie ze świeżą treścią z hosta, bez niezapisanego tekstu (odzyskiwania niezapisanych zmian nadal nie ma). Zastępuje zdanie „bez przywracania kart po restarcie” powyżej. Szczegóły: ADR-032.

## ADR-030 — Zmiany agentów: diff od HEAD i checkpointy tur (spec 017)
- **Daemon jest właścicielem gita** (ADR-001, research M2 Q4): capability `changes` (wymaga `streams`). RPC `changes.list` (zakres `head` = drzewo robocze względem HEAD, bez podziału staged/unstaged, plus pliki nieśledzone i nieignorowane; zakres `turn` = pliki zmienione w turze), `changes.turns` (oś tur per sesja), `changes.restore` (cofnięcie pliku/hunka i undo), `changes.watch`/`unwatch` + powiadomienie `changes.changed`; rodzaj strumienia 009 `changes.diff` (linia JSON z nagłówkiem, potem patch ≤ 4 MiB, priorytet Bulk). Kody 110–117 (`CHANGES_*`). Relay 009 i linki hostów niczego z tego nie przekazują: repozytoria należą do hosta.
- **Git przez binarkę `git` ≥ 2.20**, nigdy biblioteką: dokładne reguły ignorowania, filtry (`core.autocrlf`, LFS), submoduły, SHA-256. Każde wywołanie: oczyszczone środowisko, `GIT_OPTIONAL_LOCKS=0`, puste `core.hooksPath` (bez hooków właściciela, także `reference-transaction`/`post-index-change`), `gc.auto=0`, `maintenance.auto=false`, `commit-tree --no-gpg-sign`. Divider **nigdy** nie zapisuje indeksu właściciela, HEAD, gałęzi, tagów, stasha ani konfiguracji, nie bierze `index.lock` i nie uruchamia `gc`.
- **Tura = licznik tur ze spec 003**: start, gdy licznik rośnie (wejście w `working` z nie-pracy), koniec przy wyjściu z working/blocked do innego stanu, wyjściu programu albo starcie następnej tury; `blocked` nie kończy tury. Checkpointy start/koniec dla sesji, których projekt (spec 005) jest drzewem roboczym gita; tylko daemon będący właścicielem sesji. Hook `UserPromptSubmit` Claude Code dostaje odpowiedź dopiero po zapisaniu checkpointu startu (≤ 2 s), więc tury z hooków są dokładne; OSC 7501 i ekran — z udokumentowanym wyścigiem.
- **Zapis checkpointu**: trwały indeks roboczy per drzewo (`~/.divider/state/changes/<id>/index`, zasiany kopią indeksu właściciela albo `read-tree HEAD`) → `add -A` (nieśledzone > 16 MiB pomijane i oznaczane, > 10 000 nowych plików = checkpoint pominięty z powodem) → `write-tree` → `commit-tree` (rodzic = HEAD, tożsamość „Divider”, metadane w trailerach `Divider-*`) → `update-ref` tylko-tworzenie `refs/divider/checkpoints/<lineage>-<sesja>/<tura>/{start,end}` (ADR-008). Lineage z 009 rozdziela sesje różnych żywotów daemona. Worktree: refy wspólne, przypisane trailerem `Divider-Worktree`, listy i cofnięcia tylko we własnym drzewie.
- **Diffy**: hunki gita z par blobów (`--histogram`, `-U3`) z nagłówkiem pisanym przez Divider; desktop renderuje je gpui-kit `Diff` (Unified/Split, pamiętane). **Cofnięcie** pliku albo hunka do starszej strony diffu tylko, gdy bieżąca wersja pliku = pokazana (inaczej `CHANGED_SINCE`); hunk tylko bez konwersji dysk↔git; przed zapisem kopia stanu jako `refs/divider/reverts/<id>/<ms>` (undo); zapis atomowy rdzeniem 015; indeks nietknięty.
- **Retencja**: 200 najnowszych tur żywej sesji, wszystkie checkpointy 7 dni po końcu sesji, kopie cofnięć 7 dni, natychmiast dla usuniętych worktree; Divider usuwa tylko swoje refy, obiekty sprząta później gc właściciela. Checkpointy są widoczne w `git log --all` (zaakceptowane w ADR-008).
- **Przekazanie (009)**: nic w stanie przekazania; refy i indeksy robocze na dysku; trwające zapisy i cofnięcia kończą się przed zamrożeniem (≤ 2 s), przerwane krawędzie nowy daemon zapisuje z `Divider-Late`; tury otwarte odtwarzane z refów i licznika tur; obserwacje i strumienie odnawiają klienci. Klienci: tryb „Changes” w karcie eksploratora 015 (Ctrl+Shift+G) + karta diffu, TUI `^B D`, CLI `divider changes` (w podręczniku agenta). Szczegóły: `specs/017-agent-changes/`.
- **Stan 2026-12-05**: zaimplementowane na gałęzi `017-agent-changes` (daemon, klient, CLI, TUI, desktop); ADR sprawdzony z końcowymi kontraktami — bez rozbieżności. Doprecyzowania implementacji (strumień `changes.diff` liczony przed przyjęciem, więc błędy gita to odmowy z JSON; w desktopie Changes jest czwartym trybem obok Problems ze spec 016, F7/Shift+F7 chodzą po hunkach daemona, menu kontekstowe tylko myszą jak w 015): `specs/017-agent-changes/research.md` „Decisions taken during implementation”.

## ADR-027 — Przekierowanie portów (spec 018)
- **Wykrywanie w daemonie**, tylko gdy jakiś klient obserwuje porty (capability `ports`): Linux czyta `/proc/net/tcp{,6}` co 1 s (stan LISTEN; kosztowne szukanie procesu po inode tylko dla nowych gniazd), macOS crate `listeners` 0.6 co 2 s, Windows `GetExtendedTcpTable` co 1 s; skan > 50 ms podwaja interwał do 5 s. Proces → sesja: lider sesji (`getsid`), łańcuch rodziców, a na Linuksie znacznik środowiska `DIVIDER_SESSION` + `DIVIDER_SOCKET` (łapie demony po `setsid`/`nohup`; czytane są tylko te dwie zmienne), na Windows job object sesji. Sesje starszego daemona z relaya 009 przypisywane na Linuksie przez znacznik, na Windows nieprzypisane.
- **Adresy z wyjścia (tryb hybrydowy)**: skaner obok skanera statusu usuwa sekwencje ESC (Vite pogrubia numer portu) i rozpoznaje `http(s)://` z lokalnym hostem (`localhost`, `127.x`, `0.0.0.0`, `[::1]`, `[::]`, nazwa maszyny) i jawnym portem; port pojawia się od razu („zapowiedziany”, 60 s bez nasłuchu → znika), adres przypisuje też cudzy nasłuch do sesji i daje ścieżkę dla „Otwórz”.
- **Szum**: automatycznie tylko porty procesów z sesji (≥ 2 s, poza zakresem efemerycznym systemu) i porty z adresów wypisanych przez sesję. Inni użytkownicy (root, Docker), procesy spoza sesji, porty efemeryczne (testy) — widoczne jako „inne nasłuchy” z powodem, bez auto-przekierowania. Klient: max 20 automatycznych na host, brak powiadomień dla portów otwartych przed połączeniem, grupowanie w 1 s, „Zatrzymaj” pamiętane dla tego samego procesu, jeden przełącznik w desktopie.
- **Transport**: strumień 009 na każde połączenie TCP (rodzaj `port.connect`, priorytet Bulk, okno 1 MiB, półzamknięcie FIN ↔ END); daemon łączy się tylko z adresami pętli zwrotnej lub adresem bieżącego nasłuchu (kolejno adresy nasłuchu, `127.0.0.1`, `::1`). Bez `ssh -L` (ADR-002) i bez przepisywania HTTP.
- **Klient** (`divider-client::ports::Forwarder`, wspólny dla desktopu i `divider forward`): nasłuch tylko na `127.0.0.1` i `::1` z tym samym numerem; ten sam port co na hoście, gdy wolny (sonda wildcard wyklucza cudze nasłuchy), inaczej kolejny (porty < 1024 od port + 8000), mapowanie zawsze widoczne; jawny `PORT:LOCAL` albo dokładnie, albo błąd 81. Przeglądarka nigdy sama — powiadomienie z „Otwórz”, widok Porty (nakładka), linki w nagłówku panelu, licznik w pasku stanu; ręczne przekierowania desktopu w magazynie układu hosta. „Ten komputer” bez przekierowania; WSL bez przekierowania, gdy port już osiągalny lokalnie.
- **Ciągłość**: przekierowania i lokalne porty przeżywają zerwanie połączenia i przekazanie 009 (tabela portów w opcjonalnym polu `Header.ports`); otwarte połączenia TCP są zamykane, nowe czekają do 10 s na powrót połączenia.
- **CLI/TUI**: `divider ports [--all] [--host]`, `divider forward [--host] [--auto] [PORT[:LOCAL]]...`; TUI `^B P` — lista z przejściem do sesji i kopiowaniem adresu, bez przekierowania. Kody błędów 80 `PORTS_UNSUPPORTED`, 81 `LOCAL_PORT_UNAVAILABLE`, 82 `PORT_SCAN_FAILED` (83–89 zarezerwowane). Szczegóły: `specs/018-port-forwarding/`.
- **Stan 2026-12-05**: zaimplementowane na gałęzi `018-port-forwarding` (daemon, klient, CLI, TUI, desktop); ADR sprawdzony z kontraktami — bez rozbieżności. Doprecyzowania implementacji w `specs/018-port-forwarding/research.md` („Decisions taken during implementation”), m.in. adres wypisany przez sesję pomija 2 s oczekiwania, ale nie wyłączenie portów efemerycznych; nieznany port w `port.connect` wymusza świeży skan.

## ADR-028 — Historia sesji i wyszukiwanie (spec 019)
- **Dziennik na hoście**: wątek właściciela sesji zapisuje czysty tekst emulatora (logiczne linie, bez kodów) w chwili, gdy linia opuszcza ekran, przed `CSI 3 J`/`ESC c` i na końcu programu (ostatni ekran), do segmentów `~/.divider/history/sessions/<lineage>-<id>/` (pliki 0600, katalog 0700; `history-admin` dla sesji z podwyższonymi uprawnieniami na Windows) z niezmiennym numerem linii od startu sesji oraz znacznikami czasu i luk. Wyjście trafia do emulatora porcjami po ≤ 256 nowych linii, więc przycinanie historii (zapas ≥ 1000 wierszy) nigdy nie zgubi niezapisanej linii. Ekran alternatywny nie jest zapisywany. Domyślnie włączone; „nie zapisuj” przy starcie i w każdej chwili, pomocnicy dziedziczą; „Zapomnij” kasuje zapis sesji.
- **Indeks**: jeden daemon na użytkownika i poziom uprawnień (blokada `history/index.lock`) indeksuje w wątku o niskim priorytecie dzienniki i — tylko do odczytu, przez listę dozwolonych ścieżek ze spec'u 014 — transkrypty Claude Code, Codex i omp (tekst użytkownika i agenta, wywołania narzędzi ≤ 4 KB, początek wyników ≤ 1 KB, bez rozumowania), przyrostowo, od najnowszych. SQLite FTS5 (`rusqlite` bundled), tokenizer trigram, `detail=none`, bez treści w tabeli FTS (`contentless_delete`), rowid = czas: indeks ≈ 0,64 × tekstu (pomiar na VPS), wyniki od najnowszych, kandydaci weryfikowani w Ruście. Dopasowanie dosłowne, bez rozróżniania wielkości liter, ≥ 3 znaki, bez rankingu. Indeks zawsze odbudowywalny ze źródeł.
- **Prywatność i dysk**: przed zapisem i przed zwróceniem wyniku wartości kluczy w trybie env (spec 010) trzymane przez sesje hosta → `«key:NAME»`, znane formaty tokenów → `«secret»`; uczciwy opis ograniczeń. 30 dni i 2 GB na host (dzienniki + indeks), ≤ ¼ limitu na sesję, nigdy poniżej 1 GB wolnego miejsca (pauza widoczna wszędzie). Indeks nie opuszcza hosta; klienci nie zapisują wyników.
- **Protokół** (capability `history`): rodzaj strumienia `history.search` (NDJSON, Bulk, anulowalny), `history.state|read|locate|forget`, `session.record`, `CreateOptions.record`, `SessionInfo.record`; kody 90–94. Klient pyta tylko hosty, z którymi jest połączony (bez łączenia i pytań o hasło); CLI `--all-hosts` = ten komputer + przypięte hosty bez pytań.
- **Przekazanie (009)**: zamrożenie opróżnia dzienniki, numeracja linii przechodzi w `SessionState.history`, blokada indeksu zwalniana przed `exec`, wyszukiwania powtarzane raz po ponownym połączeniu. Relay: wszystkie daemony użytkownika dzielą jeden magazyn.
- **Ryzyko**: kompilacja SQLite dla MSVC przez `cargo xwin` wymaga clang-cl, którego VPS nie ma — bramka T002 (opakowanie `zig cc`, ewentualnie gotowa biblioteka). Szczegóły: `specs/019-history-search/`.

## ADR-031 — Zadanie z issue i worktree na zadanie (spec 020)
- **Trackery** (runda 11 #6): Jira Cloud (tokeny klasyczne przez `<site>.atlassian.net` i scoped przez `api.atlassian.com/ex/jira/<cloudId>`, Basic email:token; opis ADF → markdown) i GitHub.com (token z vaulta albo `gh auth token` na hoście). Linear, Jira DC, GitHub Enterprise później. Nowy crate `divider-tracker` bez I/O (budowanie żądań, parsowanie odpowiedzi, ADF, prompt, slug, odnośniki `jira:KEY`, `gh:o/r#N`, URL-e); bez nowych zależności zewnętrznych.
- **Gdzie idą wywołania**: zawsze w daemonie hosta zadania (capability `tasks`, `tracker.check/search/issue`), klientem HTTPS ze spec 010. Klient dołącza do żądania `TrackerAuth`: token z vaulta maszyny, na której działa (wysyłany tylko do domen dozwolonych dla tego klucza w vaulcie), albo „`gh` na hoście”. Powód: odpisywanie ma być **automatyczne** (runda 11 #7), więc musi działać przy zamkniętym desktopie i zablokowanym vaulcie. Token do odpisywania daemon trzyma wyłącznie w pamięci dla danego zadania (jak grant z 010), przenosi go przy przekazaniu w polu `tasks` pliku w pamięci, nigdy nie zapisuje i nigdy nie daje agentowi; po restarcie hosta zadanie czeka na „zalogowanie” i desktop sam go dosyła po połączeniu lub odblokowaniu vaulta.
- **Utworzenie** (`task.create`): `git worktree add` gałęzi `<KEY>-<slug>` (GitHub `<N>-<slug>`) w `<repozytorium>.worktrees/<gałąź>` od zatwierdzonego `HEAD` (bez `fetch`), istniejąca niewyewidencjonowana gałąź jest kontynuowana; rekord w `~/.divider/state/tasks/<id>.json` przed startem sesji; agent z kluczami z 010; prompt doręczany dokładnie raz wewnętrzną ścieżką `send` ze spec 004 (czeka bez limitu, gdy sesja czeka na właściciela, np. „zaufaj folderowi”); błąd = wycofanie wszystkiego, co utworzono. Bez worktree agent pracuje w folderze repozytorium bez zmiany gałęzi.
- **Prompt**: preambuła Dividera poza ramką `<issue source=… trust="external">`, w ramce tytuł, pola, opis, 20 najnowszych komentarzy z autorami, załączniki jako linki; znaczniki ramki z treści neutralizowane, znaki niewidoczne (tagi Unicode, bidi, zero-width) usuwane i liczone, komentarze HTML liczone; limit 48 KiB. Zawsze pokazywany do edycji przed startem z ostrzeżeniem; CLI bez terminala wymaga `--yes`.
- **Odpisywanie**: po „ustaleniu się” sesji (done/error bez pracy przez 5 min po turze promptu, koniec sesji albo „Zakończ teraz”) komentarz o stałym formacie z faktów gita (gałąź, wynik, commity, zmienione pliki, znacznik `divider-task <id>#<n>`), nigdy z tekstu agenta; kolejny komentarz tylko przy nowych commitach; przejście statusu Jira tylko skonfigurowane (start/koniec). Kolejka w rekordzie, ponowienia 1/2/5/10/30 min, potem co godzinę, do 72 h; przed ponowieniem niepewnej próby szukanie własnego znacznika — bez duplikatów.
- **Cykl życia**: lista zadań ze stanem gita (zmiany, niewypchnięte commity, scalona, brak folderu); usuwanie odmawia przy działającej sesji, zmianach lub niescalonych i niewypchniętych commitach bez `force`; gałąź kasowana tylko scalona; „Sprzątanie” usuwa po jednym potwierdzeniu scalone, czyste i zakończone. Nic nie jest usuwane samoczynnie.
- **Powierzchnie**: desktop „New task from issue…” (przypisane do mnie, wyszukiwanie, podgląd z edycją), „Tasks on <host>…”, ustawienia kont trackerów (`trackers.toml` na maszynie, bez sekretów); TUI `^B t` i `^B T`; CLI `divider task new|issues|list|show|finish|retry|deliver|write-back|remove|cleanup|accounts`. Kody błędów 120–129 (124 nieużywany). Przekazanie, restart i daemony obok siebie: `specs/020-issue-tasks/contracts/handover.md`; decyzje pod nieobecność właściciela: `specs/020-issue-tasks/research.md`.

## ADR-034 — Zarządzanie panelami w oknie (runda 13)
- **Bez łatki gpui-kit**: dock 0.11 daje natywnie podziały z przeciąganiem, strefy upuszczania przy przeciąganiu nagłówka (lewo/prawo/góra/dół/środek jako karta), powiększenie grupy i zamykanie kart w pasku. Brakujące rzeczy są po stronie aplikacji (`ui/dock_chrome.rs`): renderer opakowuje `DockSkin` (linia granicy w kolorze tekstu przy najechaniu i przeciąganiu — w systemie nie ma barwy akcentu; dwuklik na granicy wyrównuje podział; zapis położenia podziałów i grup dla klawiatury), nagłówki kart (przeciąganie, dwuklik i ikona powiększenia, ×). Arytmetyka (który brzeg, krok 40 px, minimum 100 px, sąsiad, wyrównanie) w `panes.rs` z testami.
- **Klawisze** (`keys.rs`): Alt+Shift+strzałki rozmiar (macOS Cmd+Ctrl+strzałki), Ctrl+Alt+strzałki zamiana z sąsiadem (macOS Cmd+Alt+Shift+strzałki; w edytorze Ctrl+Alt+↑/↓ zostaje „kursor wyżej/niżej”), Ctrl+Shift+Enter powiększenie, Ctrl+Shift+B pasek boczny (macOS Cmd+B). Skróty okna ładowane przez `KeyBinding::load` z mapowaniem klawiatury platformy: Windows zgłasza Alt+Shift+= jako Alt++, więc `KeyBinding::new("alt-shift-=")` nigdy nie pasował (podziały z klawiatury nie działały).
- **Zamykanie**: karta zamknięta × w pasku docku zgłasza się przez `Panel::on_removed` (terminal puszcza sesję jak dotąd, diff i historia jak własnym ×); edytor z niezapisanymi zmianami nie oferuje × w pasku docku, jego własne × pyta.
- **Zamiana z sąsiadem** przebudowuje środek docku (`set_center`) z tymi samymi panelami i rozmiarami — dock nie ma operacji zamiany.
- **Pamiętane**: szerokość i widoczność paska bocznego (`sidebar` w `desktop.json`, 240–480 px) i eksploratora. Rozmiary podziałów **nie** przeżywają restartu do aktualizacji: zapis restartu (spec 013) to tylko lista paneli, układu w nim nie ma.

## ADR-033 — Podgląd plików z hosta (spec 022) — szkic
Runda 13 #7–#8. Właściciel był nieosiągalny przy szczegółach: decyzje poniżej podjął integrator (*integrator-proxy*), zapisane w `specs/022-file-preview/research.md` („Decisions”).
- **Gdzie**: podgląd to karta (zakładka) w karcie edytora ze spec'u 016 — te same zasady karty podglądu/przypiętej, jedna zakładka na plik w oknie, pasek ścieżki, obserwowanie zmian. Rodzaj widoku wynika z rozszerzenia, a dla obrazów rastrowych i PDF potwierdzają go pierwsze bajty pliku. Wejścia: eksplorator, szybkie otwieranie, wyszukiwanie, lista Changes i karty diffu (017), linki w podglądach i linki `file://` w terminalu (Ctrl+klik otwiera plik na hoście sesji, nie na PC).
- **Dekodowanie na kliencie** (obrazy, SVG, PDF, Markdown, HTML, CSV): plik idzie przez `fs.read` (015), maks. 64 MiB w podglądzie. Własne, ograniczone dekodowanie zamiast ładowarek GPUI: ≤ 100 Mpx na klatkę, 512 MiB pamięci, animacje ≤ 256 MiB (inaczej pierwsza klatka), wyświetlanie ≤ 8192 px na bok (limit atlasu D3D11 to 16 384). Formaty: PNG, JPEG, GIF i WebP z animacją, SVG, ICO oraz BMP i TIFF (dekodery i tak są w aplikacji). Przybliżanie 1–3200 %, dopasowanie, 1:1, rozmiar w px w pasku ścieżki, zatrzymanie animacji (i start zatrzymany przy ograniczeniu ruchu).
- **SVG**: własne opcje `usvg` 0.46. Domyślny resolver czyta pliki z dysku renderującego, także ścieżki UNC (wyciek NTLM na Windows), więc odrzucamy każde odwołanie do plików i sieci; zostają tylko osadzone obrazy `data:`. Limity: 8192 px i 5 s.
- **Markdown**: edytor i podgląd obok siebie (domyślnie; Ctrl+K V i zapamiętany wybór), podgląd rysowany z niezapisanego bufora (`TextView::markdown`), przybliżona synchronizacja przewijania edytor → podgląd.
- **HTML bez webview** (Konstytucja VI): widok „Strona” to uproszczony natywny rendering `TextView::html` — bez stylów, skryptów, formularzy, ramek i treści zdalnej, z wyraźną etykietą; przełącznik Strona / Kod (zapamiętany). Odrzucone: WebView2/wry (konstytucja, okno potomne poza szkłem GPUI).
- **„Otwórz w przeglądarce”** (decyzja właściciela, runda 13, doprecyzowanie): tylko na kliknięcie daemon uruchamia mały serwer statyczny (capability `serve`, `serve.start`/`serve.stop`, kody 145 `SERVE_UNSUPPORTED`, 146 `SERVE_LIMIT`), desktop przekierowuje jego port przez spec 018 i otwiera stronę w domyślnej przeglądarce — działają CSS, JS i ścieżki względne. Bezpieczeństwo: nasłuch wyłącznie na `127.0.0.1`, katalog pliku pod losowym 128-bitowym prefiksem URL, nagłówek `Host` tylko pętli zwrotnej (DNS rebinding), GET/HEAD, bez listowania katalogów, bez plików i folderów ukrytych (`.env`, `.git`), bez `..` i dowiązań wychodzących poza katalog. Czas życia: zamknięcie karty (`serve.stop`), 15 min bez żądań, koniec połączenia, które go uruchomiło. `port.connect` dopuszcza port serwera mimo reguły „nie łączymy się z własnymi gniazdami Dividera”. Ryzyko opisane w podpowiedzi: skrypty strony mogą czytać pozostałe pliki tego katalogu. Starszy daemon: kopia samego pliku przez pamięć podręczną.
- **Treść zdalna**: podglądy nie czytają plików PC poza swoją pamięcią podręczną. Obrazki ze względną ścieżką ładujemy z tego samego hosta (≤ 50 na dokument, ≤ 16 MiB każdy), obrazy `data:` dekodujemy lokalnie. Obrazki z sieci w podglądzie Markdown wczytują się zawsze (decyzja właściciela): pobiera je PC (`ureq`, ≤ 16 MiB, 10 s, ≤ 5 przekierowań, bez ciasteczek), w tym samym limicie 50 i tym samym ograniczonym dekoderze; w uproszczonej stronie HTML zostaje tekst alternatywny; `file:` i UNC nigdy. Linki działają tylko po kliknięciu: ścieżka względna otwiera plik w Dividerze, `http`/`https`/`mailto` otwiera system, pozostałe schematy to zwykły tekst.
- **CSV**: `csv-core` (RFC 4180), kodowanie z BOM, UTF-8 albo `chardetng` (np. Windows-1250 z polskiego Excela), wykrywany separator (`,` `;` tab `|`). Separator i kodowanie można zmienić w pasku ścieżki. Tabela `DataTable` z nagłówkiem (przełącznik), sortowaniem tylko w widoku i limitami 1 000 000 wierszy i 1000 kolumn. Edycja w widoku Kod (edytor 016).
- **PDF**: `hayro` 0.9 (czysty Rust, Apache-2.0 OR MIT, bez DLL, `embed-fonts` ok. +240 KB) na kliencie, w wątku roboczym na dokument. Renderujemy tylko widoczne strony (≤ 8192 px), strona dłuższa niż 10 s albo z paniką dostaje komunikat. Bramka T023 mierzy przyrost `divider-desktop.exe` (budżet ≤ 4 MiB). Zapas: `pdfium-render` + `pdfium.dll` (kilka MB na system). Odrzucone: MuPDF (AGPL, niezgodne z Apache-2.0), renderowanie na hoście (narzędzia zwykle nieobecne, opóźnienie na każdą stronę i każde przybliżenie). Bez zaznaczania tekstu, wyszukiwania i formularzy: to daje „Otwórz w aplikacji systemowej”.
- **Wideo i dźwięk**: jedyna praca hosta. Nowa capability `media` (wymaga `streams` i `files`) i rodzaj strumienia 009 `media.probe`: nagłówek JSON z informacjami, potem opcjonalnie PNG z klatką (≤ 640 px, ≤ 2 MiB). Daemon uruchamia `ffprobe`/`ffmpeg` z PATH powłoki logowania właściciela (jak serwery języka w 016) z `-protocol_whitelist file`, ścieżką `file:`, wyczyszczonym środowiskiem, limitami 10 s / 15 s i limitem wyjścia, maks. 2 naraz i 8 w kolejce; zabicie grupy procesów albo job object. Bez ffmpeg karta pokazuje typ, rozmiar i „Zainstaluj ffmpeg na <host>”. Dźwięk tak samo jak wideo (okładka jako klatka). Bez odtwarzacza w aplikacji: „Odtwórz” pobiera plik w tle (wznawialne pobieranie 015) i otwiera go w aplikacji systemowej. Kody 140 `MEDIA_UNSUPPORTED`, 141 `MEDIA_NO_TOOL`, 142 `MEDIA_PROBE_FAILED`, 143 `MEDIA_TIMEOUT`, 144 `MEDIA_BUSY`, 145–149 zarezerwowane. Relay instancji i łącza hostów tego nie przekazują; przy przekazaniu (009) nic nie przechodzi, desktop pyta ponownie po połączeniu.
- **Pamięć podręczna podglądu na PC**: `%TEMP%\Divider\open\<16 hex>\<nazwa>` (klucz: host, ścieżka, rozmiar i czas modyfikacji z `fs.stat`), maks. 2 GiB (LRU, poza kopią właśnie otwartą) i 7 dni, kopie oznaczone na Windows jako pobrane z internetu (`Zone.Identifier`, ZoneId=3). „Odtwórz” i „Otwórz w aplikacji systemowej” tylko dla rodzajów podglądu (nigdy programy, skrypty, skróty) i plików ≤ 4 GiB. Podglądy w aplikacji nie mają pamięci podręcznej bajtów.
- **Odtwórz**: do 4 GiB, powyżej 500 MB (bez kopii w pamięci podręcznej) najpierw pytanie z rozmiarem (decyzja właściciela).
- **Bez zmian**: TUI (dalej `$EDITOR`), CLI. Poza zakresem: odtwarzanie w aplikacji, HTML ze stylami i skryptami w aplikacji, diff obrazów, AVIF/HEIC/PSD/RAW, dokumenty Office.
- **Weryfikacja**: logika podglądu w czystych modułach `divider-desktop/src/preview/` testowanych na Linuksie (`--no-default-features`), widoki przez `scripts/xwin.sh clippy`, zachowanie przez właściciela na Windows (`specs/022-file-preview/quickstart.md`).
- **Stan** (2026-12-07): zaimplementowane na gałęzi `022-file-preview` (host, klient, widoki desktopu); `scripts/xwin.sh clippy` czysty. Bramka T023 przekroczona: `hayro` dodaje 5,76 MiB do `divider-desktop.exe` (budżet 4 MiB) — decyzja o `pdfium-render` czeka. **Czeka na właściciela:** `specs/022-file-preview/quickstart.md` §2 na Windows (próbki: `scripts/preview-samples.sh`).

## ADR-032 — Zarządzanie oknem (spec 021)
- **Tylko desktop** (runda 12): bez zmian protokołu, daemona, CLI i TUI; kody 130–139 zarezerwowane i nieużyte. Zarządzanie panelami w oknie (runda 13: ×, środkowy klik, Ctrl+Shift+W w terminalu, zmiana rozmiaru, powiększenie, przeciąganie ze strefami, zamiana, zwijanie paska bocznego i eksploratora) to osobna poprawka przed wydaniem i punkt wyjścia 021; podgląd plików to spec 022. 021 nie używa klawiszy rundy 13.
- **Przywracanie**: plik `windows.json` (wersjonowany, zapis atomowy, 1 s po zmianie i przy zamknięciu) obok `desktop.json`; jedyny piszący trzyma `windows.lock` (druga kopia aplikacji otwiera jedno domyślne okno i niczego nie zapisuje). Okno pamięta monitor (uuid GPUI + obszar), położenie względem monitora i rozmiar w logicznych pikselach tego monitora, maksymalizację, tryb skupienia, szerokości i zwinięcie paska bocznego i eksploratora, cel eksploratora, karty terminali (`PaneRef` ze spec 013) i edytora (pliki, bez niezapisanego tekstu) w układzie podziałów. Monitor: uuid → ten sam obszar → główny. Okno zawsze w całości w obszarze roboczym monitora (rozmiar ≤ obszar, minimum 400 × 300), pierwsze uruchomienie 1440 × 900 albo 90 % obszaru. Pełny ekran i powiększony panel nie są przywracane. Odwraca „bez przywracania kart” z ADR-029 dla kart edytora (runda 12 #2). „Uruchom ponownie, aby zaktualizować” korzysta z tego samego pliku; `restart.json` ze spec 013 tylko odczytywany raz (aktualizacja z wersji bez 021) — czytnik do usunięcia, gdy każda instalacja uruchomi już wersję z 021.
- **Pasek tytułu**: zostaje `TitleBar` z gpui-kit (Linux CSD i macOS bez zmian); karty i przyciski dostają `occlude()`, więc tylko pusta przestrzeń paska jest dla Windows podpisem okna (`HTCAPTION`): przeciąganie z Aero Snap, dwuklik, menu systemowe robi sam Windows. Przycisk maksymalizacji ma już `HTMAXBUTTON` (GPUI), więc Windows 11 pokazuje układy przyciągania bez łatki forka. Alt+Spacja na Windows nie trafia do terminala. 44 px wg DESIGN.md.
- **F11** pełny ekran (pasek kart zostaje, zamiast przycisków okna „Exit full screen”), **Shift+F11** tryb skupienia (ukrywa pasek boczny i linię statusu, kropka „potrzebuje cię” na znaku aplikacji zostaje); bez „zawsze na wierzchu”.
- **Wiele okien**: Ctrl+Shift+N; stan wspólny dla aplikacji (roster, obserwatorzy hostów, przekierowania portów, `hosts.json`, aktualizacje, sejf, rejestr edytora z hubami LSP, rejestr okien, indeks elementów) w jednym globalnym `Shell`, `Workspace` zostaje per okno — jedno połączenie i jeden zestaw przekierowań na host niezależnie od liczby okien. Sesja lub plik widoczne w co najwyżej jednym oknie (otwarcie gdzie indziej przenosi do niego fokus). Pytania SSH i sejfu w aktywnym oknie.
- **Zamykanie** (decyzja pod nieobecność właściciela): X/Alt+F4 zamyka tylko to okno, gdy zostaje inne zwykłe okno; na ostatnim kończy aplikację (jawne `cx.quit()`, bo ukryte okno quake utrzymałoby proces) i zapamiętuje wszystkie otwarte okna; „Quit Divider” zamyka wszystkie. Sesje żyją w daemonach; bez zasobnika i autostartu.
- **Wyciąganie kart**: GPUI nie ma przeciągania między oknami. Przeciągnięcie zapisuje kartę przy starcie; puszczenie poza oknem źródłowym (okno ma przechwycenie myszy) → Win32 `GetCursorPos` + `WindowFromPoint`/`GetAncestor` → karta trafia do okna Dividera pod kursorem (obok jego aktywnej karty, okno pokazuje obwódkę) albo do nowego okna w miejscu kursora. Terminal przenosi żywe encje (podłączenie i emulator działają dalej, odtwarzane są tylko zaczepy okna) — nic nie ginie ani się nie dubluje; edytor przenosi dokumenty i buduje nowy `InputState` (historia cofania przepada); diff odtwarzany z opisu; eksplorator przekazuje stan. Jedna karta naraz; jedynej karty okna nie da się wyciągnąć do nowego okna. Klawiatura: „Move card to new window” / „Move card to window…”.
- **Quake (Windows)**: osobny rodzaj okna z pełnym workspace i własnym układem. Ctrl+` z `RegisterHotKey` w osobnym wątku z własną pętlą komunikatów; `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` zwalnia klawisz, gdy na pierwszym planie jest program z listy (domyślnie tylko VS Code: `Code.exe`), i zabiera go z powrotem potem. Klawisz i lista w `desktop.json` (`quake`); zajęty klawisz → jedno powiadomienie, ponowna próba przy każdej zmianie pierwszego planu. Okno na monitorze pod myszą, pełna szerokość, zapamiętana wysokość (domyślnie 50 %, 20–90 %), odsłanianie `SetWindowRgn` przez 200 ms jak w Windows Terminal (natychmiast przy wyłączonych animacjach), kolejne Ctrl+` chowa; bez przycisków okna, X chowa. Działa tylko, gdy Divider działa. macOS i Linux: bez globalnego klawisza, kod się kompiluje.
- **Doprecyzowanie właściciela** (runda 12, po dokumentacji): × zamyka tylko swoje okno, ostatnie kończy aplikację; wyciągnąć można pojedynczą kartę **albo kartę z podziałami** — grupa to najmniejszy podział zawierający kartę, przenoszony z układem (przeciąganie nagłówka lub karty paska tytułu z Shift, „Move group to new window” / „Move group to window…”); quake nie chowa się sam po utracie fokusu; Ctrl+` oddawany tylko VS Code; pliki edytora wracają po restarcie ze świeżą treścią z hosta (zmienia ADR-029); Alt+Spacja otwiera menu systemowe okna i nie trafia do terminala. Decyzje z implementacji (rejestr edytora per okno, indeks elementów przez zapytanie okien, jeden prompter): `specs/021-window-management/research.md` „Decisions taken during implementation”.
- **Stan** (2026-12-07): zaimplementowane na gałęzi `021-window-management` (`windowing` z testami, `ui::shell`, `ui::window`, `ui::quake`, `workspace/{persist,transfer}`); `scripts/xwin.sh clippy` czysty; zachowanie okien niesprawdzone na Windows. Odstępstwa od kontraktów: rejestr edytora per okno, indeks elementów przez zapytanie okien, edytor przenoszony przez ponowne otwarcie plików z niezapisanym tekstem (bez kursora i historii cofania) — `research.md` D2–D9. **Czeka na właściciela:** `specs/021-window-management/quickstart.md`.
- **Weryfikacja**: logika bez GPUI (`windowing`: rozmieszczenie, plik stanu, układ, decyzja upuszczenia, quake) testowana na VPS; desktop: `scripts/xwin.sh clippy`, zachowanie okien sprawdza właściciel (`specs/021-window-management/quickstart.md`). Szczegóły i decyzje pod nieobecność właściciela: `specs/021-window-management/research.md`.

---

## Plan

```mermaid
flowchart LR
  M0[M0 Spike<br/>terminal w GPUI + bootstrap SSH] --> M1[M1 Core + TUI]
  M1 --> M2[M2 Desktop]
  M1 --> M3[M3 Agenci]
  M2 --> M4[M4 Git + równoległość]
  M3 --> M4
  M4 --> M5[M5 Pluginy + customizacja]
  M4 --> M6[M6 Współpraca + trwałość]
```

- **M0 — Spike (bramki decyzyjne):** terminal GPUI + `ghostty-vt` + benchmark (ADR-004); `divider proxy` przez SSH do odpiętego daemona, kill SSH → proces żyje → reattach z odtworzonym ekranem.
  - **Status 2026-11-30:** spec'e 001 i 002 zaimplementowane i scalone do `main` (156 testów na VPS zielonych, clippy Linux + Windows czysty). Na VPS zweryfikowane: przeżycie rozłączenia, 100 cykli reattach przez ssh bez rozbieżności, 20/20 równoległych instalacji, zawieszony klient +6%. **Czeka na właściciela:** uruchomienie `divider-desktop.exe` i `divider.exe` na Windows 11 + `--bench` (werdykt ADR-004), test hosta na Macu — instrukcje w `specs/00{1,2}-*/quickstart.md`, artefakty w `artifacts/` (gitignored). Decyzje podjęte pod nieobecność właściciela: sekcje „Decisions taken while the owner was away” w `research.md` obu spec'ów.
- **M1 — Core + TUI:** `dividerd` (sesje PTY, scrollback, OSC 7501, JSON-RPC), komendy `dv run/ls/attach/send/wait/read`, TUI na VPS, skill dla agentów (`dv --skill`). Efekt: zastępuje tmux/herdr na serwerze.
  - **Status 2026-12-01:** zaimplementowane i scalone: 003 statusy agentów (ADR-014), 006 „Ten komputer” — lokalny macOS/Linux + WSL (ADR-015), 008 redesign „Obserwatorium” (ADR-016), 004 CLI dla agentów (ADR-017), 005 TUI (ADR-018), 007 natywny host Windows (ADR-019). Na VPS: fmt, clippy (Linux + Windows) i wszystkie testy zielone, długie testy reattach (lokalnie i przez SSH) i 20 równoległych instalacji przechodzą; 1 próba delegowania na żywo (Claude → omp) udana. **Czeka na właściciela:** zrzuty `--demo` (finalna recenzja wyglądu), `--bench` (werdykt ADR-004), testy WSL, Maca, TUI w Windows Terminal i natywnego Windows — instrukcje w `specs/00{5,6,7,8}-*/quickstart.md`.
- **M2 — Desktop:** lista hostów z `~/.ssh/config`, bootstrap jednym kliknięciem, zakładki/splity/dock, sidebar-inbox wielu hostów, explorer (drzewo, fuzzy find, upload/download), edytor GPUI Kit, auto port forwarding + otwieranie w przeglądarce. Efekt: zastępuje VS Code Remote-SSH w codziennym workflow.
  - **Status 2026-12-04:** 011 hosty (ADR-022) zaimplementowane na gałęzi `011-hosts-attach`: widok Hosts i lista z `~/.ssh/config` (Include, `ssh -G`), stany hostów bez pytań w tle, podpinanie istniejących sesji (desktop i TUI), `divider run --on HOST`, `divider hosts`. **Czeka na właściciela:** desktop na Windows (`specs/011-hosts-attach/quickstart.md`).
  - **Status 2026-12-04:** 013 automatyczne aktualizacje (ADR-024, bez rozbieżności z implementacją) zaimplementowane na gałęzi `013-auto-update`: podpisany feed (`scripts/release.sh`, klucze w `~/.config/divider-release/`), launcher `Divider.exe` z powrotem do poprzedniej wersji, pobieranie w tle i „Restart to update” z przywróceniem paneli, `divider update`, podpowiedź w TUI, sprzątanie `~/.divider/bin`, `retire` starszych daemonów. Na VPS: fmt, clippy (Linux + Windows) i testy zielone, długie testy (100 cykli reattach przez SSH i lokalnie, 20 równoległych instalacji, łańcuch przekazań) przechodzą; wydanie preview `0.0.1-preview.166` w `artifacts/feed`, feedy testowe A–E w `artifacts/013`. Panel Updates i restart nie mają testów GPUI headless (VPS nie buduje GPUI na Linuksie); logika w `updater/tests.rs`. **Czeka na właściciela:** desktop na Windows (`specs/013-auto-update/quickstart.md` §3–§6).
  - **Status 2026-12-05:** 016 edytor główny z serwerami języka (ADR-029) zaimplementowany na gałęzi `016-editor-lsp`: capability `lsp` i strumień `lsp` w daemonie (multipleksowanie, przekazanie, relay bez `lsp`), diagnostyka push i pull, karta edytora z kartami, paskami konfliktu, widokiem dużych plików i Problemami, `divider lsp ls|stop`. Na VPS: fmt, clippy (Linux + Windows) i testy zielone, e2e przez sshd (rozłączenie, przekazanie, logi bez treści), na żywo TypeScript 7 i rust-analyzer. **Czeka na właściciela:** desktop na Windows (`specs/016-editor-lsp/quickstart.md`); bramka wydania osobno.
  - **Status 2026-12-05:** wydanie preview `0.0.1-preview.207` po 016 (bramka na `main` z 009–016): fmt, clippy i 861 testów zielonych (testy plików nie zależą już od wolnego miejsca na dysku), długie testy przechodzą (100 cykli reattach przez SSH i lokalnie, 20 równoległych instalacji, łańcuch przekazań, wklejanie 100 MiB, budżety 016 bez testu zapisu 1 GiB — za mało miejsca), 015 T040/T041 zmierzone: budżety spełnione poza przepustowością SC-005 (upload 25 %, download 46 % `scp`; 015 T044). Feed `artifacts/feed` (207 + 166, zainstalowane 166 widzi 207), `artifacts/001` i `artifacts/002` odświeżone; hosty macOS wymagały stuba CoreServices.
  - **Status 2026-12-05:** 018 przekierowanie portów (ADR-027) zaimplementowane na gałęzi `018-port-forwarding`: wykrywanie w daemonie (Linux `/proc/net/tcp{,6}`, macOS `listeners`, Windows `GetExtendedTcpTable`), adresy z wyjścia sesji, strumień `port.connect`, `Forwarder` w kliencie (przeżywa zerwanie i przekazanie), desktop (powiadomienie z „Open” — przeglądarka nigdy sama, widok Ports, linki w nagłówku panelu, licznik w linii statusu, ręczne przekierowania w `desktop-ports`), `divider ports`, `divider forward`, TUI `^B P`. Na VPS: fmt, clippy (Linux, Windows, macOS `aarch64` dla `divider-core`/`divider-client`) i testy zielone; długie testy T031 przeniesione do bramki wydania 020. **Czeka na właściciela:** desktop i `divider.exe` na Windows (`specs/018-port-forwarding/quickstart.md`).
  - **Status 2026-12-05:** wydanie preview `0.0.1-preview.225` po 018, na prośbę właściciela (`main` z 009–018 i poprawką wydajności transferów): fmt, clippy (Linux + Windows) i 982 testy zielone; bez długich testów (zostają w bramce 020). Feed `artifacts/feed` (225 + 207 + 166, zainstalowane 207 widzi 225), `artifacts/001` i `artifacts/002` odświeżone.
  - **Status 2026-12-06:** wydanie preview `0.0.1-preview.265` po 020 (`main` z 009–020 i poprawką paneli ADR-034): fmt, clippy (Linux + Windows) i 1166 testów zielonych; długie testy przechodzą (100 cykli reattach przez SSH i lokalnie, 20 równoległych instalacji, łańcuch przekazań, 017 T035, 018 T031, 019 magazyn 1 GB i zalew przy przekazaniu, 020 SC-002/SC-004; wyniki w `tasks.md`/`research.md` spec'ów). Poprawki bramki: git w testach nie wchodzi do repo (`$TMPDIR/.git`), wyciek daemonów testów LSP, wyścig odpisywania zadań, skan portów Linux przez netlink. Feed `artifacts/feed` (265 + 225 + 207; 166 usunięte, zainstalowane 225 widzi 265), `artifacts/001` i `artifacts/002` odświeżone.
  - **Status 2026-12-07:** wydanie preview `0.0.1-preview.288` (`main` z 009–022: 022 podgląd plików ADR-033, 021 okna ADR-032): fmt, clippy (Linux + Windows) i pełne testy zielone na gałęziach (dwa testy CLI raz pod obciążeniem, pojedynczo zielone); bez długich testów (daemon od 265 zmieniony tylko o `media.probe` i `serve` z 022, ich testy zielone). Integrator poprawił przed scaleniem 021: przeniesiony edytor zapisuje względem wersji bazowej (konflikt zamiast nadpisania). Feed `artifacts/feed` (288 + 265 + 225; 207 usunięte, zainstalowane 225 widzi 288), `artifacts/001` i `artifacts/002` odświeżone. **M2 kodowo zamknięte; czeka na właściciela:** desktop na Windows (widoki 021/022 i całe UI od 008 tylko skompilowane).
- **M3 — Agenci:** profile agentów, statusy (OSC 7501/hooki/heurystyki), powiadomienia desktop/dźwięk, tryb strukturalny (ACP + omp RPC), menedżer logowań i kluczy, resume po reboocie.
  - **Status 2026-12-01:** 010 sejf kluczy (ADR-021) zaimplementowany na gałęzi `010-key-vault`: CLI `divider vault`, `--key`, TUI (`S`/`V`), desktop (`Keys…`), proxy trybu ukrytego, przekazanie z kluczami. **Czeka na właściciela:** desktop na Windows (`specs/010-key-vault/quickstart.md`).
  - **Status 2026-12-04:** 012 wklejanie zrzutów i plików (ADR-023) zaimplementowane na gałęzi `012-screenshot-paste`: strumień `paste.put` i `session.paste` w daemonie (relay do starszych instancji i hostów 011, przeżywa przekazanie), sprzątanie 24 h / 1 h / 512 MiB, desktop (Ctrl+V/Alt+V z obrazkiem, Ctrl+Shift+V, prawy klik, upuszczanie plików, postęp i anulowanie), `divider paste` na komputerze właściciela, podpowiedź w TUI. **Czeka na właściciela:** desktop i `divider.exe` na Windows z Claude Code, Codex i omp na VPS (`specs/012-screenshot-paste/quickstart.md` §2–§5).
- **M4 — Git + równoległość:** worktree na zadanie, checkpointy, diff review, PR + pętla CI, review drugim modelem, kanban, LSP przez daemon (diagnostyka/definicje w edytorze).
- **M5 — Pluginy + customizacja:** konfiguracja w plikach + `AGENTS.md`, motywy, keymapy, pluginy TS (GUI i daemon), przykładowe pluginy.
- **M6 — Współpraca + trwałość:** multi-attach, linki share przez relay E2E, push (ntfy/natywne), upgrade daemona bez zabijania PTY.
