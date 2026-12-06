# Specification Analysis Report (/speckit-analyze, 2026-12-06)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, DESIGN.md, dependency contracts (009 streams; 015 contracts/streams.md,
client-api, `divider-proto::fs::Entry`; 016 contracts/desktop.md "Opening files", `ui/editor.rs`
bodies; 017 diff-card open event; terminal links), gpui-pre 0.3.14 / gpui-base / gpui-component 0.11.0
sources. No CRITICAL findings. HIGH and MEDIUM findings were resolved in the artifacts (owner
unreachable: integrator-proxy).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | client-api `ensure_local`, data-model cache `key`, 015 `Entry` | The cache was keyed by an etag, but `fs.stat`'s `Entry` has no etag (only `size`, `mtime_ms`); media files are never read, so no etag exists for Play | Key = (host, path, size, mtime_ms) from `fs_stat`; second stat after download re-keys a changed file; `MediaInfo` carries `mtime_ms` (client-api, data-model, research R10, ADR-033, T004/T005) |
| H2 | Underspecification | HIGH | FR-028 vs FR-029/SC-009 | Play had no size limit while the cache is capped at 2 GiB: the sweep after a 3 GiB download would delete the file being opened | Play and Open with system app ≤ 4 GiB (larger → Download to…); the sweep keeps the entry just made; SC-009 reworded (spec, desktop.md media card, T004/T032) |
| H3 | Coverage | HIGH | US6 #3, FR-027 | When `media.probe` is refused (no ffprobe, old daemon) there is no header, so the card had no size for "type and size" and the Play label | Media card `fs_stat`s in parallel with the probe (desktop.md "Media card", T032) |
| H4 | Security | HIGH | R1, FR-010, FR-034 | GPUI's SVG path uses `usvg`'s default href resolver, which reads files on the PC by absolute path (UNC → NTLM leak on Windows) | Own `usvg::Options` refusing every string href; only `data:` rasters (research R3, T009 with file/UNC/http fixtures) |
| H5 | Security | HIGH | FR-015/016, gpui-kit `TextView` defaults | Without overrides, `TextView` resolves image URLs through GPUI's HTTP client and opens clicked links | `image_source` (host-relative and `data:` only), `link` (unsupported schemes as text), `on_link_click` (allowlist) (desktop.md, T014, T016, T022) |
| H6 | Constitution | HIGH | US4, Principle VI | An HTML page view with a web view (WebView2/wry) violates "no webview" | Static native render (`TextView::html`), explicit single-file "Open in browser"; local folder server rejected (research R5) |
| M1 | Dependency | MEDIUM | US5, research R4 | hayro's robustness (timeouts/OOM) and binary size are not known for this app | Gate T023 (size budget ≤ 4 MiB, fixture renders), worker thread + page timeout + `catch_unwind`; pdfium-render named fallback; OOM residual in plan Risks |
| M2 | Underspecification | MEDIUM | FR-008, D3D11 atlas | Images > 16,384 px cannot be uploaded; every animation frame is a tile | Shown ≤ 8,192 px with the real size kept; animations ≤ 256 MiB of frames else first frame (R1, R3, T008) |
| M3 | Underspecification | MEDIUM | FR-009, GPUI `img` | GPUI owns the animation frame index; there is no pause API | Stop swaps in a frame-0 `RenderImage`; reduce motion starts stopped (desktop.md, T011) |
| M4 | Inconsistency | MEDIUM | tasks Phase 2 vs stories | A shared dispatcher landed before the views would expose unfinished views between stories | Kinds are dispatched only by the story that adds their view; until then 016 Summary (tasks checkpoint) |
| M5 | Inconsistency | MEDIUM | tasks T024 | Marked `[P]` while sharing `preview/pdf.rs` with T023 | Marker removed; US5 strictly sequential |
| M6 | Underspecification | MEDIUM | US2 #7, FR-003 | Markdown/HTML above the editor's limits had no rendered view defined | Large view + Preview/Page only, ≤ 4 MiB of text (desktop.md "Opening files" 4) |
| M7 | Coverage | MEDIUM | Edge case "changes while being read" | 015 refuses with `CONFLICT` after its own retry; no UI wording | T007: "Changed while reading" + Reload |
| M8 | Coverage | MEDIUM | FR-005 for CSV table mode | Reload rules were only explicit for images/PDF/media | T020 keeps sort, delimiter, encoding, header and scroll row on reload |
| M9 | Coverage | MEDIUM | FR-036 | No task owned logging rules | T007 (desktop), T028 (host) |
| L1 | Terminology | LOW | spec, contracts | "preview tab" (016's transient tab) vs "preview" (this feature) | Spec uses "preview tab" only for 016's notion; the feature's views are "previews"/"views" |
| L2 | Dependency | LOW | docs/decisions.md | ADR-031 (020) and ADR-032 (021) exist only on sibling branches | ADR-033 placed after ADR-028 here; order fixed at merge (plan Risk 6) |
| L3 | Constitution | LOW | AGENTS.md "ask ≥ 3 questions" | Owner unreachable | Round 13 #7–#8 cover scope and video; all other answers recorded as integrator-proxy decisions (spec Clarifications, research Decisions) |
| L4 | Dependency | LOW | Error code ranges (015 70–79, 016 100–105, 017 110–117, 020 120–129) | No overlap | 022 uses 140–144, reserves 145–149 |
| L5 | Ambiguity | LOW | research R3/R4/R5 | Three statements are `[INFERENCE]` (roxmltree entity bounds, PDFium DLL size, browsers' `file://` origin rules) | T009 billion-laughs fixture; pdfium only if the gate fails; Open in browser is explicit and tooltipped |
| L6 | Underspecification | LOW | desktop.md image zoom | An unverified GPUI gesture API was named | Removed; Windows precision touchpads deliver pinch as Ctrl+wheel |
| L7 | Ambiguity | LOW | FR-012 "approximately" | Scroll sync precision not measurable | Defined as top-level block proportional mapping (research R6, T015); owner judges in quickstart row 14 |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T007, T011, T013, T017, T020, T021, T026, T032, T034 |
| FR-002 | T002, T007 |
| FR-003 | T002, T007, T017, T021 |
| FR-004 | T003, T007, T011, T016, T018, T025 |
| FR-005 | T013, T020, T026, T032 |
| FR-006 | T011, T017, T020, T021, T026, T032 |
| FR-007 | T010, T011 |
| FR-008 | T008, T011 |
| FR-009 | T008, T011 |
| FR-010 | T009, T012 |
| FR-011 | T006, T017 |
| FR-012 | T015, T016, T017 |
| FR-013 | T016, T021 |
| FR-014 | T005, T021 |
| FR-015 | T014, T016, T022 |
| FR-016 | T014, T016, T022 |
| FR-017 | T018 |
| FR-018 | T018, T020 |
| FR-019 | T019, T020 |
| FR-020 | T018, T019, T020 |
| FR-021 | T012, T017, T020, T021 |
| FR-022 | T024, T026 |
| FR-023 | T024, T025, T026 |
| FR-024 | T023, T025, T026 |
| FR-025 | T027, T028 |
| FR-026 | T028 |
| FR-027 | T031, T032 |
| FR-028 | T005, T032 |
| FR-029 | T004, T005, T007 |
| FR-030 | T002, T004, T007 |
| FR-031 | T033, T034 |
| FR-032 | T027, T028, T030 |
| FR-033 | T029, T030 |
| FR-034 | T008, T009, T014, T016, T022, T025 |
| FR-035 | T011, T020, T026, T036 |
| FR-036 | T007, T028 |

| Success criterion | Verified by |
|---|---|
| SC-001 | T003, T011; quickstart rows 1, 9 |
| SC-002 | owner (quickstart rows 2–3) |
| SC-003 | T015, T017; row 14 |
| SC-004 | T018, T020; row 20 |
| SC-005 | T008, T009, T022, T025 (automated); rows 7, 10 |
| SC-006 | T028 (incl. real-ffmpeg ignored test); rows 28, 32 |
| SC-007 | T005, T032; row 29 |
| SC-008 | T023, T025, T026; rows 25–26 |
| SC-009 | T004, T005 |
| SC-010 | T036; row 35 |

Tasks without a requirement of their own: T001 (dependencies), T035 (owner samples), T037 (ADR),
T038 (gate) — all support work.

## Constitution alignment

All seven principles pass (plan Constitution Check). Principle VI drove the HTML decision (H6);
Principle II is met by capability `media` with the poster carried in a 009 stream, not JSON;
Principle V by Linux-run tests of every pure module and the host service with fake tools; Principle
III by reuse (GPUI decoders, gpui-kit `TextView`/`DataTable`, 015 downloads, 016 login PATH) and three
new crates justified in Complexity Tracking.

## Metrics

- Functional requirements: 36; success criteria: 10; user stories: 7; tasks: 38.
- Requirements with ≥ 1 task: 36/36 (100 %); success criteria with a verification: 10/10.
- Ambiguities open: 0; duplications: 0; critical issues: 0.

## Next actions

Ready for `/speckit-implement` after rebasing on `main`, starting with Phase 1–3 (images, MVP).
Owner decisions still open (not blocking): see research "Decisions" — especially whether the HTML
"Simplified page" is enough or a faithful page is wanted later (only via an explicit browser copy
under the constitution), and whether remote images in Markdown should ever load on request.
