//! The editor card (spec 016 contracts/desktop.md): documents on gpui-kit's
//! code editor with tabs and a preview tab, the path bar, saving, the
//! conflict / deleted / not-editable bars, Compare, the large-file view and
//! the summary for binary files; the window's `EditorRegistry` (language
//! hubs per host, opens from language servers and Problems). The rules live
//! in `crate::editor` (tested without GPUI); language features in
//! `ui::editor_lsp`.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use divider_client::lsp::encoding::Encoding;
use divider_client::lsp::languages::{Language, language_for};
use divider_client::{Client, ReadFile};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::dock::{Panel, PanelEvent, PanelId, TabGroup};
use gpui_kit::component::input::RopeExt as _;
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputEditsEvent, InputState, Position, Replace, Rope,
    ShowCompletions, TabSize,
};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::editor::model::{
    AfterSave, Bar, CloseAsk, DiskAction, DiskRead, DiskState, DocModel, OpenMode, SaveJob,
    SaveOutcome, SaveStart, Tabs,
};
use crate::editor::problems::{Problem, Severity};
use crate::editor::tabs::{GroupKey, SetKey, Sets, Switcher, TabStash};
use crate::editor::text::{self, EDIT_MAX_BYTES, Indent};
use crate::editor::{compare, edits, sync};
use crate::files::explorer::{name_of, parent_of};
use crate::files::human_size;
use crate::glass::Surface;
use crate::keys::{self, EditorKey};
use crate::settings::Settings;
use crate::ui::editor_large::LargeView;
use crate::ui::editor_lsp::{self, Key, LspHub, char_pos};
use crate::ui::files::run;
use crate::ui::theme::{
    GAP, Look, MONO_FAMILY, MONO_SIZE, RADIUS_SM, TEXT_BODY, TEXT_SMALL, overlay_dialog,
};

use crate::preview::PreviewKind;

#[path = "editor_preview.rs"]
mod doc_preview;
pub use doc_preview::{Preview, PreviewView, Served, Shown};

gpui_kit::actions!(
    divider_editor,
    [
        Save,
        SaveAll,
        CloseTab,
        NextTab,
        PreviousTab,
        /// Ctrl+Tab: the recency switcher (spec 024).
        SwitchNext,
        SwitchPrevious,
        GoToLine,
        AddNextMatch,
        ToggleComment,
        ShowHover,
        GoToDefinitionCmd,
        FindReferences,
        RenameSymbol,
        FormatDocument,
        NextProblem,
        PreviousProblem,
        FoldAtCursor,
        UnfoldAtCursor,
        ToggleSoftWrap,
        /// Show the explorer card's Problems view (global).
        ShowProblems,
        ToggleFormatOnSave,
        RestartServer,
        OpenServerLog,
        ReopenWithEditor,
        /// Markdown: the preview beside the editor on/off (Ctrl+K V, spec 022).
        TogglePreview,
        /// Search the card's open tabs (Ctrl+E, spec 024).
        SearchTabs,
        /// Pin / unpin the active tab (Ctrl+K Shift+Enter, spec 024).
        TogglePin,
    ]
);

/// Files up to this size are read for the large-file view.
pub const READ_MAX: u64 = 64 * 1024 * 1024;
/// The large view reloads on change up to this size.
const LARGE_RELOAD_MAX: u64 = 16 * 1024 * 1024;
/// Format on save waits this long.
const FORMAT_WAIT: Duration = Duration::from_secs(2);
/// Rename waits this long.
const RENAME_WAIT: Duration = Duration::from_secs(30);
/// The Ctrl+Tab list shows once the key is held this long (spec 024 FR-002).
const SWITCHER_DELAY: Duration = Duration::from_millis(150);
/// Rows of the Ctrl+Tab list.
const SWITCHER_ROWS: usize = 12;

/// The editor keys (contracts/desktop.md "Keys", `crate::keys::EDITOR`).
pub fn key_bindings() -> Vec<KeyBinding> {
    let ctx = Some(keys::EDITOR_CONTEXT);
    let mut b: Vec<KeyBinding> = keys::EDITOR
        .iter()
        .filter_map(|(key, k)| {
            Some(match k {
                EditorKey::Save => KeyBinding::new(key, Save, ctx),
                EditorKey::SaveAll => KeyBinding::new(key, SaveAll, ctx),
                EditorKey::CloseTab => KeyBinding::new(key, CloseTab, ctx),
                EditorKey::NextTab => KeyBinding::new(key, NextTab, ctx),
                EditorKey::PreviousTab => KeyBinding::new(key, PreviousTab, ctx),
                EditorKey::SwitchNext => KeyBinding::new(key, SwitchNext, ctx),
                EditorKey::SwitchPrevious => KeyBinding::new(key, SwitchPrevious, ctx),
                EditorKey::Replace => KeyBinding::new(key, Replace, ctx),
                EditorKey::GoToLine => KeyBinding::new(key, GoToLine, ctx),
                EditorKey::AddNextMatch => KeyBinding::new(key, AddNextMatch, ctx),
                EditorKey::ToggleComment => KeyBinding::new(key, ToggleComment, ctx),
                EditorKey::Completions => KeyBinding::new(key, ShowCompletions, ctx),
                EditorKey::ShowHover => KeyBinding::new(key, ShowHover, ctx),
                EditorKey::GoToDefinition => KeyBinding::new(key, GoToDefinitionCmd, ctx),
                EditorKey::FindReferences => KeyBinding::new(key, FindReferences, ctx),
                EditorKey::Rename => KeyBinding::new(key, RenameSymbol, ctx),
                EditorKey::Format => KeyBinding::new(key, FormatDocument, ctx),
                EditorKey::NextProblem => KeyBinding::new(key, NextProblem, ctx),
                EditorKey::PreviousProblem => KeyBinding::new(key, PreviousProblem, ctx),
                EditorKey::Fold => KeyBinding::new(key, FoldAtCursor, ctx),
                EditorKey::Unfold => KeyBinding::new(key, UnfoldAtCursor, ctx),
                EditorKey::SoftWrap => KeyBinding::new(key, ToggleSoftWrap, ctx),
                EditorKey::TogglePreview => KeyBinding::new(key, TogglePreview, ctx),
                EditorKey::SearchTabs => KeyBinding::new(key, SearchTabs, ctx),
                EditorKey::TogglePin => KeyBinding::new(key, TogglePin, ctx),
                // gpui-kit binds these keys to its own add-cursor actions.
                EditorKey::AddCursorAbove | EditorKey::AddCursorBelow => return None,
            })
        })
        .collect();
    b.push(KeyBinding::new(keys::PROBLEMS, ShowProblems, None));
    // gpui-kit's macOS replace key is project search here (later bindings win).
    #[cfg(target_os = "macos")]
    b.push(KeyBinding::new(
        "cmd-shift-f",
        crate::ui::files::SearchFiles,
        Some("Input"),
    ));
    b.extend(crate::ui::editor_large::key_bindings());
    b
}

/// The palette's editor commands (contracts/desktop.md "Keys").
pub const COMMANDS: [(&str, EditorCommand); 20] = [
    ("Save", EditorCommand::Save),
    ("Save all", EditorCommand::SaveAll),
    ("Close tab", EditorCommand::CloseTab),
    ("Go to line…", EditorCommand::GoToLine),
    ("Format document", EditorCommand::Format),
    ("Rename symbol…", EditorCommand::Rename),
    ("Find all references", EditorCommand::References),
    ("Go to definition", EditorCommand::Definition),
    ("Show hover", EditorCommand::Hover),
    ("Code actions…", EditorCommand::CodeActions),
    ("Next problem", EditorCommand::NextProblem),
    ("Previous problem", EditorCommand::PreviousProblem),
    ("Show problems", EditorCommand::ShowProblems),
    ("Toggle soft wrap", EditorCommand::SoftWrap),
    ("Toggle format on save", EditorCommand::FormatOnSave),
    ("Restart language server", EditorCommand::RestartServer),
    ("Open server log", EditorCommand::ServerLog),
    ("Reopen with editor", EditorCommand::Reopen),
    ("Search open tabs…", EditorCommand::SearchTabs),
    ("Pin / unpin tab", EditorCommand::TogglePin),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorCommand {
    Save,
    SaveAll,
    CloseTab,
    GoToLine,
    Format,
    Rename,
    References,
    Definition,
    Hover,
    CodeActions,
    NextProblem,
    PreviousProblem,
    ShowProblems,
    SoftWrap,
    FormatOnSave,
    RestartServer,
    ServerLog,
    Reopen,
    SearchTabs,
    TogglePin,
}

fn error_text(e: &divider_client::Error) -> String {
    match e {
        divider_client::Error::Rpc(r) => r.message.clone(),
        e => e.to_string(),
    }
}

/// Where to put the cursor after an open: an LSP position (or range) in
/// `enc`, converted with the document's text once it is loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Goto {
    pub start: (u32, u32),
    pub end: Option<(u32, u32)>,
    pub enc: Encoding,
}

impl Goto {
    /// A 1-based line (explorer, search, quick open).
    pub fn line(line: u32) -> Goto {
        Goto {
            start: (line.saturating_sub(1), 0),
            end: None,
            enc: Encoding::Utf32,
        }
    }

    /// A 1-based line and column (terminal path links, spec 024); column 1 when absent.
    pub fn at(line: u32, col: Option<u32>) -> Goto {
        Goto {
            start: (line.saturating_sub(1), col.unwrap_or(1).saturating_sub(1)),
            end: None,
            enc: Encoding::Utf32,
        }
    }
}

/// `editor::open` (contracts/desktop.md "Opening files").
#[derive(Clone)]
pub struct OpenRequest {
    pub host: String,
    pub path: String,
    pub client: Option<Client>,
    pub goto: Option<Goto>,
    pub mode: OpenMode,
    /// The server whose location opened the file (navigation rule).
    pub origin: Option<Key>,
}

// ----- registry ------------------------------------------------------------------------------

/// The window's editor state shared by the cards, the explorer and the language hubs.
pub struct EditorRegistry {
    hubs: HashMap<String, Entity<LspHub>>,
    /// The explorer's host and root (the path bar shows folders relative to it).
    pub explorer: (String, Option<String>),
    /// Every document of the window (soft wrap applies to all).
    docs: Vec<WeakEntity<Document>>,
    /// Repository roots the window knows, (host, root): session projects and the explorer's
    /// root; tabs group by them (spec 024 FR-009).
    pub roots: Vec<(String, String)>,
    _subscriptions: Vec<Subscription>,
}

pub enum RegistryEvent {
    Open(OpenRequest),
}

impl EventEmitter<RegistryEvent> for EditorRegistry {}

impl EditorRegistry {
    pub fn new() -> Self {
        Self {
            roots: Vec::new(),
            hubs: HashMap::new(),
            explorer: (String::new(), None),
            docs: Vec::new(),
            _subscriptions: Vec::new(),
        }
    }

    /// The language hub of `host` (created on first use).
    pub fn hub(
        &mut self,
        host: &str,
        client: Option<Client>,
        cx: &mut Context<Self>,
    ) -> Entity<LspHub> {
        if let Some(h) = self.hubs.get(host).cloned() {
            if client.is_some() {
                h.update(cx, |h, cx| h.set_client(client, host.to_owned(), cx));
            }
            return h;
        }
        let registry = cx.entity().downgrade();
        let hub = cx.new(|cx| {
            let mut h = LspHub::new(registry);
            h.set_client(client, host.to_owned(), cx);
            h
        });
        self._subscriptions
            .push(cx.observe(&hub, |_, _, cx| cx.notify()));
        self.hubs.insert(host.to_owned(), hub.clone());
        hub
    }

    pub fn hub_of(&self, host: &str) -> Option<&Entity<LspHub>> {
        self.hubs.get(host)
    }

    pub fn register(&mut self, doc: WeakEntity<Document>) {
        self.docs.retain(|d| d.upgrade().is_some());
        self.docs.push(doc);
    }

    /// Alt+Z: every editor of the window, persisted.
    pub fn toggle_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut s = Settings::load();
        s.editor.soft_wrap = !s.editor.soft_wrap;
        let on = s.editor.soft_wrap;
        if let Err(e) = s.save() {
            window.push_notification(format!("Setting not saved: {e}"), cx);
        }
        for d in self.docs.iter().filter_map(WeakEntity::upgrade) {
            if let Some(e) = d.read(cx).editor() {
                e.update(cx, |e, cx| e.set_soft_wrap(on, window, cx));
            }
        }
    }

    pub fn open(&mut self, request: OpenRequest, cx: &mut Context<Self>) {
        cx.emit(RegistryEvent::Open(request));
    }
}

impl Default for EditorRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// The `show_document` hook of a document's editor: locations in other files
/// open through the registry (Preview, with the server as origin); the
/// document's own locations are left to gpui-kit.
pub fn show_document_handler(
    registry: WeakEntity<EditorRegistry>,
    host: String,
    client: Option<Client>,
    own_uri: String,
    origin: Option<Key>,
    platform: divider_client::HostPlatform,
) -> gpui_kit::component::input::ShowDocumentHandler {
    Rc::new(move |params, _, cx| {
        let uri = params.uri.as_str();
        if uri == own_uri {
            return false;
        }
        let Some(path) = divider_client::lsp::uri_to_path(uri, platform) else {
            return false;
        };
        let goto = params.selection.map(|r| Goto {
            start: (r.start.line, r.start.character),
            end: Some((r.end.line, r.end.character)),
            enc: Encoding::Utf16,
        });
        let request = OpenRequest {
            host: host.clone(),
            path,
            client: client.clone(),
            goto,
            mode: OpenMode::Preview,
            origin: origin.clone(),
        };
        registry.update(cx, |r, cx| r.open(request, cx)).is_ok()
    })
}

// ----- document ------------------------------------------------------------------------------

/// What a document shows.
pub enum Body {
    Loading,
    Editor(Entity<EditorState>),
    Large {
        view: Entity<LargeView>,
        reason: String,
        /// ≤ 4 MiB: "Edit anyway" is offered.
        editable: bool,
        /// Changed on disk and too large to reload by itself.
        changed: bool,
    },
    Summary {
        binary: bool,
        size: u64,
    },
    Failed(String),
    /// A preview with no text body (image, PDF, media, a CSV over the editor limits):
    /// the document's `preview` is shown alone.
    Preview,
    /// The bytes are not the kind the name says (spec 022 "Opening files" 3).
    NotValid {
        title: String,
        detail: String,
        /// The content reads as text: "Open as text" is offered.
        text: Option<divider_client::FileContent>,
    },
}

pub enum DocEvent {
    /// The owner edited: a preview tab is pinned.
    Edited,
    /// The text is in the view (the active tab takes focus).
    Loaded,
    /// A preview's "Download to…".
    DownloadTo,
    /// HTML "Open in browser".
    OpenInBrowser,
}

pub struct Document {
    pub host: String,
    pub path: String,
    pub client: Option<Client>,
    pub language: Option<&'static Language>,
    pub lsp_key: Option<Key>,
    pub sync: Option<sync::DocSync>,
    /// Edit batches so far (stale workspace edits are discarded by it).
    pub revision: u64,
    pub body: Body,
    pub model: Option<DocModel>,
    modified: bool,
    /// The next edit event is ours (reload, workspace edit): no pin.
    quiet: bool,
    words: Option<(String, bool, Option<String>)>,
    reloaded: Option<Instant>,
    note: Option<(SharedString, Instant)>,
    goto: Option<Goto>,
    origin: Option<Key>,
    force_edit: bool,
    hub: Entity<LspHub>,
    _watch: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
    /// The preview kind of the file name (spec 022), `None` for 016's rules.
    pub kind: Option<PreviewKind>,
    pub preview: Option<Preview>,
    /// Bytes read so far of a preview load.
    progress: crate::ui::preview::Progress,
    load_started: Instant,
    /// The HTML page's static server and forward ("Open in browser").
    pub served: Option<Served>,
    registry: WeakEntity<EditorRegistry>,
    /// A preview fed by the buffer renders again after the pause.
    refresh: Option<Task<()>>,
    /// A preview-only body could not follow the file ("Deleted on disk", …).
    disk_note: Option<String>,
    _load: Option<crate::ui::preview::Job>,
    _preview_subs: Vec<Subscription>,
    /// Unsaved text of the same file in the window it moved from (spec 021 tear-off): it
    /// replaces the loaded text, which stays the saved baseline; saving checks against the
    /// version that text was based on, so a change on disk meanwhile is a conflict.
    carry: Option<Unsaved>,
}

/// Unsaved editor text moving with its card to another window, and the file version it
/// is based on.
#[derive(Clone)]
pub struct Unsaved {
    pub text: String,
    pub base_etag: Option<String>,
}

impl EventEmitter<DocEvent> for Document {}

impl Document {
    pub fn new(
        request: &OpenRequest,
        hub: Entity<LspHub>,
        registry: WeakEntity<EditorRegistry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut doc = Self {
            host: request.host.clone(),
            path: request.path.clone(),
            client: request.client.clone(),
            language: language_for(&request.path),
            lsp_key: None,
            sync: None,
            revision: 0,
            body: Body::Loading,
            model: None,
            modified: false,
            quiet: false,
            words: None,
            reloaded: None,
            note: None,
            goto: request.goto,
            origin: request.origin.clone(),
            force_edit: false,
            hub,
            _watch: Vec::new(),
            _subscriptions: Vec::new(),
            kind: crate::preview::kind_for_name(name_of(&request.path)),
            preview: None,
            progress: Default::default(),
            load_started: Instant::now(),
            served: None,
            registry: registry.clone(),
            refresh: None,
            disk_note: None,
            _load: None,
            _preview_subs: Vec::new(),
            carry: None,
        };
        let me = cx.weak_entity();
        let _ = registry.update(cx, |r, _| r.register(me));
        doc.watch(window, cx);
        doc.load(window, cx);
        doc
    }

    pub fn name(&self) -> &str {
        name_of(&self.path)
    }

    pub fn editor(&self) -> Option<Entity<EditorState>> {
        match &self.body {
            Body::Editor(e) => Some(e.clone()),
            _ => None,
        }
    }

    pub fn is_modified(&self, _: &App) -> bool {
        self.modified
    }

    /// The editor's unsaved text and the file version it is based on (what a card move
    /// carries along).
    #[must_use]
    pub fn unsaved_text(&self, cx: &App) -> Option<Unsaved> {
        match &self.body {
            Body::Editor(e) if self.modified => Some(Unsaved {
                text: e.read(cx).text().to_string(),
                base_etag: self.model.as_ref().and_then(|m| m.base_etag.clone()),
            }),
            _ => None,
        }
    }

    /// Sets the unsaved text this document takes over once it loaded (a card move).
    pub fn carry(&mut self, unsaved: Unsaved) {
        self.carry = Some(unsaved);
    }

    pub fn read_only(&self) -> bool {
        self.model.as_ref().is_none_or(|m| m.read_only)
    }

    pub fn set_words(
        &mut self,
        words: Option<(String, bool, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        self.words = words;
        cx.notify();
    }

    fn set_note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = Some((note.into(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |d, cx| {
                if d.note
                    .as_ref()
                    .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(3))
                {
                    d.note = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `fs.watch` for the file; changes, rescans and reconnects read it again.
    fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let path = vec![self.path.clone()];
        let c = client.clone();
        run(async move { c.fs_watch(&path).await });
        let mut changes = client.fs_changes();
        let (send, recv) = smol::channel::unbounded::<()>();
        let watched = self.path.clone();
        crate::remote::runtime().spawn(async move {
            loop {
                match changes.recv().await {
                    Ok(c) if c.rescan || c.paths.contains(&watched) => {}
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
                if send.send(()).await.is_err() {
                    return;
                }
            }
        });
        self._watch.push(cx.spawn_in(window, async move |this, cx| {
            while recv.recv().await.is_ok() {
                if this
                    .update_in(cx, |d, window, cx| d.check_disk(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// Reads the file and picks the view (contracts/desktop.md "Opening files" 4).
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.body = Body::Failed(format!(
                "{} is not connected",
                crate::remote::host_label(&self.host)
            ));
            return;
        };
        match self.kind {
            Some(k @ (PreviewKind::Video | PreviewKind::Audio)) => {
                self.open_media(k, client, window, cx);
                return;
            }
            Some(k) if !k.is_text() => {
                self.load_bytes(k, client, window, cx);
                return;
            }
            _ => {}
        }
        let path = self.path.clone();
        let rx = run(async move { client.read_file(&path, READ_MAX).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update_in(cx, |d, window, cx| {
                match result {
                    Ok(ReadFile::Skipped { size, binary, .. }) => {
                        d.body = Body::Summary { binary, size };
                    }
                    Ok(ReadFile::Content(c)) => d.loaded(c, window, cx),
                    Err(divider_client::Error::Rpc(e))
                        if e.code == divider_client::code::FS_NOT_FOUND =>
                    {
                        d.body = Body::Failed(format!(
                            "{} was not found on {}",
                            name_of(&d.path),
                            crate::remote::host_label(&d.host)
                        ));
                    }
                    Err(e) => d.body = Body::Failed(error_text(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn loaded(
        &mut self,
        c: divider_client::FileContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (decoded, format, lossy) = text::decode(&c.bytes);
        let too_large = text::exceeds_limits(&decoded);
        let editable_anyway = self.force_edit && c.bytes.len() <= EDIT_MAX_BYTES;
        if let Some(reason) = too_large.filter(|_| !editable_anyway && !lossy) {
            self.attach_text_preview(&decoded, true, window, cx);
            let view = cx.new(|cx| LargeView::new(decoded, window, cx));
            if let Some(g) = self.goto.take() {
                view.update(cx, |v, cx| v.go_to(g.start.0 as usize, cx));
            }
            self.body = Body::Large {
                view,
                reason: reason.reason().to_owned(),
                editable: c.bytes.len() <= EDIT_MAX_BYTES,
                changed: false,
            };
            self.model = Some(DocModel::new(String::new(), format, c.etag, true));
            cx.emit(DocEvent::Loaded);
            return;
        }
        let settings = Settings::load().editor;
        let grammar = self.language.and_then(|l| l.grammar);
        let tab = match format.indent {
            Indent::Tabs => TabSize {
                tab_size: 4,
                hard_tabs: true,
            },
            Indent::Spaces(n) => TabSize {
                tab_size: usize::from(n),
                hard_tabs: false,
            },
        };
        let editor = cx.new(|cx| {
            let mut e = EditorState::new(window, cx)
                .line_number(true)
                .soft_wrap(settings.soft_wrap)
                .indent_guides(true)
                .tab_size(tab);
            if let Some(g) = grammar {
                e = e.language(g);
            }
            e
        });
        let carried = self.carry.take();
        editor.update(cx, |e, cx| {
            e.set_value(
                carried
                    .as_ref()
                    .map_or_else(|| decoded.clone(), |u| u.text.clone()),
                window,
                cx,
            );
            if lossy {
                e.set_readonly(true, cx);
            }
        });
        self._subscriptions
            .push(cx.subscribe(&editor, |d, _, ev: &InputEditsEvent, cx| d.edited(ev, cx)));
        if self.kind == Some(PreviewKind::Markdown) {
            self._subscriptions
                .push(cx.observe(&editor, |d, e, cx| d.sync_scroll(&e, cx)));
        }
        self.attach_text_preview(&decoded, false, window, cx);
        let base = carried
            .as_ref()
            .and_then(|u| u.base_etag.clone())
            .unwrap_or(c.etag);
        self.model = Some(DocModel::new(decoded, format, base, lossy));
        self.body = Body::Editor(editor);
        self.modified = carried.is_some();
        self.apply_goto(window, cx);
        cx.emit(DocEvent::Loaded);
        if !lossy && self.language.is_some() {
            let (origin, me) = (self.origin.clone(), cx.entity());
            let hub = self.hub.clone();
            window.defer(cx, move |window, cx| {
                hub.update(cx, |h, cx| h.attach(&me, origin, window, cx));
            });
        }
    }

    /// Moves to the pending position (after load, or an open of an open file).
    pub fn go(&mut self, goto: Option<Goto>, window: &mut Window, cx: &mut Context<Self>) {
        if goto.is_some() {
            self.goto = goto;
        }
        self.apply_goto(window, cx);
        cx.emit(DocEvent::Loaded);
    }

    fn apply_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Body::Editor(editor) => {
                let Some(g) = self.goto.take() else { return };
                editor.update(cx, |e, cx| {
                    let rope = e.text().clone();
                    let (l, c) = char_pos(&rope, g.start.0, g.start.1, g.enc);
                    e.set_cursor_position(Position::new(l, c), window, cx);
                    if let Some(end) = g.end {
                        let (el, ec) = char_pos(&rope, end.0, end.1, g.enc);
                        let a = sync::offset(&rope, l, c, Encoding::Utf32);
                        let b = sync::offset(&rope, el, ec, Encoding::Utf32);
                        e.set_selected_range(a..b.max(a), cx);
                    }
                });
            }
            Body::Large { view, .. } => {
                let Some(g) = self.goto.take() else { return };
                view.update(cx, |v, cx| v.go_to(g.start.0 as usize, cx));
            }
            _ => {}
        }
    }

    fn edited(&mut self, ev: &InputEditsEvent, cx: &mut Context<Self>) {
        self.revision += 1;
        let edits: Vec<(sync::Edit, &Rope)> = ev
            .edits()
            .iter()
            .map(|(e, r)| {
                (
                    sync::Edit {
                        start: e.start_byte,
                        old_end: e.old_end_byte,
                        new_end: e.new_end_byte,
                    },
                    r,
                )
            })
            .collect();
        let hub = self.hub.clone();
        hub.read(cx).changed(self, &edits, self.revision);
        if let Some(key) = self.lsp_key.clone() {
            let path = self.path.clone();
            hub.update(cx, |h, cx| h.pull_later(path, key, cx));
        }
        if let (Some((_, rope)), Some(m)) = (ev.edits().last(), &self.model) {
            self.modified = !rope_eq(rope, &m.saved);
        }
        self.schedule_refresh(cx);
        if !std::mem::take(&mut self.quiet) {
            cx.emit(DocEvent::Edited);
        }
        cx.notify();
    }

    fn buffer(&self, cx: &App) -> Option<String> {
        self.editor().map(|e| e.read(cx).text().to_string())
    }

    // ----- saving ---------------------------------------------------------------------------

    /// Ctrl+S: format first when the setting is on (2 s limit), then write.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() || self.editor().is_none() {
            return;
        }
        if Settings::load().editor.format_on_save
            && let Some(t) = self.format_task(cx)
        {
            let server = self
                .lsp_key
                .as_ref()
                .map(|k| k.0.clone())
                .unwrap_or_default();
            cx.spawn_in(window, async move |this, cx| {
                let timer = cx.background_executor().timer(FORMAT_WAIT);
                let edits = futures_select(t, timer).await;
                let _ = this.update_in(cx, |d, window, cx| {
                    match edits {
                        Some(Ok(edits)) => d.apply_formatting(edits, window, cx),
                        Some(Err(_)) => {}
                        None => window.push_notification(
                            Notification::info(format!(
                                "Saved without formatting: {server} took longer than 2 s"
                            )),
                            cx,
                        ),
                    }
                    d.write_now(window, cx);
                });
            })
            .detach();
            return;
        }
        self.write_now(window, cx);
    }

    fn write_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.buffer(cx) else {
            return;
        };
        let Some(model) = self.model.as_mut() else {
            return;
        };
        match model.begin_save(&buffer) {
            SaveStart::Write(job) => self.write(job, window, cx),
            SaveStart::Queued | SaveStart::ReadOnly => {}
            SaveStart::AskRecreate => cx.notify(),
        }
    }

    fn write(&mut self, job: SaveJob, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.save_done(SaveOutcome::Disconnected, window, cx);
            return;
        };
        let path = self.path.clone();
        let rx = run(async move {
            client
                .write_file(&path, &job.bytes, job.if_match.as_deref())
                .await
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(r) = rx.await else { return };
            let mut check = false;
            let outcome = match r {
                Ok(w) => {
                    check = w.etag.is_none();
                    SaveOutcome::Saved {
                        etag: w.etag.unwrap_or_default(),
                    }
                }
                Err(divider_client::Error::Rpc(e))
                    if e.code == divider_client::code::FS_CONFLICT =>
                {
                    let etag = e
                        .data
                        .as_ref()
                        .and_then(|d| d.get("etag"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    check = true;
                    SaveOutcome::Conflict { etag }
                }
                // "Recreate" found the file back: a conflict with what is there now.
                Err(divider_client::Error::Rpc(e)) if e.code == divider_client::code::FS_EXISTS => {
                    check = true;
                    SaveOutcome::Conflict {
                        etag: Some(String::new()),
                    }
                }
                Err(divider_client::Error::Disconnected) => SaveOutcome::Disconnected,
                Err(e) => SaveOutcome::Failed(error_text(&e)),
            };
            let _ = this.update_in(cx, |d, window, cx| {
                d.save_done(outcome, window, cx);
                if check {
                    // The tag (or the conflicting text for Compare) comes from a read.
                    d.check_disk(window, cx);
                }
            });
        })
        .detach();
    }

    fn save_done(&mut self, outcome: SaveOutcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_mut() else {
            return;
        };
        let name = name_of(&self.path).to_owned();
        match model.save_done(outcome) {
            AfterSave::Saved { again } => {
                if let Some(rope) = self.editor().map(|e| e.read(cx).text().clone())
                    && let Some(m) = &self.model
                {
                    self.modified = !rope_eq(&rope, &m.saved);
                }
                let hub = self.hub.clone();
                hub.read(cx).saved(self);
                if again {
                    self.write_now(window, cx);
                }
            }
            AfterSave::Conflict | AfterSave::Deleted => {}
            AfterSave::Failed(m) => window.push_notification(
                Notification::error(format!("Couldn't save {name}: {m}")),
                cx,
            ),
            AfterSave::NotConnected => window.push_notification(
                Notification::warning(format!(
                    "{} is not connected. Your changes are kept; save again when it reconnects.",
                    crate::remote::host_label(&self.host)
                )),
                cx,
            ),
        }
        cx.notify();
    }

    // ----- changes on disk ------------------------------------------------------------------

    /// After `fs.changed`, a rescan or a reconnect (contracts/desktop.md "Changes on disk").
    pub fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if matches!(self.body, Body::Preview) {
            self.preview_disk_changed(client, window, cx);
            return;
        }
        if matches!(
            self.body,
            Body::Loading | Body::Failed(_) | Body::Summary { .. } | Body::NotValid { .. }
        ) {
            return;
        }
        let large = matches!(self.body, Body::Large { .. });
        let max = if large {
            LARGE_RELOAD_MAX
        } else {
            EDIT_MAX_BYTES as u64
        };
        let path = self.path.clone();
        let rx = run(async move { client.read_file(&path, max).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(r) = rx.await else { return };
            let _ = this.update_in(cx, |d, window, cx| {
                if large {
                    d.large_read(r, cx);
                    return;
                }
                let read = match r {
                    Ok(ReadFile::Content(c)) => DiskRead::Text {
                        bytes: c.bytes,
                        etag: c.etag,
                    },
                    Ok(ReadFile::Skipped { binary, etag, .. }) => {
                        DiskRead::NotEditable { etag, binary }
                    }
                    Err(divider_client::Error::Rpc(e))
                        if e.code == divider_client::code::FS_NOT_FOUND =>
                    {
                        DiskRead::Missing
                    }
                    Err(divider_client::Error::Disconnected) => {
                        if let Some(m) = d.model.as_mut() {
                            m.disconnected();
                        }
                        cx.notify();
                        return;
                    }
                    Err(_) => return,
                };
                let modified = d.modified;
                let Some(m) = d.model.as_mut() else { return };
                if let DiskAction::Reload { text, etag, format } = m.disk_read(modified, read) {
                    d.reload(text, etag, format, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A clean buffer takes the disk text: undo keeps the old one, the cursor line and
    /// scroll stay.
    fn reload(
        &mut self,
        new: String,
        etag: String,
        format: text::TextFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor() else { return };
        if let Some(m) = self.model.as_mut() {
            m.reloaded(new.clone(), etag, format);
        }
        self.quiet = true;
        self.disk_reloaded(cx);
        editor.update(cx, |e, cx| {
            let line = e.cursor_position().line;
            let scroll = e.scroll_offset();
            e.replace_all(new, window, cx);
            let lines = e.text().len_lines(ropey::LineType::LF) as u32;
            e.set_cursor_position(
                Position::new(line.min(lines.saturating_sub(1)), 0),
                window,
                cx,
            );
            e.set_scroll_offset(scroll, cx);
        });
        self.modified = false;
        self.reloaded = Some(Instant::now());
        let started = self.reloaded;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            let _ = this.update(cx, |d, cx| {
                if d.reloaded == started {
                    d.reloaded = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn large_read(&mut self, r: Result<ReadFile, divider_client::Error>, cx: &mut Context<Self>) {
        let Body::Large { view, changed, .. } = &mut self.body else {
            return;
        };
        match r {
            Ok(ReadFile::Content(c)) => {
                let (t, _, _) = text::decode(&c.bytes);
                let shown = self.preview.is_some().then(|| t.clone());
                view.update(cx, |v, cx| v.set_text(t, cx));
                *changed = false;
                if let Some(m) = self.model.as_mut() {
                    m.base_etag = Some(c.etag);
                }
                if let Some(t) = shown {
                    self.disk_reloaded(cx);
                    self.refresh_with(t, cx);
                }
            }
            Ok(ReadFile::Skipped { .. }) => *changed = true,
            Err(_) => {}
        }
        cx.notify();
    }

    /// "Reload" of a large file over the reload limit, or "Reopen" / "Edit anyway".
    pub fn reopen(&mut self, force_edit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.lsp_key.take();
        let hub = self.hub.clone();
        let path = self.path.clone();
        let doc = cx.entity_id();
        hub.update(cx, |h, cx| h.closed(doc, &path, key, cx));
        self.sync = None;
        self._subscriptions.clear();
        self._preview_subs.clear();
        self.preview = None;
        self.disk_note = None;
        self.force_edit = force_edit;
        self.body = Body::Loading;
        self.model = None;
        self.modified = false;
        self.load(window, cx);
        cx.notify();
    }

    /// "Reload from disk" after the owner confirmed.
    pub fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((t, etag)) = self.model.as_ref().and_then(DocModel::take_disk_text) else {
            return;
        };
        let format = self.model.as_ref().map(|m| m.format).unwrap_or_default();
        self.reload(t, etag, format, window, cx);
        self.reloaded = None;
        cx.notify();
    }

    /// "Overwrite on disk": conditioned on the version shown in the bar.
    pub fn overwrite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.buffer(cx) else {
            return;
        };
        if let Some(job) = self.model.as_mut().and_then(|m| m.overwrite(&buffer)) {
            self.write(job, window, cx);
        }
    }

    /// "Recreate": create only.
    pub fn recreate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.buffer(cx) else {
            return;
        };
        if let Some(job) = self.model.as_mut().and_then(|m| m.recreate(&buffer)) {
            self.write(job, window, cx);
        }
    }

    /// The tab closes: `didClose`, the watch ends.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        let key = self.lsp_key.take();
        let hub = self.hub.clone();
        let path = self.path.clone();
        let doc = cx.entity_id();
        hub.update(cx, |h, cx| h.closed(doc, &path, key, cx));
        self._watch.clear();
        self.stop_serving();
        if let Some(client) = self.client.clone() {
            let p = vec![self.path.clone()];
            run(async move { client.fs_unwatch(&p).await });
        }
    }

    // ----- language features ----------------------------------------------------------------

    /// `publishDiagnostics` for this document (server encoding → char columns).
    pub fn set_diagnostics(&mut self, params: &Value, enc: Encoding, cx: &mut Context<Self>) {
        let Some(editor) = self.editor() else { return };
        editor.update(cx, |e, cx| {
            let rope = e.text().clone();
            let list: Vec<lsp_types::Diagnostic> = params["diagnostics"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|d| {
                            let mut d = d.clone();
                            editor_lsp::ranges_to_chars(&mut d, &rope, enc);
                            serde_json::from_value(d).ok()
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let Some(set) = e.diagnostics_mut() {
                set.reset(&rope);
                set.extend(list);
            }
            cx.notify();
        });
    }

    /// Text edits of a workspace edit (server positions) as one batch; saved
    /// afterwards when the buffer was clean.
    pub fn apply_text_edits(
        &mut self,
        list: &[crate::editor::workspace_edit::TextEdit],
        enc: Encoding,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor() else { return };
        let edits = editor.read(cx).text().clone();
        let mut converted: Vec<lsp_types::TextEdit> = list
            .iter()
            .map(|t| {
                let (sl, sc) = char_pos(&edits, t.start.0, t.start.1, enc);
                let (el, ec) = char_pos(&edits, t.end.0, t.end.1, enc);
                lsp_types::TextEdit {
                    range: lsp_types::Range::new(Position::new(sl, sc), Position::new(el, ec)),
                    new_text: t.new_text.clone(),
                }
            })
            .collect();
        apply_edits(&editor, &mut converted, window, cx);
        cx.emit(DocEvent::Edited);
        if save {
            self.write_now(window, cx);
        }
    }

    /// `textDocument/formatting` with the document's indentation.
    fn format_task(&self, cx: &App) -> Option<Task<anyhow::Result<Value>>> {
        let (conn, _, caps) = self.hub.read(cx).conn_of(self)?;
        if caps
            .get("documentFormattingProvider")
            .is_none_or(|v| v.is_null() || *v == json!(false))
        {
            return None;
        }
        let indent = self
            .model
            .as_ref()
            .map(|m| m.format.indent)
            .unwrap_or_default();
        let (size, spaces) = match indent {
            Indent::Tabs => (4, false),
            Indent::Spaces(n) => (u32::from(n), true),
        };
        let platform = self.hub.read(cx).platform();
        let params = json!({
            "textDocument": {"uri": divider_client::lsp::path_to_uri(&self.path, platform)},
            "options": {"tabSize": size, "insertSpaces": spaces},
        });
        Some(editor_lsp::request(
            &conn,
            "textDocument/formatting",
            params,
            cx,
        ))
    }

    fn apply_formatting(&mut self, result: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor() else { return };
        let enc = self
            .hub
            .read(cx)
            .conn_of(self)
            .map_or(Encoding::Utf16, |c| c.1);
        let rope = editor.read(cx).text().clone();
        let mut list: Vec<lsp_types::TextEdit> = result
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        let mut t = t.clone();
                        editor_lsp::ranges_to_chars(&mut t, &rope, enc);
                        serde_json::from_value(t).ok()
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !list.is_empty() {
            apply_edits(&editor, &mut list, window, cx);
        }
    }

    /// Shift+Alt+F.
    pub fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.format_task(cx) else {
            let server = self
                .lsp_key
                .as_ref()
                .map_or("The language server", |k| k.0.as_str());
            let note = format!("{server} can't format this file");
            self.set_note(note, cx);
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let r = t.await;
            let _ = this.update_in(cx, |d, window, cx| match r {
                Ok(v) => d.apply_formatting(v, window, cx),
                Err(e) => d.set_note(format!("Format failed: {e}"), cx),
            });
        })
        .detach();
    }

    /// The cursor as an LSP position in the server's encoding.
    fn cursor_lsp(&self, cx: &App) -> Option<(Value, Rope, usize)> {
        let editor = self.editor()?;
        let e = editor.read(cx);
        let enc = self
            .hub
            .read(cx)
            .conn_of(self)
            .map_or(Encoding::Utf16, |c| c.1);
        let offset = e.cursor();
        let rope = e.text().clone();
        Some((sync::position(&rope, offset, enc), rope, offset))
    }

    fn uri(&self, cx: &App) -> String {
        divider_client::lsp::path_to_uri(&self.path, self.hub.read(cx).platform())
    }
}

/// Edits (char columns of the current text) applied from the last to the
/// first, so earlier positions stay valid.
fn apply_edits(
    editor: &Entity<EditorState>,
    list: &mut Vec<lsp_types::TextEdit>,
    window: &mut Window,
    cx: &mut App,
) {
    list.sort_by(|a, b| {
        (b.range.start.line, b.range.start.character)
            .cmp(&(a.range.start.line, a.range.start.character))
    });
    editor.update(cx, |e, cx| e.apply_lsp_edits(list, window, cx));
}

/// Whether `rope` holds exactly `s` (length first, then chunk by chunk).
fn rope_eq(rope: &Rope, s: &str) -> bool {
    if rope.len() != s.len() {
        return false;
    }
    let mut at = 0;
    for chunk in rope.chunks() {
        if s.as_bytes()[at..at + chunk.len()] != *chunk.as_bytes() {
            return false;
        }
        at += chunk.len();
    }
    true
}

/// The first of a task and a timer: `None` when the timer wins.
async fn futures_select<T: 'static>(task: Task<T>, timer: Task<()>) -> Option<T> {
    use smol::future::FutureExt as _;
    async { Some(task.await) }
        .or(async {
            timer.await;
            None
        })
        .await
}

// ----- compare -------------------------------------------------------------------------------

/// A compare tab: the disk version (left) against the buffer (right).
pub struct CompareTab {
    doc: WeakEntity<Document>,
    state: Entity<DiffState>,
    name: String,
    disk_age: Instant,
}

impl CompareTab {
    fn new(doc: &Entity<Document>, cx: &mut App) -> Option<Self> {
        let d = doc.read(cx);
        let DiskState::Changed {
            text: Some(disk), ..
        } = &d.model.as_ref()?.disk
        else {
            return None;
        };
        let buffer = d.buffer(cx)?;
        let patch = compare::patch(&d.path, disk, &buffer);
        let files = DiffFile::parse(&patch).ok()?;
        let name = d.name().to_owned();
        let state = cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Split));
        Some(Self {
            doc: doc.downgrade(),
            state,
            name,
            disk_age: Instant::now(),
        })
    }
}

// ----- card ----------------------------------------------------------------------------------

enum Item {
    Doc(Entity<Document>),
    Compare(CompareTab),
}

/// What a card tells the workspace.
pub enum CardEvent {
    Focused,
    /// The last tab closed.
    Empty,
    DownloadTo(String),
    /// "Open in terminal editor": a session on the host in `cwd` running `command`.
    Terminal {
        host: String,
        cwd: String,
        command: Vec<String>,
    },
    /// HTML "Open in browser" (spec 022 R17): the workspace serves and forwards it.
    OpenInBrowser(WeakEntity<Document>),
    /// "Back to <previous>" (spec 024 FR-013): every card of the window shows this set.
    BackToSet(SetKey),
}

/// The keyboard hover popover.
struct Hover {
    lines: Vec<(Severity, String)>,
    markdown: Option<String>,
}

pub struct EditorCard {
    registry: WeakEntity<EditorRegistry>,
    tabs: Tabs,
    items: Vec<(u64, Item)>,
    focus: FocusHandle,
    /// The dock tab group holding this card (strip drag, zoom).
    slot: crate::ui::dock_chrome::Slot,
    hover: Option<Hover>,
    next_compare: u64,
    subscriptions: HashMap<u64, Vec<Subscription>>,
    /// Repeated Ctrl+D: the document and the matches added so far.
    added_matches: Option<(EntityId, Vec<std::ops::Range<usize>>)>,
    /// The open Ctrl+Tab switcher and when it opened (spec 024).
    switcher: Option<(Switcher, Instant)>,
    /// Tabs opened from an agent turn and their group label (spec 024 FR-011).
    agent_groups: HashMap<u64, String>,
    /// Collapsed tab groups (not persisted).
    collapsed: HashSet<GroupKey>,
    /// The tab set shown and the stashed ones (spec 024 FR-012).
    sets: Sets,
}

impl EventEmitter<PanelEvent> for EditorCard {}
impl EventEmitter<CardEvent> for EditorCard {}

impl Focusable for EditorCard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.active() {
            Some(Item::Doc(d)) => {
                let doc = d.read(cx);
                if let Some(f) = doc.preview_focus(cx) {
                    return f;
                }
                match &doc.body {
                    Body::Editor(e) => e.focus_handle(cx),
                    Body::Large { view, .. } => view.focus_handle(cx),
                    _ => self.focus.clone(),
                }
            }
            Some(Item::Compare(c)) => c.state.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl gpui_kit::component::dock::BasePanel for EditorCard {
    fn panel_name(&self) -> &'static str {
        "EditorCard"
    }

    /// A dock tab's close has no way to ask about unsaved changes, so it is offered only when
    /// there are none; the card's own close asks.
    fn closable(&self, cx: &App) -> bool {
        self.modified_names(cx).is_empty()
    }

    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.added_to(group);
        cx.notify();
    }

    fn set_zoomed(&mut self, zoomed: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.set_zoomed(zoomed);
        cx.notify();
    }

    /// A dock tab's close removed the card: its documents go with it (nothing is unsaved).
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.close_all(cx);
    }
}

impl Panel for EditorCard {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.title_text(cx)
    }

    fn title_bar(&self, _: &App) -> bool {
        false
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EditorCard {
    pub fn new(registry: WeakEntity<EditorRegistry>, cx: &mut Context<Self>) -> Self {
        Self {
            registry,
            tabs: Tabs::default(),
            items: Vec::new(),
            focus: cx.focus_handle(),
            slot: crate::ui::dock_chrome::Slot::default(),
            hover: None,
            // Compare tabs get ids that no entity has (top bit set).
            next_compare: 1 << 63,
            added_matches: None,
            switcher: None,
            agent_groups: HashMap::new(),
            collapsed: HashSet::new(),
            sets: Sets::default(),
            subscriptions: HashMap::new(),
        }
    }

    fn item(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|(i, _)| *i == id).map(|(_, it)| it)
    }

    fn active(&self) -> Option<&Item> {
        self.item(self.tabs.active_id()?)
    }

    pub fn active_doc(&self) -> Option<Entity<Document>> {
        match self.active()? {
            Item::Doc(d) => Some(d.clone()),
            Item::Compare(c) => c.doc.upgrade(),
        }
    }

    pub fn docs(&self) -> impl Iterator<Item = &Entity<Document>> {
        self.items.iter().filter_map(|(_, it)| match it {
            Item::Doc(d) => Some(d),
            Item::Compare(_) => None,
        })
    }

    pub fn find(&self, host: &str, path: &str, cx: &App) -> Option<Entity<Document>> {
        self.docs()
            .find(|d| {
                let d = d.read(cx);
                d.host == host && d.path == path
            })
            .cloned()
    }

    /// The active file name, and the drawn modified dot when it is modified.
    pub fn title_text(&self, cx: &App) -> String {
        self.active_doc()
            .map(|d| d.read(cx).name().to_owned())
            .unwrap_or_default()
    }

    pub fn active_modified(&self, cx: &App) -> bool {
        self.active_doc().is_some_and(|d| d.read(cx).modified)
    }

    /// The card's files for the title-bar tooltip (≤ 10, then "and N more").
    pub fn file_list(&self, cx: &App) -> String {
        let names: Vec<String> = self.docs().map(|d| d.read(cx).name().to_owned()).collect();
        let mut s = names
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if names.len() > 10 {
            s.push_str(&format!(" and {} more", names.len() - 10));
        }
        s
    }

    /// Adds a document (not yet open in the window) as a tab.
    pub fn add(
        &mut self,
        doc: Entity<Document>,
        mode: OpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert(doc, mode, window, cx);
        self.enforce_limit(cx);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// A document's tab and its subscriptions, without the limit or focus.
    fn insert(
        &mut self,
        doc: Entity<Document>,
        mode: OpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = doc.entity_id().as_u64();
        let subs = vec![
            cx.observe(&doc, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &doc,
                window,
                move |card, doc, ev: &DocEvent, window, cx| match ev {
                    DocEvent::Edited => {
                        card.tabs.keep(id);
                        cx.notify();
                    }
                    DocEvent::Loaded => {
                        if card.tabs.active_id() == Some(id) {
                            card.focus_active(window, cx);
                        }
                    }
                    DocEvent::DownloadTo => {
                        cx.emit(CardEvent::DownloadTo(doc.read(cx).path.clone()));
                    }
                    DocEvent::OpenInBrowser => {
                        cx.emit(CardEvent::OpenInBrowser(doc.downgrade()));
                    }
                },
            ),
        ];
        self.subscriptions.insert(id, subs);
        self.items.push((id, Item::Doc(doc)));
        if let Some(replaced) = self.tabs.open(id, mode) {
            self.drop_item(replaced, cx);
        }
    }

    /// The tab set shown and the stashed ones (spec 024 FR-012).
    pub fn sets(&self) -> &Sets {
        &self.sets
    }

    /// A new card joins the window's set; a restored one gets its remembered sets.
    pub fn set_sets(&mut self, sets: Sets) {
        self.sets = sets;
    }

    /// The host the card's files are on: its first document's, else its set's.
    pub fn host(&self, cx: &App) -> Option<String> {
        self.tabs
            .tabs
            .iter()
            .find_map(|id| match self.item(*id) {
                Some(Item::Doc(d)) => Some(d.read(cx).host.clone()),
                _ => None,
            })
            .or_else(|| self.sets.current.as_ref().map(|k| k.host.clone()))
    }

    /// The documents on `host` as a stash (strip order, pins, recency, active; its `key` names
    /// only the host), their ids and which of them are unsaved.
    fn stash_of(&self, host: &str, cx: &App) -> (TabStash, Vec<u64>, Vec<bool>) {
        let mut ids = Vec::new();
        let mut files = Vec::new();
        let mut modified = Vec::new();
        for id in &self.tabs.tabs {
            if let Some(Item::Doc(d)) = self.item(*id) {
                let d = d.read(cx);
                if d.host == host {
                    ids.push(*id);
                    files.push(d.path.clone());
                    modified.push(d.modified);
                }
            }
        }
        let ix = |id: &u64| ids.iter().position(|i| i == id).map(|i| i as u32);
        let stash = TabStash {
            key: SetKey {
                host: host.to_owned(),
                root: String::new(),
                branch: None,
            },
            files,
            pinned: self.tabs.pinned.iter().filter_map(ix).collect(),
            recent: self.tabs.recent.iter().filter_map(ix).collect(),
            active: self.tabs.active_id().as_ref().and_then(ix).unwrap_or(0),
        };
        (stash, ids, modified)
    }

    /// The card's files on `host` for spec 021's record (see `stash_of`).
    pub fn snapshot(&self, host: &str, cx: &App) -> TabStash {
        self.stash_of(host, cx).0
    }

    /// FR-012: stashes the shown set's tabs and closes the saved ones (unsaved tabs and other
    /// hosts' stay), then hands back `key`'s stash for the workspace to read fresh. Nothing
    /// when `key` is shown; a card without a set adopts its tabs.
    pub fn leave_set(&mut self, key: SetKey, cx: &mut Context<Self>) -> Option<TabStash> {
        let host = self.sets.current.as_ref().unwrap_or(&key).host.clone();
        let (tabs, ids, modified) = self.stash_of(&host, cx);
        let plan = self.sets.switch(key, tabs, &modified)?;
        for i in plan.close {
            self.drop_item(ids[i], cx);
        }
        cx.notify();
        plan.open
    }

    /// Documents read fresh by the workspace, arranged as `stash` remembers (FR-012, spec 021
    /// restore): strip order, pins, recency and the active tab, matched by path on `host`;
    /// tabs open already follow them. Focus stays where it is.
    pub fn restore_tabs(
        &mut self,
        host: &str,
        docs: Vec<Entity<Document>>,
        stash: &TabStash,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was = self.tabs.active_id();
        for doc in docs {
            self.insert(doc, OpenMode::Pinned, window, cx);
        }
        let ids: Vec<Option<u64>> = stash
            .files
            .iter()
            .map(|p| self.find(host, p, cx).map(|d| d.entity_id().as_u64()))
            .collect();
        let at = |i: &u32| ids.get(*i as usize).copied().flatten();
        let mut order: Vec<u64> = Vec::with_capacity(self.tabs.tabs.len());
        for id in ids.iter().flatten().chain(&self.tabs.tabs) {
            if !order.contains(id) {
                order.push(*id);
            }
        }
        self.tabs.tabs = order;
        for id in stash.pinned.iter().filter_map(at) {
            if !self.tabs.is_pinned(id) {
                self.tabs.pinned.push(id);
            }
        }
        let mut recent: Vec<u64> = Vec::with_capacity(self.tabs.recent.len());
        for id in stash
            .recent
            .iter()
            .filter_map(at)
            .chain(self.tabs.recent.iter().copied())
        {
            if !recent.contains(&id) {
                recent.push(id);
            }
        }
        self.tabs.recent = recent;
        let active = at(&stash.active).or(was);
        self.tabs.active = active.and_then(|id| self.tabs.index(id)).unwrap_or(0);
        self.enforce_limit(cx);
        cx.notify();
    }

    /// FR-006: least recently used document tabs above `editor.tab_limit` close; never a pinned,
    /// unsaved or active one, never a compare tab.
    fn enforce_limit(&mut self, cx: &mut Context<Self>) {
        let limit = Settings::load().editor.tab_limit();
        let active = self.tabs.active_id();
        let docs = self
            .items
            .iter()
            .filter(|(_, it)| matches!(it, Item::Doc(_)))
            .count();
        let close = crate::editor::tabs::evict(&self.tabs.recent, docs, limit, |id| {
            Some(id) != active
                && !self.tabs.is_pinned(id)
                && matches!(self.item(id), Some(Item::Doc(d)) if !d.read(cx).modified)
        });
        for id in close {
            self.drop_item(id, cx);
        }
    }

    /// Focuses an open document's tab (pinning it unless `mode` is Preview).
    pub fn show(
        &mut self,
        doc: &Entity<Document>,
        mode: OpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tabs.focus(doc.entity_id().as_u64(), mode);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Tabs opened from an agent turn form one group labelled with the turn (spec 024 FR-011).
    pub fn set_agent_group(
        &mut self,
        doc: &Entity<Document>,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let id = doc.entity_id().as_u64();
        if self.tabs.index(id).is_some() {
            self.agent_groups.insert(id, label);
            cx.notify();
        }
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hover = None;
        let handle = self.focus_handle(cx);
        window.focus(&handle, cx);
        cx.emit(CardEvent::Focused);
    }

    /// Removes a tab without asking (unmodified, or "Don't save").
    fn drop_item(&mut self, id: u64, cx: &mut Context<Self>) {
        self.tabs.close(id);
        self.subscriptions.remove(&id);
        self.agent_groups.remove(&id);
        if let Some(i) = self.items.iter().position(|(x, _)| *x == id) {
            let (_, item) = self.items.remove(i);
            if let Item::Doc(d) = item {
                d.update(cx, |d, cx| d.close(cx));
                // Compare tabs of this document go with it.
                let gone = d.downgrade();
                let compares: Vec<u64> = self
                    .items
                    .iter()
                    .filter(|(_, it)| matches!(it, Item::Compare(c) if c.doc == gone))
                    .map(|(i, _)| *i)
                    .collect();
                for c in compares {
                    self.drop_item(c, cx);
                }
            }
        }
        // A card with stashed sets stays to show "No files on <branch>" and its Back.
        if self.items.is_empty() && self.sets.stashes.is_empty() {
            cx.emit(CardEvent::Empty);
        }
        cx.notify();
    }

    /// Ctrl+W: asks first when the document is modified.
    pub fn close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Item::Doc(doc)) = self.item(id) else {
            self.drop_item(id, cx);
            self.focus_active(window, cx);
            return;
        };
        let doc = doc.clone();
        if !doc.read(cx).modified {
            self.drop_item(id, cx);
            self.focus_active(window, cx);
            return;
        }
        let name = doc.read(cx).name().to_owned();
        let card = cx.entity().downgrade();
        let CloseAsk::One(title) = crate::editor::model::close_ask(std::slice::from_ref(&name))
        else {
            return;
        };
        let (c1, c2, d1) = (card.clone(), card, doc);
        confirm(
            window,
            cx,
            title,
            "Your changes are lost if you don't save them.".into(),
            vec![
                ("Cancel", Style::Plain, Rc::new(|_, _| {})),
                (
                    "Don't save",
                    Style::Plain,
                    Rc::new(move |window, cx| {
                        let _ = c1.update(cx, |c, cx| {
                            c.drop_item(id, cx);
                            c.focus_active(window, cx);
                        });
                    }),
                ),
                (
                    "Save",
                    Style::Primary,
                    Rc::new(move |window, cx| {
                        d1.update(cx, |d, cx| d.save(window, cx));
                        let _ = c2.update(cx, |c, cx| {
                            // Closed once the save landed; a failing save keeps the tab.
                            if !c
                                .item(id)
                                .is_some_and(|it| matches!(it, Item::Doc(d) if d.read(cx).modified))
                            {
                                c.drop_item(id, cx);
                            }
                        });
                    }),
                ),
            ],
        );
    }

    /// The card's own focus (it contains its editors').
    pub fn outer_focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// Ctrl+Shift+W on an editor card: "Save changes to N files?" first; a failing save
    /// keeps the card.
    pub fn close_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.modified_names(cx);
        // Nothing unsaved: close now (the dialog path below runs later, outside this update).
        if names.is_empty() {
            self.close_all(cx);
            return;
        }
        let card = cx.entity().downgrade();
        let (c1, c2) = (card.clone(), card);
        let save_all = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = c1.update(cx, |c, cx| c.save_all(window, cx));
            let card = c1.clone();
            cx.spawn(async move |cx| {
                for _ in 0..300 {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let done = card
                        .read_with(cx, |c, cx| c.modified_names(cx).is_empty())
                        .unwrap_or(false);
                    if done {
                        let _ = card.update(cx, |c, cx| c.close_all(cx));
                        return;
                    }
                }
            })
            .detach();
        });
        let discard = Rc::new(move |_: &mut Window, cx: &mut App| {
            let _ = c2.update(cx, |c, cx| c.close_all(cx));
        });
        confirm_close(names, save_all, discard, window, cx);
    }

    /// Modified document names of this card.
    pub fn modified_names(&self, cx: &App) -> Vec<String> {
        self.docs()
            .filter(|d| d.read(cx).modified)
            .map(|d| d.read(cx).name().to_owned())
            .collect()
    }

    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let docs: Vec<Entity<Document>> = self.docs().cloned().collect();
        for d in docs {
            if d.read(cx).modified {
                d.update(cx, |d, cx| d.save(window, cx));
            }
        }
    }

    /// Closes every tab (the card goes when the last one does, or now when only stashed sets
    /// kept it; once, as the dock's removal comes back here).
    pub fn close_all(&mut self, cx: &mut Context<Self>) {
        let only_sets = self.items.is_empty() && !self.sets.stashes.is_empty();
        self.sets.stashes.clear();
        if only_sets {
            cx.emit(CardEvent::Empty);
        }
        let ids: Vec<u64> = self.items.iter().map(|(i, _)| *i).collect();
        for id in ids {
            self.drop_item(id, cx);
        }
    }

    fn cycle(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.cycle(forward);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab: opens the recency switcher, or moves its highlight. Focus moves
    /// to the card itself so the editor's own Enter, Esc and arrows stay out of it.
    fn switch(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((s, _)) = &mut self.switcher {
            s.step(forward);
            cx.notify();
            return;
        }
        let order: Vec<u64> = self
            .tabs
            .recent
            .iter()
            .copied()
            .filter(|id| self.item(*id).is_some())
            .collect();
        let Some(s) = Switcher::new(order, forward) else {
            return;
        };
        self.hover = None;
        self.switcher = Some((s, Instant::now()));
        window.focus(&self.focus, cx);
        cx.spawn(async move |card, cx| {
            cx.background_executor().timer(SWITCHER_DELAY).await;
            let _ = card.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

    /// Ctrl released, Enter or a click (`commit`), or Esc: the switcher closes.
    fn end_switch(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((s, _)) = self.switcher.take() else {
            return;
        };
        if commit {
            self.tabs.select(s.target());
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// A tab's file name, path and host (compare tabs: the document's name and path).
    fn tab_info(&self, id: u64, cx: &App) -> Option<(String, String, String)> {
        Some(match self.item(id)? {
            Item::Doc(d) => {
                let d = d.read(cx);
                (d.name().to_owned(), d.path.clone(), d.host.clone())
            }
            Item::Compare(c) => {
                let (path, host) = c
                    .doc
                    .upgrade()
                    .map(|d| (d.read(cx).path.clone(), d.read(cx).host.clone()))
                    .unwrap_or_default();
                (format!("{} (on disk ↔ yours)", c.name), path, host)
            }
        })
    }

    /// The Ctrl+Tab list (contracts/desktop.md "Switcher overlay"), once it was held long enough.
    fn switcher_view(&self, look: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (s, opened) = self.switcher.as_ref()?;
        if opened.elapsed() < SWITCHER_DELAY {
            return None;
        }
        let first = s
            .selected
            .saturating_sub(SWITCHER_ROWS - 1)
            .min(s.order.len().saturating_sub(SWITCHER_ROWS));
        let suffixes = self.suffix_map(cx);
        let rows: Vec<AnyElement> = s
            .order
            .iter()
            .enumerate()
            .skip(first)
            .take(SWITCHER_ROWS)
            .filter_map(|(i, id)| {
                let (name, _, _) = self.tab_info(*id, cx)?;
                let suffix = suffixes.get(id).map(|s| format!("· {s}"));
                let selected = i == s.selected;
                Some(
                    h_flex()
                        .id(("editor-switcher-row", i))
                        .h(px(28.))
                        .px(px(10.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(RADIUS_SM))
                        .cursor_pointer()
                        .when(selected, |r| r.bg(look.hover))
                        .child(
                            div()
                                .text_color(look.muted)
                                .child(Icon::new(IconName::File).xsmall()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(if selected { look.text } else { look.muted })
                                .child(name),
                        )
                        .when_some(suffix, |r, suffix| {
                            r.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(look.muted)
                                    .child(suffix),
                            )
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |card, _, window, cx| {
                                cx.stop_propagation();
                                if let Some((s, _)) = &mut card.switcher {
                                    s.selected = i;
                                }
                                card.end_switch(true, window, cx);
                            }),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        Some(
            deferred(
                div()
                    .absolute()
                    .top(px(44.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        v_flex()
                            .id("editor-switcher")
                            .w(px(420.))
                            .p(px(6.))
                            .gap(px(2.))
                            .rounded(px(RADIUS_SM))
                            .bg(look.fill(Surface::Overlay))
                            .border_1()
                            .border_color(look.edge_outer)
                            .shadow(look.overlay_shadow())
                            .text_size(px(TEXT_BODY))
                            .font_family(crate::ui::theme::UI_FAMILY)
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(look.muted)
                                    .child("Recently used"),
                            )
                            .children(rows),
                    ),
            )
            .into_any_element(),
        )
    }

    fn open_compare(
        &mut self,
        doc: &Entity<Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = CompareTab::new(doc, cx) else {
            return;
        };
        let id = self.next_compare;
        self.next_compare += 1;
        self.items.push((id, Item::Compare(tab)));
        self.tabs.focus(doc.entity_id().as_u64(), OpenMode::Pinned);
        self.tabs.open(id, OpenMode::Pinned);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// A palette command or key for the active document.
    pub fn command(&mut self, command: EditorCommand, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.active_doc();
        match command {
            EditorCommand::Save => {
                if let Some(d) = doc {
                    d.update(cx, |d, cx| d.save(window, cx));
                }
            }
            EditorCommand::SaveAll => self.save_all(window, cx),
            EditorCommand::CloseTab => {
                if let Some(id) = self.tabs.active_id() {
                    self.close_tab(id, window, cx);
                }
            }
            EditorCommand::GoToLine => self.go_to_line(window, cx),
            EditorCommand::Format => {
                if let Some(d) = doc {
                    d.update(cx, |d, cx| d.format(window, cx));
                }
            }
            EditorCommand::Rename => self.rename(window, cx),
            EditorCommand::References => self.locations("textDocument/references", window, cx),
            EditorCommand::Definition => self.locations("textDocument/definition", window, cx),
            EditorCommand::Hover => self.show_hover(window, cx),
            EditorCommand::CodeActions => {
                window.dispatch_action(Box::new(gpui_kit::component::input::ToggleCodeActions), cx);
            }
            EditorCommand::NextProblem => self.step_problem(true, window, cx),
            EditorCommand::PreviousProblem => self.step_problem(false, window, cx),
            EditorCommand::ShowProblems => window.dispatch_action(Box::new(ShowProblems), cx),
            EditorCommand::SoftWrap => {
                let _ = self
                    .registry
                    .update(cx, |r, cx| r.toggle_soft_wrap(window, cx));
            }
            EditorCommand::FormatOnSave => {
                let mut s = Settings::load();
                s.editor.format_on_save = !s.editor.format_on_save;
                let on = s.editor.format_on_save;
                if let Err(e) = s.save() {
                    window.push_notification(format!("Setting not saved: {e}"), cx);
                } else {
                    window.push_notification(
                        Notification::info(if on {
                            "Format on save is on"
                        } else {
                            "Format on save is off"
                        }),
                        cx,
                    );
                }
            }
            EditorCommand::RestartServer => {
                if let Some(d) = doc {
                    let (hub, key) = {
                        let d = d.read(cx);
                        (d.hub.clone(), d.lsp_key.clone())
                    };
                    let id = hub.read(cx).server_of(d.read(cx)).map(|s| s.0);
                    if let Some(key) = key {
                        hub.update(cx, |h, cx| h.restart(key, id, window, cx));
                    }
                }
            }
            EditorCommand::ServerLog => self.open_server_log(window, cx),
            EditorCommand::Reopen => {
                if let Some(d) = doc
                    && matches!(d.read(cx).body, Body::Large { editable: true, .. })
                {
                    d.update(cx, |d, cx| d.reopen(true, window, cx));
                }
            }
            EditorCommand::SearchTabs => self.search_tabs(window, cx),
            EditorCommand::TogglePin => {
                if let Some(id) = self.tabs.active_id()
                    && matches!(self.item(id), Some(Item::Doc(_)))
                {
                    self.tabs.toggle_pinned(id);
                    cx.notify();
                }
            }
        }
    }

    /// Ctrl+E (spec 024 FR-004): a fuzzy search over this card's tabs, recency order while the
    /// query is empty; Enter focuses the tab.
    fn search_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows: Rc<Vec<(u64, String, String)>> = Rc::new(
            self.tabs
                .recent
                .iter()
                .filter_map(|id| {
                    let (name, path, _) = self.tab_info(*id, cx)?;
                    Some((*id, name, path))
                })
                .collect(),
        );
        if rows.is_empty() {
            return;
        }
        let card = cx.entity().downgrade();
        let state = cx.new(|cx| CommandState::new(window, cx));
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                state.update(cx, |s, cx| s.focus(window, cx));
            }
            let look = Look::get(cx).clone();
            let query = state.read(cx).query(cx).to_string();
            let entries: Vec<(&str, &str)> = rows
                .iter()
                .map(|(_, name, path)| (name.as_str(), path.as_str()))
                .collect();
            let hits = crate::editor::tabs::search(&query, &entries);
            let targets: Rc<Vec<u64>> = Rc::new(hits.iter().map(|h| rows[h.index].0).collect());
            let items: Vec<CommandItem> = hits
                .into_iter()
                .map(|h| {
                    let (path, look) = (rows[h.index].2.clone(), look.clone());
                    CommandItem::new()
                        .label(path.clone())
                        .child(move |_, _| crate::ui::files::quick_row(&path, &h.positions, &look))
                })
                .collect();
            let (card, hint) = (card.clone(), look.muted);
            overlay_dialog(dialog, cx)
                .w(px(600.))
                .p_0()
                .close_button(false)
                .child(
                    Command::new(&state)
                        .placeholder("Search open tabs…")
                        .bordered(false)
                        .filterable(false)
                        .max_h(px(420.))
                        .items(items)
                        .on_query(|_, window, _| window.refresh())
                        .on_confirm(move |path, window, cx| {
                            window.close_dialog(cx);
                            if let Some(id) = targets.get(path.row).copied() {
                                let _ = card.update(cx, |c, cx| {
                                    c.tabs.select(id);
                                    c.focus_active(window, cx);
                                    cx.notify();
                                });
                            }
                        })
                        .on_cancel(|window, cx| window.close_dialog(cx))
                        .footer(move |_, _, _| {
                            div()
                                .px(px(16.))
                                .py(px(10.))
                                .text_size(px(TEXT_SMALL))
                                .text_color(hint)
                                .child("↑↓ select · ↵ open · Esc close")
                        }),
                )
        });
    }

    fn open_server_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.active_doc() else { return };
        let d = d.read(cx);
        let Some((_, _, Some(log))) = d.hub.read(cx).server_of(d) else {
            window.push_notification(Notification::info("No server log for this file"), cx);
            return;
        };
        let request = OpenRequest {
            host: d.host.clone(),
            path: log,
            client: d.client.clone(),
            goto: None,
            mode: OpenMode::Pinned,
            origin: None,
        };
        let _ = self.registry.update(cx, |r, cx| r.open(request, cx));
    }

    // ----- editor actions -------------------------------------------------------------------

    fn go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Line[:column]"));
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (input_ok, doc) = (input.clone(), doc.clone());
            overlay_dialog(dialog, cx)
                .title("Go to line")
                .w(px(320.))
                .child(Input::new(&input))
                .on_ok(move |_, window, cx| {
                    let value = input_ok.read(cx).value().to_string();
                    if let Some((line, col)) = edits::parse_line_col(&value) {
                        doc.update(cx, |d, cx| {
                            d.go(
                                Some(Goto {
                                    start: (line, col),
                                    end: None,
                                    enc: Encoding::Utf32,
                                }),
                                window,
                                cx,
                            );
                        });
                    }
                    true
                })
        });
    }

    fn add_next_match(&mut self, _: &AddNextMatch, _: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let Some(editor) = doc.read(cx).editor() else {
            return;
        };
        let mut taken = match self.added_matches.take() {
            Some((id, taken)) if id == doc.entity_id() => taken,
            _ => Vec::new(),
        };
        editor.update(cx, |e, cx| {
            let text = e.text().to_string();
            let sel = e.selected_range();
            if sel.is_empty() {
                taken.clear();
                if let Some(w) = edits::word_at(&text, sel.start) {
                    e.set_selected_range(w, cx);
                }
                return;
            }
            if let Some(next) = edits::add_next_match(&text, sel, &mut taken) {
                e.add_selection(next, cx);
            }
        });
        self.added_matches = Some((doc.entity_id(), taken));
    }

    fn toggle_comment(&mut self, _: &ToggleComment, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let d = doc.read(cx);
        let (Some(editor), Some(token)) = (d.editor(), d.language.and_then(|l| l.line_comment))
        else {
            return;
        };
        editor.update(cx, |e, cx| {
            let rope = e.text().clone();
            let sel = e.selected_range();
            let first = rope.byte_to_line_idx(sel.start, ropey::LineType::LF);
            let mut last = rope.byte_to_line_idx(sel.end, ropey::LineType::LF);
            if last > first && rope.line_to_byte_idx(last, ropey::LineType::LF) == sel.end {
                last -= 1;
            }
            let text = rope.to_string();
            let list: Vec<lsp_types::TextEdit> = edits::toggle_comment(&text, first, last, token)
                .into_iter()
                .map(|r| {
                    let a = rope.offset_to_position(r.start);
                    let b = rope.offset_to_position(r.end);
                    lsp_types::TextEdit {
                        range: lsp_types::Range::new(a, b),
                        new_text: r.text,
                    }
                })
                .collect();
            // Already in descending order.
            e.apply_lsp_edits(&list, window, cx);
        });
    }

    fn fold(&mut self, fold: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.active_doc().and_then(|d| d.read(cx).editor()) else {
            return;
        };
        editor.update(cx, |e, cx| {
            let line = e.cursor_position().line as usize;
            if fold {
                let start = e
                    .fold_candidates()
                    .iter()
                    .filter(|r| r.start_line <= line && line <= r.end_line)
                    .map(|r| r.start_line)
                    .max();
                if let Some(s) = start {
                    e.set_folded(s, true, cx);
                }
            } else {
                e.unfold_at(e.cursor_position(), cx);
            }
        });
    }

    /// Ctrl+K Ctrl+I: diagnostics at the cursor, then the server's hover.
    fn show_hover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let d = doc.read(cx);
        let Some((pos, _, _)) = d.cursor_lsp(cx) else {
            return;
        };
        let at = (
            pos["line"].as_u64().unwrap_or(0) as u32,
            pos["character"].as_u64().unwrap_or(0) as u32,
        );
        let lines: Vec<(Severity, String)> = d
            .hub
            .read(cx)
            .problems
            .of_file(&d.path)
            .into_iter()
            .filter(|p| p.start <= at && at <= p.end)
            .map(problem_line)
            .collect();
        let conn = d.hub.read(cx).conn_of(d);
        let uri = d.uri(cx);
        self.hover = Some(Hover {
            lines,
            markdown: None,
        });
        cx.notify();
        let Some((conn, _, caps)) = conn else { return };
        if caps
            .get("hoverProvider")
            .is_none_or(|h| h.is_null() || *h == json!(false))
        {
            return;
        }
        let params = json!({"textDocument": {"uri": uri}, "position": pos});
        let t = editor_lsp::request(&conn, "textDocument/hover", params, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(v) = t.await else { return };
            let text = hover_text(&v["contents"]);
            let _ = this.update(cx, |card, cx| {
                if let Some(h) = card.hover.as_mut() {
                    h.markdown = (!text.is_empty()).then_some(text);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// F8 / Shift+F8.
    fn step_problem(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let d = doc.read(cx);
        let Some((pos, _, _)) = d.cursor_lsp(cx) else {
            return;
        };
        let at = (
            pos["line"].as_u64().unwrap_or(0) as u32,
            pos["character"].as_u64().unwrap_or(0) as u32,
        );
        let hub = d.hub.read(cx);
        let Some(p) = hub.problems.step(&d.path, at, forward).cloned() else {
            return;
        };
        let enc = hub.conn_of(d).map_or(Encoding::Utf16, |c| c.1);
        doc.update(cx, |d, cx| {
            d.go(
                Some(Goto {
                    start: p.start,
                    end: Some(p.end),
                    enc,
                }),
                window,
                cx,
            );
        });
        self.hover = Some(Hover {
            lines: vec![problem_line(&p)],
            markdown: None,
        });
        cx.notify();
    }

    /// F12 / Shift+F12: one location → open; several → picker; none → note.
    fn locations(&mut self, method: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let d = doc.read(cx);
        let Some((pos, rope, offset)) = d.cursor_lsp(cx) else {
            return;
        };
        let Some((conn, enc, _)) = d.hub.read(cx).conn_of(d) else {
            return;
        };
        let references = method == "textDocument/references";
        let mut params = json!({"textDocument": {"uri": d.uri(cx)}, "position": pos});
        if references {
            params["context"] = json!({"includeDeclaration": true});
        }
        let word = rope
            .slice(edits::word_at(&rope.to_string(), offset).unwrap_or(offset..offset))
            .to_string();
        let t = editor_lsp::request(&conn, method, params, cx);
        let platform = d.hub.read(cx).platform();
        let (host, client, key) = (d.host.clone(), d.client.clone(), d.lsp_key.clone());
        let registry = self.registry.clone();
        let doc_w = doc.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(v) = t.await else { return };
            let found: Vec<(String, Goto)> = editor_lsp::links(v)
                .into_iter()
                .filter_map(|l| {
                    let path = divider_client::lsp::uri_to_path(l.target_uri.as_str(), platform)?;
                    let r = l.target_selection_range;
                    Some((
                        path,
                        Goto {
                            start: (r.start.line, r.start.character),
                            end: Some((r.end.line, r.end.character)),
                            enc,
                        },
                    ))
                })
                .collect();
            let _ = cx.update(|window, cx| {
                let open = {
                    let (registry, host, client, key) =
                        (registry.clone(), host.clone(), client.clone(), key.clone());
                    Rc::new(move |(path, goto): (String, Goto), cx: &mut App| {
                        let request = OpenRequest {
                            host: host.clone(),
                            path,
                            client: client.clone(),
                            goto: Some(goto),
                            mode: OpenMode::Preview,
                            origin: key.clone(),
                        };
                        let _ = registry.update(cx, |r, cx| r.open(request, cx));
                    })
                };
                match found.len() {
                    0 => {
                        let note = if references {
                            "No references found"
                        } else {
                            "No definition found"
                        };
                        let _ = doc_w.update(cx, |d, cx| d.set_note(note, cx));
                    }
                    1 => open(found[0].clone(), cx),
                    n => {
                        let title = if references {
                            let files: std::collections::BTreeSet<&str> =
                                found.iter().map(|(p, _)| p.as_str()).collect();
                            format!("References to {word} · {n} in {} files", files.len())
                        } else {
                            format!("Definitions of {word} · {n}")
                        };
                        picker(title, found, client.clone(), open, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// F2: prepareRename when supported, a dialog, then the edit.
    fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.active_doc() else { return };
        let d = doc.read(cx);
        let Some((pos, rope, offset)) = d.cursor_lsp(cx) else {
            return;
        };
        let Some((conn, _, caps)) = d.hub.read(cx).conn_of(d) else {
            return;
        };
        if caps
            .get("renameProvider")
            .is_none_or(|v| v.is_null() || *v == json!(false))
        {
            doc.update(cx, |d, cx| d.set_note("This symbol can't be renamed", cx));
            return;
        }
        let uri = d.uri(cx);
        let word = rope
            .slice(edits::word_at(&rope.to_string(), offset).unwrap_or(offset..offset))
            .to_string();
        let prepare = caps.pointer("/renameProvider/prepareProvider") == Some(&json!(true));
        let t = prepare.then(|| {
            editor_lsp::request(
                &conn,
                "textDocument/prepareRename",
                json!({"textDocument": {"uri": uri}, "position": pos}),
                cx,
            )
        });
        let doc_w = doc.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let mut placeholder = word.clone();
            if let Some(t) = t {
                match t.await {
                    Ok(v) if !v.is_null() => {
                        if let Some(p) = v.get("placeholder").and_then(Value::as_str) {
                            placeholder = p.to_owned();
                        }
                    }
                    _ => {
                        let _ = doc_w
                            .update(cx, |d, cx| d.set_note("This symbol can't be renamed", cx));
                        return;
                    }
                }
            }
            let _ = cx.update(|window, cx| {
                rename_dialog(doc_w, conn, uri, pos, placeholder, window, cx);
            });
        })
        .detach();
    }

    /// Ctrl+K V: Markdown's preview beside the editor on/off, persisted
    /// (`preview.markdown_side`).
    fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.active_doc()
            && d.update(cx, |d, cx| d.toggle_side(window, cx))
        {
            return;
        }
        // No Markdown preview here: only the stored preference flips.
        let mut s = Settings::load();
        s.preview.markdown_side = !s.preview.markdown_side;
        if let Err(e) = s.save() {
            window.push_notification(format!("Setting not saved: {e}"), cx);
        }
        cx.notify();
    }

    /// A preview's `⋯` menu: Open with system app, Download to…, Copy path.
    fn more_menu(&self, doc: &Entity<Document>, cx: &Context<Self>) -> AnyElement {
        let d = doc.read(cx);
        let system = crate::preview::openable_externally(d.name());
        let (host, path, client) = (d.host.clone(), d.path.clone(), d.client.clone());
        let weak = cx.entity().downgrade();
        Button::new("preview-more")
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .tooltip("More")
            .dropdown_menu(move |mut menu, _, _| {
                if system {
                    let (host, path, client) = (host.clone(), path.clone(), client.clone());
                    menu = menu.item(PopupMenuItem::new("Open with system app").on_click(
                        move |_, window, cx| {
                            crate::ui::preview::open_with_system_app(
                                &host,
                                &path,
                                client.clone(),
                                window,
                                cx,
                            );
                        },
                    ));
                }
                let (p1, p2, w) = (path.clone(), path.clone(), weak.clone());
                menu.item(
                    PopupMenuItem::new("Download to…").on_click(move |_, _, cx| {
                        let _ = w.update(cx, |_, cx| cx.emit(CardEvent::DownloadTo(p1.clone())));
                    }),
                )
                .item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(p2.clone()));
                }))
            })
            .into_any_element()
    }

    // ----- render ---------------------------------------------------------------------------

    /// FR-005: the distinguishing folder (or host) of each document tab whose name collides.
    fn suffix_map(&self, cx: &App) -> HashMap<u64, String> {
        let rows: Vec<(u64, String, String)> = self
            .items
            .iter()
            .filter_map(|(id, it)| match it {
                Item::Doc(d) => {
                    let d = d.read(cx);
                    Some((*id, crate::remote::host_label(&d.host), d.path.clone()))
                }
                Item::Compare(_) => None,
            })
            .collect();
        let entries: Vec<(&str, &str)> = rows
            .iter()
            .map(|(_, h, p)| (h.as_str(), p.as_str()))
            .collect();
        crate::editor::tabs::suffixes(&entries)
            .into_iter()
            .zip(&rows)
            .filter_map(|(s, (id, _, _))| Some((*id, s?)))
            .collect()
    }

    /// One tab of the strip: icon, name (italic preview), the muted distinguishing folder, then
    /// the modified dot, the pin (spec 024) or ×; right-click offers pin and close.
    fn tab_view(
        &self,
        id: u64,
        suffix: Option<&String>,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let item = self.item(id)?;
        let (name, tip, modified) = match item {
            Item::Doc(d) => {
                let d = d.read(cx);
                (
                    d.name().to_owned(),
                    format!("{} on {}", d.path, crate::remote::host_label(&d.host)),
                    d.modified,
                )
            }
            Item::Compare(c) => (
                format!("{} (on disk ↔ yours)", c.name),
                c.name.clone(),
                false,
            ),
        };
        let is_active = self.tabs.active_id() == Some(id);
        let preview = self.tabs.preview == Some(id);
        let pinned = self.tabs.is_pinned(id);
        let trailing = if modified {
            div()
                .flex_none()
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(8.)).rounded_full().bg(look.text))
                .into_any_element()
        } else {
            let icon = if pinned {
                Icon::new(gpui_kit::assets::IconName::Pin)
            } else {
                Icon::new(IconName::Close)
            };
            div()
                .id(("editor-tab-close", id))
                .flex_none()
                .size(px(16.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(look.muted)
                .hover(|s| s.text_color(look.text).bg(look.hover))
                .child(icon.xsmall())
                .tooltip(move |window, cx| {
                    Tooltip::new(if pinned { "Unpin tab" } else { "Close tab" }).build(window, cx)
                })
                .on_click(cx.listener(move |card, _, window, cx| {
                    cx.stop_propagation();
                    if pinned {
                        card.tabs.toggle_pinned(id);
                        cx.notify();
                    } else {
                        card.close_tab(id, window, cx);
                    }
                }))
                .into_any_element()
        };
        let menu_card = cx.entity().downgrade();
        let is_doc = matches!(item, Item::Doc(_));
        Some(
            h_flex()
                .id(("editor-tab", id))
                .group("editor-tab")
                .flex_none()
                .max_w(px(240.))
                .h(px(28.))
                .pl(px(10.))
                .pr(px(6.))
                .gap(px(6.))
                .items_center()
                .rounded(px(RADIUS_SM))
                .cursor_pointer()
                .text_color(if is_active && !preview {
                    look.text
                } else {
                    look.muted
                })
                .when(is_active, |s| {
                    s.bg(look.chip())
                        .border_1()
                        .border_color(look.edge_outer)
                        .shadow(vec![look.catch_light_edge()])
                })
                .when(!is_active, |s| {
                    s.hover(|s| s.text_color(look.text).bg(look.hover))
                })
                .child(Icon::new(IconName::File).xsmall())
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(px(4.))
                        .items_baseline()
                        .child(div().flex_none().when(preview, |s| s.italic()).child(name))
                        .when_some(suffix.cloned(), |s, suffix| {
                            s.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(look.muted)
                                    .child(format!("· {suffix}")),
                            )
                        }),
                )
                .child(trailing)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |card, ev: &ClickEvent, window, cx| {
                    // A double-click keeps the tab; it must not zoom the card too.
                    cx.stop_propagation();
                    if ev.click_count() >= 2 {
                        card.tabs.keep(id);
                    }
                    card.tabs.select(id);
                    card.focus_active(window, cx);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |card, _, window, cx| card.close_tab(id, window, cx)),
                )
                .context_menu(move |menu, _, _| {
                    let (c1, c2) = (menu_card.clone(), menu_card.clone());
                    let menu = if is_doc {
                        menu.item(
                            PopupMenuItem::new(if pinned { "Unpin tab" } else { "Pin tab" })
                                .on_click(move |_, _, cx| {
                                    let _ = c1.update(cx, |c, cx| {
                                        c.tabs.toggle_pinned(id);
                                        cx.notify();
                                    });
                                }),
                        )
                    } else {
                        menu
                    };
                    menu.item(
                        PopupMenuItem::new("Close tab").on_click(move |_, window, cx| {
                            let _ = c2.update(cx, |c, cx| c.close_tab(id, window, cx));
                        }),
                    )
                })
                .into_any_element(),
        )
    }

    /// The automatic group of a tab (FR-009): an agent turn's label, else the window's repository
    /// root holding the file and its first folder; a compare tab goes with its document.
    fn group_key(&self, id: u64, roots: &[(String, String)], cx: &App) -> GroupKey {
        if let Some(label) = self.agent_groups.get(&id) {
            return GroupKey::Agent(label.clone());
        }
        match self.item(id) {
            Some(Item::Doc(d)) => {
                let d = d.read(cx);
                crate::editor::tabs::group_of(&d.host, &d.path, roots)
            }
            Some(Item::Compare(c)) => match c.doc.upgrade() {
                Some(d) => self.group_key(d.entity_id().as_u64(), roots, cx),
                None => GroupKey::Other {
                    host: String::new(),
                },
            },
            None => GroupKey::Other {
                host: String::new(),
            },
        }
    }

    /// Every tab's group, with the strip reordered so each group is contiguous.
    fn regroup(&mut self, cx: &App) -> HashMap<u64, GroupKey> {
        let roots = self
            .registry
            .upgrade()
            .map(|r| r.read(cx).roots.clone())
            .unwrap_or_default();
        let keys: HashMap<u64, GroupKey> = self
            .tabs
            .tabs
            .iter()
            .map(|id| (*id, self.group_key(*id, &roots, cx)))
            .collect();
        self.tabs.regroup(|id| keys.get(&id).cloned());
        keys
    }

    /// A group's label chip (FR-009): colour dot, label (with the count when collapsed),
    /// chevron; a click collapses or expands the group.
    fn group_chip(
        &self,
        index: usize,
        key: &GroupKey,
        label: &crate::editor::tabs::GroupLabel,
        count: usize,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let collapsed = self.collapsed.contains(key);
        let dot =
            crate::ui::theme::hsla(crate::palette::group_colour(look.mode, label.colour), 1.0);
        let text = if collapsed {
            format!("{} ({count})", label.text)
        } else {
            label.text.clone()
        };
        let key = key.clone();
        h_flex()
            .id(("editor-group", index))
            .flex_none()
            .h(px(24.))
            .px(px(6.))
            .gap(px(6.))
            .items_center()
            .rounded(px(RADIUS_SM))
            .cursor_pointer()
            .text_size(px(TEXT_SMALL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(look.muted)
            .hover(|s| s.text_color(look.text).bg(look.hover))
            .child(div().flex_none().size(px(6.)).rounded_full().bg(dot))
            .child(div().flex_none().child(text))
            .child(
                Icon::new(if collapsed {
                    gpui_kit::assets::IconName::ChevronRight
                } else {
                    gpui_kit::assets::IconName::ChevronDown
                })
                .xsmall(),
            )
            .tooltip(move |window, cx| {
                Tooltip::new(if collapsed {
                    "Expand group"
                } else {
                    "Collapse group"
                })
                .build(window, cx)
            })
            .on_click(cx.listener(move |card, _, _, cx| {
                cx.stop_propagation();
                if !card.collapsed.remove(&key) {
                    card.collapsed.insert(key.clone());
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn tab_strip(
        &self,
        keys: &HashMap<u64, GroupKey>,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let suffixes = self.suffix_map(cx);
        let other = GroupKey::Other {
            host: String::new(),
        };
        let runs = crate::editor::tabs::runs(&self.tabs.tabs, |id| {
            keys.get(&id).unwrap_or(&other).clone()
        });
        let grouped = runs.len() > 1;
        let labels = if grouped {
            crate::editor::tabs::labels(&runs.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>())
        } else {
            Vec::new()
        };
        let active = self.tabs.active_id();
        let mut tabs: Vec<AnyElement> = Vec::new();
        for (i, (key, ids)) in runs.iter().enumerate() {
            let collapsed = grouped && self.collapsed.contains(key);
            if let Some(label) = labels.get(i) {
                tabs.push(self.group_chip(i, key, label, ids.len(), look, cx));
            }
            for id in ids {
                if collapsed && active != Some(*id) {
                    continue;
                }
                tabs.extend(self.tab_view(*id, suffixes.get(id), look, cx));
            }
        }
        let card = cx.entity().downgrade();
        let controls =
            crate::ui::dock_chrome::controls(&self.slot, "Close card", move |window, cx| {
                let _ = card.update(cx, |c, cx| c.close_card(window, cx));
            });
        let panel = PanelId::from(cx.entity_id());
        let label = SharedString::from(self.title_text(cx));
        let strip = h_flex().id("editor-strip");
        crate::ui::dock_chrome::header(strip, panel, &self.slot, label, cx)
            .h(px(32.))
            .flex_none()
            .pr(px(6.))
            .items_center()
            .child(
                h_flex()
                    .id("editor-tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(4.))
                    .gap(px(2.))
                    .items_center()
                    .overflow_x_scroll()
                    .text_size(px(TEXT_BODY))
                    .children(tabs),
            )
            .children(self.set_controls(look, cx))
            .child(controls)
    }

    /// "Back to <previous>" (FR-013): every card of the window shows the set stashed last.
    fn back_button(&self, id: &'static str, cx: &mut Context<Self>) -> Option<Button> {
        let previous = self.sets.previous()?.clone();
        Some(
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(gpui_kit::assets::IconName::ArrowLeft)
                .label(format!("Back to {}", previous.label()))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardEvent::BackToSet(previous.clone()));
                })),
        )
    }

    /// FR-013: the shown set's chip (branch; tooltip: root on host) and its Back button.
    fn set_controls(&self, look: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.sets.current.as_ref()?;
        let tip = format!("{} on {}", key.root, crate::remote::host_label(&key.host));
        Some(
            h_flex()
                .flex_none()
                .gap(px(2.))
                .items_center()
                .child(
                    h_flex()
                        .id("editor-set")
                        .h(px(24.))
                        .px(px(6.))
                        .gap(px(4.))
                        .items_center()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(Icon::new(gpui_kit::assets::IconName::GitBranch).xsmall())
                        .child(key.label())
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
                .children(self.back_button("editor-set-back", cx))
                .into_any_element(),
        )
    }

    /// A set without files (FR-013): the card stays with "No files on <branch>" and Back.
    fn empty_set(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let label = self
            .sets
            .current
            .as_ref()
            .map(SetKey::label)
            .unwrap_or_default();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .font_family(crate::ui::theme::UI_FAMILY)
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .child(format!("No files on {label}")),
            )
            .child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(look.muted)
                    .child("Files you open here belong to this branch's tabs."),
            )
            .children(self.back_button("editor-empty-back", cx))
            .into_any_element()
    }

    fn path_bar(
        &self,
        doc: &Entity<Document>,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let d = doc.read(cx);
        let folder = parent_of(&d.path).unwrap_or("").to_owned();
        let shown_folder = self
            .registry
            .upgrade()
            .and_then(|r| {
                let r = r.read(cx);
                let root = r.explorer.1.clone()?;
                (r.explorer.0 == d.host).then_some(root)
            })
            .and_then(|root| {
                let rel = folder.strip_prefix(root.trim_end_matches(['/', '\\']))?;
                Some(rel.trim_start_matches(['/', '\\']).to_owned())
            })
            .unwrap_or(folder);
        let mut right: Vec<AnyElement> = Vec::new();
        let muted = |s: String| div().text_color(look.muted).child(s).into_any_element();
        if let Some((note, _)) = &d.note {
            right.push(muted(note.to_string()));
        }
        let phrase = match &d.body {
            Body::Large { view, changed, .. } => {
                let n = view.read(cx).lines();
                Some(if *changed {
                    ("Changed on disk".to_owned(), true)
                } else {
                    (
                        format!("Large file — read-only · {} lines", group_digits(n)),
                        false,
                    )
                })
            }
            _ => d
                .model
                .as_ref()
                .and_then(|m| m.phrase())
                .map(|(p, e)| (p.to_owned(), e))
                .or_else(|| {
                    d.reloaded
                        .map(|at| (format!("Reloaded · {}s", at.elapsed().as_secs()), false))
                }),
        };
        if let Some((p, error)) = phrase {
            right.push(
                div()
                    .text_color(if error { look.error } else { look.muted })
                    .child(p)
                    .into_any_element(),
            );
        }
        if let Some((words, error, tip)) = d.words.clone() {
            let has_server = d.lsp_key.is_some();
            let label = div()
                .text_color(if error { look.error } else { look.muted })
                .child(words.clone());
            if has_server {
                let button = Button::new("editor-server")
                    .ghost()
                    .xsmall()
                    .label(words)
                    .when_some(tip, |b, t| b.tooltip(t))
                    .dropdown_menu(|menu, _, _| {
                        menu.menu("Restart language server", Box::new(RestartServer))
                            .menu("Open server log", Box::new(OpenServerLog))
                            .menu("Copy root path", Box::new(CopyRootPath))
                    });
                right.push(button.into_any_element());
            } else {
                right.push(
                    label
                        .id("editor-server-words")
                        .when_some(tip, |l, t| {
                            l.tooltip(move |window, cx| Tooltip::new(t.clone()).build(window, cx))
                        })
                        .into_any_element(),
                );
            }
        }
        // A preview on screen alone: its facts replace the editor's.
        let alone = d
            .preview_shown()
            .filter(|p| matches!(d.body, Body::Preview) || p.shown == Shown::Rendered);
        if let Some(p) = alone {
            let facts = if d.kind == Some(PreviewKind::Html) {
                vec!["Simplified page".to_owned()]
            } else {
                p.view.facts(cx)
            };
            right.extend(facts.into_iter().map(muted));
        } else {
            if let Some(l) = d.language {
                right.push(muted(l.id.to_owned()));
            }
            if let Some(e) = d.editor() {
                let p = e.read(cx).cursor_position();
                right.push(muted(format!("Ln {}, Col {}", p.line + 1, p.character + 1)));
            }
            if let Some(m) = &d.model
                && !matches!(d.body, Body::Large { .. })
            {
                right.push(muted(m.format.indent.label()));
                for n in m.format.notes() {
                    right.push(muted(n.to_owned()));
                }
            }
        }
        let mut row = h_flex()
            .gap(px(6.))
            .items_center()
            .text_size(px(TEXT_SMALL));
        for (i, el) in right.into_iter().enumerate() {
            if i > 0 {
                row = row.child(div().text_color(look.muted).child("·"));
            }
            row = row.child(el);
        }
        if let Some(p) = alone {
            row = row.children(p.view.controls(cx));
        }
        let switch = d.switch();
        if !switch.is_empty() {
            let current = d.preview.as_ref().map(|p| p.shown);
            let doc_s = doc.clone();
            let segments = switch.clone();
            row = row.child(
                ButtonGroup::new("preview-switch")
                    .compact()
                    .xsmall()
                    .children(switch.into_iter().map(|(label, shown)| {
                        Button::new(SharedString::from(format!("preview-switch-{label}")))
                            .xsmall()
                            .label(label)
                            .tooltip(format!("View: {label}"))
                            .accessibility_label(format!("View: {label}"))
                            .selected(current == Some(shown))
                    }))
                    .on_click(move |ix: &Vec<usize>, window, cx| {
                        if let Some((_, shown)) = ix.first().and_then(|i| segments.get(*i)) {
                            let shown = *shown;
                            doc_s.update(cx, |d, cx| d.set_shown(shown, window, cx));
                        }
                    }),
            );
        }
        if d.kind == Some(PreviewKind::Html) && d.client.is_some() {
            let serves = d.client.as_ref().is_some_and(Client::has_serve);
            let tip = if serves {
                format!(
                    "Serves this file's folder from {} to your browser through a forwarded port. Scripts in the page run in your browser and can read the other files in this folder.",
                    crate::remote::host_label(&d.host)
                )
            } else {
                "Copies this file to your PC and opens it in your browser. Scripts in it will run there; linked files are not copied.".to_owned()
            };
            let weak = doc.downgrade();
            row = row.child(
                Button::new("html-open-browser")
                    .ghost()
                    .xsmall()
                    .label("Open in browser")
                    .tooltip(tip)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(CardEvent::OpenInBrowser(weak.clone()));
                    })),
            );
        }
        if d.kind.is_some() {
            row = row.child(self.more_menu(doc, cx));
        }
        h_flex()
            .h(px(28.))
            .flex_none()
            .px(px(14.))
            .gap(px(8.))
            .items_center()
            .text_size(px(TEXT_SMALL))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.muted)
                    .child(format!(
                        "{shown_folder} · {}",
                        crate::remote::host_label(&d.host)
                    )),
            )
            .child(row)
    }

    fn bar(
        &self,
        doc: &Entity<Document>,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let d = doc.read(cx);
        let name = d.name().to_owned();
        let base = |text: String| {
            h_flex()
                .h(px(36.))
                .flex_none()
                .px(px(14.))
                .gap(px(8.))
                .items_center()
                .bg(look.chip())
                .text_size(px(TEXT_BODY))
                .child(div().flex_1().min_w_0().truncate().child(text))
        };
        if let Some(problem) = d.preview_problem(cx) {
            let doc = doc.clone();
            return Some(
                base(problem)
                    .child(
                        Button::new("preview-reload")
                            .ghost()
                            .small()
                            .label("Reload")
                            .on_click(move |_, window, cx| {
                                doc.update(cx, |d, cx| d.reopen(false, window, cx));
                            }),
                    )
                    .into_any_element(),
            );
        }
        if let Body::Large {
            editable, reason, ..
        } = &d.body
        {
            let reason = reason.clone();
            let (d1, d2) = (doc.clone(), doc.clone());
            let unix = d.path.starts_with('/');
            return Some(
                base(format!("This file is too large for the editor ({reason})."))
                    .when(unix, |b| {
                        b.child(
                            Button::new("large-terminal")
                                .ghost()
                                .small()
                                .label("Open in terminal editor")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let d = d1.read(cx);
                                    let cwd = parent_of(&d.path).unwrap_or("/").to_owned();
                                    cx.emit(CardEvent::Terminal {
                                        host: d.host.clone(),
                                        cwd,
                                        command: vec![
                                            "sh".into(),
                                            "-c".into(),
                                            "exec ${EDITOR:-vi} \"$1\"".into(),
                                            "sh".into(),
                                            d.path.clone(),
                                        ],
                                    });
                                })),
                        )
                    })
                    .when(*editable, |b| {
                        b.child(
                            Button::new("large-edit")
                                .ghost()
                                .small()
                                .label("Edit anyway")
                                .on_click(move |_, window, cx| {
                                    d2.update(cx, |d, cx| d.reopen(true, window, cx));
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }
        let bar = d.model.as_ref()?.visible_bar()?;
        let hide = {
            let doc = doc.clone();
            Button::new("editor-bar-hide")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip("Hide this message")
                .on_click(move |_, _, cx| {
                    doc.update(cx, |d, cx| {
                        if let Some(m) = d.model.as_mut() {
                            m.hide_bar();
                        }
                        cx.notify();
                    });
                })
        };
        let el = match bar {
            Bar::Conflict => {
                let (dc, dr, dov) = (doc.clone(), doc.clone(), doc.clone());
                let has_text = d
                    .model
                    .as_ref()
                    .and_then(DocModel::take_disk_text)
                    .is_some();
                base(format!(
                    "{name} changed on disk since you opened it. Your changes are kept."
                ))
                .when(has_text, |b| {
                    b.child(
                        Button::new("editor-compare")
                            .small()
                            .label("Compare")
                            .on_click(cx.listener(move |card, _, window, cx| {
                                card.open_compare(&dc, window, cx);
                            })),
                    )
                })
                .when(has_text, |b| {
                    b.child(reload_button("editor-reload", dr, name.clone()))
                })
                .child(
                    Button::new("editor-overwrite")
                        .ghost()
                        .small()
                        .label("Overwrite on disk")
                        .on_click(move |_, window, cx| {
                            dov.update(cx, |d, cx| d.overwrite(window, cx))
                        }),
                )
                .child(hide)
            }
            Bar::Deleted => {
                let host = crate::remote::host_label(&d.host);
                let (dr, card) = (doc.clone(), doc.entity_id().as_u64());
                base(format!("{name} was deleted on {host}."))
                    .child(
                        Button::new("editor-recreate")
                            .small()
                            .label("Recreate")
                            .on_click(move |_, window, cx| {
                                dr.update(cx, |d, cx| d.recreate(window, cx))
                            }),
                    )
                    .child(
                        Button::new("editor-close-deleted")
                            .ghost()
                            .small()
                            .label("Close tab")
                            .on_click(
                                cx.listener(move |c, _, window, cx| c.close_tab(card, window, cx)),
                            ),
                    )
                    .child(hide)
            }
            Bar::NotEditable => {
                let binary = matches!(
                    d.model.as_ref().map(|m| &m.disk),
                    Some(DiskState::Changed { text: None, .. })
                );
                let what = if binary {
                    "binary or too large for the editor"
                } else {
                    "not editable here"
                };
                let (dr, dov) = (doc.clone(), doc.clone());
                base(format!("The file on disk is now {what}."))
                    .child(
                        Button::new("editor-reopen")
                            .small()
                            .label("Reopen")
                            .on_click(move |_, window, cx| {
                                let modified = dr.read(cx).modified;
                                let d = dr.clone();
                                let go = Rc::new(move |window: &mut Window, cx: &mut App| {
                                    d.update(cx, |d, cx| d.reopen(false, window, cx));
                                });
                                if modified {
                                    let name = dr.read(cx).name().to_owned();
                                    confirm(
                                        window,
                                        cx,
                                        format!("Discard your changes to {name}?"),
                                        "The file opens again as it is on disk.".into(),
                                        vec![
                                            ("Cancel", Style::Plain, Rc::new(|_, _| {})),
                                            ("Reopen", Style::Danger, go),
                                        ],
                                    );
                                } else {
                                    go(window, cx);
                                }
                            }),
                    )
                    .child(
                        Button::new("editor-overwrite-ne")
                            .ghost()
                            .small()
                            .label("Overwrite on disk")
                            .on_click(move |_, window, cx| {
                                dov.update(cx, |d, cx| d.overwrite(window, cx))
                            }),
                    )
                    .child(hide)
            }
        };
        Some(el.into_any_element())
    }

    fn body(&self, doc: &Entity<Document>, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let d = doc.read(cx);
        if let Some(p) = &d.preview {
            match (&d.body, p.shown) {
                (Body::Preview, _) | (Body::Editor(_) | Body::Large { .. }, Shown::Rendered) => {
                    return div()
                        .size_full()
                        .font_family(crate::ui::theme::UI_FAMILY)
                        .text_size(px(TEXT_BODY))
                        .child(p.view.element())
                        .into_any_element();
                }
                (Body::Editor(e), Shown::Side) => {
                    return h_flex()
                        .size_full()
                        .gap(px(GAP / 2.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .child(Editor::new(e).bordered(false).h_full()),
                        )
                        .child(div().w(px(1.)).h_full().flex_none().bg(look.divider))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .font_family(crate::ui::theme::UI_FAMILY)
                                .text_size(px(TEXT_BODY))
                                .child(p.view.element()),
                        )
                        .into_any_element();
                }
                _ => {}
            }
        }
        match &d.body {
            Body::Loading => match d.loading() {
                Some((percent, words)) => v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .font_family(crate::ui::theme::UI_FAMILY)
                    .child(div().w(px(200.)).child(
                        gpui_kit::component::progress::Progress::new("doc-loading").value(percent),
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child(words),
                    )
                    .into_any_element(),
                None => div().size_full().into_any_element(),
            },
            Body::Editor(e) => Editor::new(e).bordered(false).h_full().into_any_element(),
            Body::Large { view, .. } => view.clone().into_any_element(),
            Body::Preview => div().size_full().into_any_element(),
            Body::Summary { binary, size } => {
                let preview = d.kind.is_some_and(|k| !k.is_text());
                let title = if preview {
                    format!("Too large to preview · {}", human_size(*size))
                } else if *binary {
                    format!("Binary file · {}", human_size(*size))
                } else {
                    format!("Too large to open · {}", human_size(*size))
                };
                let system = d.kind.is_some()
                    && crate::preview::openable_externally(d.name())
                    && *size <= crate::preview::cache::OPEN_MAX;
                let path = d.path.clone();
                let doc = doc.clone();
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .font_family(crate::ui::theme::UI_FAMILY)
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                Button::new("editor-download")
                                    .primary()
                                    .label("Download to…")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(CardEvent::DownloadTo(path.clone()));
                                    })),
                            )
                            .when(system, |el| {
                                el.child(
                                    Button::new("editor-system-open")
                                        .ghost()
                                        .label("Open with system app")
                                        .on_click(move |_, window, cx| {
                                            let d = doc.read(cx);
                                            let (host, path, client) =
                                                (d.host.clone(), d.path.clone(), d.client.clone());
                                            crate::ui::preview::open_with_system_app(
                                                &host, &path, client, window, cx,
                                            );
                                        }),
                                )
                            }),
                    )
                    .into_any_element()
            }
            Body::NotValid {
                title,
                detail,
                text,
            } => {
                let mut buttons = Vec::new();
                if text.is_some() {
                    let doc = doc.clone();
                    buttons.push(
                        Button::new("editor-open-as-text")
                            .small()
                            .label("Open as text")
                            .on_click(move |_, window, cx| {
                                doc.update(cx, |d, cx| d.open_as_text(window, cx));
                            })
                            .into_any_element(),
                    );
                }
                let path = d.path.clone();
                buttons.push(
                    Button::new("editor-not-valid-download")
                        .small()
                        .ghost()
                        .label("Download to…")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(CardEvent::DownloadTo(path.clone()));
                        }))
                        .into_any_element(),
                );
                crate::ui::preview::message(title.clone(), Some(detail.clone()), buttons, look)
            }
            Body::Failed(e) => {
                let doc = doc.clone();
                v_flex()
                    .p(px(16.))
                    .gap(px(8.))
                    .items_start()
                    .font_family(crate::ui::theme::UI_FAMILY)
                    .child(div().text_color(look.error).child(e.clone()))
                    .child(
                        Button::new("editor-failed-reload")
                            .ghost()
                            .small()
                            .label("Reload")
                            .on_click(move |_, window, cx| {
                                doc.update(cx, |d, cx| d.reopen(false, window, cx));
                            }),
                    )
                    .into_any_element()
            }
        }
    }

    fn compare_view(&self, c: &CompareTab, look: &Look) -> AnyElement {
        let Some(doc) = c.doc.upgrade() else {
            return div().into_any_element();
        };
        let name = c.name.clone();
        let age = c.disk_age.elapsed().as_secs();
        let header = |t: String| {
            div()
                .flex_1()
                .px(px(14.))
                .text_size(px(TEXT_SMALL))
                .text_color(look.muted)
                .child(t)
        };
        let dov = doc.clone();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .h(px(36.))
                    .flex_none()
                    .px(px(14.))
                    .gap(px(8.))
                    .items_center()
                    .bg(look.chip())
                    .text_size(px(TEXT_BODY))
                    .child(
                        div()
                            .flex_1()
                            .child(format!("{name}: on disk ↔ your changes")),
                    )
                    .child(reload_button("compare-reload", doc.clone(), name))
                    .child(
                        Button::new("compare-overwrite")
                            .ghost()
                            .small()
                            .label("Overwrite on disk")
                            .on_click(move |_, window, cx| {
                                dov.update(cx, |d, cx| d.overwrite(window, cx))
                            }),
                    ),
            )
            .child(
                h_flex()
                    .h(px(24.))
                    .flex_none()
                    .child(header(format!("On disk · changed {age}s ago")))
                    .child(header("Your changes".into())),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Diff::new(&c.state).line_number(true)),
            )
            .into_any_element()
    }
}

/// "Reload from disk" with its confirmation.
fn reload_button(id: &'static str, doc: Entity<Document>, name: String) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .label("Reload from disk")
        .on_click(move |_, window, cx| {
            let d = doc.clone();
            confirm(
                window,
                cx,
                format!("Discard your changes to {name}?"),
                "The version on disk replaces your text. You can undo this.".into(),
                vec![
                    ("Cancel", Style::Plain, Rc::new(|_, _| {})),
                    (
                        "Reload",
                        Style::Danger,
                        Rc::new(move |window, cx| {
                            d.update(cx, |d, cx| d.reload_from_disk(window, cx))
                        }),
                    ),
                ],
            );
        })
}

gpui_kit::actions!(divider_editor_menu, [CopyRootPath]);

impl Render for EditorCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        // Compare tabs close themselves once their conflict is resolved.
        let resolved: Vec<u64> = self
            .items
            .iter()
            .filter(|(_, it)| match it {
                Item::Compare(c) => c.doc.upgrade().is_none_or(|d| {
                    !matches!(
                        d.read(cx).model.as_ref().map(|m| &m.disk),
                        Some(DiskState::Changed { .. })
                    )
                }),
                Item::Doc(_) => false,
            })
            .map(|(i, _)| *i)
            .collect();
        for id in resolved {
            self.drop_item(id, cx);
        }
        let (bar, body, path_bar): (Option<AnyElement>, AnyElement, Option<AnyElement>) =
            match self.active() {
                Some(Item::Doc(d)) => {
                    let d = d.clone();
                    (
                        self.bar(&d, &look, cx),
                        self.body(&d, &look, cx),
                        Some(self.path_bar(&d, &look, cx).into_any_element()),
                    )
                }
                Some(Item::Compare(c)) => (None, self.compare_view(c, &look), None),
                None if self.sets.current.is_some() => (None, self.empty_set(&look, cx), None),
                None => (None, div().into_any_element(), None),
            };
        let hover = self.hover.as_ref().and_then(|h| {
            let editor = self.active_doc()?.read(cx).editor()?;
            let (bounds, _) = editor.read(cx).cursor_layout()?;
            let lines: Vec<AnyElement> = h
                .lines
                .iter()
                .map(|(s, m)| {
                    div()
                        .text_color(if *s == Severity::Error {
                            look.error
                        } else {
                            look.text
                        })
                        .child(m.clone())
                        .into_any_element()
                })
                .collect();
            let md = h.markdown.clone();
            Some(deferred(
                anchored().position(bounds.bottom_left()).child(
                    v_flex()
                        .id("editor-hover")
                        .max_w(px(560.))
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .p(px(10.))
                        .gap(px(6.))
                        .rounded(px(RADIUS_SM))
                        .bg(look.fill(Surface::Overlay))
                        .border_1()
                        .border_color(look.edge_outer)
                        .shadow(look.overlay_shadow())
                        .text_size(px(TEXT_BODY))
                        .font_family(crate::ui::theme::UI_FAMILY)
                        .children(lines)
                        .when_some(md, |s, md| {
                            s.child(TextView::markdown("editor-hover-md", md))
                        })
                        .on_mouse_down_out(cx.listener(|card, _, _, cx| {
                            card.hover = None;
                            cx.notify();
                        })),
                ),
            ))
        });
        // Ctrl released while the window was elsewhere: the switcher still opens its choice.
        if self
            .switcher
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= SWITCHER_DELAY)
            && !window.modifiers().control
        {
            cx.defer_in(window, |card, window, cx| card.end_switch(true, window, cx));
        }
        let groups = self.regroup(cx);
        let switcher = self.switcher_view(&look, cx);
        div()
            .size_full()
            .relative()
            .p(px(GAP / 2.))
            .key_context(keys::EDITOR_CONTEXT)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|card, ev: &KeyDownEvent, window, cx| {
                if card.hover.take().is_some() {
                    cx.notify();
                }
                if card.switcher.is_none() {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "escape" => card.end_switch(false, window, cx),
                    "enter" => card.end_switch(true, window, cx),
                    "up" | "down" => {
                        if let Some((s, _)) = &mut card.switcher {
                            s.step(ev.keystroke.key == "down");
                        }
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_modifiers_changed(cx.listener(|card, ev: &ModifiersChangedEvent, window, cx| {
                if card.switcher.is_some() && !ev.modifiers.control {
                    card.end_switch(true, window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|card, _, window, cx| {
                card.end_switch(false, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(CardEvent::Focused)),
            )
            .on_action(cx.listener(|c, _: &Save, w, cx| c.command(EditorCommand::Save, w, cx)))
            .on_action(
                cx.listener(|c, _: &SaveAll, w, cx| c.command(EditorCommand::SaveAll, w, cx)),
            )
            .on_action(
                cx.listener(|c, _: &CloseTab, w, cx| c.command(EditorCommand::CloseTab, w, cx)),
            )
            .on_action(cx.listener(|c, _: &NextTab, w, cx| c.cycle(true, w, cx)))
            .on_action(cx.listener(|c, _: &PreviousTab, w, cx| c.cycle(false, w, cx)))
            .on_action(cx.listener(|c, _: &SwitchNext, w, cx| c.switch(true, w, cx)))
            .on_action(cx.listener(|c, _: &SwitchPrevious, w, cx| c.switch(false, w, cx)))
            .on_action(
                cx.listener(|c, _: &GoToLine, w, cx| c.command(EditorCommand::GoToLine, w, cx)),
            )
            .on_action(cx.listener(Self::add_next_match))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(
                cx.listener(|c, _: &ShowHover, w, cx| c.command(EditorCommand::Hover, w, cx)),
            )
            .on_action(cx.listener(|c, _: &GoToDefinitionCmd, w, cx| {
                c.command(EditorCommand::Definition, w, cx);
            }))
            .on_action(cx.listener(|c, _: &FindReferences, w, cx| {
                c.command(EditorCommand::References, w, cx);
            }))
            .on_action(
                cx.listener(|c, _: &RenameSymbol, w, cx| c.command(EditorCommand::Rename, w, cx)),
            )
            .on_action(
                cx.listener(|c, _: &FormatDocument, w, cx| c.command(EditorCommand::Format, w, cx)),
            )
            .on_action(
                cx.listener(|c, _: &NextProblem, w, cx| {
                    c.command(EditorCommand::NextProblem, w, cx)
                }),
            )
            .on_action(cx.listener(|c, _: &PreviousProblem, w, cx| {
                c.command(EditorCommand::PreviousProblem, w, cx);
            }))
            .on_action(cx.listener(|c, _: &FoldAtCursor, _, cx| c.fold(true, cx)))
            .on_action(cx.listener(|c, _: &UnfoldAtCursor, _, cx| c.fold(false, cx)))
            .on_action(
                cx.listener(|c, _: &ToggleSoftWrap, w, cx| {
                    c.command(EditorCommand::SoftWrap, w, cx)
                }),
            )
            .on_action(cx.listener(|c, _: &RestartServer, w, cx| {
                c.command(EditorCommand::RestartServer, w, cx);
            }))
            .on_action(
                cx.listener(|c, _: &OpenServerLog, w, cx| {
                    c.command(EditorCommand::ServerLog, w, cx)
                }),
            )
            .on_action(
                cx.listener(|c, _: &ReopenWithEditor, w, cx| {
                    c.command(EditorCommand::Reopen, w, cx)
                }),
            )
            .on_action(
                cx.listener(|c, _: &crate::ui::workspace::ClosePane, w, cx| c.close_card(w, cx)),
            )
            .on_action(cx.listener(|c, _: &CopyRootPath, _, cx| {
                if let Some(d) = c.active_doc()
                    && let Some(key) = d.read(cx).lsp_key.clone()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(key.1));
                }
            }))
            .on_action(cx.listener(|c, _: &TogglePreview, w, cx| c.toggle_preview(w, cx)))
            .on_action(cx.listener(|c, _: &SearchTabs, w, cx| c.search_tabs(w, cx)))
            .on_action(
                cx.listener(|c, _: &TogglePin, w, cx| c.command(EditorCommand::TogglePin, w, cx)),
            )
            .child(
                look.card(Surface::Content)
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.tab_strip(&groups, &look, cx))
                    .children(path_bar)
                    .children(bar)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .font_family(MONO_FAMILY)
                            .text_size(px(MONO_SIZE))
                            .child(body),
                    ),
            )
            .children(hover)
            .children(switcher)
    }
}

/// The diagnostic as a hover line: "Error: message source(code)".
fn problem_line(p: &Problem) -> (Severity, String) {
    let mut s = format!("{}: {}", p.severity.word(), p.message);
    if let Some(o) = p.origin() {
        s.push_str(&format!(" {o}"));
    }
    (p.severity, s)
}

/// `Hover.contents` (MarkupContent, MarkedString or an array) as markdown.
fn hover_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(hover_text).collect::<Vec<_>>().join("\n\n"),
        Value::Object(o) => match (o.get("language"), o.get("value")) {
            (Some(l), Some(Value::String(t))) => {
                format!("```{}\n{t}\n```", l.as_str().unwrap_or(""))
            }
            (_, Some(Value::String(t))) => t.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[derive(Clone, Copy)]
pub(crate) enum Style {
    Plain,
    Primary,
    Danger,
}

/// A dialog button's action.
pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;
/// Opens a location.
type OpenAt = Rc<dyn Fn((String, Goto), &mut App)>;

/// A dialog with buttons (the last is the default); every button closes it.
pub(crate) fn confirm(
    window: &mut Window,
    cx: &mut App,
    title: String,
    body: String,
    buttons: Vec<(&'static str, Style, Act)>,
) {
    let title: SharedString = title.into();
    window.open_dialog(cx, move |dialog, _, cx| {
        let row = buttons.iter().enumerate().fold(
            h_flex().gap_2().justify_end(),
            |row, (i, (label, style, act))| {
                let act = act.clone();
                let b = Button::new(("editor-confirm", i)).label(*label);
                let b = match style {
                    Style::Plain => b,
                    Style::Primary => b.primary(),
                    Style::Danger => b.danger(),
                };
                row.child(b.on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    act(window, cx);
                }))
            },
        );
        overlay_dialog(dialog, cx)
            .title(title.clone())
            .w(px(440.))
            .child(body.clone())
            .footer(row)
    });
}

/// The window or the app closes: "Save changes to N files?" first.
pub fn confirm_close(
    names: Vec<String>,
    save_all: Act,
    discard: Act,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, body) = match crate::editor::model::close_ask(&names) {
        CloseAsk::Nothing => return discard(window, cx),
        CloseAsk::One(t) => (
            t,
            "Your changes are lost if you don't save them.".to_owned(),
        ),
        CloseAsk::Many { title, names } => (title, names),
    };
    confirm(
        window,
        cx,
        title,
        body,
        vec![
            ("Cancel", Style::Plain, Rc::new(|_, _| {})),
            ("Don't save", Style::Plain, discard),
            ("Save all", Style::Primary, save_all),
        ],
    );
}

/// Several locations: a picker with "file:line" and the line text.
fn picker(
    title: String,
    found: Vec<(String, Goto)>,
    client: Option<Client>,
    open: OpenAt,
    window: &mut Window,
    cx: &mut App,
) {
    let lines: Rc<std::cell::RefCell<Vec<Option<String>>>> =
        Rc::new(std::cell::RefCell::new(vec![None; found.len()]));
    if let Some(client) = client {
        let locations: Vec<(String, u32)> = found
            .iter()
            .take(1000)
            .map(|(p, g)| (p.clone(), g.start.0))
            .collect();
        let rx = run(async move { client.lsp_lines(&locations).await });
        let lines = lines.clone();
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            if let Ok(Ok(l)) = rx.await {
                *lines.borrow_mut() = l;
                let _ = handle.update(cx, |_, window, _| window.refresh());
            }
        })
        .detach();
    }
    let state = cx.new(|cx| CommandState::new(window, cx));
    let found = Rc::new(found);
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            state.update(cx, |s, cx| s.focus(window, cx));
        }
        let look = Look::get(cx).clone();
        let shown = lines.borrow().clone();
        let items = found.iter().enumerate().map(|(i, (path, g))| {
            let label = format!("{}:{}", name_of(path), g.start.0 + 1);
            let text = shown.get(i).cloned().flatten().unwrap_or_default();
            let folder = parent_of(path).unwrap_or("").to_owned();
            let muted = look.muted;
            CommandItem::new().label(label.clone()).child(move |_, _| {
                v_flex()
                    .px(px(4.))
                    .py(px(4.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(div().text_size(px(TEXT_BODY)).child(label.clone()))
                            .child(
                                div()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(muted)
                                    .child(folder.clone()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(MONO_FAMILY)
                            .text_size(px(TEXT_SMALL))
                            .text_color(muted)
                            .truncate()
                            .child(text.trim().to_owned()),
                    )
            })
        });
        let (found, open) = (found.clone(), open.clone());
        overlay_dialog(dialog, cx)
            .w(px(600.))
            .p_0()
            .close_button(false)
            .child(
                Command::new(&state)
                    .placeholder(title.clone())
                    .bordered(false)
                    .max_h(px(420.))
                    .items(items)
                    .on_confirm(move |path, window, cx| {
                        window.close_dialog(cx);
                        if let Some(f) = found.get(path.row).cloned() {
                            open(f, cx);
                        }
                    })
                    .on_cancel(|window, cx| window.close_dialog(cx)),
            )
    });
}

/// The rename dialog: input pre-filled and selected, Enter renames.
fn rename_dialog(
    doc: WeakEntity<Document>,
    conn: std::sync::Arc<divider_client::LspConn>,
    uri: String,
    pos: Value,
    placeholder: String,
    window: &mut Window,
    cx: &mut App,
) {
    let input = cx.new(|cx| InputState::new(window, cx));
    input.update(cx, |s, cx| {
        s.set_value(placeholder.clone(), window, cx);
        s.select_all(window, cx);
    });
    let error: Rc<std::cell::RefCell<Option<String>>> = Rc::default();
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            input.focus_handle(cx).focus(window, cx);
        }
        let look = Look::get(cx).clone();
        let shown = error.borrow().clone();
        let (input_ok, doc, conn, uri, pos, error, old) = (
            input.clone(),
            doc.clone(),
            conn.clone(),
            uri.clone(),
            pos.clone(),
            error.clone(),
            placeholder.clone(),
        );
        overlay_dialog(dialog, cx)
            .title(format!("Rename {placeholder}"))
            .w(px(420.))
            .child(
                v_flex()
                    .gap_2()
                    .child(Input::new(&input))
                    .when_some(shown, |s, e| {
                        s.child(
                            div()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.error)
                                .child(e),
                        )
                    }),
            )
            .on_ok(move |_, window, cx| {
                let new = input_ok.read(cx).value().to_string();
                if new.is_empty() || new == old {
                    return true;
                }
                let Some(d) = doc.upgrade() else { return true };
                // Revisions when the request goes out: stale results are dropped.
                let hub = d.read(cx).hub.clone();
                let revisions = hub.read(cx).revisions(cx);
                let params = json!({"textDocument": {"uri": uri}, "position": pos, "newName": new});
                let t = editor_lsp::request(&conn, "textDocument/rename", params, cx);
                let (error, old) = (error.clone(), old.clone());
                let handle = window.window_handle();
                cx.spawn(async move |cx| {
                    let timer = cx.background_executor().timer(RENAME_WAIT);
                    let r = futures_select(t, timer).await;
                    let _ = handle.update(cx, |_, window, cx| match r {
                        Some(Ok(edit)) if !edit.is_null() => {
                            window.close_dialog(cx);
                            hub.update(cx, |h, cx| {
                                h.apply_edit(
                                    edit,
                                    format!("Renamed {old} to {new} in"),
                                    Some(revisions),
                                    window,
                                    cx,
                                );
                            });
                        }
                        Some(Ok(_)) => {
                            *error.borrow_mut() =
                                Some("The language server found nothing to rename".into());
                            window.refresh();
                        }
                        Some(Err(e)) => {
                            *error.borrow_mut() = Some(e.to_string());
                            window.refresh();
                        }
                        None => {
                            *error.borrow_mut() =
                                Some("The language server took longer than 30 s".into());
                            window.refresh();
                        }
                    });
                })
                .detach();
                false
            })
    });
}
