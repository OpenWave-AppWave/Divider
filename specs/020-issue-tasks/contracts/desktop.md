# Contract: Desktop — New task from issue, Tasks, Trackers settings

Owner: `divider-desktop::ui::task` (dialogs) and small additions to `sidebar.rs`, `pane.rs`,
`palette_view.rs`. Visual language: DESIGN.md (Obserwatorium) — overlays at 97 % raised tint,
gpui-kit components themed through `Theme::update`, state by shape, red-light only for "needs you"
(never for write-back problems), every text ≥ 4.5:1 on its surface (contrast tests in `glass.rs`
cover the new text roles; no new colour is introduced).

## Entry points

- Palette commands (`PaletteCommand`): `New task from issue…`, `Tasks on <host>…` (one per
  connected host with `tasks`), `Tracker accounts…`.
- Sidebar host header context menu: `New task from issue…`, `Tasks…`.
- Host without `tasks`: commands disabled with tooltip "Divider on <host> is too old for tasks.
  Reconnect to update it." No tracker account configured: the dialog opens on an empty state with
  `Add a tracker account…`.

## New task from issue (overlay, 980 × 680, min 760 × 560, radius 14)

**Left column (360 px)**
- Host select (connected hosts with `tasks`; "This computer" first) and Repository select (the
  host's recent projects from sessions and tasks, plus `Other folder…` → path input checked with
  `task.repo`, errors inline "Not a git repository on <host>").
- Account select (from `trackers.toml`; Jira shows site, GitHub shows "GitHub CLI on <host>" or
  "token from vault").
- gpui-kit `Tabs`: `Assigned to me` · `Search`. Search: `Input` with search icon, 300 ms debounce,
  ≥ 2 characters; a pasted URL or key resolves directly. GitHub: `Checkbox` "Only <owner/repo>"
  (checked when the repository has a GitHub origin).
- List (virtual): rows 46 px like sidebar rows — line 1: key (Geist Mono 12 px, muted) · title
  (13 px, SemiBold when selected); line 2: status · type · updated age (12 px, muted). Selection =
  text 7 % fill. Loading = one muted line "Loading issues…" (no animation; only the tracking arc moves, DESIGN.md).
  Errors replace the list: message + action (`Unlock vault`, `Test account`, `Retry`).
- Vault locked and the account needs it → the list area shows `Unlock the vault to see issues`
  with the spec 010 unlock dialog button.

**Right column (fills)**
- Header: key · title (16 px SemiBold), `Open in browser` ghost link button.
- Notes block (raised card, no colour fill): T-EXTERNAL in text colour with the gpui-kit warning
  icon; T-INVISIBLE / T-HTML / T-CUT below in muted, when they apply.
- Form (gpui-kit `Form`, 2 columns at ≥ 900 px, else 1): `Branch` (Input, prefilled; on change
  `task.repo {branch}` → hint "Branch exists — the task continues on it" or error "Checked out in
  <path>"), `Base` (Input, default current branch, placeholder `HEAD`), `Separate worktree`
  (Checkbox, default from settings; hint shows the worktree path), `Agent` (Select of recent agent
  commands + free text; default from settings), `Keys…` (spec 010 key checklist for the
  repository's project, none ticked; button label shows the count), `Write back when the agent
  finishes` (Switch; default from the account), `Move issue to` (Select: `Don't change` + the
  issue's transitions; Jira only; default from the account's `finish_status` when available),
  `Move to at start` (same, collapsed under `More…`), `Settle time` (Select 0, 1, 5, 15, 60 min;
  under `More…`).
- Prompt: gpui-kit input in code mode (as the spec 015/016 file card), editable, markdown, Geist
  Mono 13 px, min 12 lines, fills the remaining height; `Reset to generated` ghost button.
  Changing the branch rewrites only the prompt's branch line when the owner has not edited that
  line.
- Footer: `Cancel` (ghost) · `Start task` (primary; disabled while required fields are invalid,
  with the reason as tooltip). Enter in single-line inputs does not start; Ctrl+Enter does.

**Start**: builds `TrackerAuth` (vault unlock if needed), calls `task.create`; on success closes,
opens the session in a new card focused (as opening any session), and shows a notification
"Task PROJ-123 started on <host> · branch PROJ-123-fix-…"; errors appear inline above the footer
(error colour + ×, with the server's message), nothing closes.

## Tasks on <host> (overlay, 900 × 600)

Table (virtual list), refreshed every 5 s while open (`task.list {git: true}`):

| Column | Content |
|---|---|
| Session | spec 008 mark of the session's state (exited/lost = dashed ring) |
| Issue | key (mono, muted) + title |
| Branch | branch and worktree folder (tooltip = full path), `missing` tag |
| Git | `dirty`, `↑n`, `merged` (text tags, muted) |
| Write-back | `Posted 3m ago` (link opens the comment), `Settling · 2m`, `Pending · retry in 4m` + last error tooltip, `Sign-in needed` + `Unlock vault` button, `Failed` + reason tooltip, `Off` |
| Actions | `…` menu: Open session, Open issue, Finish now, Retry write-back, Send prompt (only when not delivered), Write-back on/off, Show prompt, Remove… |

Header: host label, `Clean up (n)` button (n = `task.cleanup {dry_run: true}` candidates; disabled at
0) → AlertDialog listing them → removes. `Remove…` → AlertDialog with what will happen ("Removes
the worktree folder <path>. Deletes branch <b> if it is merged."); refusals show the reasons and a
`Remove anyway` destructive button (force) except for `running`; pending write-backs need the
checkbox "Drop n pending write-backs".

## Tracker accounts (overlay, 640 × 520)

List of accounts; editor: kind (Jira / GitHub), name, Jira site + email, token source (`Vault
key…` picker showing the vault's items by project with their domains; GitHub also `GitHub CLI on
the task's host`), start/finish status (free text), write-back default, `Test` (runs
`tracker.check` on a chosen connected host; shows "Signed in as <user>" or the error, and saves
detected `api`/`cloud_id`). Warning when the chosen item's domains do not include the address the
account needs ("Add <domain> to the key's allowed domains in the vault"). Saves `trackers.toml`.
Task defaults (agent, worktree, settle) at the bottom.

## Session surfaces

- Sidebar row line 2 for task sessions without a status message: `host · KEY title`.
- Pane header: after the agent name, a chip `KEY` (mono 12 px, hairline, no fill); click opens the
  issue in the browser (`cx.open_url`); tooltip = title.

## Background behaviour

- After connecting to a host with `tasks`, and after every vault unlock: `trackers::arm_pending`.
- Notification (gpui-kit, once per task and state change) when a task's write-back becomes `Failed`
  or `Sign-in needed`: "Couldn't update PROJ-123: <reason>" with `Show tasks`.

## Tests (headless GPUI)

Dialog flow with a fake client (assigned list → select → prompt shown with notes → branch change
updates the prompt line → start sends the edited prompt and selected keys); vault-locked state;
host without `tasks`; tasks overlay with every write-back state; remove refusal → force flow; clean
up confirmation lists exactly the candidates; arm-on-unlock calls `task.arm` once per account;
contrast tests for chip and notes text on overlay and pane surfaces.
