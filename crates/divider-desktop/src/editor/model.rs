//! The document state machine (spec 016 contracts/desktop.md "Saving",
//! "Changes on disk", research R12, R13): saved text and version, one save
//! at a time, conflicts with the shown disk version, reloads of clean
//! buffers, deleted files; and the tab rules of an editor card. Pure: the
//! GPUI document does the I/O and feeds results back.

use super::text::{self, TextFormat};

/// What the editor knows about the file on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskState {
    InSync,
    /// A newer version than the buffer's base; `text` is `None` when it
    /// cannot be shown in the editor (binary, too large) or is not read yet.
    Changed {
        etag: String,
        text: Option<String>,
    },
    Deleted,
    /// The host is not connected.
    Unknown,
}

/// The bar under the path bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bar {
    Conflict,
    Deleted,
    NotEditable,
}

/// A write to start: `write_file(path, bytes, if_match)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveJob {
    pub bytes: Vec<u8>,
    pub if_match: Option<String>,
    /// The buffer text the save started from (becomes the saved text).
    pub snapshot: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveStart {
    Write(SaveJob),
    /// A save is running; this one follows it.
    Queued,
    ReadOnly,
    /// The file was deleted on the host: ask "Recreate <name>?".
    AskRecreate,
}

/// How a write ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved {
        etag: String,
    },
    /// `CONFLICT` with the current tag (`None`: the file is gone).
    Conflict {
        etag: Option<String>,
    },
    Failed(String),
    Disconnected,
}

/// What the document shows after a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AfterSave {
    /// Saved; send `didSave`; start the queued save when `again`.
    Saved {
        again: bool,
    },
    Conflict,
    Deleted,
    /// "Couldn't save <name>: <message>".
    Failed(String),
    NotConnected,
}

/// A read of the file after a change on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskRead {
    Text {
        bytes: Vec<u8>,
        etag: String,
    },
    /// Binary or over the editable limits now.
    NotEditable {
        etag: String,
        binary: bool,
    },
    Missing,
}

/// What to do after a disk read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskAction {
    Nothing,
    /// Replace the buffer (undo keeps the old text), then `reloaded`.
    Reload {
        text: String,
        etag: String,
        format: TextFormat,
    },
    ShowConflict,
    ShowNotEditable {
        binary: bool,
    },
    Deleted,
}

/// One document's state, beside its buffer.
#[derive(Debug, Clone)]
pub struct DocModel {
    pub saved: String,
    pub format: TextFormat,
    pub base_etag: Option<String>,
    pub disk: DiskState,
    pub bar: Option<Bar>,
    pub bar_hidden: bool,
    pub read_only: bool,
    saving: Option<String>,
    queued: bool,
}

impl DocModel {
    /// A document loaded with version `etag`.
    pub fn new(saved: String, format: TextFormat, etag: String, read_only: bool) -> DocModel {
        DocModel {
            saved,
            format,
            base_etag: Some(etag),
            disk: DiskState::InSync,
            bar: None,
            bar_hidden: false,
            read_only,
            saving: None,
            queued: false,
        }
    }

    pub fn is_modified(&self, buffer: &str) -> bool {
        buffer.len() != self.saved.len() || buffer != self.saved
    }

    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    fn show(&mut self, bar: Bar) {
        self.bar = Some(bar);
        self.bar_hidden = false;
    }

    /// Ctrl+S.
    pub fn begin_save(&mut self, buffer: &str) -> SaveStart {
        if self.read_only {
            return SaveStart::ReadOnly;
        }
        if self.saving.is_some() {
            self.queued = true;
            return SaveStart::Queued;
        }
        if self.disk == DiskState::Deleted {
            self.show(Bar::Deleted);
            return SaveStart::AskRecreate;
        }
        SaveStart::Write(self.job(buffer, self.base_etag.clone()))
    }

    fn job(&mut self, buffer: &str, if_match: Option<String>) -> SaveJob {
        self.saving = Some(buffer.to_owned());
        SaveJob {
            bytes: text::encode(buffer, self.format),
            if_match,
            snapshot: buffer.to_owned(),
        }
    }

    /// "Overwrite on disk": conditioned on the disk version shown.
    pub fn overwrite(&mut self, buffer: &str) -> Option<SaveJob> {
        let DiskState::Changed { etag, .. } = &self.disk else {
            return None;
        };
        let etag = etag.clone();
        (self.saving.is_none()).then(|| self.job(buffer, Some(etag)))
    }

    /// "Recreate": create only.
    pub fn recreate(&mut self, buffer: &str) -> Option<SaveJob> {
        (self.saving.is_none()).then(|| self.job(buffer, None))
    }

    pub fn save_done(&mut self, outcome: SaveOutcome) -> AfterSave {
        let snapshot = self.saving.take().unwrap_or_default();
        let again = std::mem::take(&mut self.queued);
        match outcome {
            SaveOutcome::Saved { etag } => {
                self.saved = snapshot;
                self.base_etag = Some(etag);
                self.disk = DiskState::InSync;
                self.bar = None;
                AfterSave::Saved { again }
            }
            SaveOutcome::Conflict { etag: Some(etag) } => {
                // A newer conflict replaces the shown version.
                self.disk = DiskState::Changed { etag, text: None };
                self.show(Bar::Conflict);
                AfterSave::Conflict
            }
            SaveOutcome::Conflict { etag: None } => {
                self.disk = DiskState::Deleted;
                self.show(Bar::Deleted);
                AfterSave::Deleted
            }
            SaveOutcome::Failed(m) => AfterSave::Failed(m),
            SaveOutcome::Disconnected => AfterSave::NotConnected,
        }
    }

    /// The file changed on disk (watch, rescan, reconnect) and was read.
    pub fn disk_read(&mut self, buffer_modified: bool, read: DiskRead) -> DiskAction {
        match read {
            DiskRead::Text { bytes, etag } => {
                if bytes == text::encode(&self.saved, self.format) {
                    // A touch or our own save.
                    self.base_etag = Some(etag);
                    self.disk = DiskState::InSync;
                    if self.bar == Some(Bar::Conflict) {
                        self.bar = None;
                    }
                    return DiskAction::Nothing;
                }
                let (text, format, lossy) = text::decode(&bytes);
                if lossy || text::exceeds_limits(&text).is_some() {
                    self.disk = DiskState::Changed { etag, text: None };
                    self.show(Bar::NotEditable);
                    return DiskAction::ShowNotEditable { binary: false };
                }
                if !buffer_modified && !self.read_only {
                    return DiskAction::Reload { text, etag, format };
                }
                self.disk = DiskState::Changed {
                    etag,
                    text: Some(text),
                };
                self.show(Bar::Conflict);
                DiskAction::ShowConflict
            }
            DiskRead::NotEditable { etag, binary } => {
                self.disk = DiskState::Changed { etag, text: None };
                self.show(Bar::NotEditable);
                DiskAction::ShowNotEditable { binary }
            }
            DiskRead::Missing => {
                self.disk = DiskState::Deleted;
                DiskAction::Deleted
            }
        }
    }

    /// The buffer now holds `text` from disk version `etag`.
    pub fn reloaded(&mut self, text: String, etag: String, format: TextFormat) {
        self.saved = text;
        self.format = format;
        self.base_etag = Some(etag);
        self.disk = DiskState::InSync;
        self.bar = None;
    }

    /// "Reload from disk" (after the owner confirmed): the shown version.
    pub fn take_disk_text(&self) -> Option<(String, String)> {
        match &self.disk {
            DiskState::Changed {
                etag,
                text: Some(t),
            } => Some((t.clone(), etag.clone())),
            _ => None,
        }
    }

    pub fn hide_bar(&mut self) {
        self.bar_hidden = true;
    }

    pub fn disconnected(&mut self) {
        self.disk = DiskState::Unknown;
    }

    /// The path bar's phrase and whether it is in the error colour.
    pub fn phrase(&self) -> Option<(&'static str, bool)> {
        if self.saving.is_some() {
            return Some(("Saving…", false));
        }
        match self.disk {
            DiskState::Changed { .. } => Some(("Changed on disk", true)),
            DiskState::Deleted => Some(("Deleted on disk", true)),
            DiskState::Unknown => Some(("Not connected", true)),
            DiskState::InSync if self.read_only => Some(("Read-only — Not UTF-8", false)),
            DiskState::InSync => None,
        }
    }

    /// The bar to show, if any.
    pub fn visible_bar(&self) -> Option<Bar> {
        self.bar.filter(|_| !self.bar_hidden)
    }
}

/// How a file is opened (contracts/desktop.md "Opening files").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    Preview,
    Pinned,
    ToTheSide,
}

/// The tabs of one editor card, by document id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tabs {
    /// Drawn order (spec 024: contiguous by group, see `regroup`).
    pub tabs: Vec<u64>,
    pub active: usize,
    /// The preview tab's id.
    pub preview: Option<u64>,
    /// Most recently active first; the same ids as `tabs` (spec 024 FR-001).
    pub recent: Vec<u64>,
    /// Pinned by the owner: never auto-closed (spec 024 FR-007).
    pub pinned: Vec<u64>,
}

impl Tabs {
    /// Adds `id` (not yet open in this card): `Preview` replaces the
    /// preview tab (returned: the document to close), `Pinned` goes after
    /// the active tab.
    pub fn open(&mut self, id: u64, mode: OpenMode) -> Option<u64> {
        let mut replaced = None;
        let at = match (mode, self.preview) {
            (OpenMode::Preview, Some(p)) => {
                let i = self.index(p).expect("preview is a tab");
                self.tabs[i] = id;
                self.forget(p);
                replaced = Some(p);
                i
            }
            _ => {
                let i = if self.tabs.is_empty() {
                    0
                } else {
                    self.active + 1
                };
                self.tabs.insert(i, id);
                i
            }
        };
        self.preview = (mode == OpenMode::Preview).then_some(id);
        self.active = at;
        self.touch(id);
        replaced
    }

    pub fn index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| *t == id)
    }

    /// Focuses an open tab; a non-preview open keeps it.
    pub fn focus(&mut self, id: u64, mode: OpenMode) {
        if self.select(id) && mode != OpenMode::Preview {
            self.keep(id);
        }
    }

    /// Makes `id` the active tab (and the most recent); false when it is not a tab.
    pub fn select(&mut self, id: u64) -> bool {
        let Some(i) = self.index(id) else {
            return false;
        };
        self.active = i;
        self.touch(id);
        true
    }

    /// Editing or double-clicking keeps the preview tab (spec 016 "pin").
    pub fn keep(&mut self, id: u64) {
        if self.preview == Some(id) {
            self.preview = None;
        }
    }

    pub fn is_pinned(&self, id: u64) -> bool {
        self.pinned.contains(&id)
    }

    /// Pin tab / Unpin tab; pinning a preview tab keeps it.
    pub fn toggle_pinned(&mut self, id: u64) {
        if self.index(id).is_none() {
            return;
        }
        if let Some(i) = self.pinned.iter().position(|p| *p == id) {
            self.pinned.remove(i);
        } else {
            self.keep(id);
            self.pinned.push(id);
        }
    }

    /// Removes `id`; the tab to its left (or the new first) becomes active.
    pub fn close(&mut self, id: u64) {
        let Some(i) = self.index(id) else {
            return;
        };
        self.tabs.remove(i);
        self.forget(id);
        if self.preview == Some(id) {
            self.preview = None;
        }
        if self.active >= i && self.active > 0 {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
    }

    pub fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).copied()
    }

    /// Ctrl+PgDn / Ctrl+PgUp (wrapping, by drawn position).
    pub fn cycle(&mut self, forward: bool) {
        let n = self.tabs.len();
        if n > 0 {
            self.active = if forward {
                (self.active + 1) % n
            } else {
                (self.active + n - 1) % n
            };
            if let Some(id) = self.active_id() {
                self.touch(id);
            }
        }
    }

    /// Reorders the tabs so equal keys are contiguous, groups in order of first appearance and
    /// tabs in their relative order (stable); the active tab stays active.
    pub fn regroup<K: PartialEq>(&mut self, key: impl Fn(u64) -> K) {
        let active = self.active_id();
        let keys: Vec<K> = self.tabs.iter().map(|id| key(*id)).collect();
        let mut firsts: Vec<usize> = Vec::with_capacity(keys.len());
        for (i, k) in keys.iter().enumerate() {
            firsts.push(keys[..i].iter().position(|o| o == k).unwrap_or(i));
        }
        let mut order: Vec<usize> = (0..self.tabs.len()).collect();
        order.sort_by_key(|i| firsts[*i]);
        if order.iter().enumerate().all(|(a, b)| a == *b) {
            return;
        }
        self.tabs = order.iter().map(|i| self.tabs[*i]).collect();
        if let Some(a) = active.and_then(|a| self.index(a)) {
            self.active = a;
        }
    }

    fn touch(&mut self, id: u64) {
        self.recent.retain(|r| *r != id);
        self.recent.insert(0, id);
    }

    fn forget(&mut self, id: u64) {
        self.recent.retain(|r| *r != id);
        self.pinned.retain(|p| *p != id);
    }
}

/// Where an open goes when the file is not open in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target<C> {
    Card(C),
    /// A new editor card split right of the focused card.
    NewCard,
}

/// The card for an open: `ToTheSide` → new; else the most recently
/// focused editor card still open; none → new.
pub fn target_card<C: Copy + PartialEq>(
    mode: OpenMode,
    focus_order: &[C],
    open: &[C],
) -> Target<C> {
    if mode == OpenMode::ToTheSide {
        return Target::NewCard;
    }
    focus_order
        .iter()
        .rev()
        .find(|c| open.contains(c))
        .map_or(Target::NewCard, |c| Target::Card(*c))
}

/// Navigation rule (research R7): a file opened from server S's location
/// outside S's root stays with S instead of being resolved.
pub fn stays_with_origin(path: &str, origin_root: &str) -> bool {
    let root = origin_root.trim_end_matches(['/', '\\']);
    !(path.starts_with(root)
        && path[root.len()..]
            .chars()
            .next()
            .is_some_and(|c| c == '/' || c == '\\'))
}

/// What closing several modified documents asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseAsk {
    Nothing,
    /// "Save changes to <name>?"
    One(String),
    /// "Save changes to N files?" with up to 5 names, then "and K more".
    Many {
        title: String,
        names: String,
    },
}

pub fn close_ask(modified: &[String]) -> CloseAsk {
    match modified {
        [] => CloseAsk::Nothing,
        [one] => CloseAsk::One(format!("Save changes to {one}?")),
        many => {
            let shown: Vec<&str> = many.iter().take(5).map(String::as_str).collect();
            let mut names = shown.join(", ");
            if many.len() > 5 {
                names.push_str(&format!(" and {} more", many.len() - 5));
            }
            CloseAsk::Many {
                title: format!("Save changes to {} files?", many.len()),
                names,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> DocModel {
        DocModel::new(text.into(), TextFormat::default(), "e1".into(), false)
    }

    fn write(m: &mut DocModel, buffer: &str) -> SaveJob {
        match m.begin_save(buffer) {
            SaveStart::Write(j) => j,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn modified_save_queue_and_snapshot() {
        let mut m = doc("a\n");
        assert!(!m.is_modified("a\n"));
        assert!(m.is_modified("ab\n"));
        let j = write(&mut m, "ab\n");
        assert_eq!(
            (j.if_match.as_deref(), j.bytes.as_slice()),
            (Some("e1"), &b"ab\n"[..])
        );
        assert_eq!(m.phrase(), Some(("Saving…", false)));
        // Edits during the save stay modified; a second save waits.
        assert_eq!(m.begin_save("abc\n"), SaveStart::Queued);
        assert_eq!(
            m.save_done(SaveOutcome::Saved { etag: "e2".into() }),
            AfterSave::Saved { again: true }
        );
        assert!(m.is_modified("abc\n"));
        assert!(
            !m.is_modified("ab\n"),
            "undo back to the saved text clears it"
        );
        let j = write(&mut m, "abc\n");
        assert_eq!(j.if_match.as_deref(), Some("e2"));
        assert_eq!(
            m.save_done(SaveOutcome::Failed("disk full".into())),
            AfterSave::Failed("disk full".into())
        );
        assert!(m.is_modified("abc\n"));
        let mut ro = DocModel::new("x".into(), TextFormat::default(), "e".into(), true);
        assert_eq!(ro.begin_save("y"), SaveStart::ReadOnly);
    }

    #[test]
    fn conflicts_deleted_and_overwrite() {
        let mut m = doc("a\n");
        write(&mut m, "mine\n");
        assert_eq!(
            m.save_done(SaveOutcome::Conflict {
                etag: Some("e5".into())
            }),
            AfterSave::Conflict
        );
        assert_eq!(m.visible_bar(), Some(Bar::Conflict));
        assert_eq!(m.phrase(), Some(("Changed on disk", true)));
        // Overwrite is conditioned on the shown version; a newer conflict replaces it.
        let j = m.overwrite("mine\n").unwrap();
        assert_eq!(j.if_match.as_deref(), Some("e5"));
        m.save_done(SaveOutcome::Conflict {
            etag: Some("e6".into()),
        });
        assert_eq!(
            m.overwrite("mine\n").unwrap().if_match.as_deref(),
            Some("e6")
        );
        m.save_done(SaveOutcome::Saved { etag: "e7".into() });
        assert_eq!((m.disk.clone(), m.visible_bar()), (DiskState::InSync, None));
        // Hide keeps the phrase; the next save shows the bar again.
        m.disk_read(
            true,
            DiskRead::Text {
                bytes: b"agent\n".to_vec(),
                etag: "e8".into(),
            },
        );
        m.hide_bar();
        assert_eq!(m.visible_bar(), None);
        assert_eq!(m.phrase(), Some(("Changed on disk", true)));
        write(&mut m, "mine 2\n");
        m.save_done(SaveOutcome::Conflict {
            etag: Some("e8".into()),
        });
        assert_eq!(m.visible_bar(), Some(Bar::Conflict));
        // CONFLICT without a tag: deleted; saving asks to recreate.
        write(&mut m, "mine 3\n");
        assert_eq!(
            m.save_done(SaveOutcome::Conflict { etag: None }),
            AfterSave::Deleted
        );
        assert_eq!(m.begin_save("mine 3\n"), SaveStart::AskRecreate);
        assert_eq!(m.recreate("mine 3\n").unwrap().if_match, None);
    }

    #[test]
    fn disk_changes() {
        let mut m = doc("a\n");
        // Equal bytes: only the tag.
        assert_eq!(
            m.disk_read(
                false,
                DiskRead::Text {
                    bytes: b"a\n".to_vec(),
                    etag: "e2".into()
                }
            ),
            DiskAction::Nothing
        );
        assert_eq!(m.base_etag.as_deref(), Some("e2"));
        // Clean: reload.
        let a = m.disk_read(
            false,
            DiskRead::Text {
                bytes: b"b\r\n".to_vec(),
                etag: "e3".into(),
            },
        );
        let DiskAction::Reload { text, etag, format } = a else {
            panic!("{a:?}")
        };
        assert_eq!(text, "b\n");
        m.reloaded(text, etag, format);
        assert_eq!(m.format.eol, text::Eol::Crlf);
        assert!(!m.is_modified("b\n"));
        // Modified: conflict with the disk text kept for Compare / Reload.
        assert_eq!(
            m.disk_read(
                true,
                DiskRead::Text {
                    bytes: b"c\n".to_vec(),
                    etag: "e4".into()
                }
            ),
            DiskAction::ShowConflict
        );
        assert_eq!(m.take_disk_text(), Some(("c\n".into(), "e4".into())));
        // Not editable any more.
        assert_eq!(
            m.disk_read(
                false,
                DiskRead::NotEditable {
                    etag: "e5".into(),
                    binary: true
                }
            ),
            DiskAction::ShowNotEditable { binary: true }
        );
        assert_eq!(m.visible_bar(), Some(Bar::NotEditable));
        assert_eq!(
            m.disk_read(
                false,
                DiskRead::Text {
                    bytes: b"\xff\xfe".to_vec(),
                    etag: "e6".into()
                }
            ),
            DiskAction::ShowNotEditable { binary: false }
        );
        // Gone: phrase only.
        assert_eq!(m.disk_read(false, DiskRead::Missing), DiskAction::Deleted);
        assert_eq!(m.phrase(), Some(("Deleted on disk", true)));
        m.disconnected();
        assert_eq!(m.phrase(), Some(("Not connected", true)));
    }

    /// SC-003: random interleavings of owner edits, saves and agent writes
    /// (same-size rewrites and deletes included) never lose text and never
    /// overwrite a version the owner has not seen.
    #[test]
    fn random_interleavings_lose_nothing() {
        struct Host {
            bytes: Option<Vec<u8>>,
            etag: u64,
        }
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..100 {
            let mut host = Host {
                bytes: Some(b"v0\n".to_vec()),
                etag: 1,
            };
            let mut m = doc("v0\n");
            let mut buffer = "v0\n".to_owned();
            let mut agent_texts = Vec::new();
            for step in 0..40 {
                match rnd(5) {
                    0 => buffer.push_str(&format!("o{step}\n")),
                    1 => {
                        // An agent rewrites (same size sometimes) or deletes.
                        if rnd(5) == 0 {
                            host.bytes = None;
                        } else {
                            let t = if rnd(2) == 0 {
                                "v9\n".to_owned()
                            } else {
                                format!("a{step}\n")
                            };
                            agent_texts.push(t.clone());
                            host.bytes = Some(t.into_bytes());
                        }
                        host.etag += 1;
                        // The watch fires: read and decide.
                        let read = match &host.bytes {
                            Some(b) => DiskRead::Text {
                                bytes: b.clone(),
                                etag: host.etag.to_string(),
                            },
                            None => DiskRead::Missing,
                        };
                        let modified = m.is_modified(&buffer);
                        if let DiskAction::Reload { text, etag, format } =
                            m.disk_read(modified, read)
                        {
                            assert!(!modified);
                            buffer = text.clone();
                            m.reloaded(text, etag, format);
                        }
                    }
                    _ => {
                        let job = match m.begin_save(&buffer) {
                            SaveStart::Write(j) => j,
                            SaveStart::AskRecreate => m.recreate(&buffer).unwrap(),
                            other => panic!("{other:?}"),
                        };
                        // The host's conditional write.
                        let current = host.bytes.as_ref().map(|_| host.etag.to_string());
                        let outcome = if job.if_match == current {
                            host.bytes = Some(job.bytes.clone());
                            host.etag += 1;
                            SaveOutcome::Saved {
                                etag: host.etag.to_string(),
                            }
                        } else {
                            SaveOutcome::Conflict { etag: current }
                        };
                        let saved = matches!(outcome, SaveOutcome::Saved { .. });
                        m.save_done(outcome);
                        if !saved {
                            // The owner's text is still in the buffer.
                            assert!(m.visible_bar().is_some());
                        }
                    }
                }
                // Invariant: the buffer is either saved on the host or kept.
                if !m.is_modified(&buffer) && m.disk == DiskState::InSync {
                    assert_eq!(
                        host.bytes.as_deref(),
                        Some(text::encode(&buffer, m.format).as_slice())
                    );
                }
            }
        }
    }

    #[test]
    fn tabs_preview_and_targets() {
        let mut t = Tabs::default();
        assert_eq!(t.open(1, OpenMode::Preview), None);
        assert_eq!(
            t.open(2, OpenMode::Preview),
            Some(1),
            "the preview tab is replaced"
        );
        assert_eq!(t.tabs, [2]);
        t.keep(2);
        assert_eq!(t.open(3, OpenMode::Preview), None);
        assert_eq!(t.tabs, [2, 3]);
        t.open(4, OpenMode::Pinned);
        assert_eq!((t.tabs.clone(), t.preview), (vec![2, 3, 4], None));
        t.focus(3, OpenMode::Pinned);
        assert_eq!(t.active_id(), Some(3));
        t.cycle(true);
        assert_eq!(t.active_id(), Some(4));
        t.cycle(true);
        assert_eq!(t.active_id(), Some(2));
        t.close(2);
        assert_eq!((t.tabs.clone(), t.active_id()), (vec![3, 4], Some(3)));
        assert_eq!(
            target_card(OpenMode::Preview, &[1, 2, 3], &[1, 2]),
            Target::Card(2)
        );
        assert_eq!(
            target_card(OpenMode::ToTheSide, &[1], &[1]),
            Target::NewCard
        );
        assert_eq!(
            target_card::<u8>(OpenMode::Pinned, &[], &[]),
            Target::NewCard
        );
        assert!(stays_with_origin(
            "/home/kc/.cargo/registry/x.rs",
            "/home/kc/src/p"
        ));
        assert!(!stays_with_origin("/home/kc/src/p/a.rs", "/home/kc/src/p/"));
        assert!(stays_with_origin("/home/kc/src/px/a.rs", "/home/kc/src/p"));
        assert_eq!(close_ask(&[]), CloseAsk::Nothing);
        assert_eq!(
            close_ask(&["a.rs".into()]),
            CloseAsk::One("Save changes to a.rs?".into())
        );
        let many: Vec<String> = (0..7).map(|i| format!("f{i}")).collect();
        assert_eq!(
            close_ask(&many),
            CloseAsk::Many {
                title: "Save changes to 7 files?".into(),
                names: "f0, f1, f2, f3, f4 and 2 more".into()
            }
        );
    }

    #[test]
    fn tabs_recency_follows_use_and_close() {
        let mut t = Tabs::default();
        t.open(1, OpenMode::Pinned);
        t.open(2, OpenMode::Pinned);
        t.open(3, OpenMode::Pinned);
        assert_eq!(t.recent, [3, 2, 1]);
        t.select(1);
        assert_eq!((t.active_id(), t.recent.clone()), (Some(1), vec![1, 3, 2]));
        t.cycle(true);
        assert_eq!(t.recent[0], t.active_id().unwrap());
        t.close(3);
        assert!(!t.recent.contains(&3));
        assert!(!t.select(9), "not a tab");
        // A replaced preview leaves the recency list and the pins.
        t.open(4, OpenMode::Preview);
        t.toggle_pinned(4);
        assert_eq!((t.preview, t.is_pinned(4)), (None, true), "pinning keeps");
        t.toggle_pinned(4);
        t.open(5, OpenMode::Preview);
        assert_eq!(t.open(6, OpenMode::Preview), Some(5));
        assert!(!t.recent.contains(&5) && !t.pinned.contains(&5));
        assert_eq!(t.recent.len(), t.tabs.len());
    }

    #[test]
    fn regroup_is_stable_and_keeps_the_active_tab() {
        let mut t = Tabs::default();
        for id in [1, 2, 3, 4, 5] {
            t.open(id, OpenMode::Pinned);
        }
        // Tabs are 1..5 in order; groups: odd / even.
        t.select(4);
        t.regroup(|id| id % 2);
        assert_eq!(t.tabs, [1, 3, 5, 2, 4]);
        assert_eq!(t.active_id(), Some(4));
        let before = t.clone();
        t.regroup(|id| id % 2);
        assert_eq!(t, before, "already grouped: unchanged");
    }
}
