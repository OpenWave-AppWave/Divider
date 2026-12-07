# Contract: Updates panel source choice (desktop)

Implements FR-038–FR-040, FR-024, FR-027. Amends 013 contracts/desktop-ui.md "Updates panel"; every
other part of that contract (palette commands, ready prompt, restart confirm, rolled-back notice)
stays. Look: DESIGN.md ("Obserwatorium"): overlay glass 97 %, text/muted only, no status colour for
updates, focus ring = text colour, gpui-kit components themed by `Theme::update`, no icons added.
Code: `ui/updates_view.rs` (view), `updater.rs` (texts and `SourceKind` logic, tested without GPUI),
`ui/workspace.rs`/`ui/shell.rs` (saving, checks).

## Layout (480 px dialog, title "Updates")

GitHub selected:

```text
Divider 0.0.1-preview.301 · preview                    (13 px SemiBold; channel muted)
Up to date · checked 14:02                              (12 px muted state line)

Source      (•) GitHub   ( ) Folder                     (13 px label + RadioGroup, as Channel)
Releases from github.com/OpenWave-AppWave/Divider       (12 px muted, selectable)

Channel     ( ) Stable   (•) Preview
[x] Check for updates automatically

[Check now]  [Restart to update]            Use previous version (0.0.1-preview.293)
```

Folder selected:

```text
Source      ( ) GitHub   (•) Folder
[ C:\divider-feed                                    ]  [Choose folder…]
Folder, file:// or https:// address of the release folder      (12 px muted hint, or the BadSource text)
```

## Behaviour

| Action | Result |
|---|---|
| Panel opens | `SourceKind` from the saved source: absent/empty/`github` → GitHub; anything else → Folder with the saved text in the field. No field focus by default (013's `NoSource` focus rule is gone); focus starts on the source radio. |
| Select "GitHub" while Folder was saved | `set_update_source("")`: saved source cleared (written as absent), check starts (source changed). The field's text is kept in the view until the panel closes, so switching back restores it without saving. |
| Select "Folder" while GitHub is saved | Field row appears with the last text of this panel session (else empty) and gets focus; nothing saved. |
| Commit the field (Enter / blur) with Folder selected | 013 rules: valid non-empty text is saved and starts a check when changed; invalid shows the `BadSource` text; **empty saves nothing** (stays on the previously saved source). Typing `github` saves GitHub (stored as absent) and flips the radio to GitHub. |
| "Choose folder…" | Unchanged (system folder picker, then commit). |
| Panel closes with Folder selected and nothing committed | Saved source unchanged (GitHub). |

## Texts (in `updater`, tested)

| Situation | Text |
|---|---|
| Source line (GitHub) | `Releases from github.com/OpenWave-AppWave/Divider` |
| No stable release | `No stable release on GitHub yet · checked HH:MM` |
| No release | `No release on GitHub yet · checked HH:MM` |
| Rate limited | `Update check failed · HH:MM · GitHub's limit for anonymous update checks from this network is reached; try again after HH:MM` |
| Unmanaged (GitHub) | `<v> is available. This copy isn't installed with the Divider launcher; install it with the command in the README or from https://github.com/OpenWave-AppWave/Divider/releases/download/v<v>/Divider-<v>-windows-x86_64.zip` |
| `NoSource` text | removed |

The no-release texts are `Idle` lines (muted), not failures with a reason prefix.

## Keyboard and accessibility

Tab order: source radio → (field → Choose folder, when Folder) → channel radio → checkbox → Check now →
Restart to update (when shown) → Use previous version (when shown); arrows move inside a radio group;
Esc closes. Radio items have labels "GitHub" and "Folder"; the GitHub source line is plain text (no
link — the app never opens a browser without a reason). Contrast: existing `text`/`muted` tokens only.

## Verification

`updater` tests: `SourceKind` for absent / `""` / `"github"` / folder / URL; texts above;
`Unmanaged` zip for GitHub. View: `scripts/xwin.sh clippy -p divider-desktop`; behaviour by the owner
(quickstart §5).
