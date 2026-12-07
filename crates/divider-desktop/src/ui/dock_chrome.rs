//! Pane management chrome over gpui-kit's dock: the split borders (text-coloured on hover and
//! while dragged, double-click equalizes the split), the laid-out bounds of every split and
//! card (keyboard resize and swap read them), and the card header pieces every dock card shares
//! (drag to another card's edge or centre, double-click and the zoom button, the close button).
//!
//! The dock itself (resizable splits, drop zones, zoom, tab close) is gpui-kit's; this wraps its
//! skin and adds only what it lacks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{ResizeHandleContext, ResizeHandleRenderer, ResizeHandleState, h_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{
    BasePanelView, DockArea, DockAreaRenderer, DockContext, DockPlacement, DockSkin, DragPanel,
    DropIndicator, NodeId, PaneRef, PanelId, PanelState, TabGroup, TabGroupContext,
    TabGroupRenderer,
};
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::glass::Surface;
use crate::panes::{self, Rect};
use crate::ui::theme::{Look, RADIUS_SM, TEXT_SMALL};
use crate::ui::workspace::{ClosePane, ZoomPane};

/// Where the dock last laid out each split and each card's tab group.
#[derive(Default)]
pub struct Geometry {
    pub splits: HashMap<NodeId, (Axis, Bounds<Pixels>)>,
    pub groups: HashMap<NodeId, Bounds<Pixels>>,
}

impl Geometry {
    /// The laid-out size of `node` along `axis`.
    pub fn extent(&self, node: NodeId, axis: Axis) -> Option<f32> {
        let bounds = self
            .groups
            .get(&node)
            .or_else(|| self.splits.get(&node).map(|(_, b)| b))?;
        Some(f32::from(match axis {
            Axis::Horizontal => bounds.size.width,
            Axis::Vertical => bounds.size.height,
        }))
    }
}

/// Window bounds as a plain rectangle.
#[must_use]
pub fn rect(b: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        w: f32::from(b.size.width),
        h: f32::from(b.size.height),
    }
}

/// Records `bounds` of whatever it is laid over, every frame.
fn recorder(record: impl Fn(Bounds<Pixels>) + 'static) -> impl IntoElement {
    canvas(move |b, _, _| record(b), |_, _, _, _| {})
        .absolute()
        .size_full()
}

/// The painted line of a resize border: nothing at rest, text colour on hover (the system has
/// no accent hue) and stronger while held or dragged.
pub fn border_line(handle: &ResizeHandleContext, cx: &App) -> Div {
    let alpha = match handle.state() {
        ResizeHandleState::Idle => 0.,
        ResizeHandleState::Hovered => 0.45,
        ResizeHandleState::Pressed | ResizeHandleState::Dragging => 0.9,
    };
    let line = div()
        .flex_none()
        .rounded_full()
        .bg(Look::get(cx).text.opacity(alpha));
    // Two pixels on the band's one-pixel line, half a pixel overhanging each side.
    match handle.axis() {
        Axis::Horizontal => line.w(px(2.)).h_full().ml(px(-0.5)),
        Axis::Vertical => line.h(px(2.)).w_full().mt(px(-0.5)),
    }
}

/// [`border_line`] as a handle appearance, for the side cards' edges.
pub fn border_appearance() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| Some(border_line(handle, cx).into_any_element()))
}

/// gpui-kit's dock skin with this app's split borders and the geometry recorder.
pub struct PaneSkin {
    skin: Rc<DockSkin>,
    geometry: Rc<RefCell<Geometry>>,
    area: WeakEntity<DockArea>,
}

impl PaneSkin {
    /// The workspace dock wearing this skin, and the geometry it records into.
    pub fn dock_area(
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<DockArea>, Rc<DockSkin>, Rc<RefCell<Geometry>>) {
        let geometry = Rc::new(RefCell::new(Geometry::default()));
        let mut skin = None;
        let area = cx.new(|cx| {
            let inner = DockSkin::new(cx);
            skin = Some(inner.clone());
            let renderer = Rc::new(PaneSkin {
                skin: inner,
                geometry: geometry.clone(),
                area: cx.weak_entity(),
            });
            DockArea::new("workspace", Some(1), window, cx).with_renderer(renderer)
        });
        // The closure above runs before `cx.new` returns.
        let skin = skin.expect("the skin is built inside the constructor");
        (area, skin, geometry)
    }
}

/// The laid-out sizes of the split `node`'s children along its axis (two or more).
pub fn child_sizes(dock: &DockArea, geometry: &Geometry, node: NodeId) -> Option<Vec<f32>> {
    let found = dock.layout(DockPlacement::Center)?.find_node(node)?;
    let PaneRef::Split { axis, children, .. } = found.kind() else {
        return None;
    };
    let sizes = children
        .iter()
        .map(|child| geometry.extent(child.id(), axis))
        .collect::<Option<Vec<f32>>>()?;
    (sizes.len() > 1).then_some(sizes)
}

/// Double-click on a split border at `position`: that split's children get equal sizes.
fn equalize_at(
    geometry: &RefCell<Geometry>,
    area: &WeakEntity<DockArea>,
    axis: Axis,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(area) = area.upgrade() else {
        return;
    };
    let sizes = {
        let g = geometry.borrow();
        let tree = area.read(cx).layout(DockPlacement::Center);
        // Splits that left the tree keep their last bounds here; only live ones count.
        let splits: Vec<(u64, bool, Rect)> = g
            .splits
            .iter()
            .filter(|(id, _)| tree.is_some_and(|t| t.find_node(**id).is_some()))
            .map(|(id, (a, b))| (id.as_u64(), *a == Axis::Horizontal, rect(*b)))
            .collect();
        panes::split_at(
            &splits,
            f32::from(position.x),
            f32::from(position.y),
            axis == Axis::Horizontal,
        )
        .and_then(|raw| g.splits.keys().copied().find(|id| id.as_u64() == raw))
        .and_then(|node| Some((node, child_sizes(area.read(cx), &g, node)?)))
    };
    let Some((node, sizes)) = sizes else {
        return;
    };
    let sizes = panes::equalize(&sizes).into_iter().map(px).collect();
    area.update(cx, |dock, cx| dock.set_split_sizes(node, sizes, window, cx));
}

impl DockAreaRenderer for PaneSkin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        DockAreaRenderer::frame(&*self.skin, window, cx)
    }

    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let geometry = self.geometry.clone();
        DockAreaRenderer::split_frame(&*self.skin, node, axis, window, cx).child(recorder(
            move |b| {
                geometry.borrow_mut().splits.insert(node, (axis, b));
            },
        ))
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        DockAreaRenderer::center_frame(&*self.skin, window, cx)
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let axis = handle.axis();
        let (geometry, area) = (self.geometry.clone(), self.area.clone());
        // The band is 9 px around the one-pixel line this is drawn in; the overlay covers it so
        // a double-click anywhere on the band lands.
        let overlay = div()
            .absolute()
            .map(|d| match axis {
                Axis::Horizontal => d.top_0().bottom_0().left(px(-4.)).w(px(9.)),
                Axis::Vertical => d.left_0().right_0().top(px(-4.)).h(px(9.)),
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if event.click_count == 2 {
                    equalize_at(&geometry, &area, axis, event.position, window, cx);
                }
            });
        Some(
            div()
                .relative()
                .flex_none()
                .flex()
                .map(|d| match axis {
                    Axis::Horizontal => d.w(px(1.)).h_full(),
                    Axis::Vertical => d.h(px(1.)).w_full(),
                })
                .child(border_line(handle, cx))
                .child(overlay)
                .into_any_element(),
        )
    }

    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        DockAreaRenderer::closed_dock_extent(&*self.skin, placement)
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        DockAreaRenderer::render_dock(&*self.skin, dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        DockAreaRenderer::build_placeholder(&*self.skin, state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(GroupSkin {
            inner: DockAreaRenderer::tab_group_renderer(&*self.skin),
            geometry: self.geometry.clone(),
        })
    }
}

/// gpui-kit's tab group skin plus the bounds recorder.
struct GroupSkin {
    inner: Rc<dyn TabGroupRenderer>,
    geometry: Rc<RefCell<Geometry>>,
}

impl TabGroupRenderer for GroupSkin {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        let (geometry, node) = (self.geometry.clone(), group.node());
        self.inner
            .frame(group, window, cx)
            .child(recorder(move |b| {
                geometry.borrow_mut().groups.insert(node, b);
            }))
    }

    fn content_frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.inner.content_frame(group, window, cx)
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_tab_bar(group, window, cx)
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_active_panel(panel, group, window, cx)
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.inner.render_empty(group, window, cx)
    }
}

/// The dock tab group a card sits in (the dock tells the card through `Panel::on_added_to`),
/// and whether that group fills the dock.
#[derive(Default)]
pub struct Slot {
    group: Option<WeakEntity<TabGroup>>,
    zoomed: bool,
}

impl Slot {
    pub fn added_to(&mut self, group: WeakEntity<TabGroup>) {
        self.group = Some(group);
    }

    pub fn set_zoomed(&mut self, zoomed: bool) {
        self.zoomed = zoomed;
    }

    #[must_use]
    pub fn zoomed(&self) -> bool {
        self.zoomed
    }

    /// The group's node, which a header drag names as its source.
    #[must_use]
    pub fn node(&self, cx: &App) -> Option<NodeId> {
        Some(self.group.as_ref()?.upgrade()?.read(cx).node())
    }

    /// Something that zooms this card's group in or out (the zoom button, a header
    /// double-click); gpui-kit's dock then fills or gives back the area.
    fn zoom_toggle(&self) -> impl Fn(&mut Window, &mut App) + 'static {
        let group = self.group.clone();
        move |window, cx| {
            if let Some(group) = group.as_ref().and_then(WeakEntity::upgrade) {
                group.update(cx, |group, cx| group.toggle_zoom(window, cx));
            }
        }
    }
}

/// A card header: dragging it moves the card (gpui-kit's dock shows the drop zones: left,
/// right, top, bottom, or centre as a tab), a double-click zooms it.
pub fn header(
    header: Stateful<Div>,
    panel: PanelId,
    slot: &Slot,
    label: SharedString,
    cx: &App,
) -> Stateful<Div> {
    let zoom = slot.zoom_toggle();
    header
        .cursor_grab()
        .when_some(slot.node(cx), |s, node| {
            s.on_drag(
                DragPanel::new(panel, node),
                move |drag, offset, window, cx| {
                    cx.stop_propagation();
                    // Released outside the window, the card tears off (spec 021).
                    crate::ui::workspace::transfer::drag_started(panel, window, cx);
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(size(px(180.), px(30.)));
                    let label = label.clone();
                    cx.new(|_| DragPreview { label })
                },
            )
        })
        .on_click(move |event, window, cx| {
            if event.click_count() == 2 {
                zoom(window, cx);
            }
        })
}

/// A card header's trailing buttons: zoom toggle and close. `on_close` is the card's own close
/// (an editor asks about unsaved changes first; a terminal's session keeps running).
pub fn controls(
    slot: &Slot,
    close_tip: &'static str,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (zoomed, zoom) = (slot.zoomed(), slot.zoom_toggle());
    h_flex()
        .flex_none()
        .gap(px(2.))
        .child(
            Button::new("card-zoom")
                .ghost()
                .xsmall()
                .icon(if zoomed {
                    IconName::Minimize
                } else {
                    IconName::Maximize
                })
                .tooltip_with_action(
                    if zoomed { "Restore size" } else { "Zoom" },
                    &ZoomPane,
                    None,
                )
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    zoom(window, cx);
                }),
        )
        .child(
            Button::new("card-close")
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip_with_action(close_tip, &ClosePane, None)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_close(window, cx);
                }),
        )
}

/// What follows the pointer while a card is dragged by its header.
struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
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
