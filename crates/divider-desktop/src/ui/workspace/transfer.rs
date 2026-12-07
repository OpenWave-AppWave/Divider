//! Cards between windows (spec 021 US4–US5): new windows, tear-off by dragging a card header
//! or a title-bar tab out of the window (Shift: the card's split group), and the palette's
//! "Move card / group to …" commands. Terminal cards move live (research R12); editor cards
//! reopen their files in the target with any unsaved text; diff cards are rebuilt.

use std::sync::Arc;

use gpui_kit::base::dock::PanelView;
use gpui_kit::component::dock::DragPanel;

use super::persist::dock_layout;
use super::*;
use crate::ui::editor::Unsaved;
use crate::ui::shell::Registered;
use crate::ui::window::{self as window_ui, Place};
use crate::windowing::layout::{Axis as LayoutAxis, Child, Node};
use crate::windowing::placement::Opening;
use crate::windowing::tearoff::{Landing, Release, classify_drop};
use crate::windowing::{Point, monitor_at};

/// A card on its way to another window.
pub(crate) enum Carried {
    /// The live pane: its attachment and emulator keep running.
    Terminal(Entity<TerminalPane>),
    /// The files of an editor card, each with its unsaved text, and the active one.
    Editor {
        host: String,
        client: Option<divider_client::Client>,
        files: Vec<(String, Option<Unsaved>)>,
        active: usize,
    },
    /// A diff card's descriptor (it is read again from the host).
    Diff(DiffTarget),
}

/// Where cards go.
pub(crate) enum Target {
    Window(u64),
    /// A new window at this place (`None`: the platform's default place).
    New(Option<Place>),
}

/// A title-bar tab being dragged (tear-off source; the dock ignores it).
#[derive(Clone)]
pub struct TabDrag {
    panel: PanelId,
    label: SharedString,
}

impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx);
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(px(RADIUS_SM))
            .bg(look.fill(Surface::Overlay))
            .border_1()
            .border_color(look.edge_outer)
            .text_size(px(TEXT_SMALL))
            .text_color(look.text)
            .child(self.label.clone())
    }
}

impl TabDrag {
    #[must_use]
    pub fn new(panel: PanelId, label: SharedString) -> Self {
        Self { panel, label }
    }

    /// The drag began: it is the window's tear-off until the mouse goes up.
    pub fn started(&self, window: &Window, cx: &mut App) -> Entity<Self> {
        drag_started(self.panel, window, cx);
        cx.new(|_| self.clone())
    }
}

/// A card drag started in `window` (a header or a title-bar tab): remembered until the mouse
/// is released (data-model.md TearOff).
pub fn drag_started(panel: PanelId, window: &Window, cx: &mut App) {
    let Some(shell) = crate::ui::shell::try_shell(cx) else {
        return;
    };
    let handle = window.window_handle();
    shell.update(cx, |s, _| {
        let source = s
            .windows()
            .iter()
            .find(|w| w.handle == handle)
            .map(|w| w.id);
        s.tear = source.map(|id| (id, panel));
    });
}

impl Workspace {
    /// Ctrl+Shift+N (FR-023): a new window cascaded from this one, with a new terminal on this
    /// computer.
    pub fn new_window(&mut self, cx: &mut Context<Self>) {
        let shell = self.shell.clone();
        let handle = self.shell.read(cx).window(self.id).map(|w| w.handle);
        cx.defer(move |cx| {
            let place = handle
                .and_then(|h| h.update(cx, |_, window, cx| cascade_place(window, cx)).ok())
                .flatten();
            let id = crate::windowing::state::new_id(&shell.read(cx).ids());
            window_ui::open(
                &shell,
                WindowKind::Normal,
                id,
                place,
                cx,
                |ws, window, cx| {
                    ws.new_shell(window, cx);
                },
            );
        });
    }

    /// The card with keyboard focus (or last focused), as a dock panel.
    fn focused_card(&self, window: &Window, cx: &App) -> Option<PanelId> {
        self.focused_panel(window, cx)
    }

    /// What moves for `panel`: the card alone, or its split group (research D1), and whether
    /// something stays behind.
    fn moving(&self, panel: PanelId, group: bool, cx: &App) -> Option<(Node<PanelId>, bool)> {
        let tree = self.panel_tree(cx)?;
        let index = tree.position(|p| *p == panel)?;
        let part = if group {
            tree.group_of(index)?.clone()
        } else {
            Node::Card(panel)
        };
        let leaves = part.leaf_count() < tree.leaf_count();
        Some((part, leaves))
    }

    /// Palette "Move card / group to new window" and "… to window n" (FR-034).
    pub fn move_focused(
        &mut self,
        group: bool,
        to: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .explorer
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
        {
            if let Some(to) = to {
                self.move_explorer(to, cx);
            }
            return;
        }
        let Some(panel) = self.focused_card(window, cx) else {
            window.push_notification(Notification::info("Focus a card first"), cx);
            return;
        };
        let Some((part, leaves)) = self.moving(panel, group, cx) else {
            return;
        };
        let target = match to {
            Some(id) => Target::Window(id),
            None if leaves => Target::New(cascade_place(window, cx)),
            // The window's only card stays (FR-033).
            None => {
                window.push_notification(
                    Notification::info("This is everything the window holds"),
                    cx,
                );
                return;
            }
        };
        self.move_out(&part, target, window, cx);
    }

    /// "Move card to window…": the other windows to choose from.
    pub fn pick_move_target(&mut self, group: bool, window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<(u64, String)> = self
            .shell
            .read(cx)
            .windows()
            .iter()
            .enumerate()
            .filter(|(_, w)| w.id != self.id)
            .map(|(n, w)| {
                let label = match w.kind {
                    WindowKind::Quake => "Quake window".to_owned(),
                    WindowKind::Normal => {
                        let card = w
                            .workspace
                            .upgrade()
                            .map(|ws| ws.read(cx).focused_label(cx))
                            .unwrap_or_default();
                        format!("Window {} — {card}", n + 1)
                    }
                };
                (w.id, label)
            })
            .collect();
        if targets.is_empty() {
            window.push_notification(Notification::info("No other window is open"), cx);
            return;
        }
        let ws = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let mut list = v_flex().gap(px(4.));
            for (id, label) in &targets {
                let (ws, id) = (ws.clone(), *id);
                list = list.child(
                    Button::new(ElementId::Name(format!("move-to-{id}").into()))
                        .ghost()
                        .label(label.clone())
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let _ = ws.update(cx, |ws, cx| {
                                ws.move_focused(group, Some(id), window, cx);
                            });
                        }),
                );
            }
            overlay_dialog(dialog, cx)
                .title(if group {
                    "Move group to window"
                } else {
                    "Move card to window"
                })
                .w(px(420.))
                .child(list)
        });
    }

    /// The palette's window commands (contracts/desktop.md "Palette commands").
    pub(super) fn window_commands(&self, cx: &App) -> Vec<(&'static str, PaletteCommand)> {
        let mut commands = vec![
            ("New window", PaletteCommand::NewWindow),
            ("Toggle full screen", PaletteCommand::FullScreen),
            ("Toggle focus mode", PaletteCommand::FocusMode),
        ];
        if self.kind == Kind::Live || self.kind == Kind::Demo {
            commands.extend([
                (
                    "Move card to new window",
                    PaletteCommand::Move {
                        group: false,
                        to: None,
                    },
                ),
                (
                    "Move card to window…",
                    PaletteCommand::MoveTo { group: false },
                ),
                (
                    "Move group to new window",
                    PaletteCommand::Move {
                        group: true,
                        to: None,
                    },
                ),
                (
                    "Move group to window…",
                    PaletteCommand::MoveTo { group: true },
                ),
            ]);
        }
        if crate::ui::quake::available(cx) {
            commands.push(("Toggle quake window", PaletteCommand::Quake));
        }
        commands.push(("Quit Divider", PaletteCommand::Quit));
        commands
    }

    /// The focused card's label ("Window n — <label>").
    fn focused_label(&self, cx: &App) -> String {
        if let Some(pane) = self
            .selected
            .and_then(|id| self.panes.iter().find(|p| p.entity_id() == id))
        {
            return pane.read(cx).label(cx).to_string();
        }
        self.editor_cards
            .first()
            .map(|c| c.read(cx).title_text(cx))
            .unwrap_or_else(|| "empty".to_owned())
    }

    /// The explorer's host, root and mode go to window `to`, which shows it; this window hides
    /// its own (CardTransfer `Explorer`).
    fn move_explorer(&mut self, to: u64, cx: &mut Context<Self>) {
        let Some(target) = self.shell.read(cx).window(to).cloned() else {
            return;
        };
        let (pinned, mode) = self.explorer.read(cx).remembered();
        let host = self.explorer.read(cx).host().to_owned();
        self.explorer_visible = false;
        self.explorer.update(cx, |e, cx| e.set_shown(false, cx));
        self.remember(cx);
        cx.notify();
        cx.defer(move |cx| {
            let _ = target.handle.update(cx, |_, window, cx| {
                window.activate_window();
                let _ = target.workspace.update(cx, |ws, cx| {
                    ws.explorer_visible = true;
                    let pinned =
                        pinned.or_else(|| (!host.is_empty()).then(|| (host, String::new())));
                    ws.explorer.update(cx, |e, cx| {
                        e.set_shown(true, cx);
                        e.restore_state(
                            pinned
                                .as_ref()
                                .filter(|(_, r)| !r.is_empty())
                                .map(|(h, r)| (h.as_str(), r.clone())),
                            mode,
                            cx,
                        );
                    });
                    ws.remember(cx);
                    cx.notify();
                });
            });
        });
    }

    /// Moves `part` out of this window to `target`.
    pub(crate) fn move_out(
        &mut self,
        part: &Node<PanelId>,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(carried) = self.take_out(part, window, cx) else {
            return;
        };
        let shell = self.shell.clone();
        match target {
            Target::Window(id) => {
                let Some(w) = shell.read(cx).window(id).cloned() else {
                    return;
                };
                cx.defer(move |cx| {
                    let _ = w.handle.update(cx, |_, window, cx| {
                        let _ = w
                            .workspace
                            .update(cx, |ws, cx| ws.put_in(carried, window, cx));
                        crate::ui::platform::bring_to_front(window);
                    });
                });
            }
            Target::New(place) => {
                cx.defer(move |cx| {
                    let id = crate::windowing::state::new_id(&shell.read(cx).ids());
                    window_ui::open(
                        &shell,
                        WindowKind::Normal,
                        id,
                        place,
                        cx,
                        move |ws, window, cx| {
                            ws.put_in(carried, window, cx);
                        },
                    );
                });
            }
        }
    }

    /// Takes `part`'s cards out of this window (the dock forgets them without closing them).
    fn take_out(
        &mut self,
        part: &Node<PanelId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Node<Carried>> {
        let carried = part.clone().filter_map(&mut |panel| {
            if let Some(i) = self
                .panes
                .iter()
                .position(|p| PanelId::from(p.entity_id()) == panel)
            {
                let pane = self.panes.remove(i);
                let id = pane.entity_id();
                self.opened.remove(&id);
                self.card_subscriptions.remove(&id);
                self.pane_refs.remove(&id);
                if self.selected == Some(id) {
                    self.selected = None;
                }
                pane.update(cx, |p, _| p.set_moving());
                self.dock
                    .update(cx, |dock, cx| dock.remove_panel(pane.clone(), window, cx));
                return Some(Carried::Terminal(pane));
            }
            if let Some(i) = self
                .editor_cards
                .iter()
                .position(|c| PanelId::from(c.entity_id()) == panel)
            {
                let card = self.editor_cards.remove(i);
                let id = card.entity_id();
                self.card_focus.retain(|c| *c != id);
                self.card_subscriptions.remove(&id);
                let (host, client, files, active) = {
                    let c = card.read(cx);
                    let active_doc = c.active_doc();
                    let mut host = None;
                    let mut client = None;
                    let mut files = Vec::new();
                    let mut active = 0;
                    for doc in c.docs() {
                        let d = doc.read(cx);
                        if host.get_or_insert_with(|| d.host.clone()) != &d.host {
                            continue;
                        }
                        client = client.or(d.client.clone());
                        if active_doc.as_ref() == Some(doc) {
                            active = files.len();
                        }
                        files.push((d.path.clone(), d.unsaved_text(cx)));
                    }
                    (host, client, files, active)
                };
                // Its documents close with it here (nothing asks: the text travels along).
                self.dock
                    .update(cx, |dock, cx| dock.remove_panel(card, window, cx));
                return Some(Carried::Editor {
                    host: host?,
                    client,
                    files,
                    active,
                });
            }
            if let Some(i) = self
                .diff_cards
                .iter()
                .position(|c| PanelId::from(c.entity_id()) == panel)
            {
                let card = self.diff_cards.remove(i);
                let id = card.entity_id();
                self.diff_focus.retain(|c| *c != id);
                self.card_subscriptions.remove(&id);
                let target = card.read(cx).target.clone();
                self.dock
                    .update(cx, |dock, cx| dock.remove_panel(card, window, cx));
                return Some(Carried::Diff(target));
            }
            None
        })?;
        self.refresh_pane_rows(cx);
        if let Some(pane) = self.panes.first().cloned() {
            self.focus_pane(&pane, window, cx);
        } else {
            self.sync(cx);
        }
        self.remember(cx);
        cx.notify();
        Some(carried)
    }

    /// Takes cards from another window: beside the focused card (below it when that card is
    /// taller than wide), a group with its arrangement; the first card gets focus.
    pub(crate) fn put_in(
        &mut self,
        carried: Node<Carried>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut diffs = Vec::new();
        let mut first: Option<PanelId> = None;
        let views = carried.filter_map(&mut |card| {
            let view: (PanelId, Arc<dyn PanelView>) = match card {
                Carried::Terminal(pane) => {
                    pane.update(cx, |p, cx| p.rebind(window, cx));
                    self.track(&pane, window, cx);
                    self.panes.push(pane.clone());
                    (PanelId::from(pane.entity_id()), panel_handle(pane))
                }
                Carried::Editor {
                    host,
                    client,
                    files,
                    active,
                } => {
                    let client = client.or_else(|| crate::remote::connected_client(&host));
                    let card = self.editor_card(window, cx);
                    let mut docs = Vec::new();
                    for (path, unsaved) in files {
                        let request = OpenRequest {
                            host: host.clone(),
                            path,
                            client: client.clone(),
                            goto: None,
                            mode: OpenMode::Pinned,
                            origin: None,
                        };
                        let hub = self
                            .registry
                            .update(cx, |r, cx| r.hub(&host, client.clone(), cx));
                        let registry = self.registry.downgrade();
                        let doc = cx.new(|cx| {
                            let mut d = Document::new(&request, hub, registry, window, cx);
                            if let Some(unsaved) = unsaved {
                                d.carry(unsaved);
                            }
                            d
                        });
                        card.update(cx, |c, cx| c.add(doc.clone(), OpenMode::Pinned, window, cx));
                        docs.push(doc);
                    }
                    if let Some(doc) = docs.get(active).or(docs.first()) {
                        card.update(cx, |c, cx| c.show(doc, OpenMode::Pinned, window, cx));
                    }
                    (PanelId::from(card.entity_id()), panel_handle(card))
                }
                Carried::Diff(target) => {
                    diffs.push(target);
                    return None;
                }
            };
            first.get_or_insert(view.0);
            Some(view)
        });
        if let Some(views) = views {
            self.dock_group(views, window, cx);
        }
        for target in diffs {
            let client = crate::remote::connected_client(&target.host);
            self.open_diff(target, client, true, window, cx);
        }
        self.refresh_pane_rows(cx);
        if let Some(id) = first {
            self.active_panel = Some(id);
            if let Some(pane) = self
                .panes
                .iter()
                .find(|p| PanelId::from(p.entity_id()) == id)
                .cloned()
            {
                self.focus_pane(&pane, window, cx);
            } else if let Some(view) = self.dock.read(cx).panel(id).cloned() {
                view.focus_handle(cx).focus(window, cx);
            }
        }
        self.sync(cx);
        self.remember(cx);
        cx.notify();
    }

    /// Docks arriving views: alone into an empty dock as they are; one card beside the focused
    /// card; a group beside everything, keeping its arrangement.
    fn dock_group(
        &mut self,
        views: Node<(PanelId, Arc<dyn PanelView>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let extent = self.content_extent(window);
        let existing = self.panel_tree(cx).and_then(|tree| {
            let dock = self.dock.read(cx);
            tree.filter_map(&mut |id| dock.panel(id).cloned().map(|v| (id, v)))
        });
        let layout = match (existing, views) {
            (None, views) => views,
            (Some(_), Node::Card((id, view))) => {
                let below = self.focused_taller_than_wide(cx);
                self.dock_card(id, view, below, window, cx);
                return;
            }
            (Some(existing), views) => Node::Split {
                axis: LayoutAxis::Row,
                children: vec![
                    Child {
                        size: 0.5,
                        node: existing,
                    },
                    Child {
                        size: 0.5,
                        node: views,
                    },
                ],
            },
        };
        let layout = dock_layout(&layout, extent, cx);
        self.dock
            .update(cx, |dock, cx| dock.set_center(layout, window, cx));
    }

    /// The focused card is taller than wide (a moved card then goes below it).
    fn focused_taller_than_wide(&self, cx: &App) -> bool {
        let Some(node) = self.focused_node(cx) else {
            return false;
        };
        self.geometry
            .borrow()
            .groups
            .get(&node)
            .is_some_and(|b| b.size.height > b.size.width)
    }

    fn dock_card(
        &mut self,
        id: PanelId,
        view: Arc<dyn PanelView>,
        below: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.focused_node(cx);
        self.dock.update(cx, |dock, cx| {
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
                        placement: if below {
                            Placement::Bottom
                        } else {
                            Placement::Right
                        },
                        size: None,
                    },
                    window,
                    cx,
                );
            }
        });
    }

    // ----- tear-off by dragging (research R11) ---------------------------------------------

    /// The Divider window (other than this one) under a point of this window, topmost first.
    fn window_under(
        &self,
        position: gpui_kit::Point<Pixels>,
        window: &Window,
        cx: &mut App,
    ) -> Option<Registered> {
        let windows: Vec<Registered> = self
            .shell
            .read(cx)
            .windows()
            .iter()
            .filter(|w| w.id != self.id)
            .cloned()
            .collect();
        // Windows: the real z-order (a foreign window on top means "nothing").
        if let Some(cursor) = crate::ui::platform::cursor_screen() {
            let top = crate::ui::platform::top_window_at(cursor);
            return windows
                .into_iter()
                .find(|w| w.hwnd.is_some() && w.hwnd == top);
        }
        let origin = window.bounds().origin;
        let screen = gpui_kit::point(origin.x + position.x, origin.y + position.y);
        windows.into_iter().find(|w| {
            w.handle
                .update(cx, |_, win, _| win.bounds().contains(&screen))
                .unwrap_or(false)
        })
    }

    /// A card drag moves outside this window: the Divider window under it shows the drop
    /// highlight.
    pub(super) fn tear_hover(
        &mut self,
        position: gpui_kit::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shell.read(cx).tear.is_none_or(|(id, _)| id != self.id) {
            return;
        }
        let size = window.viewport_size();
        let inside = position.x >= px(0.)
            && position.y >= px(0.)
            && position.x < size.width
            && position.y < size.height;
        let hit = if inside {
            None
        } else {
            self.window_under(position, window, cx)
        };
        self.set_hover(hit.map(|w| w.id), cx);
    }

    /// The mouse went up after a card drag (data-model.md TearOff `classify_drop`).
    pub(super) fn tear_release(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tear = self.shell.update(cx, |s, _| s.tear.take());
        self.set_hover(None, cx);
        let Some((source, panel)) = tear else {
            return;
        };
        if source != self.id {
            return;
        }
        let position = event.position;
        let size = window.viewport_size();
        let inside = position.x >= px(0.)
            && position.y >= px(0.)
            && position.x < size.width
            && position.y < size.height;
        if inside {
            return;
        }
        let Some((part, leaves)) = self.moving(panel, event.modifiers.shift, cx) else {
            return;
        };
        let hit = self.window_under(position, window, cx).map(|w| w.id);
        let bounds = window_ui::rect(window.bounds());
        let cursor = Point {
            x: bounds.x + f32::from(position.x),
            y: bounds.y + f32::from(position.y),
        };
        let (monitors, displays) = window_ui::monitors(cx);
        let monitor = monitor_at(&monitors, cursor);
        let release = Release {
            inside_source_viewport: false,
            hit,
            source: self.id,
            leaves_something: leaves,
            cursor,
            source_size: bounds.size(),
            cursor_work_area: monitor.map(|m| monitors[m].work_area),
        };
        match classify_drop(&release) {
            Landing::Window(id) => self.move_out(&part, Target::Window(id), window, cx),
            Landing::NewWindow(rect) => {
                let place = rect.zip(monitor).map(|(bounds, monitor)| {
                    Place::on(
                        Opening {
                            monitor,
                            bounds,
                            maximized: false,
                        },
                        &displays,
                    )
                });
                self.move_out(&part, Target::New(place), window, cx);
            }
            Landing::InWindow | Landing::Nothing => {}
        }
    }

    /// The root's listeners for card drags leaving the window.
    pub(super) fn tear_listeners(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_drag_move(
            cx.listener(|this, e: &DragMoveEvent<DragPanel>, window, cx| {
                this.tear_hover(e.event.position, window, cx);
            }),
        )
        .on_drag_move(cx.listener(|this, e: &DragMoveEvent<TabDrag>, window, cx| {
            this.tear_hover(e.event.position, window, cx);
        }))
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, e: &MouseUpEvent, window, cx| this.tear_release(e, window, cx)),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                // Released inside: the dock's own docking handled it.
                if this
                    .shell
                    .read(cx)
                    .tear
                    .is_some_and(|(id, _)| id == this.id)
                {
                    this.shell.update(cx, |s, _| s.tear = None);
                    this.set_hover(None, cx);
                }
            }),
        )
    }

    /// The drop highlight goes to window `hover` (and off everywhere else). This window is
    /// set directly: it is being updated, so reading it through its entity would panic.
    fn set_hover(&mut self, hover: Option<u64>, cx: &mut Context<Self>) {
        let on = hover == Some(self.id);
        if self.drop_target != on {
            self.drop_target = on;
            cx.notify();
        }
        let me = self.id;
        let windows: Vec<Registered> = self.shell.read(cx).windows().to_vec();
        for w in windows.into_iter().filter(|w| w.id != me) {
            let on = Some(w.id) == hover;
            if let Some(ws) = w.workspace.upgrade()
                && ws.read(cx).drop_target != on
            {
                ws.update(cx, |ws, cx| {
                    ws.drop_target = on;
                    cx.notify();
                });
            }
        }
    }
}

/// A new window's place: this window's bounds + 25 px on its monitor (research R6 step 6).
fn cascade_place(window: &Window, cx: &App) -> Option<Place> {
    let (monitors, displays) = window_ui::monitors(cx);
    let display = window.display(cx)?;
    let index = displays.iter().position(|d| d.id() == display.id())?;
    let bounds = crate::windowing::placement::cascade(
        window_ui::rect(window.bounds()),
        &monitors[index].work_area,
    );
    Some(Place::on(
        Opening {
            monitor: index,
            bounds,
            maximized: false,
        },
        &displays,
    ))
}
