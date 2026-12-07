//! What a window remembers (spec 021 data-model.md WindowRecord) and how it comes back: the
//! dock's layout as a tree of cards, terminal cards by session (spec 013's `PaneRef`, matched
//! as their hosts list), editor cards by file (read fresh from the host, never unsaved text).

use std::sync::Arc;

use gpui_kit::base::dock::PanelView;

use super::*;
use crate::windowing::layout::{Axis as LayoutAxis, CardRef, Child, LayoutNode, Node};
use crate::windowing::state::{ExplorerRecord, PanelSide, WindowRecord};

/// A card waiting in a restored window: a resolved view, or what to open.
type View = (PanelId, Arc<dyn PanelView>);

/// A window's remembered cards while they arrive (contracts/desktop.md "Restore at start").
pub(crate) struct Pending {
    /// The remembered layout with leaf numbers.
    tree: Node<usize>,
    /// Views of the leaves that opened.
    views: HashMap<usize, View>,
    /// Panels placed by the last build.
    applied: HashSet<PanelId>,
    /// The leaf that had focus, until it got it back.
    focused: Option<usize>,
    /// Terminal leaves waiting for their hosts' session lists.
    restore: Restore,
    terminal_leaf: Vec<usize>,
    /// Editor leaves waiting for their hosts: (leaf, host, files, active).
    editors: Vec<(usize, String, Vec<String>, u32)>,
    /// The owner changed the layout meanwhile: late cards are added beside it.
    frozen: bool,
}

impl Workspace {
    /// The dock's centre as a tree of panel ids with the laid-out sizes as weights.
    pub(crate) fn panel_tree(&self, cx: &App) -> Option<Node<PanelId>> {
        let dock = self.dock.read(cx);
        let tree = dock.layout(DockPlacement::Center)?;
        let geometry = self.geometry.borrow();
        fn walk(node: &PaneNode, geometry: &Geometry) -> Node<PanelId> {
            match node.kind() {
                PaneRef::Split {
                    axis,
                    children,
                    sizes,
                } => Node::Split {
                    axis: if axis == Axis::Horizontal {
                        LayoutAxis::Row
                    } else {
                        LayoutAxis::Column
                    },
                    children: children
                        .iter()
                        .zip(sizes.iter())
                        .map(|(c, s)| Child {
                            size: geometry
                                .extent(c.id(), axis)
                                .or_else(|| s.map(f32::from))
                                .unwrap_or(1.),
                            node: walk(c, geometry),
                        })
                        .collect(),
                },
                PaneRef::Tabs { panels, active_ix } => Node::Tabs {
                    cards: panels.to_vec(),
                    active: u32::try_from(active_ix).unwrap_or(0),
                },
            }
        }
        walk(tree.root(), &geometry).normalised()
    }

    /// Keeps each terminal card's last known session reference (written even while its host
    /// is offline).
    pub(super) fn refresh_pane_refs(&mut self, cx: &App) {
        let hosts = &self.shell.read(cx).updates.hosts;
        for pane in &self.panes {
            let Some(RowKey::Session { host, id }) = pane.read(cx).session_key() else {
                continue;
            };
            if let Some(r) = hosts
                .get(&host)
                .and_then(|view| updater::pane_ref(&host, view, id, false))
            {
                self.pane_refs.insert(pane.entity_id(), r);
            }
        }
        let live: HashSet<EntityId> = self.panes.iter().map(Entity::entity_id).collect();
        self.pane_refs.retain(|id, _| live.contains(id));
    }

    /// What a card is on disk; diff, history and replay cards are not remembered.
    fn card_ref(&self, panel: PanelId, cx: &App) -> Option<CardRef> {
        if let Some(pane) = self
            .panes
            .iter()
            .find(|p| PanelId::from(p.entity_id()) == panel)
        {
            return self
                .pane_refs
                .get(&pane.entity_id())
                .cloned()
                .map(|pane| CardRef::Terminal { pane });
        }
        let card = self
            .editor_cards
            .iter()
            .find(|c| PanelId::from(c.entity_id()) == panel)?;
        let c = card.read(cx);
        let active = c.active_doc();
        let mut host = None;
        let mut files = Vec::new();
        let mut active_ix = 0;
        for doc in c.docs() {
            let d = doc.read(cx);
            if host.get_or_insert_with(|| d.host.clone()) != &d.host {
                continue;
            }
            if active.as_ref() == Some(doc) {
                active_ix = files.len() as u32;
            }
            files.push(d.path.clone());
        }
        Some(CardRef::Editor {
            host: host?,
            files,
            active: active_ix,
        })
    }

    /// This window's record (data-model.md WindowRecord).
    pub fn record(&self, cx: &App) -> WindowRecord {
        let focused_panel = self.active_panel.or(self.selected.map(PanelId::from));
        let mut focused = None;
        let mut seen = 0u32;
        let layout: Option<LayoutNode> = self.panel_tree(cx).and_then(|tree| {
            tree.filter_map(&mut |panel| {
                let card = self.card_ref(panel, cx)?;
                if Some(panel) == focused_panel {
                    focused = Some(seen);
                }
                seen += 1;
                Some(card)
            })
        });
        let (pinned, mode) = self.explorer.read(cx).remembered();
        let (host, root) = pinned.map_or((None, None), |(h, r)| (Some(h), Some(r)));
        WindowRecord {
            id: self.id,
            placement: self.placement.clone(),
            focus_mode: self.focus_mode,
            sidebar: PanelSide {
                width: self.sidebar_width,
                collapsed: !self.sidebar_visible,
            },
            explorer: ExplorerRecord {
                visible: self.explorer_visible,
                side: PanelSide {
                    width: self.explorer_width,
                    collapsed: !self.explorer_visible,
                },
                host,
                root,
                mode,
            },
            focused: layout.as_ref().and(focused.or(Some(0))),
            layout,
        }
    }

    /// Opens what `record` remembers (contracts/desktop.md "Restore at start"): side cards and
    /// the explorer at once, the layout as its cards arrive.
    pub fn apply_record(
        &mut self,
        record: WindowRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.placement = record.placement.clone().or(self.placement.take());
        self.focus_mode = record.focus_mode;
        self.sidebar_visible = !record.sidebar.collapsed;
        self.sidebar_width = record.sidebar.width;
        let width = f32::from(self.sidebar_width);
        self.sidebar.update(cx, |s, cx| {
            s.width = width;
            cx.notify();
        });
        if self.kind != Kind::Bench {
            self.explorer_visible = record.explorer.visible;
        }
        self.explorer_width = record.explorer.side.width;
        let (shown, width) = (self.explorer_visible, f32::from(self.explorer_width));
        let explorer = record.explorer.clone();
        self.explorer.update(cx, |e, cx| {
            e.width = width;
            e.set_shown(shown, cx);
            e.restore_state(
                explorer.host.as_deref().zip(explorer.root.clone()),
                explorer.mode,
                cx,
            );
        });
        if let Some(layout) = record.layout {
            self.start_pending(layout, record.focused, window, cx);
        }
        cx.notify();
    }

    fn start_pending(
        &mut self,
        layout: LayoutNode,
        focused: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut next = 0usize;
        let mut panes = Vec::new();
        let mut terminal_leaf = Vec::new();
        let mut editors = Vec::new();
        let Some(tree) = layout.filter_map(&mut |card| {
            let leaf = next;
            next += 1;
            match card {
                CardRef::Terminal { pane } => {
                    terminal_leaf.push(leaf);
                    panes.push(pane);
                }
                CardRef::Editor {
                    host,
                    files,
                    active,
                } => editors.push((leaf, host, files, active)),
            }
            Some(leaf)
        }) else {
            return;
        };
        let restore = Restore::of(panes);
        let mut hosts = restore.hosts();
        for (_, host, _, _) in &editors {
            if !hosts.contains(host) {
                hosts.push(host.clone());
            }
        }
        for host in &hosts {
            self.watch(host, PromptPolicy::Initial, cx);
        }
        self.pending = Some(Pending {
            tree,
            views: HashMap::new(),
            applied: HashSet::new(),
            focused: focused.map(|f| f as usize),
            restore,
            terminal_leaf,
            editors,
            frozen: false,
        });
        // Hosts another window already listed resolve now.
        for host in hosts {
            let listed = self.roster.read(cx).roster.listed(&host);
            if listed {
                self.pending_listed(&host, window, cx);
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(updater::RESTORE_WAIT).await;
            let _ = this.update_in(cx, |ws, window, cx| ws.pending_give_up(window, cx));
        })
        .detach();
    }

    /// `host` listed its sessions: its remembered terminal cards attach and its editor cards
    /// open, then the layout is rebuilt with what arrived.
    pub(super) fn pending_listed(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut p) = self.pending.take() else {
            return;
        };
        let view = self.shell.read(cx).updates.hosts.get(host).cloned();
        if let Some(view) = view
            && p.restore.hosts().iter().any(|h| h == host)
        {
            for (index, host, id, _) in p.restore.listed(host, &view) {
                let key = RowKey::Session {
                    host: host.clone(),
                    id,
                };
                // One place per session: a card another window shows stays there.
                if self
                    .shell
                    .read(cx)
                    .window_showing(&key, self.id, cx)
                    .is_some()
                {
                    continue;
                }
                let pane = self.attached_pane(&host, &id.to_string(), window, cx);
                self.track(&pane, window, cx);
                self.panes.push(pane.clone());
                let leaf = p.terminal_leaf[index];
                p.views
                    .insert(leaf, (PanelId::from(pane.entity_id()), panel_handle(pane)));
            }
            self.refresh_pane_rows(cx);
        }
        if let Some(client) = crate::remote::connected_client(host) {
            let (mine, rest): (Vec<_>, Vec<_>) =
                p.editors.drain(..).partition(|(_, h, _, _)| h == host);
            p.editors = rest;
            for (leaf, host, files, active) in mine {
                if let Some(card) = self.restored_editor(&host, &files, active, &client, window, cx)
                {
                    p.views
                        .insert(leaf, (PanelId::from(card.entity_id()), panel_handle(card)));
                }
            }
        }
        self.pending = Some(p);
        self.apply_pending(window, cx);
        let done = self
            .pending
            .as_ref()
            .is_some_and(|p| p.restore.done() && p.editors.is_empty());
        if done && let Some(p) = self.pending.take() {
            self.pending_done(&p, window, cx);
        }
    }

    /// An editor card with `files` read fresh from `host` (documents another window has open
    /// stay there); `None` when none is left.
    fn restored_editor(
        &mut self,
        host: &str,
        files: &[String],
        active: u32,
        client: &divider_client::Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorCard>> {
        let files: Vec<&String> = files
            .iter()
            .filter(|f| {
                self.shell
                    .read(cx)
                    .window_editing(host, f, self.id, cx)
                    .is_none()
            })
            .collect();
        if files.is_empty() {
            return None;
        }
        let card = self.editor_card(window, cx);
        let mut docs = Vec::new();
        for path in files {
            let request = OpenRequest {
                host: host.to_owned(),
                path: path.clone(),
                client: Some(client.clone()),
                goto: None,
                mode: OpenMode::Pinned,
                origin: None,
            };
            let hub = self
                .registry
                .update(cx, |r, cx| r.hub(host, Some(client.clone()), cx));
            let registry = self.registry.downgrade();
            let doc = cx.new(|cx| Document::new(&request, hub, registry, window, cx));
            card.update(cx, |c, cx| c.add(doc.clone(), OpenMode::Pinned, window, cx));
            docs.push(doc);
        }
        if let Some(doc) = docs.get(active as usize).or(docs.first()) {
            card.update(cx, |c, cx| c.show(doc, OpenMode::Pinned, window, cx));
        }
        Some(card)
    }

    /// Builds the dock from the remembered layout with the cards that opened (a card the owner
    /// closed meanwhile stays closed); after the owner changed the layout, late cards are added
    /// beside the focused one instead.
    fn apply_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut p) = self.pending.take() else {
            return;
        };
        let docked: HashSet<PanelId> = self
            .dock
            .read(cx)
            .layout(DockPlacement::Center)
            .map(|t| t.panels().collect())
            .unwrap_or_default();
        p.views
            .retain(|_, (id, _)| !p.applied.contains(id) || docked.contains(id));
        let ours: HashSet<PanelId> = p.views.values().map(|(id, _)| *id).collect();
        if docked.iter().any(|id| !ours.contains(id)) {
            p.frozen = true;
        }
        if p.frozen {
            let late: Vec<View> = p
                .views
                .values()
                .filter(|(id, _)| !p.applied.contains(id))
                .cloned()
                .collect();
            for (id, view) in late {
                self.dock_view(view, window, cx);
                p.applied.insert(id);
            }
        } else if let Some(tree) = p
            .tree
            .clone()
            .filter_map(&mut |leaf| p.views.get(&leaf).cloned())
        {
            let extent = self.content_extent(window);
            let layout = dock_layout(&tree, extent, cx);
            self.dock
                .update(cx, |dock, cx| dock.set_center(layout, window, cx));
            p.applied = ours;
        }
        if let Some(leaf) = p.focused
            && let Some((id, view)) = p.views.get(&leaf).cloned()
        {
            p.focused = None;
            self.active_panel = Some(id);
            if let Some(pane) = self
                .panes
                .iter()
                .find(|pane| PanelId::from(pane.entity_id()) == id)
                .cloned()
            {
                self.focus_pane(&pane, window, cx);
            } else {
                view.focus_handle(cx).focus(window, cx);
            }
        }
        self.pending = Some(p);
        cx.notify();
    }

    fn pending_give_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut p) = self.pending.take() else {
            return;
        };
        p.restore.give_up();
        for (_, host, _, _) in p.editors.drain(..) {
            p.restore.missed(&host);
        }
        self.pending_done(&p, window, cx);
    }

    /// Everything arrived or the wait ended: one notice for what did not come back.
    fn pending_done(&mut self, p: &Pending, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(notice) = p.restore.notice(&host_label) {
            window.push_notification(notice, cx);
        }
        self.remember(cx);
    }

    /// Docks `view` beside the focused card (or as the only one).
    pub(super) fn dock_view(
        &mut self,
        view: Arc<dyn PanelView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.focused_node(cx);
        let id = view.panel_id(cx);
        let empty = self
            .dock
            .read(cx)
            .layout(DockPlacement::Center)
            .is_none_or(|t| t.panels().next().is_none());
        self.dock.update(cx, |dock, cx| {
            if empty {
                dock.set_center(DockLayout::tabs().panel_view(view, cx), window, cx);
                return;
            }
            dock.add_panel_view(view, DockPlacement::Center, None, window, cx);
            let node = anchor.or_else(|| {
                dock.layout(DockPlacement::Center)
                    .map(|tree| tree.root().id())
            });
            if let Some(node) = node {
                dock.move_panel(
                    id,
                    InsertTarget::Split {
                        node,
                        placement: Placement::Right,
                        size: None,
                    },
                    window,
                    cx,
                );
            }
        });
    }

    /// The content area's size (logical px) for turning layout weights into sizes.
    pub(super) fn content_extent(&self, window: &Window) -> (f32, f32) {
        let size = window.viewport_size();
        let mut w = f32::from(size.width) - 2. * GAP;
        if self.sidebar_visible && !self.focus_mode {
            w -= f32::from(self.sidebar_width) + GAP;
        }
        if self.explorer_visible {
            w -= f32::from(self.explorer_width) + GAP;
        }
        let h = f32::from(size.height) - TITLE_HEIGHT - if self.focus_mode { 0. } else { 36. };
        (w.max(200.), h.max(150.))
    }
}

/// A dock layout from a tree of views; weights become sizes within `extent` (w, h).
pub(super) fn dock_layout(tree: &Node<View>, extent: (f32, f32), cx: &App) -> DockLayout {
    match tree {
        Node::Split { axis, children } => {
            let row = *axis == LayoutAxis::Row;
            let mut layout = if row {
                DockLayout::h_split()
            } else {
                DockLayout::v_split()
            };
            for c in children {
                let child_extent = if row {
                    (extent.0 * c.size, extent.1)
                } else {
                    (extent.0, extent.1 * c.size)
                };
                let size = if row { child_extent.0 } else { child_extent.1 };
                layout = layout.child(dock_layout(&c.node, child_extent, cx), Some(px(size)));
            }
            layout
        }
        Node::Card((_, view)) => DockLayout::tabs().panel_view(view.clone(), cx),
        Node::Tabs { cards, active } => {
            let mut layout = DockLayout::tabs();
            for (_, view) in cards {
                layout = layout.panel_view(view.clone(), cx);
            }
            layout.active_index(*active as usize)
        }
    }
}
