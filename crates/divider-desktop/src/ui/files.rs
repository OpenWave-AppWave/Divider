//! Remote files in the window (spec 015 contracts/desktop.md): the explorer card (tree,
//! root line, context menu, dialogs, search panel, transfers footer, drop-in uploads,
//! drag-out), the read-only file card and quick open. The rules live in `crate::files`
//! (tested without GPUI); this module draws them and runs the client calls on the shared
//! client runtime.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use divider_client::{
    Client, Conflict, CreateKind, Entry, FsChanged, PromptPolicy, Prompter, SearchItem,
    SearchParams,
};
use gpui_kit::base::actions::{Confirm, SelectDown, SelectUp};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress as ProgressBar;
use gpui_kit::component::tree::{Tree, TreeEntry, TreeEvent, TreeItem, TreeState};
use gpui_kit::component::{Icon, IconName, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::changes::diff_card::DiffTarget;
use crate::editor::model::OpenMode;
use crate::editor::problems::{Problem, Severity};
use crate::files::explorer::{self as model, ExplorerModel, NodeKind, Root};
use crate::files::quick_open::{QuickOpen as QuickModel, Recent, split_line};
use crate::files::search::{SearchModel, Step};
use crate::files::transfers::{
    self as tx, Candidate, Choice, Direction, State as TxState, TransferList,
};
use crate::files::{drag_out, older_host};
use crate::glass::Surface;
use crate::ui::changes::{ChangesEvent, ChangesView};
use crate::ui::editor::{EditorRegistry, Goto, OpenRequest};
use crate::ui::marks::severity_mark;
use crate::ui::theme::{Look, MONO_FAMILY, TEXT_BODY, TEXT_SMALL, overlay_dialog};

gpui_kit::actions!(
    divider_files,
    [
        /// Quick open (everywhere).
        QuickOpen,
        /// Show the search panel.
        SearchFiles,
        /// Show / hide the explorer card.
        ToggleExplorer,
        /// Re-read every expanded folder.
        RefreshFiles,
        /// Rename the selected entry.
        RenameEntry,
        /// Delete the selected entry.
        DeleteEntry,
        /// Open the selected file in a new card to the side.
        OpenToSide,
    ]
);

/// Key bindings of the file features (`crate::keys`): global quick open, search and explorer;
/// Ctrl+P only where no terminal is focused; tree keys in the explorer.
#[must_use]
pub fn key_bindings() -> Vec<KeyBinding> {
    use crate::keys;
    let mut b = vec![
        KeyBinding::new(keys::QUICK_OPEN, QuickOpen, None),
        KeyBinding::new(keys::SEARCH, SearchFiles, None),
        KeyBinding::new(keys::EXPLORER, ToggleExplorer, None),
        KeyBinding::new("f5", RefreshFiles, Some("Explorer")),
        KeyBinding::new("f2", RenameEntry, Some("Explorer")),
        KeyBinding::new("delete", DeleteEntry, Some("Explorer")),
        KeyBinding::new("ctrl-enter", OpenToSide, Some("Explorer")),
        // The Problems view (the tree has its own keys in its deeper context).
        KeyBinding::new("up", SelectUp, Some("Explorer")),
        KeyBinding::new("down", SelectDown, Some("Explorer")),
        KeyBinding::new("enter", Confirm { secondary: false }, Some("Explorer")),
    ];
    for context in keys::QUICK_OPEN_LOCAL_CONTEXTS {
        b.push(KeyBinding::new(
            keys::QUICK_OPEN_LOCAL,
            QuickOpen,
            Some(context),
        ));
    }
    b
}

/// Runs `fut` on the client runtime; the answer arrives on the returned channel.
pub fn run<T: Send + 'static>(
    fut: impl Future<Output = T> + Send + 'static,
) -> tokio::sync::oneshot::Receiver<T> {
    let (send, recv) = tokio::sync::oneshot::channel();
    crate::remote::runtime().spawn(async move {
        let _ = send.send(fut.await);
    });
    recv
}

fn error_text(e: &divider_client::Error) -> String {
    match e {
        divider_client::Error::Rpc(r) => r.message.clone(),
        e => e.to_string(),
    }
}

/// What the explorer asks the workspace for.
#[derive(Clone)]
pub enum ExplorerEvent {
    /// Open `path` of `host` in the editor (preview, pinned or to the side), at `line`.
    Open {
        host: String,
        path: String,
        line: Option<u32>,
        mode: OpenMode,
    },
    /// Open a diff card (spec 017): the most recently focused one, or a new one to the side.
    OpenDiff {
        target: DiffTarget,
        client: Option<Client>,
        to_side: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Files,
    Search,
    Problems,
    Changes,
}

/// An explorer row being dragged (inside the tree: move; out of the window: drag-out).
#[derive(Clone)]
struct DraggedEntry {
    entry: Entry,
    /// The drag-out copy: the payload path once its folder exists.
    copy: Rc<std::cell::RefCell<Option<(PathBuf, PathBuf)>>>,
}

type MenuAction = Rc<dyn Fn(&mut ExplorerView, &mut Window, &mut Context<ExplorerView>)>;

struct DragLabel(SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx);
        div()
            .px(px(10.))
            .py(px(4.))
            .rounded(px(crate::ui::theme::RADIUS_SM))
            .bg(look.fill(Surface::Overlay))
            .border_1()
            .border_color(look.edge_outer)
            .text_size(px(TEXT_SMALL))
            .text_color(look.text)
            .child(self.0.clone())
    }
}

pub struct ExplorerView {
    prompter: Prompter,
    model: ExplorerModel,
    client: Option<Client>,
    home: Option<String>,
    tree: Entity<TreeState>,
    mode: Mode,
    query: Entity<InputState>,
    include: Entity<InputState>,
    case: bool,
    word: bool,
    regex: bool,
    with_ignored: bool,
    search: SearchModel,
    search_task: Option<Task<()>>,
    pub transfers: TransferList,
    transfer_tasks: HashMap<u64, tokio::task::JoinHandle<()>>,
    transfers_open: bool,
    drop_target: Option<(String, usize)>,
    move_target: Option<String>,
    pub width: f32,
    pub recent: Recent,
    focus: FocusHandle,
    changes: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    /// The window's editors: the Problems view reads the explorer host's hub.
    pub registry: Option<Entity<EditorRegistry>>,
    problems_collapsed: std::collections::HashSet<String>,
    /// The Problems row chosen with Up/Down (or a click); Enter opens it.
    problems_selected: Option<usize>,
    problems_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
    /// The Changes mode (spec 017).
    changes_view: Entity<ChangesView>,
    /// The card is on screen (the workspace shows it).
    shown: bool,
}

impl EventEmitter<ExplorerEvent> for ExplorerView {}

impl Focusable for ExplorerView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ExplorerView {
    /// Keyboard focus into the tree (arrow keys, F2, Delete), or the Changes list.
    pub fn focus_tree(&self, window: &mut Window, cx: &mut App) {
        if self.mode == Mode::Changes {
            let tree = self.changes_view.read(cx).tree();
            tree.update(cx, |tree, cx| tree.focus(window, cx));
            return;
        }
        self.tree.update(cx, |tree, cx| tree.focus(window, cx));
    }

    pub fn new(
        prompter: Prompter,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let include = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Files to include, e.g. src/**, *.rs")
        });
        let changes_view = cx.new(ChangesView::new);
        let subscriptions = vec![
            cx.subscribe(
                &changes_view,
                |this, _, event: &ChangesEvent, cx| match event {
                    ChangesEvent::OpenDiff { target, to_side } => {
                        cx.emit(ExplorerEvent::OpenDiff {
                            target: target.clone(),
                            client: this.client.clone(),
                            to_side: *to_side,
                        })
                    }
                    ChangesEvent::OpenFile { abs } => this.open(abs, None, OpenMode::Pinned, cx),
                },
            ),
            cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| match event {
                TreeEvent::Expanded(id) => this.expanded(id.to_string(), cx),
                TreeEvent::Collapsed(id) => this.collapsed(id.to_string(), cx),
            }),
            cx.subscribe_in(
                &query,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => this.search_edited(cx),
                    InputEvent::PressEnter { .. } => this.search_enter(cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &include,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => this.search_edited(cx),
                    InputEvent::PressEnter { .. } => this.search_enter(cx),
                    _ => {}
                },
            ),
        ];
        // Ticks: search debounce, finished transfers, drag folders' sweep.
        let tasks = vec![cx.spawn(async move |this, cx| {
            let mut swept = Instant::now() - Duration::from_secs(7200);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let alive = this.update(cx, |view, cx| {
                    if let Some(Step::Start(g)) = view.search.tick(Instant::now()) {
                        view.start_search(g, cx);
                    }
                    if view.transfers.sweep(Instant::now()) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
                if swept.elapsed() > Duration::from_secs(3600) {
                    swept = Instant::now();
                    std::thread::spawn(|| {
                        drag_out::sweep(&drag_out::base(), std::time::SystemTime::now());
                    });
                }
            }
        })];
        Self {
            prompter,
            model: ExplorerModel::new(""),
            client: None,
            home: None,
            tree,
            mode: Mode::Files,
            query,
            include,
            case: false,
            word: false,
            regex: false,
            with_ignored: false,
            search: SearchModel::default(),
            search_task: None,
            transfers: TransferList::default(),
            transfer_tasks: HashMap::new(),
            transfers_open: true,
            drop_target: None,
            move_target: None,
            width,
            recent: Recent::default(),
            focus: cx.focus_handle(),
            changes: None,
            _tasks: tasks,
            registry: None,
            problems_collapsed: std::collections::HashSet::new(),
            problems_selected: None,
            problems_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
            changes_view,
            shown: true,
        }
    }

    pub fn host(&self) -> &str {
        &self.model.host
    }

    pub fn root(&self) -> Option<String> {
        self.model.root.as_ref().map(|r| r.path().to_owned())
    }

    pub fn client(&self) -> Option<Client> {
        self.client.clone()
    }

    /// What a window remembers (spec 021 ExplorerRecord): the pinned root with its host
    /// (`None` while it follows the focused session) and the view.
    #[must_use]
    pub fn remembered(
        &self,
    ) -> (
        Option<(String, String)>,
        crate::windowing::state::ExplorerMode,
    ) {
        use crate::windowing::state::ExplorerMode;
        let pinned = match &self.model.root {
            Some(Root::Pinned { path }) => Some((self.model.host.clone(), path.clone())),
            _ => None,
        };
        let mode = match self.mode {
            Mode::Files | Mode::Search => ExplorerMode::Files,
            Mode::Problems => ExplorerMode::Problems,
            Mode::Changes => ExplorerMode::Changes,
        };
        (pinned, mode)
    }

    /// A remembered explorer comes back: `pinned` (host, root) is pinned again; `mode` shows.
    pub fn restore_state(
        &mut self,
        pinned: Option<(&str, String)>,
        mode: crate::windowing::state::ExplorerMode,
        cx: &mut Context<Self>,
    ) {
        use crate::windowing::state::ExplorerMode;
        if let Some((host, root)) = pinned {
            if host != self.model.host {
                self.switch_host(host, cx);
            }
            self.model.pin(root);
            self.reload_all(cx);
        }
        self.mode = match mode {
            ExplorerMode::Files => Mode::Files,
            ExplorerMode::Problems => Mode::Problems,
            ExplorerMode::Changes => Mode::Changes,
        };
        self.sync_changes(cx);
        cx.notify();
    }

    // ----- host, root and focus -------------------------------------------------------------

    /// The focused pane: a session on `host` (row key, project, cwd), or something else
    /// (`None`: the root stays).
    pub fn focus_session(
        &mut self,
        session: Option<(String, String, String, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some((host, key, project, cwd)) = session else {
            return;
        };
        if host != self.model.host {
            self.switch_host(&host, cx);
        }
        if let Some(path) = model::session_root(&project, &cwd)
            && self.model.focus_session(Some((&key, path)))
        {
            self.reload_all(cx);
        }
        // The focused session leads the Changes timeline even when the root stays.
        self.sync_changes(cx);
    }

    /// Hands the Changes mode the explorer's host, client, root and focused session, and
    /// whether it is on screen (it watches only then).
    fn sync_changes(&mut self, cx: &mut Context<Self>) {
        let active = self.shown && self.mode == Mode::Changes;
        let focused = match &self.model.root {
            Some(Root::Following { session, .. }) => {
                session.rsplit('/').next().and_then(|s| s.parse().ok())
            }
            _ => None,
        };
        let (host, client, root, connected) = (
            self.model.host.clone(),
            self.client.clone(),
            self.root(),
            self.model.connected,
        );
        self.changes_view.update(cx, |v, cx| {
            v.sync(&host, client, root, focused, connected, active, cx);
        });
    }

    /// The workspace showed or hid the card.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        self.sync_changes(cx);
    }

    /// Ctrl+Shift+G: Changes mode with the list focused.
    pub fn show_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Changes;
        self.shown = true;
        self.sync_changes(cx);
        self.focus_tree(window, cx);
        cx.notify();
    }

    /// "Refresh changes".
    pub fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        self.changes_view.update(cx, |v, cx| v.refresh(cx));
    }

    fn switch_host(&mut self, host: &str, cx: &mut Context<Self>) {
        if let Some(client) = &self.client {
            let (client, watched) = (client.clone(), self.model.watched());
            if !watched.is_empty() {
                run(async move { client.fs_unwatch(&watched).await });
            }
        }
        self.model = ExplorerModel::new(host);
        self.client = None;
        self.home = None;
        self.changes = None;
        self.connect(cx);
    }

    /// Connects to the host (owner action: may prompt once) and starts listening for changes.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let host = self.model.host.clone();
        if host.is_empty() {
            return;
        }
        let prompter = self.prompter.clone();
        let rx = run(async move {
            let client = crate::remote::client_for(&host, PromptPolicy::Never, prompter).await?;
            let info = if client.has_files() {
                Some(client.fs_info().await?)
            } else {
                None
            };
            Ok::<_, divider_client::Error>((client, info))
        });
        let host = self.model.host.clone();
        cx.spawn(async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update(cx, |view, cx| {
                if view.model.host != host {
                    return;
                }
                match result {
                    Ok((client, info)) => {
                        view.model.unsupported = info.is_none();
                        view.model.connected = true;
                        if let Some(info) = info {
                            view.home = Some(info.home.clone());
                            view.model.default_root(&info.home);
                            view.listen(&client, cx);
                        }
                        view.client = Some(client);
                        view.reload_all(cx);
                    }
                    Err(_) => view.model.connected = false,
                }
                view.sync_changes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `fs.changed` of the client: re-list affected folders (everything on `rescan`).
    fn listen(&mut self, client: &Client, cx: &mut Context<Self>) {
        let mut changes = client.fs_changes();
        let (send, recv) = smol::channel::unbounded::<FsChanged>();
        crate::remote::runtime().spawn(async move {
            loop {
                let c = match changes.recv().await {
                    Ok(c) => c,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => FsChanged {
                        paths: Vec::new(),
                        rescan: true,
                    },
                    Err(_) => return,
                };
                if send.send(c).await.is_err() {
                    return;
                }
            }
        });
        self.changes = Some(cx.spawn(async move |this, cx| {
            while let Ok(c) = recv.recv().await {
                let alive = this.update(cx, |view, cx| {
                    for dir in view.model.stale(&c) {
                        view.list(&dir, 0, cx);
                    }
                    if c.rescan && view.search.running {
                        // A reconnect: the active search runs again (results replaced).
                        let g = view.search.generation;
                        view.search.restarted(g);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Re-lists and re-watches every expanded folder.
    fn reload_all(&mut self, cx: &mut Context<Self>) {
        let watched = self.model.watched();
        for dir in &watched {
            self.list(dir, 0, cx);
        }
        self.watch(watched, cx);
        self.rebuild(cx);
        self.sync_changes(cx);
    }

    fn watch(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let rx = run(async move { client.fs_watch(&paths).await });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(r)) = rx.await {
                let _ = this.update(cx, |view, cx| {
                    for p in &r.watching {
                        view.model.set_live(p, true);
                    }
                    for p in &r.refused {
                        view.model.set_live(&p.path, false);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn list(&mut self, dir: &str, offset: u32, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let d = dir.to_owned();
        let rx = run(async move { client.fs_list(&d, offset, model::PAGE).await });
        let dir = dir.to_owned();
        cx.spawn(async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(l) => view
                        .model
                        .listed(&dir, offset, l.entries, l.total, l.ignored),
                    Err(e) => view.model.list_failed(&dir, error_text(&e)),
                }
                view.rebuild(cx);
            });
        })
        .detach();
    }

    fn expanded(&mut self, id: String, cx: &mut Context<Self>) {
        if !model::is_path(&id) {
            return;
        }
        if self.model.expand(&id) {
            self.list(&id, 0, cx);
        }
        self.watch(vec![id], cx);
        self.rebuild(cx);
    }

    fn collapsed(&mut self, id: String, cx: &mut Context<Self>) {
        let gone = self.model.collapse(&id);
        if let Some(client) = self.client.clone()
            && !gone.is_empty()
        {
            run(async move { client.fs_unwatch(&gone).await });
        }
        self.rebuild(cx);
    }

    /// Rebuilds the gpui-kit tree items from the model, re-applying the selection.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        fn item(n: &model::Node) -> TreeItem {
            let expanded = matches!(n.kind, NodeKind::Folder { expanded: true });
            TreeItem::new(n.id.clone(), n.label.clone())
                .children(n.children.iter().map(item))
                .expanded(expanded)
                .disabled(n.lossy || n.kind == NodeKind::Placeholder)
        }
        let nodes = self.model.nodes();
        let items: Vec<TreeItem> = nodes.iter().map(item).collect();
        let selected = self.model.reselect(&nodes);
        self.tree.update(cx, |tree, cx| {
            tree.set_items(items.clone(), cx);
            if let Some(sel) = selected {
                let found = find_item(&items, &sel);
                tree.set_selected_item(found.as_ref(), cx);
            }
        });
        cx.notify();
    }

    fn selected_path(&self, cx: &App) -> Option<String> {
        let id = self.tree.read(cx).selected_item()?.id.to_string();
        model::is_path(&id).then_some(id)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.client.is_none() || !self.model.connected {
            self.connect(cx);
            return;
        }
        self.reload_all(cx);
    }

    // ----- opening -------------------------------------------------------------------------

    pub fn open(&mut self, path: &str, line: Option<u32>, mode: OpenMode, cx: &mut Context<Self>) {
        if let Some(root) = self.root() {
            self.recent.opened(&root, path);
        }
        cx.emit(ExplorerEvent::Open {
            host: self.model.host.clone(),
            path: path.to_owned(),
            line,
            mode,
        });
    }

    fn activate(
        &mut self,
        path: &str,
        mode: OpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.model.entry(path).cloned() else {
            return;
        };
        if entry.lossy {
            return;
        }
        if entry.is_dir() {
            return;
        }
        let _ = window;
        self.open(path, None, mode, cx);
    }

    // ----- file actions --------------------------------------------------------------------

    fn name_dialog(
        &mut self,
        title: &'static str,
        initial: String,
        apply: impl Fn(
            Client,
            String,
        ) -> tokio::sync::oneshot::Receiver<Result<Entry, divider_client::Error>>
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx));
        // Rename selects the stem (before the last extension).
        let stem_end = match initial.rfind('.') {
            Some(dot) if dot > 0 => dot,
            _ => initial.len(),
        };
        input.update(cx, |state, cx| {
            state.set_value(initial.clone(), window, cx);
        });
        let _ = stem_end;
        let error: Rc<std::cell::RefCell<Option<String>>> = Rc::default();
        let this = cx.entity().downgrade();
        let apply = Rc::new(apply);
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let look = Look::get(cx).clone();
            let shown = error.borrow().clone();
            let submit = {
                let (input, error, apply, client, this) = (
                    input.clone(),
                    error.clone(),
                    apply.clone(),
                    client.clone(),
                    this.clone(),
                );
                move |window: &mut Window, cx: &mut App| {
                    let name = input.read(cx).value().to_string();
                    let rx = apply(client.clone(), name);
                    let (error, this) = (error.clone(), this.clone());
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        let Ok(r) = rx.await else { return };
                        let _ = handle.update(cx, |_, window, cx| match r {
                            Ok(entry) => {
                                window.close_dialog(cx);
                                let _ = this.update(cx, |view, cx| {
                                    view.model.selected = Some(entry.path.clone());
                                    view.refresh(cx);
                                });
                            }
                            Err(e) => {
                                *error.borrow_mut() = Some(error_text(&e));
                                window.refresh();
                            }
                        });
                    })
                    .detach();
                }
            };
            let submit = Rc::new(submit);
            let ok = submit.clone();
            overlay_dialog(dialog, cx)
                .title(title)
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
                    submit(window, cx);
                    false
                })
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("files-name-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("files-name-ok")
                                .primary()
                                .label("OK")
                                .on_click(move |_, window, cx| ok(window, cx)),
                        ),
                )
        });
    }

    fn new_entry(
        &mut self,
        dir: String,
        kind: CreateKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match kind {
            CreateKind::File => "New file",
            CreateKind::Dir => "New folder",
        };
        self.name_dialog(
            title,
            String::new(),
            move |client, name| {
                let dir = dir.clone();
                run(async move { client.fs_create(&dir, &name, kind).await })
            },
            window,
            cx,
        );
    }

    fn rename(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = model::name_of(&path).to_owned();
        self.name_dialog(
            "Rename",
            name,
            move |client, name| {
                let path = path.clone();
                run(async move { client.fs_rename(&path, &name).await })
            },
            window,
            cx,
        );
    }

    fn confirm_delete(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let name = model::name_of(&path).to_owned();
        let host = crate::remote::host_label(&self.model.host);
        let is_dir = self.model.entry(&path).is_some_and(Entry::is_dir);
        let items = self.model.dirs.get(&path).map(|d| d.total);
        let body = if is_dir {
            let mut b = format!(
                "This permanently deletes the folder {name} and everything in it on {host}."
            );
            if let Some(n) = items {
                b.push_str(&format!(" It holds {n} items."));
            }
            b
        } else {
            format!("This permanently deletes {name} on {host}.")
        };
        let this = cx.entity().downgrade();
        let title: SharedString = format!("Delete {name}?").into();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (client, path, this) = (client.clone(), path.clone(), this.clone());
            overlay_dialog(dialog, cx)
                .title(title.clone())
                .w(px(420.))
                .child(body.clone())
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("files-delete-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("files-delete-ok")
                                .danger()
                                .label("Delete")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let (client, path) = (client.clone(), path.clone());
                                    let rx = run(async move { client.fs_delete(&path).await });
                                    let this = this.clone();
                                    let handle = window.window_handle();
                                    cx.spawn(async move |cx| {
                                        let Ok(r) = rx.await else { return };
                                        let _ = handle.update(cx, |_, window, cx| {
                                            if let Err(e) = r {
                                                window.push_notification(
                                                    Notification::error(error_text(&e)),
                                                    cx,
                                                );
                                            }
                                            let _ = this.update(cx, |view, cx| view.refresh(cx));
                                        });
                                    })
                                    .detach();
                                }),
                        ),
                )
        });
    }

    fn confirm_move(
        &mut self,
        path: String,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Onto its own folder or itself: nothing.
        if model::parent_of(&path) == Some(dir.as_str()) || path == dir {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let title: SharedString = format!(
            "Move {} into {}?",
            model::name_of(&path),
            model::name_of(&dir)
        )
        .into();
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (client, path, dir, this) =
                (client.clone(), path.clone(), dir.clone(), this.clone());
            overlay_dialog(dialog, cx)
                .title(title.clone())
                .w(px(420.))
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("files-move-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("files-move-ok")
                                .primary()
                                .label("Move")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let (client, path, dir) =
                                        (client.clone(), path.clone(), dir.clone());
                                    let rx = run(async move { client.fs_move(&path, &dir).await });
                                    let this = this.clone();
                                    let handle = window.window_handle();
                                    cx.spawn(async move |cx| {
                                        let Ok(r) = rx.await else { return };
                                        let _ = handle.update(cx, |_, window, cx| {
                                            if let Err(e) = r {
                                                window.push_notification(
                                                    Notification::error(error_text(&e)),
                                                    cx,
                                                );
                                            }
                                            let _ = this.update(cx, |view, cx| view.refresh(cx));
                                        });
                                    })
                                    .detach();
                                }),
                        ),
                )
        });
    }

    fn copy_path(&self, path: &str, relative: bool, cx: &mut App) {
        let text = if relative {
            self.model.relative(path).unwrap_or_else(|| path.to_owned())
        } else {
            path.to_owned()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn find_in_folder(&mut self, dir: &str, window: &mut Window, cx: &mut Context<Self>) {
        let rel = self.model.relative(dir).unwrap_or_default();
        let glob = if rel.is_empty() {
            String::new()
        } else {
            format!("{}/**", rel.replace('\\', "/"))
        };
        self.include
            .update(cx, |s, cx| s.set_value(glob, window, cx));
        self.show_search(window, cx);
    }

    pub fn show_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Search;
        self.sync_changes(cx);
        self.query.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    // ----- search ----------------------------------------------------------------------------

    fn search_edited(&mut self, cx: &mut Context<Self>) {
        let q = self.query.read(cx).value().to_string();
        self.search.edited(&q, Instant::now());
        self.search_task = None;
        cx.notify();
    }

    fn search_enter(&mut self, cx: &mut Context<Self>) {
        let q = self.query.read(cx).value().to_string();
        if let Some(Step::Start(g)) = self.search.enter(&q) {
            self.start_search(g, cx);
        }
    }

    fn start_search(&mut self, generation: u64, cx: &mut Context<Self>) {
        let (Some(client), Some(root)) = (self.client.clone(), self.root()) else {
            return;
        };
        let include: Vec<String> = self
            .include
            .read(cx)
            .value()
            .split(',')
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty())
            .collect();
        let params = SearchParams {
            root,
            query: self.query.read(cx).value().to_string(),
            regex: self.regex,
            case: if self.case {
                divider_client::CaseMode::Sensitive
            } else {
                divider_client::CaseMode::Smart
            },
            word: self.word,
            include,
            ignored: self.with_ignored,
        };
        let (send, recv) = smol::channel::unbounded::<Result<SearchItem, String>>();
        let worker = crate::remote::runtime().spawn(async move {
            let mut s = match client.search(params).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = send.send(Err(error_text(&e))).await;
                    return;
                }
            };
            while let Some(item) = s.next().await {
                let item = item.map_err(|e| error_text(&e));
                if send.send(item).await.is_err() {
                    return; // the panel moved on: dropping `s` cancels the search
                }
            }
        });
        self.search_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(item) = recv.recv().await {
                let alive = this.update(cx, |view, cx| {
                    match item {
                        Ok(SearchItem::File(f)) => view.search.file(generation, f),
                        Ok(SearchItem::Done(s)) => view.search.done(generation, s),
                        Ok(SearchItem::Restarted) => view.search.restarted(generation),
                        Err(e) => view.search.failed(generation, e),
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
            worker.abort();
        }));
        cx.notify();
    }

    // ----- transfers -------------------------------------------------------------------------

    /// Upload flow: preflight `fs.stat`, conflicts dialog, queue.
    pub fn upload_paths(
        &mut self,
        paths: Vec<PathBuf>,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = drag_out::base();
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !drag_out::is_own(p, &base))
            .collect();
        let Some(client) = self.client.clone() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let names: Vec<(String, bool)> = paths
            .iter()
            .map(|p| {
                (
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    p.is_dir(),
                )
            })
            .collect();
        let platform = if dir.contains('\\') {
            divider_client::HostPlatform::Windows
        } else {
            divider_client::HostPlatform::Unix
        };
        let targets: Vec<String> = names
            .iter()
            .map(|(n, _)| divider_client::join_remote(&dir, n, platform))
            .collect();
        let rx = run(async move { client.fs_stat(&targets).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(stats)) = rx.await else { return };
            let candidates: Vec<Candidate> = names
                .iter()
                .zip(&stats)
                .map(|((name, is_dir), s)| Candidate {
                    name: name.clone(),
                    is_dir: *is_dir,
                    exists: s.is_some(),
                })
                .collect();
            let _ = this.update_in(cx, |view, window, cx| {
                view.with_conflicts(
                    candidates,
                    dir.clone(),
                    paths.clone(),
                    Direction::Up,
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    /// Asks about clashing names (if any), then queues each item.
    fn with_conflicts(
        &mut self,
        candidates: Vec<Candidate>,
        dest: String,
        sources: Vec<PathBuf>,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = model::name_of(&dest).to_owned();
        let Some(prompt) = tx::conflict_prompt(&candidates, &folder) else {
            let decisions = tx::decide(&candidates, Choice::Skip, true);
            self.enqueue(&candidates, &sources, &dest, decisions, direction, cx);
            return;
        };
        let this = cx.entity().downgrade();
        let apply_all = Rc::new(std::cell::Cell::new(true));
        let (candidates, sources) = (Rc::new(candidates), Rc::new(sources));
        window.open_dialog(cx, move |dialog, _, cx| {
            let choose = |id: &'static str, label: &'static str, choice: Choice| {
                let (this, candidates, sources, dest, apply_all) = (
                    this.clone(),
                    candidates.clone(),
                    sources.clone(),
                    dest.clone(),
                    apply_all.clone(),
                );
                Button::new(id).label(label).on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    let decisions = tx::decide(&candidates, choice, apply_all.get());
                    let _ = this.update(cx, |view, cx| {
                        view.enqueue(&candidates, &sources, &dest, decisions, direction, cx);
                    });
                })
            };
            let mut names = prompt.names.join(", ");
            if prompt.more > 0 {
                names.push_str(&format!(" and {} more", prompt.more));
            }
            let all = apply_all.clone();
            overlay_dialog(dialog, cx)
                .title(prompt.title.clone())
                .w(px(460.))
                .child(
                    v_flex().gap_2().child(names).child(
                        Checkbox::new("files-apply-all")
                            .label("Apply to all conflicts")
                            .checked(apply_all.get())
                            .on_click(move |on, window, _| {
                                all.set(*on);
                                window.refresh();
                            }),
                    ),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(choose("files-skip", "Skip", Choice::Skip))
                        .child(choose("files-keep", "Keep both", Choice::KeepBoth))
                        .when(prompt.replace, |s| {
                            s.child(choose("files-replace", "Replace", Choice::Replace).primary())
                        }),
                )
        });
    }

    fn enqueue(
        &mut self,
        candidates: &[Candidate],
        sources: &[PathBuf],
        dest: &str,
        decisions: Vec<Option<Conflict>>,
        direction: Direction,
        cx: &mut Context<Self>,
    ) {
        for ((c, src), d) in candidates.iter().zip(sources).zip(decisions) {
            let Some(conflict) = d else { continue };
            self.transfers.push(
                &self.model.host.clone(),
                direction,
                src.to_string_lossy().into_owned(),
                dest.to_owned(),
                c.name.clone(),
                c.is_dir,
                conflict,
            );
        }
        self.pump(cx);
    }

    /// Starts what may run now (one per host and direction).
    fn pump(&mut self, cx: &mut Context<Self>) {
        for item in self.transfers.start_ready() {
            let Some(client) = self.client.clone() else {
                self.transfers
                    .finished(item.id, Err("not connected".into()), Instant::now());
                continue;
            };
            let (send, recv) = smol::channel::unbounded::<
                Result<divider_client::Progress, Result<String, String>>,
            >();
            let it = item.clone();
            let handle = crate::remote::runtime().spawn(async move {
                let progress = {
                    let send = send.clone();
                    move |p| {
                        let _ = send.try_send(Ok(p));
                    }
                };
                let done = match it.direction {
                    Direction::Up => client
                        .upload(
                            std::path::Path::new(&it.source),
                            &it.dest,
                            it.conflict,
                            progress,
                        )
                        .await
                        .map(|u| u.result.entry.path),
                    Direction::Down => {
                        let entry = client
                            .fs_stat(std::slice::from_ref(&it.source))
                            .await
                            .and_then(|mut v| {
                                v.pop().flatten().ok_or(divider_client::Error::Rpc(
                                    divider_client::RpcError::new(
                                        divider_client::code::FS_NOT_FOUND,
                                        format!("{} does not exist", it.source),
                                    ),
                                ))
                            });
                        match entry {
                            Ok(entry) => client
                                .download(
                                    &entry,
                                    std::path::Path::new(&it.dest),
                                    it.conflict,
                                    progress,
                                )
                                .await
                                .map(|d| {
                                    let mut note = d.path.to_string_lossy().into_owned();
                                    if !d.renamed.is_empty() {
                                        note.push_str(&format!(
                                            "\u{0}{} names changed for this computer",
                                            d.renamed.len()
                                        ));
                                    }
                                    if d.skipped_links > 0 {
                                        note.push_str(&format!(
                                            "\u{0}{} links skipped",
                                            d.skipped_links
                                        ));
                                    }
                                    note
                                }),
                            Err(e) => Err(e),
                        }
                    }
                };
                let _ = send.send(Err(done.map_err(|e| error_text(&e)))).await;
            });
            self.transfer_tasks.insert(item.id, handle);
            let id = item.id;
            let direction = item.direction;
            let name = item.name.clone();
            let dest = item.dest.clone();
            cx.spawn(async move |this, cx| {
                while let Ok(msg) = recv.recv().await {
                    let finished = msg.is_err();
                    let alive = this.update(cx, |view, cx| {
                        match msg {
                            Ok(p) => view.transfers.progress(id, p),
                            Err(result) => {
                                view.transfer_tasks.remove(&id);
                                let ok = result.is_ok();
                                if let Ok(note) = &result
                                    && direction == Direction::Down
                                {
                                    view.notify_download(&name, &dest, note, cx);
                                }
                                view.transfers
                                    .finished(id, result.map(|_| ()), Instant::now());
                                if ok && direction == Direction::Up {
                                    view.refresh(cx);
                                }
                                view.pump(cx);
                            }
                        }
                        cx.notify();
                    });
                    if alive.is_err() || finished {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn notify_download(&mut self, name: &str, dest: &str, note: &str, cx: &mut Context<Self>) {
        let mut parts = note.split('\u{0}');
        let path = PathBuf::from(parts.next().unwrap_or(dest));
        let mut message = format!("Downloaded {name} to {dest}");
        for extra in parts {
            message.push_str(&format!(" · {extra}"));
        }
        cx.defer(move |cx| {
            let Some(window) = cx.active_window() else {
                return;
            };
            let _ = window.update(cx, |_, window, cx| {
                let path = path.clone();
                window.push_notification(
                    Notification::new()
                        .message(message.clone())
                        .action(move |_, _, _| {
                            let path = path.clone();
                            Button::new("files-show-in-folder")
                                .label("Show in folder")
                                .on_click(move |_, _, cx| cx.reveal_path(&path))
                        }),
                    cx,
                );
            });
        });
    }

    fn cancel_transfer(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(h) = self.transfer_tasks.remove(&id) {
            h.abort();
        }
        self.transfers
            .finished(id, Err("cancelled".into()), Instant::now());
        self.transfers.dismiss(id);
        self.pump(cx);
    }

    /// "Download to…": a local folder from the OS picker, conflicts, queue.
    pub fn download_to(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let is_dir = self.model.entry(&path).is_some_and(Entry::is_dir);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Download here".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut dirs))) = picked.await else {
                return;
            };
            let Some(dir) = dirs.pop() else { return };
            let (name, _) = divider_client::local_name(model::name_of(&path));
            let exists = dir.join(&name).exists();
            let candidates = vec![Candidate {
                name,
                is_dir,
                exists,
            }];
            let _ = this.update_in(cx, |view, window, cx| {
                view.with_conflicts(
                    candidates,
                    dir.to_string_lossy().into_owned(),
                    vec![PathBuf::from(&path)],
                    Direction::Down,
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn pick_upload(
        &mut self,
        dir: String,
        folders: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.upload_paths(paths, dir.clone(), window, cx)
            });
        })
        .detach();
    }

    // ----- drag-out ------------------------------------------------------------------------

    /// Drag start: the copy downloads into a fresh temporary folder at once (not queued). A
    /// GPUI task watches it: the drag ended inside (folder removed) or the drop was refused
    /// while the copy was still arriving (`.late`, written by the vendored drag source) cancel
    /// it; a folder whose archive is over the limit is cancelled too; failures are notified.
    fn start_drag_out(&mut self, dragged: &DraggedEntry, cx: &mut App) {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let Some(client) = self.client.clone() else {
            return;
        };
        let e = dragged.entry.clone();
        if !e.is_dir() && e.size > drag_out::LIMIT {
            return;
        }
        let Ok(dir) = drag_out::prepare(&drag_out::base()) else {
            return;
        };
        let (name, _) = divider_client::local_name(&e.name);
        *dragged.copy.borrow_mut() = Some((dir.clone(), dir.join(&name)));
        let name_shown = e.name.clone();
        let over = Arc::new(AtomicBool::new(false));
        let download = crate::remote::runtime().spawn({
            let (dir, over) = (dir.clone(), over.clone());
            async move {
                let result = client
                    .download(&e, &dir, Conflict::Fail, move |p| {
                        if p.total.is_some_and(|t| t > drag_out::LIMIT) {
                            over.store(true, Ordering::Relaxed);
                        }
                    })
                    .await
                    .map(|_| ())
                    .map_err(|err| error_text(&err));
                drag_out::finish(&dir, result.as_ref().map(|_| ()).map_err(String::as_str));
                result.err()
            }
        });
        cx.spawn(async move |cx| {
            let message = loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if !dir.exists() {
                    download.abort();
                    break None;
                }
                if dir.join(drag_out::LATE).exists() {
                    download.abort();
                    let _ = std::fs::remove_dir_all(&dir);
                    break Some(drag_out::late(&name_shown));
                }
                if over.load(Ordering::Relaxed) {
                    download.abort();
                    let reason = format!("{name_shown} is larger than 256 MB");
                    let _ = std::fs::remove_dir_all(dir.join(&name));
                    drag_out::finish(&dir, Err(&reason));
                    break Some(format!("Drag-out of {name_shown} failed: {reason}"));
                }
                if download.is_finished() {
                    break match download.await {
                        Ok(Some(reason)) => {
                            Some(format!("Drag-out of {name_shown} failed: {reason}"))
                        }
                        _ => None,
                    };
                }
            };
            let Some(message) = message else {
                return;
            };
            cx.update(|cx| {
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, cx| {
                        window.push_notification(Notification::error(message), cx);
                    });
                }
            });
        })
        .detach();
    }

    // ----- rendering -------------------------------------------------------------------------

    fn context_menu(
        this: WeakEntity<ExplorerView>,
        entry: Option<Entry>,
        root: String,
        menu: gpui_kit::component::menu::PopupMenu,
    ) -> gpui_kit::component::menu::PopupMenu {
        let Some(e) = entry else { return menu };
        let path = e.path.clone();
        let dir_of = if e.is_dir() {
            path.clone()
        } else {
            model::parent_of(&path).unwrap_or(&root).to_owned()
        };
        let act = |label: &str, f: MenuAction| {
            let this = this.clone();
            PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
                let f = f.clone();
                let _ = this.update(cx, |view, cx| f(view, window, cx));
            })
        };
        let mut m = menu;
        if !e.is_dir() {
            let (p1, p2) = (path.clone(), path.clone());
            m = m
                .item(act(
                    "Open",
                    Rc::new(move |v, _, cx| v.open(&p1, None, OpenMode::Preview, cx)),
                ))
                .item(act(
                    "Open to the side",
                    Rc::new(move |v, _, cx| v.open(&p2, None, OpenMode::ToTheSide, cx)),
                ))
                .separator();
        }
        let (d1, d2, d3, d4) = (
            dir_of.clone(),
            dir_of.clone(),
            dir_of.clone(),
            dir_of.clone(),
        );
        m = m
            .item(act(
                "New file…",
                Rc::new(move |v, w, cx| v.new_entry(d1.clone(), CreateKind::File, w, cx)),
            ))
            .item(act(
                "New folder…",
                Rc::new(move |v, w, cx| v.new_entry(d2.clone(), CreateKind::Dir, w, cx)),
            ))
            .item(act(
                "Upload files…",
                Rc::new(move |v, w, cx| v.pick_upload(d3.clone(), false, w, cx)),
            ))
            .item(act(
                "Upload folder…",
                Rc::new(move |v, w, cx| v.pick_upload(d4.clone(), true, w, cx)),
            ))
            .separator();
        let p = path.clone();
        m = m.item(act(
            "Download to…",
            Rc::new(move |v, w, cx| v.download_to(p.clone(), w, cx)),
        ));
        if e.is_dir() {
            let p = path.clone();
            m = m.item(act(
                "Find in folder",
                Rc::new(move |v, w, cx| v.find_in_folder(&p, w, cx)),
            ));
        }
        let (p1, p2, p3, p4) = (path.clone(), path.clone(), path.clone(), path.clone());
        m = m
            .item(act(
                "Copy path",
                Rc::new(move |v, _, cx| v.copy_path(&p1, false, cx)),
            ))
            .item(act(
                "Copy relative path",
                Rc::new(move |v, _, cx| v.copy_path(&p2, true, cx)),
            ))
            .separator()
            .item(act(
                "Rename…",
                Rc::new(move |v, w, cx| v.rename(p3.clone(), w, cx)),
            ))
            .item(act(
                "Delete…",
                Rc::new(move |v, w, cx| v.confirm_delete(p4.clone(), w, cx)),
            ));
        if e.is_dir() {
            m = m
                .separator()
                .item(act("Refresh", Rc::new(|v, _, cx| v.refresh(cx))));
        }
        m
    }

    fn header(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |id: &'static str, label: String, mode: Mode, active: bool| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .when(active, |b| b.selected(true))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.mode = mode;
                    if mode == Mode::Search {
                        view.query.focus_handle(cx).focus(window, cx);
                    }
                    view.sync_changes(cx);
                    if mode == Mode::Changes {
                        view.focus_tree(window, cx);
                    }
                    cx.notify();
                }))
        };
        h_flex()
            .h(px(42.))
            .px(px(10.))
            .gap(px(4.))
            .items_center()
            .flex_none()
            .child(tab(
                "files-tab-files",
                "Files".into(),
                Mode::Files,
                self.mode == Mode::Files,
            ))
            .child(tab(
                "files-tab-search",
                "Search".into(),
                Mode::Search,
                self.mode == Mode::Search,
            ))
            .child(tab(
                "files-tab-problems",
                self.problems_label(cx),
                Mode::Problems,
                self.mode == Mode::Problems,
            ))
            .child(tab(
                "files-tab-changes",
                "Changes".into(),
                Mode::Changes,
                self.mode == Mode::Changes,
            ))
            .child(div().flex_1())
            .child(
                Button::new("files-refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .tooltip("Refresh (F5)")
                    .on_click(cx.listener(|view, _, _, cx| {
                        if view.mode == Mode::Changes {
                            view.refresh_changes(cx);
                        } else {
                            view.refresh(cx);
                        }
                    })),
            )
            .text_color(look.text)
    }

    fn root_line(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let host = crate::remote::host_label(&self.model.host);
        let root = self.root().unwrap_or_default();
        let name = model::name_of(&root).to_owned();
        let right: AnyElement = match &self.model.root {
            _ if !self.model.connected => div()
                .text_color(look.error)
                .child("Disconnected")
                .into_any_element(),
            Some(Root::Pinned { .. }) => Button::new("files-follow")
                .ghost()
                .xsmall()
                .label("Follow focused session")
                .on_click(cx.listener(|view, _, _, cx| {
                    view.model.follow(None);
                    view.reload_all(cx);
                }))
                .into_any_element(),
            _ if self.model.some_not_live() => div()
                .text_color(look.muted)
                .child("Some folders are not live")
                .into_any_element(),
            _ => div().into_any_element(),
        };
        h_flex()
            .id("files-root-line")
            .h(px(32.))
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .flex_none()
            .text_size(px(TEXT_SMALL))
            .child(div().text_color(look.muted).child(host))
            .child(div().text_color(look.muted).child("·"))
            .child(
                div()
                    .id("files-root-name")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .truncate()
                    .child(name)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(root.clone()).build(window, cx)
                    }),
            )
            .child(div().flex_1())
            .child(right)
            .when(self.move_target.as_deref() == self.root().as_deref(), |s| {
                s.border_1().border_color(look.text)
            })
            .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                view.drop_target = None;
                if let Some(root) = view.root() {
                    view.upload_paths(paths.paths().to_vec(), root, window, cx);
                }
            }))
            .on_drop(cx.listener(|view, d: &DraggedEntry, window, cx| {
                view.move_target = None;
                if let Some(root) = view.root() {
                    view.confirm_move(d.entry.path.clone(), root, window, cx);
                }
            }))
    }

    fn tree_view(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let model_entries: HashMap<String, Entry> = self
            .model
            .dirs
            .values()
            .flat_map(|d| d.entries.iter().map(|e| (e.path.clone(), e.clone())))
            .collect();
        let entries = Rc::new(model_entries);
        let nodes: HashMap<String, model::Node> = {
            fn walk(n: &[model::Node], out: &mut HashMap<String, model::Node>) {
                for x in n {
                    out.insert(x.id.clone(), x.clone());
                    walk(&x.children, out);
                }
            }
            let mut m = HashMap::new();
            walk(&self.model.nodes(), &mut m);
            m
        };
        let nodes = Rc::new(nodes);
        let lives: Rc<HashMap<String, bool>> = Rc::new(
            self.model
                .dirs
                .iter()
                .map(|(k, d)| (k.clone(), d.live))
                .collect(),
        );
        let root = self.root().unwrap_or_default();
        let floor = look.name_color(0.0);
        let (text, muted, ring) = (look.text, look.muted, look.text);
        let drop_target = self.drop_target.as_ref().map(|(d, _)| d.clone());
        let move_target = self.move_target.clone();
        let menu_entries = entries.clone();
        let menu_this = this.clone();
        let menu_root = root.clone();
        Tree::new(&self.tree, move |ix, entry: &TreeEntry, _selected, _, _| {
            let id = entry.item().id.to_string();
            let node = nodes.get(&id).cloned();
            let e = entries.get(&id).cloned();
            let depth = entry.depth();
            let label = entry.item().label.clone();
            let (kind, ignored, lossy) = node
                .as_ref()
                .map_or((NodeKind::Placeholder, false, false), |n| {
                    (n.kind.clone(), n.ignored, n.lossy)
                });
            let icon = match &kind {
                NodeKind::Folder { expanded: true } => Some(IconName::FolderOpen),
                NodeKind::Folder { expanded: false } => Some(IconName::Folder),
                NodeKind::Link { .. } => Some(IconName::ExternalLink),
                NodeKind::File | NodeKind::Other => Some(IconName::File),
                _ => None,
            };
            let color = match &kind {
                NodeKind::Placeholder => muted,
                _ if lossy => muted,
                _ if ignored => floor,
                _ => text,
            };
            let live = lives.get(&id).copied().unwrap_or(true);
            let tip = node
                .as_ref()
                .map(|n| model::describe(n, e.as_ref(), live))
                .unwrap_or_else(|| label.to_string());
            let is_dir = matches!(kind, NodeKind::Folder { .. });
            let target_here = drop_target.as_deref() == Some(id.as_str())
                || move_target.as_deref() == Some(id.as_str());
            let mut row = div()
                .id(ElementId::Name(format!("files-row-{id}").into()))
                .w_full()
                .h(px(28.))
                .pl(px(12. * depth as f32))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(TEXT_BODY))
                .text_color(color)
                .when(target_here, |s| s.border_1().border_color(ring))
                .children(icon.map(|i| Icon::new(i).small()))
                .child(div().truncate().child(label.clone()))
                .tooltip({
                    let tip: SharedString = tip.clone().into();
                    move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    }
                });
            if let NodeKind::More { dir, shown } = &kind {
                let (this, dir, shown) = (this.clone(), dir.clone(), *shown);
                row = row.cursor_pointer().on_click(move |_, _, cx| {
                    let _ = this.update(cx, |view, cx| view.list(&dir, shown, cx));
                });
            } else if let Some(e) = e.clone().filter(|e| !e.lossy) {
                let this_click = this.clone();
                let path = e.path.clone();
                row = row.on_click(move |ev, window, cx| {
                    if ev.click_count() >= 1 && !is_dir {
                        let mode = if window.modifiers().control {
                            OpenMode::ToTheSide
                        } else if ev.click_count() >= 2 {
                            OpenMode::Pinned
                        } else {
                            OpenMode::Preview
                        };
                        let _ = this_click.update(cx, |view, cx| view.open(&path, None, mode, cx));
                    }
                });
                let dragged = DraggedEntry {
                    entry: e.clone(),
                    copy: Rc::default(),
                };
                let this_drag = this.clone();
                row = row
                    .on_drag(dragged, move |d: &DraggedEntry, _, _, cx| {
                        let _ = this_drag.update(cx, |view, cx| view.start_drag_out(d, cx));
                        let label: SharedString = d.entry.name.clone().into();
                        cx.new(|_| DragLabel(label))
                    })
                    .external_drag_payload(|d: &DraggedEntry, window, cx| {
                        if let Some(refusal) = (!d.entry.is_dir())
                            .then(|| drag_out::over_limit(&d.entry.name, d.entry.size))
                            .flatten()
                        {
                            window.push_notification(Notification::warning(refusal), cx);
                            return None;
                        }
                        let (dir, path) = d.copy.borrow().clone()?;
                        // Windows waits for the copy in the drag source (vendored patch);
                        // elsewhere only complete copies are offered.
                        if !cfg!(windows) && drag_out::ready(&dir) != drag_out::Ready::Complete {
                            return None;
                        }
                        Some(ExternalDragPayload::Files(FileDragPaths::new([(
                            path,
                            d.entry.is_dir(),
                        )])))
                    });
                let drop_dir = if is_dir {
                    e.path.clone()
                } else {
                    model::parent_of(&e.path).unwrap_or(&root).to_owned()
                };
                let (this_ext, this_move, dir_ext, dir_move) = (
                    this.clone(),
                    this.clone(),
                    drop_dir.clone(),
                    drop_dir.clone(),
                );
                let (this_hover, dir_hover) = (this.clone(), drop_dir.clone());
                row = row
                    .on_drag_move::<ExternalPaths>(move |ev, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let n = ev.drag(cx).paths().len();
                        let _ = this_hover.update(cx, |view, cx| {
                            let next = Some((dir_hover.clone(), n));
                            if view.drop_target != next {
                                view.drop_target = next;
                                cx.notify();
                            }
                        });
                    })
                    .on_drop(move |paths: &ExternalPaths, window, cx| {
                        let _ = this_ext.update(cx, |view, cx| {
                            view.drop_target = None;
                            view.upload_paths(paths.paths().to_vec(), dir_ext.clone(), window, cx);
                        });
                    })
                    .on_drop(move |d: &DraggedEntry, window, cx| {
                        let _ = this_move.update(cx, |view, cx| {
                            view.move_target = None;
                            // A drag that ends inside drops its copy.
                            if let Some((dir, _)) = d.copy.borrow_mut().take() {
                                let _ = std::fs::remove_dir_all(dir);
                            }
                            view.confirm_move(d.entry.path.clone(), dir_move.clone(), window, cx);
                        });
                    });
            }
            let _ = ix;
            ListItem::new(ElementId::Name(format!("files-item-{id}").into()))
                .accessibility_label(tip)
                .child(row)
        })
        .context_menu(move |_, entry, menu, _, _| {
            let id = entry.item().id.to_string();
            Self::context_menu(
                menu_this.clone(),
                menu_entries.get(&id).cloned(),
                menu_root.clone(),
                menu,
            )
        })
    }

    fn search_view(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = |id: &'static str,
                      label: &'static str,
                      tip: &'static str,
                      on: bool,
                      f: fn(&mut ExplorerView)| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .when(on, |b| b.selected(true))
                .tooltip(tip)
                .on_click(cx.listener(move |view, _, _, cx| {
                    f(view);
                    view.search_edited(cx);
                }))
        };
        let line = self.search.line();
        let results: Vec<AnyElement> = self
            .search
            .results
            .iter()
            .map(|f| {
                let collapsed = self.search.collapsed.contains(&f.path);
                let file = f.path.clone();
                let header = h_flex()
                    .id(ElementId::Name(format!("files-hit-{}", f.path).into()))
                    .gap(px(6.))
                    .px(px(10.))
                    .h(px(26.))
                    .items_center()
                    .text_size(px(TEXT_BODY))
                    .cursor_pointer()
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .xsmall(),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(model::name_of(&f.file).to_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(look.muted)
                            .child(model::parent_of(&f.file).unwrap_or("").to_owned()),
                    )
                    .child(
                        div()
                            .text_color(look.muted)
                            .child(f.matches.len().to_string()),
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !view.search.collapsed.remove(&file) {
                            view.search.collapsed.insert(file.clone());
                        }
                        cx.notify();
                    }));
                let rows: Vec<AnyElement> = if collapsed {
                    Vec::new()
                } else {
                    f.matches
                        .iter()
                        .map(|m| {
                            let (path, line_no) = (f.path.clone(), m.line);
                            let mut segs: Vec<AnyElement> = Vec::new();
                            let mut at = 0usize;
                            for [a, b] in &m.ranges {
                                let (a, b) = (*a as usize, *b as usize);
                                if a < at
                                    || b > m.text.len()
                                    || !m.text.is_char_boundary(a)
                                    || !m.text.is_char_boundary(b)
                                {
                                    continue;
                                }
                                segs.push(div().child(m.text[at..a].to_owned()).into_any_element());
                                segs.push(
                                    div()
                                        .text_color(look.text)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(m.text[a..b].to_owned())
                                        .into_any_element(),
                                );
                                at = b;
                            }
                            segs.push(div().child(m.text[at..].to_owned()).into_any_element());
                            h_flex()
                                .id(ElementId::Name(
                                    format!("files-hit-{}-{}", f.path, m.line).into(),
                                ))
                                .gap(px(8.))
                                .pl(px(28.))
                                .h(px(22.))
                                .items_center()
                                .text_size(px(TEXT_SMALL))
                                .font_family(MONO_FAMILY)
                                .text_color(look.muted)
                                .cursor_pointer()
                                .child(div().w(px(36.)).flex_none().child(m.line.to_string()))
                                .child(h_flex().flex_1().min_w_0().overflow_hidden().children(segs))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.open(&path, Some(line_no), OpenMode::Preview, cx);
                                }))
                                .into_any_element()
                        })
                        .chain(f.more.then(|| {
                            div()
                                .pl(px(28.))
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child("more matches in this file")
                                .into_any_element()
                        }))
                        .collect()
                };
                v_flex().child(header).children(rows).into_any_element()
            })
            .collect();
        v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(6.))
            .child(
                v_flex()
                    .px(px(10.))
                    .gap(px(6.))
                    .child(Input::new(&self.query).small())
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .child(toggle("files-case", "Aa", "Match case", self.case, |v| {
                                v.case = !v.case
                            }))
                            .child(toggle(
                                "files-word",
                                "ab",
                                "Match whole word",
                                self.word,
                                |v| v.word = !v.word,
                            ))
                            .child(toggle(
                                "files-regex",
                                ".*",
                                "Use regular expression",
                                self.regex,
                                |v| v.regex = !v.regex,
                            )),
                    )
                    .child(Input::new(&self.include).small())
                    .child(
                        Checkbox::new("files-ignored")
                            .label("Include ignored files")
                            .checked(self.with_ignored)
                            .on_click(cx.listener(|view, on: &bool, _, cx| {
                                view.with_ignored = *on;
                                view.search_edited(cx);
                            })),
                    ),
            )
            .children(line.map(|(text, error)| {
                div()
                    .px(px(10.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(if error { look.error } else { look.muted })
                    .child(text)
            }))
            .child(
                v_flex()
                    .id("files-results")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(results),
            )
    }
}

/// A row of the Problems list.
enum ProblemRow {
    File {
        path: String,
        count: usize,
        collapsed: bool,
    },
    Problem(Problem),
}

impl ExplorerView {
    // ----- problems (spec 016) --------------------------------------------------------------

    /// Shows the Problems view (Ctrl+Shift+M); toggles back to Files when it already shows.
    pub fn toggle_problems(&mut self, cx: &mut Context<Self>) -> bool {
        self.mode = if self.mode == Mode::Problems {
            Mode::Files
        } else {
            Mode::Problems
        };
        self.sync_changes(cx);
        cx.notify();
        self.mode == Mode::Problems
    }

    /// The window's editors (for Problems); the view follows their changes.
    pub fn set_registry(&mut self, registry: Entity<EditorRegistry>, cx: &mut Context<Self>) {
        self._subscriptions
            .push(cx.observe(&registry, |_, _, cx| cx.notify()));
        self.registry = Some(registry);
    }

    fn hub(&self, cx: &App) -> Option<Entity<crate::ui::editor_lsp::LspHub>> {
        self.registry
            .as_ref()?
            .read(cx)
            .hub_of(&self.model.host)
            .cloned()
    }

    /// "Problems 12".
    fn problems_label(&self, cx: &App) -> String {
        let n = self.hub(cx).map_or(0, |h| h.read(cx).problems.listed());
        if n == 0 {
            "Problems".into()
        } else {
            format!("Problems {n}")
        }
    }

    fn open_problem(&mut self, p: &Problem, cx: &mut Context<Self>) {
        let (Some(registry), Some(hub)) = (self.registry.clone(), self.hub(cx)) else {
            return;
        };
        let enc = hub.read(cx).encoding_for(&p.path);
        let request = OpenRequest {
            host: self.model.host.clone(),
            path: p.path.clone(),
            client: self.client.clone(),
            goto: Some(Goto {
                start: p.start,
                end: Some(p.end),
                enc,
            }),
            mode: OpenMode::Preview,
            origin: None,
        };
        registry.update(cx, |r, cx| r.open(request, cx));
    }

    /// The Problems rows (each file, then its problems unless collapsed) and
    /// the number of problems before the row cap.
    fn problem_rows(&self, m: &crate::editor::problems::ProblemsModel) -> (Vec<ProblemRow>, usize) {
        let (groups, total) = m.groups();
        let mut rows: Vec<ProblemRow> = Vec::new();
        for g in groups {
            let collapsed = self.problems_collapsed.contains(g.path);
            rows.push(ProblemRow::File {
                path: g.path.to_owned(),
                count: g.problems.len(),
                collapsed,
            });
            if !collapsed {
                rows.extend(
                    g.problems
                        .into_iter()
                        .map(|p| ProblemRow::Problem(p.clone())),
                );
            }
        }
        (rows, total)
    }

    /// Up/Down in the Problems view.
    fn step_problem(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.mode != Mode::Problems {
            cx.propagate();
            return;
        }
        let Some(hub) = self.hub(cx) else { return };
        let n = self.problem_rows(&hub.read(cx).problems).0.len();
        if n == 0 {
            return;
        }
        let i = match self.problems_selected {
            Some(i) if down => (i + 1).min(n - 1),
            Some(i) => i.saturating_sub(1).min(n - 1),
            None => 0,
        };
        self.problems_selected = Some(i);
        self.problems_scroll
            .scroll_to_item(i, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Enter or a click on Problems row `i`: a file row folds or unfolds, a
    /// problem opens at its place.
    fn activate_problem_row(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(hub) = self.hub(cx) else { return };
        let row = self
            .problem_rows(&hub.read(cx).problems)
            .0
            .into_iter()
            .nth(i);
        self.problems_selected = Some(i);
        match row {
            Some(ProblemRow::File { path, .. }) => {
                if !self.problems_collapsed.remove(&path) {
                    self.problems_collapsed.insert(path);
                }
            }
            Some(ProblemRow::Problem(p)) => self.open_problem(&p, cx),
            None => {}
        }
        cx.notify();
    }

    fn problems_view(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.hub(cx);
        let host = crate::remote::host_label(&self.model.host);
        let (counts, filters, rows, total, notes, any_server) = match &hub {
            Some(h) => {
                let m = &h.read(cx).problems;
                let (rows, total) = self.problem_rows(m);
                let shown = rows
                    .iter()
                    .filter(|r| matches!(r, ProblemRow::Problem(_)))
                    .count();
                (
                    m.counts(),
                    m.filters,
                    rows,
                    total.max(shown),
                    m.truncation_notes(),
                    h.read(cx).has_servers() || m.has_servers(),
                )
            }
            None => (
                (0, 0, 0),
                crate::editor::problems::Filters::default(),
                Vec::new(),
                0,
                Vec::new(),
                false,
            ),
        };
        let toggle = |id: &'static str, sev: Severity, n: usize, on: bool, word: &'static str| {
            let hub = hub.clone();
            Button::new(id)
                .ghost()
                .xsmall()
                .child(
                    h_flex()
                        .gap(px(4.))
                        .items_center()
                        .child(severity_mark(sev, look))
                        .child(n.to_string()),
                )
                .when(on, |b| b.selected(true))
                .tooltip(format!("{word}: {n}"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(h) = &hub {
                        h.update(cx, |h, cx| {
                            let f = &mut h.problems.filters;
                            match sev {
                                Severity::Error => f.errors = !f.errors,
                                Severity::Warning => f.warnings = !f.warnings,
                                _ => f.info = !f.info,
                            }
                            cx.notify();
                        });
                    }
                    cx.notify();
                }))
        };
        let shown = rows
            .iter()
            .filter(|r| matches!(r, ProblemRow::Problem(_)))
            .count();
        let mut lines: Vec<String> = notes;
        if total > shown && shown >= crate::editor::problems::ROWS_MAX {
            lines.insert(0, format!("Showing the first 10,000 of {total} problems"));
        }
        let empty = rows.is_empty().then(|| {
            div()
                .px(px(10.))
                .py(px(6.))
                .text_size(px(TEXT_SMALL))
                .text_color(look.muted)
                .child(if any_server {
                    "No problems".to_owned()
                } else {
                    format!("No language servers running on {host}")
                })
        });
        let rows = Rc::new(rows);
        let list = {
            let rows = rows.clone();
            uniform_list(
                "problems-list",
                rows.len(),
                cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                    let look = Look::get(cx).clone();
                    range
                        .map(|i| view.problem_row(i, &rows[i], &look, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.problems_scroll)
            .flex_1()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(4.))
            .child(
                h_flex()
                    .px(px(10.))
                    .gap(px(4.))
                    .child(toggle(
                        "problems-errors",
                        Severity::Error,
                        counts.0,
                        filters.errors,
                        "Errors",
                    ))
                    .child(toggle(
                        "problems-warnings",
                        Severity::Warning,
                        counts.1,
                        filters.warnings,
                        "Warnings",
                    ))
                    .child(toggle(
                        "problems-info",
                        Severity::Info,
                        counts.2,
                        filters.info,
                        "Info",
                    )),
            )
            .children(lines.into_iter().map(|l| {
                div()
                    .px(px(10.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child(l)
            }))
            .children(empty)
            .child(list)
    }

    fn problem_row(
        &self,
        i: usize,
        row: &ProblemRow,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.problems_selected == Some(i);
        match row {
            ProblemRow::File {
                path,
                count,
                collapsed,
            } => h_flex()
                .id(("problem-file", i))
                .h(px(28.))
                .px(px(10.))
                .gap(px(6.))
                .items_center()
                .text_size(px(TEXT_BODY))
                .cursor_pointer()
                .hover(|s| s.bg(look.hover))
                .when(selected, |s| s.bg(look.hover))
                .child(
                    Icon::new(if *collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .xsmall(),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(model::name_of(path).to_owned()),
                )
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(look.muted)
                        .child(model::parent_of(path).unwrap_or("").to_owned()),
                )
                .child(div().text_color(look.muted).child(count.to_string()))
                .on_click(cx.listener(move |view, _, window, cx| {
                    window.focus(&view.focus, cx);
                    view.activate_problem_row(i, cx);
                }))
                .into_any_element(),
            ProblemRow::Problem(p) => {
                let tip = format!("{}: {}", p.severity.word(), p.message);
                h_flex()
                    .id(("problem", i))
                    .h(px(28.))
                    .pl(px(28.))
                    .pr(px(10.))
                    .gap(px(6.))
                    .items_center()
                    .text_size(px(TEXT_SMALL))
                    .cursor_pointer()
                    .hover(|s| s.bg(look.hover))
                    .when(selected, |s| s.bg(look.hover))
                    .child(severity_mark(p.severity, look))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(p.message.lines().next().unwrap_or("").to_owned()),
                    )
                    .children(
                        p.origin()
                            .map(|o| div().flex_none().text_color(look.muted).child(o)),
                    )
                    .child(div().flex_none().text_color(look.muted).child(p.place()))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |view, _, window, cx| {
                        window.focus(&view.focus, cx);
                        view.activate_problem_row(i, cx);
                    }))
                    .into_any_element()
            }
        }
    }

    fn footer(&self, look: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.transfers.items.is_empty() {
            return None;
        }
        let running = self.transfers.running();
        let header = h_flex()
            .id("files-transfers")
            .h(px(28.))
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .text_size(px(TEXT_SMALL))
            .text_color(look.muted)
            .cursor_pointer()
            .child(
                Icon::new(if self.transfers_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .xsmall(),
            )
            .child(format!("Transfers · {running} running"))
            .on_click(cx.listener(|view, _, _, cx| {
                view.transfers_open = !view.transfers_open;
                cx.notify();
            }));
        let rows: Vec<AnyElement> =
            if self.transfers_open {
                self.transfers
                    .items
                    .iter()
                    .map(|i| {
                        let id = i.id;
                        let verb = match i.direction {
                            Direction::Up => "upload",
                            Direction::Down => "download",
                        };
                        let failed = matches!(i.state, TxState::Failed(_));
                        let value = i
                            .progress
                            .total
                            .filter(|t| *t > 0)
                            .map_or(0., |t| i.progress.done as f32 / t as f32 * 100.);
                        v_flex()
                            .px(px(12.))
                            .py(px(4.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .text_size(px(TEXT_BODY))
                                    .child(
                                        Icon::new(match i.direction {
                                            Direction::Up => IconName::ArrowUp,
                                            Direction::Down => IconName::ArrowDown,
                                        })
                                        .xsmall(),
                                    )
                                    .child(div().flex_1().truncate().child(i.name.clone()))
                                    .when(!failed && !matches!(i.state, TxState::Done(_)), |s| {
                                        s.child(
                                            Button::new(ElementId::Name(
                                                format!("files-cancel-{id}").into(),
                                            ))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Close)
                                            .tooltip(format!("Cancel {verb} of {}", i.name))
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.cancel_transfer(id, cx)
                                            })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(if failed { look.error } else { look.muted })
                                    .child(tx::phrase(i, None)),
                            )
                            .when(matches!(i.state, TxState::Running), |s| {
                                s.child(
                                    ProgressBar::new(ElementId::Name(
                                        format!("files-progress-{id}").into(),
                                    ))
                                    .value(value),
                                )
                            })
                            .when(failed, |s| {
                                s.child(
                                    h_flex()
                                        .gap(px(4.))
                                        .child(
                                            Button::new(ElementId::Name(
                                                format!("files-retry-{id}").into(),
                                            ))
                                            .xsmall()
                                            .label("Retry")
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.transfers.retry(id);
                                                view.pump(cx);
                                            })),
                                        )
                                        .child(
                                            Button::new(ElementId::Name(
                                                format!("files-dismiss-{id}").into(),
                                            ))
                                            .xsmall()
                                            .ghost()
                                            .label("Dismiss")
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.transfers.dismiss(id);
                                                cx.notify();
                                            })),
                                        ),
                                )
                            })
                            .into_any_element()
                    })
                    .collect()
            } else {
                Vec::new()
            };
        Some(
            v_flex()
                .flex_none()
                .border_t_1()
                .border_color(look.divider)
                .child(header)
                .child(
                    v_flex()
                        .id("files-transfer-rows")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

pub(crate) fn find_item(items: &[TreeItem], id: &str) -> Option<TreeItem> {
    for i in items {
        if i.id.as_ref() == id {
            return Some(i.clone());
        }
        if let Some(found) = find_item(&i.children, id) {
            return Some(found);
        }
    }
    None
}

impl Render for ExplorerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let body: AnyElement = if self.model.unsupported {
            div()
                .flex_1()
                .p(px(16.))
                .text_size(px(TEXT_SMALL))
                .text_color(look.muted)
                .child(older_host(&crate::remote::host_label(&self.model.host)))
                .into_any_element()
        } else if self.mode == Mode::Search {
            self.search_view(&look, cx).into_any_element()
        } else if self.mode == Mode::Problems {
            self.problems_view(&look, cx).into_any_element()
        } else if self.mode == Mode::Changes {
            self.changes_view.clone().into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(self.root_line(&look, cx))
                .child(
                    div()
                        .id("files-tree")
                        .flex_1()
                        .min_h_0()
                        .child(self.tree_view(&look, cx))
                        .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                            view.drop_target = None;
                            if let Some(root) = view.root() {
                                view.upload_paths(paths.paths().to_vec(), root, window, cx);
                            }
                        })),
                )
                .children(self.drop_target.as_ref().map(|(dir, n)| {
                    div()
                        .mx(px(10.))
                        .mb(px(6.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(crate::ui::theme::RADIUS_LG))
                        .bg(look.fill(Surface::Overlay))
                        .text_size(px(TEXT_BODY))
                        .child(format!(
                            "Upload {n} items to {} on {}",
                            model::name_of(dir),
                            crate::remote::host_label(&self.model.host)
                        ))
                }))
                .into_any_element()
        };
        let _ = window;
        look.card(Surface::Sidebar)
            .id("explorer-card")
            .key_context("Explorer")
            .track_focus(&self.focus)
            .w(px(self.width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_action(cx.listener(|view, _: &SelectDown, _, cx| view.step_problem(true, cx)))
            .on_action(cx.listener(|view, _: &SelectUp, _, cx| view.step_problem(false, cx)))
            .capture_action(cx.listener(|view, a: &Confirm, window, cx| {
                if view.mode == Mode::Changes {
                    // A file row opens its diff; other rows expand / collapse in the tree.
                    let secondary = a.secondary;
                    if view
                        .changes_view
                        .update(cx, |c, cx| c.activate(secondary, cx))
                    {
                        cx.stop_propagation();
                    }
                    return;
                }
                if view.mode == Mode::Problems {
                    if let Some(i) = view.problems_selected {
                        view.activate_problem_row(i, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                // Enter opens a file (the tree only toggles folders).
                if let Some(p) = view.selected_path(cx)
                    && view.model.entry(&p).is_some_and(|e| !e.is_dir())
                {
                    let mode = if a.secondary {
                        OpenMode::ToTheSide
                    } else {
                        OpenMode::Preview
                    };
                    view.activate(&p, mode, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|view, _: &RefreshFiles, _, cx| {
                if view.mode == Mode::Changes {
                    view.refresh_changes(cx);
                } else {
                    view.refresh(cx);
                }
            }))
            .on_action(cx.listener(|view, _: &RenameEntry, window, cx| {
                if let Some(p) = view.selected_path(cx) {
                    view.rename(p, window, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &DeleteEntry, window, cx| {
                if let Some(p) = view.selected_path(cx) {
                    view.confirm_delete(p, window, cx);
                }
            }))
            .on_action(cx.listener(|view, _: &OpenToSide, window, cx| {
                if view.mode == Mode::Changes {
                    view.changes_view.update(cx, |c, cx| c.activate(true, cx));
                } else if let Some(p) = view.selected_path(cx) {
                    view.activate(&p, OpenMode::ToTheSide, window, cx);
                }
            }))
            .on_drag_move::<ExternalPaths>(cx.listener(
                |view, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
                    if !ev.bounds.contains(&ev.event.position) && view.drop_target.is_some() {
                        view.drop_target = None;
                        cx.notify();
                    }
                },
            ))
            .child(self.header(&look, cx))
            .child(body)
            .children(self.footer(&look, cx))
    }
}

// ----- quick open ------------------------------------------------------------------------

struct QuickState {
    model: QuickModel,
    client: Client,
    recent: Vec<String>,
}

/// Opens quick open over the explorer's root.
pub fn open_quick(explorer: Entity<ExplorerView>, window: &mut Window, cx: &mut App) {
    let (client, root, host, recent) = {
        let e = explorer.read(cx);
        let root = e.root();
        let recent = root
            .as_deref()
            .map(|r| e.recent.under(r).into_iter().map(str::to_owned).collect())
            .unwrap_or_default();
        (e.client(), root, e.host().to_owned(), recent)
    };
    let (Some(client), Some(root)) = (client, root) else {
        window.push_notification(Notification::info("Open a session or a folder first"), cx);
        return;
    };
    if !client.has_files() {
        window.push_notification(
            Notification::info(older_host(&crate::remote::host_label(&host))),
            cx,
        );
        return;
    }
    let quick = cx.new(|_| QuickState {
        model: QuickModel::new(root.clone()),
        client,
        recent,
    });
    let state = cx.new(|cx| CommandState::new(window, cx));
    let ask = {
        let quick = quick.downgrade();
        Rc::new(move |cx: &mut App| {
            let Some(q) = quick.upgrade() else { return };
            let (seq, text, client, root) = q.update(cx, |q, _| {
                let (seq, text) = q.model.request();
                (seq, text, q.client.clone(), q.model.root.clone())
            });
            let rx = run(async move {
                client
                    .fs_find(&root, &text, crate::files::quick_open::LIMIT)
                    .await
            });
            let quick = q.downgrade();
            cx.spawn(async move |cx| {
                if let Ok(Ok(r)) = rx.await {
                    let _ = quick.update(cx, |q, cx| {
                        q.model.answer(seq, r, Instant::now());
                        cx.notify();
                    });
                }
            })
            .detach();
        })
    };
    ask(cx);
    // While indexing, the query repeats every 250 ms.
    {
        let (quick, ask) = (quick.downgrade(), ask.clone());
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let Some(q) = quick.upgrade() else { break };
                let due = cx.update(|cx| q.read(cx).model.due(Instant::now()));
                if due {
                    cx.update(|cx| ask(cx));
                }
            }
        })
        .detach();
    }
    let root_name = model::name_of(&root).to_owned();
    let label = crate::remote::host_label(&host);
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            state.update(cx, |s, cx| s.focus(window, cx));
        }
        let look = Look::get(cx).clone();
        let q = quick.read(cx);
        let paths: Vec<(String, Vec<u32>, String)> = if q.model.query.trim().is_empty() {
            q.recent
                .iter()
                .map(|p| {
                    let rel = p
                        .strip_prefix(&q.model.root)
                        .unwrap_or(p)
                        .trim_start_matches(['/', '\\'])
                        .to_owned();
                    (rel, Vec::new(), p.clone())
                })
                .collect()
        } else {
            q.model
                .result
                .items
                .iter()
                .map(|i| (i.rel.clone(), i.positions.clone(), i.path.clone()))
                .collect()
        };
        let note = q.model.note();
        let indexed = q.model.result.indexed;
        let empty_hint = format!("Type to find among {indexed} files");
        let items = paths.iter().map(|(rel, pos, _)| {
            let (rel, pos, look) = (rel.clone(), pos.clone(), look.clone());
            CommandItem::new()
                .label(rel.clone())
                .child(move |_, _| quick_row(&rel, &pos, &look))
        });
        let targets: Rc<Vec<String>> = Rc::new(paths.iter().map(|(_, _, p)| p.clone()).collect());
        let (quick_q, quick_c, ask) = (quick.downgrade(), quick.downgrade(), ask.clone());
        let explorer_c = explorer.downgrade();
        let hint = look.muted;
        overlay_dialog(dialog, cx)
            .w(px(600.))
            .p_0()
            .close_button(false)
            .child(
                Command::new(&state)
                    .placeholder(format!("Go to file in {root_name} on {label}…"))
                    .bordered(false)
                    .filterable(false)
                    .max_h(px(420.))
                    .items(items)
                    .empty(move |_, _, _| {
                        div()
                            .px(px(16.))
                            .py(px(10.))
                            .text_color(hint)
                            .child(empty_hint.clone())
                    })
                    .on_query(move |query, _, cx| {
                        if let Some(q) = quick_q.upgrade() {
                            q.update(cx, |q, _| q.model.query = query.to_owned());
                            ask(cx);
                        }
                    })
                    .on_confirm(move |path, window, cx| {
                        let side = window.modifiers().control || window.modifiers().platform;
                        window.close_dialog(cx);
                        let Some(target) = targets.get(path.row).cloned() else {
                            return;
                        };
                        let line = quick_c
                            .upgrade()
                            .and_then(|q| split_line(&q.read(cx).model.query).1);
                        let mode = if side {
                            OpenMode::ToTheSide
                        } else {
                            OpenMode::Preview
                        };
                        let _ = explorer_c.update(cx, |e, cx| e.open(&target, line, mode, cx));
                    })
                    .on_cancel(|window, cx| window.close_dialog(cx))
                    .footer(move |_, _, _| {
                        div()
                            .px(px(16.))
                            .py(px(10.))
                            .text_size(px(TEXT_SMALL))
                            .text_color(hint)
                            .child(match &note {
                                Some(n) => format!(
                                    "{n} · ↑↓ select · ↵ open · Ctrl ↵ to the side · Esc close"
                                ),
                                None => {
                                    "↑↓ select · ↵ open · Ctrl ↵ to the side · Esc close".to_owned()
                                }
                            })
                    }),
            )
    });
}

/// A quick-open row: file name, then its folder; matched characters by weight.
pub(crate) fn quick_row(rel: &str, positions: &[u32], look: &Look) -> impl IntoElement + use<> {
    let split = rel.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let chars: Vec<char> = rel.chars().collect();
    let split_chars = rel[..split].chars().count();
    let part = |from: usize, to: usize, base: Hsla| {
        h_flex().children((from..to).map(|i| {
            let hit = positions.contains(&(i as u32));
            div()
                .when(hit, |d| {
                    d.font_weight(FontWeight::SEMIBOLD).text_color(look.text)
                })
                .when(!hit, |d| d.text_color(base))
                .child(chars[i].to_string())
        }))
    };
    v_flex()
        .px(px(4.))
        .py(px(4.))
        .gap(px(2.))
        .child(part(split_chars, chars.len(), look.text).text_size(px(TEXT_BODY)))
        .child(part(0, split_chars, look.muted).text_size(px(TEXT_SMALL)))
}
