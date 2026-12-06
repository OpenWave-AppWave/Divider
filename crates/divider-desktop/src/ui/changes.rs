//! Agent changes in the window (spec 017 contracts/desktop.md): the explorer card's Changes
//! mode (root line, a gpui-kit `Tree` of groups, files and the turn timeline, context menu)
//! and the diff card (gpui-kit `Diff`, Unified/Split, hunk revert markers, F7 / Shift+F7,
//! Alt+R, the revert confirmation with Undo). The rules live in `crate::changes` (tested
//! without GPUI); this module draws them and runs the client calls on the client runtime.

use std::collections::HashMap;
use std::rc::Rc;

use divider_client::changes::{DiffHeader, Scope};
use divider_client::{Client, code};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffChangeIndicator, DiffFile, DiffGutterMarker, DiffHoverHighlight, DiffHunkSeparator,
    DiffLinePosition, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::dock::{Panel, PanelEvent, PanelId, TabGroup};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tree::{Tree, TreeEntry, TreeEvent, TreeItem, TreeState};
use gpui_kit::component::{
    Disableable as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::changes::diff_card::{self as rules, DiffTarget, HunkSpan, LineSide, Revert, View};
use crate::changes::model::{
    self as model, ChangesModel, Failure, Node, NodeKind, Request, State, failure,
};
use crate::glass::Surface;
use crate::roster::Mark;
use crate::settings::{DiffMode as ModeSetting, Settings};
use crate::ui::dock_chrome::{self, Slot};
use crate::ui::files::run;
use crate::ui::marks::{status_mark, sweep_at};
use crate::ui::theme::{
    GAP, Look, MONO_FAMILY, MONO_SIZE, TEXT_BODY, TEXT_LABEL, TEXT_SMALL, overlay_dialog,
};

gpui_kit::actions!(
    divider_changes,
    [
        /// Show the explorer card in Changes mode.
        ShowChanges,
        /// Next change in the diff card.
        NextChange,
        /// Previous change in the diff card.
        PreviousChange,
        /// Revert the current change (confirmation).
        RevertChange,
    ]
);

/// Key bindings (`crate::keys`): Ctrl+Shift+G everywhere, the diff card's keys in its context.
#[must_use]
pub fn key_bindings() -> Vec<KeyBinding> {
    use crate::keys;
    let ctx = Some(keys::DIFF_CONTEXT);
    vec![
        KeyBinding::new(keys::CHANGES, ShowChanges, None),
        KeyBinding::new(keys::NEXT_CHANGE, NextChange, ctx),
        KeyBinding::new(keys::PREVIOUS_CHANGE, PreviousChange, ctx),
        KeyBinding::new(keys::REVERT_CHANGE, RevertChange, ctx),
    ]
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn error_text(e: &divider_client::Error) -> String {
    match e {
        divider_client::Error::Rpc(r) => r.message.clone(),
        e => e.to_string(),
    }
}

fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

/// `changes.changed` of a client as a GPUI-side channel (a lagged receiver re-reads all).
fn events(client: &Client) -> smol::channel::Receiver<divider_client::changes::ChangesChanged> {
    let mut rx = client.changes_events();
    let (send, recv) = smol::channel::unbounded();
    crate::remote::runtime().spawn(async move {
        loop {
            let c = match rx.recv().await {
                Ok(c) => c,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    divider_client::changes::ChangesChanged {
                        root: String::new(),
                        list: true,
                        turns: true,
                    }
                }
                Err(_) => return,
            };
            if send.send(c).await.is_err() {
                return;
            }
        }
    });
    recv
}

// ----- Changes mode ----------------------------------------------------------------------------

/// What the Changes mode asks the explorer for.
#[derive(Clone)]
pub enum ChangesEvent {
    OpenDiff {
        target: DiffTarget,
        to_side: bool,
    },
    /// Open the file at `abs` in the editor.
    OpenFile {
        abs: String,
    },
}

pub struct ChangesView {
    model: ChangesModel,
    client: Option<Client>,
    tree: Entity<TreeState>,
    /// Rows by id, for drawing and menus.
    rows: Rc<HashMap<String, Node>>,
    /// The mode is on screen (watching).
    active: bool,
    watched: Option<String>,
    listener: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChangesEvent> for ChangesView {}

impl ChangesView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let subscriptions =
            vec![
                cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| match event {
                    TreeEvent::Expanded(id) => {
                        if let Some(r) = this.model.expand(id) {
                            this.request(r, cx);
                        }
                        this.rebuild(cx);
                    }
                    TreeEvent::Collapsed(id) => {
                        this.model.collapse(id);
                        this.rebuild(cx);
                    }
                }),
            ];
        Self {
            model: ChangesModel::new(""),
            client: None,
            tree,
            rows: Rc::default(),
            active: false,
            watched: None,
            listener: None,
            _subscriptions: subscriptions,
        }
    }

    /// The list (keyboard focus goes there).
    pub fn tree(&self) -> Entity<TreeState> {
        self.tree.clone()
    }

    /// The explorer's host, client, root and focused session, and whether the mode shows.
    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        host: &str,
        client: Option<Client>,
        root: Option<String>,
        focused: Option<u64>,
        connected: bool,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        if host != self.model.host {
            self.unwatch();
            self.model = ChangesModel::new(host);
            self.listener = None;
            self.client = None;
        }
        let got_client = self.client.is_none() && client.is_some();
        self.client = client;
        if !connected {
            self.model.connected = false;
        }
        let refocused = self.model.focused_session != focused;
        self.model.focused_session = focused;
        if self.model.set_source(root) {
            self.unwatch();
        }
        let was_active = std::mem::replace(&mut self.active, active);
        if !active {
            if was_active {
                self.unwatch();
            }
            return;
        }
        let reconnected = connected && !self.model.connected;
        if got_client || !was_active || self.model.state == State::Idle || reconnected {
            self.request(Request::Head, cx);
        }
        if refocused {
            self.rebuild(cx);
        }
    }

    /// "Refresh changes" / F5: everything again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.request(Request::Head, cx);
        if self.model.root.is_some() {
            self.request(Request::Turns, cx);
        }
    }

    fn unwatch(&mut self) {
        if let (Some(root), Some(client)) = (self.watched.take(), self.client.clone()) {
            run(async move { client.changes_unwatch(&root).await });
        }
    }

    /// Watches the resolved root (once per root) and listens for its changes.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(client)) = (self.model.root.clone(), self.client.clone()) else {
            return;
        };
        if self.watched.as_deref() == Some(root.as_str()) {
            return;
        }
        self.unwatch();
        self.watched = Some(root.clone());
        run(async move { client.changes_watch(&root).await });
        self.request(Request::Turns, cx);
        if self.listener.is_none()
            && let Some(client) = &self.client
        {
            let recv = events(client);
            self.listener = Some(cx.spawn(async move |this, cx| {
                while let Ok(c) = recv.recv().await {
                    let alive = this.update(cx, |view, cx| {
                        let mut c = c;
                        if c.root.is_empty() {
                            c.root = view.model.root.clone().unwrap_or_default();
                        }
                        if !view.active {
                            return;
                        }
                        for r in view.model.on_changed(&c) {
                            view.request(r, cx);
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(root) = self
            .model
            .root
            .clone()
            .or_else(|| self.model.source.clone())
        else {
            return;
        };
        let seq = self.model.begin(&request);
        match request {
            Request::Head => {
                let rx = run(async move { client.changes_list(&root, &Scope::Head).await });
                cx.spawn(async move |this, cx| {
                    let Ok(r) = rx.await else { return };
                    let _ = this.update(cx, |view, cx| {
                        let ok = r.is_ok();
                        if view.model.head_listed(seq, r.map_err(|e| failure(&e))) && ok {
                            view.watch(cx);
                        }
                        view.rebuild(cx);
                    });
                })
                .detach();
            }
            Request::Turns => {
                let rx = run(async move { client.changes_turns(&root).await });
                cx.spawn(async move |this, cx| {
                    let Ok(r) = rx.await else { return };
                    let _ = this.update(cx, |view, cx| {
                        for next in view.model.turns_listed(seq, r.map_err(|e| failure(&e))) {
                            view.request(next, cx);
                        }
                        view.rebuild(cx);
                    });
                })
                .detach();
            }
            Request::TurnFiles { ns, turn } => {
                let scope = Scope::Turn {
                    ns: ns.clone(),
                    turn,
                };
                let rx = run(async move { client.changes_list(&root, &scope).await });
                cx.spawn(async move |this, cx| {
                    let Ok(r) = rx.await else { return };
                    let _ = this.update(cx, |view, cx| {
                        view.model
                            .turn_listed(&ns, turn, seq, r.map_err(|e| failure(&e)));
                        view.rebuild(cx);
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// Rebuilds the gpui-kit tree items, re-applying the selection.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        fn item(n: &Node) -> TreeItem {
            TreeItem::new(n.id.clone(), n.label.clone())
                .children(n.children.iter().map(item))
                .expanded(n.expanded)
                .disabled(matches!(n.kind, NodeKind::Note))
        }
        fn walk(nodes: &[Node], out: &mut HashMap<String, Node>) {
            for n in nodes {
                out.insert(n.id.clone(), n.clone());
                walk(&n.children, out);
            }
        }
        self.model.selected = self
            .tree
            .read(cx)
            .selected_item()
            .map(|i| i.id.to_string())
            .or_else(|| self.model.selected.take());
        let nodes = self.model.nodes(now_ms());
        let items: Vec<TreeItem> = nodes.iter().map(item).collect();
        let selected = self.model.reselect(&nodes);
        let mut rows = HashMap::new();
        walk(&nodes, &mut rows);
        self.rows = Rc::new(rows);
        self.tree.update(cx, |tree, cx| {
            tree.set_items(items.clone(), cx);
            if let Some(sel) = selected {
                let found = crate::ui::files::find_item(&items, &sel);
                tree.set_selected_item(found.as_ref(), cx);
            }
        });
        cx.notify();
    }

    fn selected(&self, cx: &App) -> Option<Node> {
        let id = self.tree.read(cx).selected_item()?.id.to_string();
        self.rows.get(&id).cloned()
    }

    /// Enter / Ctrl+Enter on the selection: a file row opens its diff (true); other rows are
    /// left to the tree (expand / collapse).
    pub fn activate(&mut self, to_side: bool, cx: &mut Context<Self>) -> bool {
        match self.selected(cx) {
            Some(n) if matches!(n.kind, NodeKind::File { .. }) => {
                self.open(&n, to_side, cx);
                true
            }
            _ => false,
        }
    }

    fn open(&mut self, node: &Node, to_side: bool, cx: &mut Context<Self>) {
        let NodeKind::File { scope, entry } = &node.kind else {
            return;
        };
        if let Some(target) = self.model.target(scope, entry) {
            cx.emit(ChangesEvent::OpenDiff { target, to_side });
        }
    }

    /// "Revert file…" from the list: the header (the precondition) first, then the dialog.
    fn revert_from_list(&mut self, node: &Node, window: &mut Window, cx: &mut Context<Self>) {
        let (NodeKind::File { scope, entry }, Some(client)) = (&node.kind, self.client.clone())
        else {
            return;
        };
        let Some(target) = self.model.target(scope, entry) else {
            return;
        };
        let t = target.clone();
        let c = client.clone();
        let rx = run(async move {
            c.changes_diff(&t.root, &t.scope, &t.path, t.old_path.as_deref())
                .await
        });
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let Ok(r) = rx.await else { return };
            let _ = handle.update(cx, |_, window, cx| match r {
                Ok(d) => {
                    let spans = Rc::new(rules::hunk_spans(&d.patch));
                    confirm_revert(
                        client,
                        target,
                        d.header,
                        spans,
                        Revert::File,
                        Rc::new(|_, _| {}),
                        window,
                        cx,
                    );
                }
                Err(e) => window.push_notification(Notification::error(error_text(&e)), cx),
            });
        })
        .detach();
    }

    fn context_menu(this: WeakEntity<Self>, node: Option<Node>, menu: PopupMenu) -> PopupMenu {
        let Some(node) = node else { return menu };
        type Act = Rc<dyn Fn(&mut ChangesView, &mut Window, &mut Context<ChangesView>)>;
        let act = |label: &str, f: Act| {
            let this = this.clone();
            PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
                let f = f.clone();
                let _ = this.update(cx, |view, cx| f(view, window, cx));
            })
        };
        match node.kind.clone() {
            NodeKind::File { entry, .. } => {
                let (n1, n2, n3) = (node.clone(), node.clone(), node.clone());
                let mut m = menu
                    .item(act(
                        "Open diff",
                        Rc::new(move |v, _, cx| v.open(&n1, false, cx)),
                    ))
                    .item(act(
                        "Open diff to the side",
                        Rc::new(move |v, _, cx| v.open(&n2, true, cx)),
                    ));
                if entry.kind != divider_client::changes::ChangeKind::Deleted {
                    let abs = entry.abs.clone();
                    m = m.item(act(
                        "Open file",
                        Rc::new(move |_, _, cx| {
                            cx.emit(ChangesEvent::OpenFile { abs: abs.clone() })
                        }),
                    ));
                }
                if !entry.skipped
                    && !entry.lossy
                    && entry.kind != divider_client::changes::ChangeKind::Submodule
                {
                    m = m.item(act(
                        "Revert file…",
                        Rc::new(move |v, w, cx| v.revert_from_list(&n3, w, cx)),
                    ));
                }
                let (abs, rel) = (entry.abs.clone(), entry.path.clone());
                m.separator()
                    .item(act(
                        "Copy path",
                        Rc::new(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(abs.clone()));
                        }),
                    ))
                    .item(act(
                        "Copy relative path",
                        Rc::new(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(rel.clone()));
                        }),
                    ))
            }
            NodeKind::Turn { ns, turn, .. } => menu.item(act(
                "Copy turn diff command",
                Rc::new(move |v, _, cx| {
                    if let Some(command) = v.model.turn_command(&ns, turn) {
                        cx.write_to_clipboard(ClipboardItem::new_string(command));
                    }
                }),
            )),
            _ => menu,
        }
    }

    fn root_line(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let host = crate::remote::host_label(&self.model.host);
        let root = self.model.root.clone().unwrap_or_default();
        let name = crate::files::explorer::name_of(&root).to_owned();
        let right: AnyElement = if self.model.connected {
            Button::new("changes-refresh")
                .ghost()
                .xsmall()
                .icon(IconName::RefreshCw)
                .tooltip("Refresh changes (F5)")
                .on_click(cx.listener(|view, _, _, cx| view.refresh(cx)))
                .into_any_element()
        } else {
            div()
                .text_color(look.error)
                .child("Disconnected")
                .into_any_element()
        };
        h_flex()
            .id("changes-root-line")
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
                    .id("changes-root-name")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .truncate()
                    .child(name)
                    .tooltip(tooltip(root)),
            )
            .child(
                div()
                    .text_color(look.muted)
                    .truncate()
                    .child(self.model.branch_text()),
            )
            .child(div().flex_1())
            .child(right)
    }

    fn tree_view(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let rows = self.rows.clone();
        let menu_rows = rows.clone();
        let menu_this = this.clone();
        let look = look.clone();
        let sweep = sweep_at(now_ms(), look.reduced_motion);
        Tree::new(&self.tree, move |_, entry: &TreeEntry, _, _, _| {
            let id = entry.item().id.to_string();
            let node = rows.get(&id).cloned();
            let depth = entry.depth();
            let label = entry.item().label.to_string();
            let mut row = h_flex()
                .id(ElementId::Name(format!("changes-row-{id}").into()))
                .w_full()
                .h(px(28.))
                .pl(px(12. * depth as f32))
                .pr(px(8.))
                .gap(px(6.))
                .items_center()
                .text_size(px(TEXT_BODY))
                .text_color(look.text);
            let mut accessible = label.clone();
            match node.as_ref().map(|n| (n, &n.kind)) {
                Some((_, NodeKind::Group)) => {
                    row = row.child(
                        div()
                            .text_size(px(TEXT_LABEL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look.muted)
                            .child(label),
                    );
                }
                Some((n, NodeKind::File { entry: e, .. })) => {
                    accessible = model::describe(e);
                    let this_click = this.clone();
                    let n = n.clone();
                    row = row
                        .child(Icon::new(IconName::File).small())
                        .child(div().flex_none().max_w(px(160.)).truncate().child(label))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child(model::folder_of(e)),
                        )
                        .child(
                            div()
                                .w(px(16.))
                                .flex_none()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child(model::kind_letter(e).to_string()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .font_family(MONO_FAMILY)
                                .child(model::counts_text(e)),
                        )
                        .tooltip(tooltip(accessible.clone()))
                        .on_click(move |_, window, cx| {
                            let to_side = window.modifiers().control;
                            let _ = this_click.update(cx, |view, cx| view.open(&n, to_side, cx));
                        });
                }
                Some((_, NodeKind::Session { live, .. })) => {
                    let mark = if *live { Mark::Ring } else { Mark::DashedRing };
                    row = row.child(status_mark(mark, &look, 0.)).child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(label),
                    );
                }
                Some((_, NodeKind::Turn { running, .. })) => {
                    row = row
                        .when(*running, |r| r.child(status_mark(Mark::Arc, &look, sweep)))
                        .child(div().truncate().child(label.clone()))
                        .tooltip(tooltip(label));
                }
                Some((_, NodeKind::Note)) | None => {
                    row = row.child(
                        div()
                            .truncate()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child(label),
                    );
                }
            }
            ListItem::new(ElementId::Name(format!("changes-item-{id}").into()))
                .accessibility_label(accessible)
                .child(row)
        })
        .context_menu(move |_, entry, menu, _, _| {
            let id = entry.item().id.to_string();
            Self::context_menu(menu_this.clone(), menu_rows.get(&id).cloned(), menu)
        })
    }
}

fn centred(text: String, color: Hsla) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.))
        .text_size(px(TEXT_SMALL))
        .text_color(color)
        .text_center()
        .child(text)
        .into_any_element()
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let host = crate::remote::host_label(&self.model.host);
        let body = match &self.model.state {
            State::Unsupported => centred(
                format!(
                    "{host} runs an older Divider without the changes view. Update it from the \
                     Hosts view."
                ),
                look.muted,
            ),
            State::NotRepository(folder) => {
                centred(format!("{folder} is not in a git repository"), look.muted)
            }
            State::Failed(m) => centred(m.clone(), look.muted),
            State::Idle | State::Loading if self.model.since_head.is_none() => {
                let text = if self.model.connected {
                    "Loading…"
                } else {
                    "Disconnected"
                };
                centred(text.into(), look.muted)
            }
            _ => v_flex()
                .flex_1()
                .min_h_0()
                .child(self.root_line(&look, cx))
                .child(if self.model.is_empty() {
                    centred("No changes since the last commit".into(), look.muted)
                } else {
                    div()
                        .id("changes-tree")
                        .flex_1()
                        .min_h_0()
                        .child(self.tree_view(&look, cx))
                        .into_any_element()
                })
                .into_any_element(),
        };
        v_flex().flex_1().min_h_0().child(body)
    }
}

// ----- revert flow -----------------------------------------------------------------------------

/// What runs after a revert landed or was refused (the caller re-fetches).
type After = Rc<dyn Fn(&mut Window, &mut App)>;

/// The revert confirmation (contracts/desktop.md "Revert flow"); `after` runs once the
/// revert landed or was refused because the file changed.
#[allow(clippy::too_many_arguments)]
pub fn confirm_revert(
    client: Client,
    target: DiffTarget,
    header: DiffHeader,
    spans: Rc<Vec<HunkSpan>>,
    revert: Revert,
    after: After,
    window: &mut Window,
    cx: &mut App,
) {
    let host = crate::remote::host_label(&target.host);
    let words = rules::wording(&target, &header, revert, &spans, &host);
    let params = rules::restore_params(&target, &header, revert);
    window.open_dialog(cx, move |dialog, _, cx| {
        // No Enter shortcut: the revert needs a deliberate press on "Revert".
        let cancel = Button::new("changes-revert-cancel")
            .label("Cancel")
            .on_click(|_, window, cx| window.close_dialog(cx));
        let (client, target, params, after) = (
            client.clone(),
            target.clone(),
            params.clone(),
            after.clone(),
        );
        overlay_dialog(dialog, cx)
            .title(words.title.clone())
            .w(px(440.))
            .child(
                v_flex()
                    .gap_2()
                    .child(words.body.clone())
                    .child(div().text_color(Look::get(cx).muted).child(words.note)),
            )
            .footer(
                h_flex().gap_2().justify_end().child(cancel).child(
                    Button::new("changes-revert-ok")
                        .danger()
                        .label("Revert")
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            restore(
                                client.clone(),
                                target.clone(),
                                params.clone(),
                                revert,
                                after.clone(),
                                window,
                                cx,
                            );
                        }),
                ),
            )
    });
}

fn restore(
    client: Client,
    target: DiffTarget,
    params: divider_client::changes::RestoreParams,
    revert: Revert,
    after: After,
    window: &mut Window,
    cx: &mut App,
) {
    let c = client.clone();
    let rx = run(async move { c.changes_restore(params).await });
    let handle = window.window_handle();
    let name = target.name().to_owned();
    cx.spawn(async move |cx| {
        let Ok(r) = rx.await else { return };
        let _ = handle.update(cx, |_, window, cx| {
            match r {
                Ok(result) => {
                    let undo = rules::undo_params(&target, &result);
                    window.push_notification(
                        Notification::new()
                            .message(rules::reverted(&name, revert))
                            .action(move |_, _, _| {
                                let (client, undo) = (client.clone(), undo.clone());
                                Button::new("changes-undo").label("Undo").on_click(
                                    move |_, window, cx| {
                                        let (client, undo) = (client.clone(), undo.clone());
                                        let rx =
                                            run(async move { client.changes_restore(undo).await });
                                        let handle = window.window_handle();
                                        cx.spawn(async move |cx| {
                                            if let Ok(Err(e)) = rx.await {
                                                let _ = handle.update(cx, |_, window, cx| {
                                                    window.push_notification(
                                                        Notification::error(error_text(&e)),
                                                        cx,
                                                    );
                                                });
                                            }
                                        })
                                        .detach();
                                    },
                                )
                            })
                            // The action turns autohide off; Undo lasts as long as the
                            // notification does.
                            .autohide(true),
                        cx,
                    );
                }
                Err(divider_client::Error::Rpc(e)) if e.code == code::CHANGES_CHANGED_SINCE => {
                    window.push_notification(Notification::error(rules::changed_since(&name)), cx);
                }
                Err(e) => window.push_notification(Notification::error(error_text(&e)), cx),
            }
            after(window, cx);
        });
    })
    .detach();
}

// ----- diff card -------------------------------------------------------------------------------

/// What a diff card asks the workspace for.
pub enum DiffCardEvent {
    Focused,
    Closed,
    /// Open the file (015/016 file-open entry) at a 1-based line.
    OpenFile {
        host: String,
        abs: String,
        line: Option<u32>,
        client: Option<Client>,
    },
}

fn side(s: LineSide) -> DiffSide {
    match s {
        LineSide::Original => DiffSide::Original,
        LineSide::Modified => DiffSide::Modified,
    }
}

fn line_side(s: DiffSide) -> LineSide {
    match s {
        DiffSide::Original => LineSide::Original,
        DiffSide::Modified => LineSide::Modified,
    }
}

fn diff_mode(m: ModeSetting) -> DiffMode {
    match m {
        ModeSetting::Unified => DiffMode::Unified,
        ModeSetting::Split => DiffMode::Split,
    }
}

pub struct DiffCard {
    pub target: DiffTarget,
    client: Option<Client>,
    state: Entity<DiffState>,
    header: Option<DiffHeader>,
    spans: Rc<Vec<HunkSpan>>,
    view: View,
    connected: bool,
    /// The hunk F7 / a click chose (Alt+R reverts it).
    current: Option<usize>,
    /// The line kept in view across live re-fetches.
    anchor: Option<(LineSide, u32)>,
    mode: ModeSetting,
    focus: FocusHandle,
    /// The dock tab group holding this card (header drag, zoom).
    slot: Slot,
    seq: u64,
    listener: Option<Task<()>>,
}

impl EventEmitter<PanelEvent> for DiffCard {}
impl EventEmitter<DiffCardEvent> for DiffCard {}

impl Focusable for DiffCard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.view {
            View::Diff => self.state.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl gpui_kit::component::dock::BasePanel for DiffCard {
    fn panel_name(&self) -> &'static str {
        "DiffCard"
    }

    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.added_to(group);
        cx.notify();
    }

    fn set_zoomed(&mut self, zoomed: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.set_zoomed(zoomed);
        cx.notify();
    }

    /// A tab's close in the dock removes the card without the workspace: tell it.
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DiffCardEvent::Closed);
    }
}

impl Panel for DiffCard {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tip = format!("{} · {}", self.target.abs, self.target.phrase());
        h_flex()
            .id("diff-card-title")
            .gap(px(6.))
            .items_center()
            .child(Icon::new(IconName::File).small())
            .child(self.target.name().to_owned())
            .tooltip(tooltip(tip))
    }

    fn title_bar(&self, _: &App) -> bool {
        false
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl DiffCard {
    pub fn new(target: DiffTarget, client: Option<Client>, cx: &mut Context<Self>) -> Self {
        let mode = Settings::load().changes.diff_mode;
        let state = cx.new(|cx| DiffState::new(Vec::new(), cx).with_mode(diff_mode(mode)));
        let mut card = Self {
            target,
            client,
            state,
            header: None,
            spans: Rc::default(),
            view: View::Loading,
            connected: true,
            current: None,
            anchor: None,
            mode,
            focus: cx.focus_handle(),
            slot: Slot::default(),
            seq: 0,
            listener: None,
        };
        card.listen(cx);
        card.fetch(cx);
        card
    }

    /// Reuse: another file in this card.
    pub fn show(&mut self, target: DiffTarget, client: Option<Client>, cx: &mut Context<Self>) {
        let same_client = self.client.is_some() == client.is_some();
        self.target = target;
        self.client = client;
        self.header = None;
        self.view = View::Loading;
        self.current = None;
        self.anchor = None;
        if !same_client || self.listener.is_none() {
            self.listener = None;
            self.listen(cx);
        }
        self.fetch(cx);
    }

    fn listen(&mut self, cx: &mut Context<Self>) {
        let Some(client) = &self.client else { return };
        let recv = events(client);
        self.listener = Some(cx.spawn(async move |this, cx| {
            while let Ok(c) = recv.recv().await {
                let alive = this.update(cx, |card, cx| {
                    let ours = c.root.is_empty() || c.root == card.target.root;
                    if ours && c.list && card.target.live() {
                        card.fetch(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.connected = false;
            cx.notify();
            return;
        };
        self.seq += 1;
        let seq = self.seq;
        let t = self.target.clone();
        // Fetch and parse off the UI thread.
        let rx = run(async move {
            let d = client
                .changes_diff(&t.root, &t.scope, &t.path, t.old_path.as_deref())
                .await?;
            let files = (rules::view_for(&d.header) == View::Diff)
                .then(|| DiffFile::parse(&d.patch).ok())
                .flatten();
            let spans = rules::hunk_spans(&d.patch);
            Ok::<_, divider_client::Error>((d.header, files, spans))
        });
        cx.spawn(async move |this, cx| {
            let Ok(r) = rx.await else { return };
            let _ = this.update(cx, |card, cx| {
                if card.seq != seq {
                    return;
                }
                match r {
                    Ok((header, files, spans)) => {
                        card.connected = true;
                        card.view = match (rules::view_for(&header), files) {
                            (View::Diff, Some(files)) => {
                                card.state.update(cx, |s, cx| s.set_files(files, cx));
                                if let Some((s, line)) = card.anchor {
                                    let pos = DiffLinePosition::new(
                                        header.path.clone(),
                                        side(s),
                                        line as usize,
                                    );
                                    card.state.update(cx, |st, cx| st.scroll_to_line(pos, cx));
                                }
                                View::Diff
                            }
                            (View::Diff, None) => View::Error("The diff could not be read.".into()),
                            (v, _) => v,
                        };
                        if card.current.is_some_and(|i| i >= header.hunks.len()) {
                            card.current = None;
                        }
                        card.spans = Rc::new(spans);
                        card.header = Some(header);
                    }
                    Err(e) => match failure(&e) {
                        Failure::Disconnected => card.connected = false,
                        Failure::Other(m) => card.view = View::Error(m),
                        Failure::Unsupported | Failure::NotRepository => {
                            card.view = View::Error(error_text(&e));
                        }
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_mode(&mut self, mode: ModeSetting, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.state
            .update(cx, |s, cx| s.set_mode(diff_mode(mode), cx));
        let mut settings = Settings::load();
        settings.changes.diff_mode = mode;
        if let Err(error) = settings.save() {
            window.push_notification(format!("Setting not saved: {error}"), cx);
        }
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.header.as_ref().map_or(0, |h| h.hunks.len());
        self.current = rules::step(self.current, n, forward);
        let (Some(i), Some(h)) = (self.current, &self.header) else {
            return;
        };
        if let Some(span) = self.spans.get(i) {
            self.anchor = Some((span.side, span.first));
            let pos = DiffLinePosition::new(h.path.clone(), side(span.side), span.first as usize);
            self.state.update(cx, |s, cx| s.scroll_to_line(pos, cx));
        }
        cx.notify();
    }

    fn revert(&mut self, revert: Revert, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(client), Some(header)) = (self.client.clone(), self.header.clone()) else {
            return;
        };
        let allowed = match revert {
            Revert::File => header.restore.file,
            Revert::Hunk(_) => header.restore.hunks,
        };
        if !allowed || !self.connected {
            return;
        }
        let this = cx.entity().downgrade();
        let after: After = Rc::new(move |_, cx| {
            let _ = this.update(cx, |card, cx| card.fetch(cx));
        });
        confirm_revert(
            client,
            self.target.clone(),
            header,
            self.spans.clone(),
            revert,
            after,
            window,
            cx,
        );
    }

    /// Alt+R: the current hunk (the first when none was chosen), else the whole file.
    fn revert_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = &self.header else { return };
        let revert = if h.restore.hunks && !h.hunks.is_empty() {
            Revert::Hunk(self.current.unwrap_or(0))
        } else {
            Revert::File
        };
        self.revert(revert, window, cx);
    }

    fn open_file(&mut self, line: Option<u32>, cx: &mut Context<Self>) {
        if self.target.deleted {
            return;
        }
        cx.emit(DiffCardEvent::OpenFile {
            host: self.target.host.clone(),
            abs: self.target.abs.clone(),
            line,
            client: self.client.clone(),
        });
    }

    fn line_clicked(&mut self, pos: &DiffLinePosition, ev: &ClickEvent, cx: &mut Context<Self>) {
        let Some(h) = &self.header else { return };
        let (s, line) = (
            line_side(pos.side()),
            u32::try_from(pos.line()).unwrap_or(1),
        );
        self.anchor = Some((s, line));
        if let Some(i) = rules::hunk_at(&h.hunks, s, line) {
            self.current = Some(i);
        }
        if ev.click_count() >= 2 {
            let at = rules::open_line(&h.hunks, s, line);
            self.open_file(Some(at), cx);
        }
        cx.notify();
    }

    fn header_bar(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.target;
        let host = crate::remote::host_label(&t.host);
        let restore = self
            .header
            .as_ref()
            .map(|h| (h.restore.file, rules::revert_tooltip(h)));
        let has_hunks = self.header.as_ref().is_some_and(|h| !h.hunks.is_empty());
        let segment =
            |id: &'static str, label: &'static str, mode: ModeSetting, on: bool| {
                Button::new(id).small().label(label).selected(on).on_click(
                    cx.listener(move |card, _, window, cx| card.set_mode(mode, window, cx)),
                )
            };
        let card = cx.entity().downgrade();
        let controls = dock_chrome::controls(&self.slot, "Close", move |_, cx| {
            let _ = card.update(cx, |_, cx| cx.emit(DiffCardEvent::Closed));
        });
        let panel = PanelId::from(cx.entity_id());
        let header = h_flex().id("diff-header");
        let name = SharedString::from(t.name().to_owned());
        let mut bar = dock_chrome::header(header, panel, &self.slot, name, cx)
            .h(px(42.))
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .flex_none()
            .text_size(px(TEXT_SMALL))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(TEXT_BODY))
                    .text_color(look.text)
                    .child(t.name().to_owned()),
            )
            .child(
                div()
                    .text_color(look.muted)
                    .truncate()
                    .child(t.folder().to_owned()),
            )
            .child(div().text_color(look.muted).child(host))
            .child(div().text_color(look.muted).truncate().child(t.phrase()))
            .when(!self.connected, |b| {
                b.child(div().text_color(look.error).child("Not connected"))
            })
            .child(div().flex_1())
            .child(
                ButtonGroup::new("diff-mode")
                    .compact()
                    .child(segment(
                        "diff-unified",
                        "Unified",
                        ModeSetting::Unified,
                        self.mode == ModeSetting::Unified,
                    ))
                    .child(segment(
                        "diff-split",
                        "Split",
                        ModeSetting::Split,
                        self.mode == ModeSetting::Split,
                    )),
            )
            .child(
                Button::new("diff-prev")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronUp)
                    .tooltip("Previous change (Shift+F7)")
                    .disabled(!has_hunks)
                    .on_click(cx.listener(|card, _, _, cx| card.step(false, cx))),
            )
            .child(
                Button::new("diff-next")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronDown)
                    .tooltip("Next change (F7)")
                    .disabled(!has_hunks)
                    .on_click(cx.listener(|card, _, _, cx| card.step(true, cx))),
            )
            .child(
                Button::new("diff-open")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ExternalLink)
                    .tooltip(if t.deleted {
                        "Deleted in this version"
                    } else {
                        "Open file"
                    })
                    .disabled(t.deleted)
                    .on_click(cx.listener(|card, _, _, cx| card.open_file(None, cx))),
            );
        if let Some((file, tip)) = restore {
            bar = bar.child(
                Button::new("diff-revert")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Undo2)
                    .tooltip(tip)
                    .disabled(!file || !self.connected)
                    .on_click(
                        cx.listener(|card, _, window, cx| card.revert(Revert::File, window, cx)),
                    ),
            );
        }
        bar.child(controls)
    }

    fn empty_state(
        &self,
        look: &Look,
        heading: &str,
        sentence: String,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .child(heading.to_owned()),
            )
            .when(!sentence.is_empty(), |s| {
                s.child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .text_color(look.muted)
                        .child(sentence),
                )
            })
            .when(open && !self.target.deleted, |s| {
                s.child(
                    Button::new("diff-empty-open")
                        .small()
                        .label("Open file")
                        .on_click(cx.listener(|card, _, _, cx| card.open_file(None, cx))),
                )
            })
            .into_any_element()
    }

    fn body(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        match &self.view {
            View::Loading => centred("Loading…".into(), look.muted),
            View::Diff => {
                let Some(header) = self.header.clone() else {
                    return centred("Loading…".into(), look.muted);
                };
                let markers: Vec<DiffGutterMarker> = rules::markers(&header, &self.spans)
                    .into_iter()
                    .map(|(i, span)| {
                        DiffGutterMarker::new(
                            ElementId::Name(format!("hunk-{i}").into()),
                            DiffLinePosition::new(
                                header.path.clone(),
                                side(span.side),
                                span.first as usize,
                            ),
                        )
                        .with_label(rules::marker_label(&span))
                    })
                    .collect();
                let this = cx.entity().downgrade();
                let click = this.clone();
                let hunk_of: Rc<HashMap<DiffLinePosition, usize>> = Rc::new(
                    markers
                        .iter()
                        .enumerate()
                        .map(|(i, m)| (m.position().clone(), i))
                        .collect(),
                );
                div()
                    .flex_1()
                    .min_h_0()
                    .font_family(MONO_FAMILY)
                    .text_size(px(MONO_SIZE))
                    .child(
                        Diff::new(&self.state)
                            .line_number(true)
                            .syntax_highlight(true)
                            .hunk_separator(DiffHunkSeparator::Metadata)
                            .change_indicator(DiffChangeIndicator::Signs)
                            .hover_highlight(DiffHoverHighlight::Line)
                            .header_visible(false)
                            .gutter_markers(markers)
                            .render_gutter_marker(move |marker, _, _| {
                                let label = marker.label().clone();
                                let i = hunk_of.get(marker.position()).copied().unwrap_or(0);
                                let this = this.clone();
                                Button::new(marker.id().clone())
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Undo2)
                                    .tooltip(label)
                                    .on_click(move |_, window, cx| {
                                        let _ = this.update(cx, |card, cx| {
                                            card.current = Some(i);
                                            card.revert(Revert::Hunk(i), window, cx);
                                        });
                                    })
                            })
                            .on_line_click(move |pos, ev, _, cx| {
                                let _ = click.update(cx, |card, cx| card.line_clicked(pos, ev, cx));
                            }),
                    )
                    .into_any_element()
            }
            View::Binary { sizes } => {
                self.empty_state(look, "Binary file", sizes.clone(), true, cx)
            }
            View::TooLarge => {
                self.empty_state(look, "Diff too large to show", "over 4 MB".into(), true, cx)
            }
            View::NotCaptured => self.empty_state(
                look,
                "Not captured",
                "Larger than 16 MB; Divider did not store it in this turn's checkpoints".into(),
                false,
                cx,
            ),
            View::NoLongerChanged => self.empty_state(
                look,
                "No longer changed",
                "The file now matches the older version.".into(),
                true,
                cx,
            ),
            View::Submodule { commits } => {
                self.empty_state(look, "Submodule", commits.clone(), false, cx)
            }
            View::Error(m) => self.empty_state(look, "Diff not available", m.clone(), false, cx),
        }
    }
}

impl Render for DiffCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        div()
            .size_full()
            .p(px(GAP / 2.))
            .key_context(crate::keys::DIFF_CONTEXT)
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(DiffCardEvent::Focused)),
            )
            .on_action(cx.listener(|card, _: &NextChange, _, cx| card.step(true, cx)))
            .on_action(cx.listener(|card, _: &PreviousChange, _, cx| card.step(false, cx)))
            .on_action(cx.listener(|card, _: &RevertChange, window, cx| {
                card.revert_current(window, cx);
            }))
            // Ctrl+Shift+W closes the focused diff card (the workspace's close key).
            .on_action(
                cx.listener(|_, _: &crate::ui::workspace::ClosePane, _, cx| {
                    cx.emit(DiffCardEvent::Closed);
                }),
            )
            .child(
                look.card(Surface::Content)
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.header_bar(&look, cx))
                    .child(self.body(&look, cx)),
            )
    }
}
