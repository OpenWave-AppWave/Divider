# Contract: Drag-out to Windows Explorer (vendored `gpui-pre-windows` patch 3)

Implements FR-029 / User Story 5. Research R13 holds the facts and alternatives. Two parts: the
desktop (`crates/divider-desktop/src/files/drag_out.rs`) and a third local patch in
`vendor/gpui-pre-windows` (marked `Divider patch: drag-out`, listed in `vendor/README.md`), kept
local like patches 1–2 (rounds 3–4: no upstream PR).

## GPUI contract used (gpui-pre 0.3.14, unchanged)

- `.on_drag(value, render)` then `.external_drag_payload(|value, window, cx| Option<ExternalDragPayload>)`
  on the explorer row. The resolver runs once per drag, when the pointer leaves the window.
- `ExternalDragPayload::Files(FileDragPaths::new([(path, is_dir)]))` — local paths only.
- Platform: `PlatformWindow::can_start_external_drag()` and `start_external_drag(&payload) ->
  bool`; when the platform drag ends the window must receive
  `PlatformInput::FileDrop(FileDropEvent::Ended)` (→ `App::end_platform_drag`). Re-entering the
  source window is restored to an internal drag by GPUI.

## Desktop part

1. `on_drag` on a file or folder row (not lossy, not "other"):
   - file larger than 256 MiB → no drag-out: the resolver returns `None`; on leaving the window a
     notification says "<name> is 1.2 GB; drag-out is limited to 256 MB. Use Download to…".
   - otherwise create `%TEMP%\Divider\drag\<16 hex>\` with a `.pending` marker and start the
     download (client `download` into that folder; folders as archives — cancelled with
     "<name> is larger than 256 MB" when the archive header's `bytes` exceeds the limit). The
     transfer is not shown in the Transfers list and not queued behind other transfers (it runs
     at once), but failures are notified.
   - on success remove `.pending`; on failure write `.failed` containing the reason and remove
     `.pending`.
2. Resolver: returns `Files([(<dir>\<local name>, is_dir)])` immediately (the path is final; its
   content may still be arriving). On non-Windows platforms it returns the payload only when the
   download already completed, else `None`.
3. The drag ends inside the window (drop on a tree row = move flow; elsewhere = nothing) → the
   download is cancelled and the folder removed.
4. Sweep: at start and hourly, remove `%TEMP%\Divider\drag\*` older than 24 h unless `.pending`
   exists and is younger than 24 h.
5. Explorer and terminal drop handlers ignore external paths under `%TEMP%\Divider\drag\`.

## Patch part (`vendor/gpui-pre-windows`)

New module `src/drag_source.rs` plus small hooks in `window.rs`/`platform.rs`; `Cargo.toml` adds
the `windows` features it needs (`Win32_System_Ole`, `Win32_System_Com`,
`Win32_System_Com_StructuredStorage`, `Win32_System_Memory`, `Win32_UI_Shell`; several are
already enabled for the drop target — keep the list minimal).

1. `can_start_external_drag(&self) -> bool { true }`.
2. `start_external_drag(&self, payload)`: store the payload in the window state and
   `PostMessageW(hwnd, WM_DIVIDER_DRAG_OUT, …)`; return `true`. (`DoDragDrop` runs a modal loop;
   starting it from inside GPUI's event dispatch would re-enter the window's borrowed state.)
3. Window procedure, on `WM_DIVIDER_DRAG_OUT`: release mouse capture, build the data object, call
   `SHDoDragDrop(hwnd, data_object, None, DROPEFFECT_COPY, &mut effect)` (shell default drop
   source and drag image), then deliver `FileDropEvent::Ended` to the window's input handler.
4. Data object (`#[implement(IDataObject, IDataObjectAsyncCapability)]`), aggregating the
   free-threaded marshaler (`CoCreateFreeThreadedMarshaler`):
   - formats: `CF_HDROP` (`DROPFILES` with wide, double-NUL-terminated paths in an `HGLOBAL`) and
     `CFSTR_PREFERREDDROPEFFECT` (`DROPEFFECT_COPY`); `EnumFormatEtc` lists both; `SetData`
     accepts the shell's private formats (stored, returned on `GetData`) so the drag image helper
     works; everything else `DV_E_FORMATETC`.
   - `IDataObjectAsyncCapability`: `GetAsyncMode → TRUE`; `StartOperation` records "async";
     `InOperation`; `EndOperation` records the result.
   - `GetData(CF_HDROP)`:
     - no `.pending` in any payload path's parent folder → answer at once;
     - async (after `StartOperation`, called on a non-UI thread through the free-threaded
       marshaler) → wait until `.pending` disappears (poll every 50 ms, at most 30 min); a
       `.failed` marker → `E_FAIL`;
     - synchronous → wait at most 1 s, then `DV_E_FORMATETC` and post `WM_DIVIDER_DRAG_LATE` so
       the desktop shows "The download of <name> was still running; use Download to… for large
       files".
     The marker convention (`.pending`/`.failed` beside the payload path) is the only coupling
     between the patch and the desktop; the patch knows nothing about Divider's protocol.
5. `IDropTarget` (existing) is unchanged; GPUI's restore-on-reentry handles drags returning into
   the window.

## Verification

- Spike first (tasks T028–T030, owner's Windows 11): log which path Explorer takes (async
  `StartOperation` + `GetData` thread id vs UI thread), drop on the desktop and in an Explorer
  window, a 5 MB file (ready before the drop), a 200 MB file dropped at once (pending at drop),
  drag back into the window, Esc during the drag; GPUI keeps repainting during the modal loop.
- If Explorer never uses async mode: keep the synchronous rule (1 s, then refuse with the message)
  and update quickstart §2 and research R13 "Unverified" accordingly — no further fallback code.
- `scripts/xwin.sh clippy -p divider-desktop` builds the patch; unit tests of the marker wait logic
  run on the host (pure function over a filesystem path, `cfg(test)` on all platforms).
