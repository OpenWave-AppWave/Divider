//! Spaces, tabs and split trees (data-model.md), their geometry, and the
//! saved form the host keeps (`layout.set`, key `tui`).

use std::collections::{HashMap, HashSet};

use ratatui::layout::Rect;
use serde::{Deserialize, Serialize};

use super::keys::Dir;

pub type PaneId = u64;

/// Ratios are permille of the split's length.
const RATIO_MIN: u16 = 100;
const RATIO_MAX: u16 = 900;
const RATIO_STEP: u16 = 50;
/// A pane needs its two border cells plus one of content.
const MIN_CELLS: u16 = 3;
/// Saved trees deeper than this are dropped on restore (untrusted input).
const MAX_DEPTH: usize = 16;
pub const SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// `a` left of `b`.
    Right,
    /// `a` above `b`.
    Down,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaf {
    pub id: PaneId,
    pub session: u64,
    /// The session's `created_ms`: with the id it names one session forever.
    pub created: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Leaf(Leaf),
    Split {
        axis: Axis,
        ratio: u16,
        a: Box<Node>,
        b: Box<Node>,
    },
}

/// A draggable boundary between the two children of a split.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Divider {
    /// From the root: `false` = `a`, `true` = `b`.
    pub path: Vec<bool>,
    pub axis: Axis,
    /// The split's whole area.
    pub area: Rect,
    /// First column (row) of `b`; `at - 1` is the last of `a`.
    pub at: u16,
}

impl Divider {
    /// Whether a cell lies on the two border lines that meet here.
    pub fn hit(&self, x: u16, y: u16) -> bool {
        let a = self.area;
        match self.axis {
            Axis::Right => (x == self.at || x + 1 == self.at) && y >= a.y && y < a.bottom(),
            Axis::Down => (y == self.at || y + 1 == self.at) && x >= a.x && x < a.right(),
        }
    }

    /// The ratio that puts the boundary at cell `x` (or `y`).
    pub fn ratio_at(&self, x: u16, y: u16) -> u16 {
        let (start, len, pos) = match self.axis {
            Axis::Right => (self.area.x, self.area.width, x),
            Axis::Down => (self.area.y, self.area.height, y),
        };
        let off = u32::from(pos.saturating_sub(start)) + 1;
        let r = off * 1000 / u32::from(len.max(1));
        // Clamped below 1000.
        #[allow(clippy::cast_possible_truncation)]
        let r = r.clamp(u32::from(RATIO_MIN), u32::from(RATIO_MAX)) as u16;
        r
    }
}

impl Node {
    pub fn leaves(&self) -> Vec<&Leaf> {
        let mut out = Vec::new();
        let mut stack = vec![self];
        while let Some(n) = stack.pop() {
            match n {
                Node::Leaf(l) => out.push(l),
                Node::Split { a, b, .. } => {
                    stack.push(b);
                    stack.push(a);
                }
            }
        }
        out
    }

    pub fn leaf(&self, id: PaneId) -> Option<&Leaf> {
        self.leaves().into_iter().find(|l| l.id == id)
    }

    pub fn leaf_mut(&mut self, id: PaneId) -> Option<&mut Leaf> {
        match self {
            Node::Leaf(l) => (l.id == id).then_some(l),
            Node::Split { a, b, .. } => a.leaf_mut(id).or_else(|| b.leaf_mut(id)),
        }
    }

    /// Replaces leaf `id` with a split of it and `new` (`new` second).
    pub fn split(&mut self, id: PaneId, axis: Axis, new: Leaf) -> bool {
        match self {
            Node::Leaf(l) if l.id == id => {
                let old = std::mem::replace(self, Node::Leaf(new.clone()));
                *self = Node::Split {
                    axis,
                    ratio: 500,
                    a: Box::new(old),
                    b: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(id, axis, new.clone()) || b.split(id, axis, new),
        }
    }

    /// The tree without leaf `id`; its sibling takes the split's place.
    pub fn without(self, id: PaneId) -> Option<Node> {
        self.retain(&|l| l.id != id)
    }

    /// The tree with only the leaves `keep` accepts; `None` when none is left.
    fn retain(self, keep: &dyn Fn(&Leaf) -> bool) -> Option<Node> {
        match self {
            Node::Leaf(l) => keep(&l).then_some(Node::Leaf(l)),
            Node::Split { axis, ratio, a, b } => match (a.retain(keep), b.retain(keep)) {
                (Some(a), Some(b)) => Some(Node::Split {
                    axis,
                    ratio,
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    /// Pane rectangles and dividers inside `area`.
    pub fn arrange(
        &self,
        area: Rect,
        panes: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
    ) {
        self.arrange_at(area, panes, dividers, &mut Vec::new());
    }

    fn arrange_at(
        &self,
        area: Rect,
        panes: &mut Vec<(PaneId, Rect)>,
        dividers: &mut Vec<Divider>,
        path: &mut Vec<bool>,
    ) {
        match self {
            Node::Leaf(l) => panes.push((l.id, area)),
            Node::Split { axis, ratio, a, b } => {
                let (ra, rb) = cut(area, *axis, *ratio);
                dividers.push(Divider {
                    path: path.clone(),
                    axis: *axis,
                    area,
                    at: match axis {
                        Axis::Right => rb.x,
                        Axis::Down => rb.y,
                    },
                });
                path.push(false);
                a.arrange_at(ra, panes, dividers, path);
                path.pop();
                path.push(true);
                b.arrange_at(rb, panes, dividers, path);
                path.pop();
            }
        }
    }

    fn at_path(&mut self, path: &[bool]) -> Option<&mut Node> {
        match (path.split_first(), self) {
            (None, n) => Some(n),
            (Some((side, rest)), Node::Split { a, b, .. }) => {
                if *side { b } else { a }.at_path(rest)
            }
            (Some(_), Node::Leaf(_)) => None,
        }
    }

    pub fn set_ratio(&mut self, path: &[bool], value: u16) {
        if let Some(Node::Split { ratio, .. }) = self.at_path(path) {
            *ratio = value.clamp(RATIO_MIN, RATIO_MAX);
        }
    }

    /// The splits from the root down to leaf `id`: (path, axis, `id` is in `b`).
    fn ancestors(&self, id: PaneId) -> Vec<(Vec<bool>, Axis, bool)> {
        fn walk(
            n: &Node,
            id: PaneId,
            path: &mut Vec<bool>,
            out: &mut Vec<(Vec<bool>, Axis, bool)>,
        ) -> bool {
            match n {
                Node::Leaf(l) => l.id == id,
                Node::Split { axis, a, b, .. } => {
                    for (side, child) in [(false, a), (true, b)] {
                        path.push(side);
                        if walk(child, id, path, out) {
                            path.pop();
                            out.push((path.clone(), *axis, side));
                            return true;
                        }
                        path.pop();
                    }
                    false
                }
            }
        }
        let mut out = Vec::new();
        walk(self, id, &mut Vec::new(), &mut out);
        out // nearest first
    }
}

/// Splits `area` at `ratio`‰ along `axis`; each side keeps a pane's minimum
/// when there is room for two.
fn cut(area: Rect, axis: Axis, ratio: u16) -> (Rect, Rect) {
    let len = match axis {
        Axis::Right => area.width,
        Axis::Down => area.height,
    };
    let first = if len < 2 * MIN_CELLS {
        len.div_ceil(2)
    } else {
        // At most `len`.
        #[allow(clippy::cast_possible_truncation)]
        let want = (u32::from(len) * u32::from(ratio) / 1000) as u16;
        want.clamp(MIN_CELLS, len - MIN_CELLS)
    };
    match axis {
        Axis::Right => (
            Rect {
                width: first,
                ..area
            },
            Rect {
                x: area.x + first,
                width: len - first,
                ..area
            },
        ),
        Axis::Down => (
            Rect {
                height: first,
                ..area
            },
            Rect {
                y: area.y + first,
                height: len - first,
                ..area
            },
        ),
    }
}

/// The pane next to `from` in direction `dir`: adjacent on that side and
/// overlapping it most across.
pub fn neighbour(panes: &[(PaneId, Rect)], from: PaneId, dir: Dir) -> Option<PaneId> {
    let f = panes.iter().find(|(id, _)| *id == from)?.1;
    let overlap = |a0: u16, a1: u16, b0: u16, b1: u16| a1.min(b1).saturating_sub(a0.max(b0));
    panes
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, r)| {
            let (gap, across) = match dir {
                Dir::Left if r.right() <= f.left() => (
                    f.left() - r.right(),
                    overlap(r.top(), r.bottom(), f.top(), f.bottom()),
                ),
                Dir::Right if r.left() >= f.right() => (
                    r.left() - f.right(),
                    overlap(r.top(), r.bottom(), f.top(), f.bottom()),
                ),
                Dir::Up if r.bottom() <= f.top() => (
                    f.top() - r.bottom(),
                    overlap(r.left(), r.right(), f.left(), f.right()),
                ),
                Dir::Down if r.top() >= f.bottom() => (
                    r.top() - f.bottom(),
                    overlap(r.left(), r.right(), f.left(), f.right()),
                ),
                _ => return None,
            };
            (across > 0).then_some((gap, std::cmp::Reverse(across), *id))
        })
        .min()
        .map(|(_, _, id)| id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub root: Node,
    pub focus: PaneId,
    pub zoom: bool,
}

impl Tab {
    pub fn new(leaf: Leaf) -> Tab {
        Tab {
            focus: leaf.id,
            root: Node::Leaf(leaf),
            zoom: false,
        }
    }

    pub fn focused(&self) -> &Leaf {
        self.root
            .leaf(self.focus)
            .unwrap_or_else(|| self.root.leaves()[0])
    }

    /// Removes pane `id`; `false` when it was the last one (drop the tab).
    pub fn close(&mut self, id: PaneId) -> bool {
        let leaves = self.root.leaves();
        let index = leaves.iter().position(|l| l.id == id);
        let Some(rest) = self.root.clone().without(id) else {
            return false;
        };
        if self.focus == id {
            let left = rest.leaves();
            let i = index.unwrap_or(0).min(left.len() - 1);
            self.focus = left[i].id;
            self.zoom = false;
        }
        self.root = rest;
        true
    }

    /// Moves the nearest boundary on `dir`'s axis one step toward `dir`.
    pub fn resize(&mut self, dir: Dir) {
        let axis = match dir {
            Dir::Left | Dir::Right => Axis::Right,
            Dir::Up | Dir::Down => Axis::Down,
        };
        let Some((path, _, _)) = self
            .root
            .ancestors(self.focus)
            .into_iter()
            .find(|(_, a, _)| *a == axis)
        else {
            return;
        };
        if let Some(Node::Split { ratio, .. }) = self.root.at_path(&path) {
            *ratio = match dir {
                Dir::Left | Dir::Up => ratio.saturating_sub(RATIO_STEP),
                Dir::Right | Dir::Down => ratio.saturating_add(RATIO_STEP),
            }
            .clamp(RATIO_MIN, RATIO_MAX);
        }
    }

    pub fn next_pane(&mut self) {
        let leaves = self.root.leaves();
        let i = leaves.iter().position(|l| l.id == self.focus).unwrap_or(0);
        self.focus = leaves[(i + 1) % leaves.len()].id;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Space {
    /// The sessions' `project` (or `cwd`) this space groups.
    pub project: String,
    /// The owner's rename.
    pub name: Option<String>,
    pub tabs: Vec<Tab>,
    pub active: usize,
}

impl Space {
    pub fn new(project: &str) -> Space {
        Space {
            project: project.to_owned(),
            name: None,
            tabs: Vec::new(),
            active: 0,
        }
    }

    /// The owner's name, else the last path component (`~` for a home).
    pub fn label(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        project_label(&self.project)
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }
}

/// `~` for a home directory (`/root`, `/home/<u>`, `/Users/<u>`), else the
/// last path component; a `HOST:` before the path (a session of another
/// host, spec 011) stays in front. A drive letter (`C:\`) is no host.
pub fn project_label(project: &str) -> String {
    if let Some(i) = project.find(['/', '\\'])
        && i > 2
        && project[..i].ends_with(':')
    {
        return format!("{}{}", &project[..i], project_label(&project[i..]));
    }
    let parts: Vec<&str> = project
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    match parts.as_slice() {
        [] => "/".into(),
        ["root"] | ["home" | "Users", _] => "~".into(),
        [.., last] => (*last).to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Layout {
    pub spaces: Vec<Space>,
    pub active: usize,
    next: PaneId,
}

impl Layout {
    pub fn leaf(&mut self, session: u64, created: u64) -> Leaf {
        self.next += 1;
        Leaf {
            id: self.next,
            session,
            created,
        }
    }

    pub fn space(&self) -> Option<&Space> {
        self.spaces.get(self.active)
    }

    pub fn space_mut(&mut self) -> Option<&mut Space> {
        self.spaces.get_mut(self.active)
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.space()?.tab()
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.space_mut()?.tab_mut()
    }

    /// The index of `project`'s space, created (last) when missing.
    pub fn space_index(&mut self, project: &str) -> usize {
        if let Some(i) = self.spaces.iter().position(|s| s.project == project) {
            return i;
        }
        self.spaces.push(Space::new(project));
        self.spaces.len() - 1
    }

    /// Where `session` is shown: (space, tab, pane).
    pub fn find(&self, session: u64) -> Option<(usize, usize, PaneId)> {
        self.spaces.iter().enumerate().find_map(|(si, s)| {
            s.tabs.iter().enumerate().find_map(|(ti, t)| {
                t.root
                    .leaves()
                    .into_iter()
                    .find(|l| l.session == session)
                    .map(|l| (si, ti, l.id))
            })
        })
    }

    /// Makes the spaces follow the live projects: a space for each (new ones
    /// last, in the given order); spaces without tabs or sessions go.
    pub fn sync(&mut self, projects: &[&str]) {
        for p in projects {
            self.space_index(p);
        }
        let active = self.spaces.get(self.active).map(|s| s.project.clone());
        self.spaces
            .retain(|s| !s.tabs.is_empty() || projects.contains(&s.project.as_str()));
        self.active = active
            .and_then(|p| self.spaces.iter().position(|s| s.project == p))
            .unwrap_or(0);
    }

    pub fn save(&self) -> SavedLayout {
        fn node(n: &Node) -> SavedNode {
            match n {
                Node::Leaf(l) => SavedNode::Leaf {
                    session: l.session,
                    created: l.created,
                },
                Node::Split { axis, ratio, a, b } => SavedNode::Split {
                    dir: *axis,
                    ratio: *ratio,
                    a: Box::new(node(a)),
                    b: Box::new(node(b)),
                },
            }
        }
        SavedLayout {
            version: SCHEMA,
            active: self.active,
            spaces: self
                .spaces
                .iter()
                .map(|s| SavedSpace {
                    project: s.project.clone(),
                    name: s.name.clone(),
                    active: s.active,
                    tabs: s
                        .tabs
                        .iter()
                        .map(|t| SavedTab {
                            root: node(&t.root),
                            focus: t.focused().session,
                            zoom: t.zoom,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    /// The layout in `value` (from the host; untrusted), keeping only panes
    /// of live sessions (id → created), each session once.
    pub fn restore(value: serde_json::Value, live: &HashMap<u64, u64>) -> Layout {
        let mut layout = Layout::default();
        let Ok(saved) = serde_json::from_value::<SavedLayout>(value) else {
            return layout;
        };
        if saved.version != SCHEMA {
            return layout;
        }
        let mut seen = HashSet::new();
        for s in saved.spaces {
            let mut space = Space::new(&s.project);
            space.name = s.name.filter(|n| !n.trim().is_empty());
            for t in s.tabs {
                if t.root.depth() > MAX_DEPTH {
                    continue;
                }
                let Some(root) = layout.node(t.root, live, &mut seen) else {
                    continue;
                };
                let focus = root
                    .leaves()
                    .into_iter()
                    .find(|l| l.session == t.focus)
                    .unwrap_or_else(|| root.leaves()[0])
                    .id;
                space.tabs.push(Tab {
                    root,
                    focus,
                    zoom: t.zoom,
                });
            }
            space.active = s.active.min(space.tabs.len().saturating_sub(1));
            if !layout.spaces.iter().any(|x| x.project == space.project) {
                layout.spaces.push(space);
            }
        }
        layout.active = saved.active.min(layout.spaces.len().saturating_sub(1));
        layout
    }

    fn node(
        &mut self,
        n: SavedNode,
        live: &HashMap<u64, u64>,
        seen: &mut HashSet<u64>,
    ) -> Option<Node> {
        match n {
            SavedNode::Leaf { session, created } => (live.get(&session) == Some(&created)
                && seen.insert(session))
            .then(|| Node::Leaf(self.leaf(session, created))),
            SavedNode::Split { dir, ratio, a, b } => {
                match (self.node(*a, live, seen), self.node(*b, live, seen)) {
                    (Some(a), Some(b)) => Some(Node::Split {
                        axis: dir,
                        ratio: ratio.clamp(RATIO_MIN, RATIO_MAX),
                        a: Box::new(a),
                        b: Box::new(b),
                    }),
                    (Some(x), None) | (None, Some(x)) => Some(x),
                    (None, None) => None,
                }
            }
        }
    }
}

/// The host-stored form (data-model.md "Saved layout").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub version: u32,
    pub active: usize,
    pub spaces: Vec<SavedSpace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSpace {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    pub root: SavedNode,
    /// Session of the focused pane.
    pub focus: u64,
    #[serde(default)]
    pub zoom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SavedNode {
    Leaf {
        session: u64,
        created: u64,
    },
    Split {
        dir: Axis,
        ratio: u16,
        a: Box<SavedNode>,
        b: Box<SavedNode>,
    },
}

impl SavedNode {
    fn depth(&self) -> usize {
        match self {
            SavedNode::Leaf { .. } => 1,
            SavedNode::Split { a, b, .. } => 1 + a.depth().max(b.depth()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn area(w: u16, h: u16) -> Rect {
        Rect::new(0, 0, w, h)
    }

    /// One tab: 1 | (2 / 3).
    fn three(layout: &mut Layout) -> Tab {
        let (l1, l2, l3) = (layout.leaf(1, 10), layout.leaf(2, 20), layout.leaf(3, 30));
        let mut tab = Tab::new(l1.clone());
        assert!(tab.root.split(l1.id, Axis::Right, l2.clone()));
        assert!(tab.root.split(l2.id, Axis::Down, l3.clone()));
        tab.focus = l3.id;
        tab
    }

    #[test]
    fn split_arrange_and_dividers() {
        let mut layout = Layout::default();
        let tab = three(&mut layout);
        let ids: Vec<u64> = tab.root.leaves().iter().map(|l| l.session).collect();
        assert_eq!(ids, [1, 2, 3]);
        let (mut panes, mut divs) = (Vec::new(), Vec::new());
        tab.root.arrange(area(100, 40), &mut panes, &mut divs);
        assert_eq!(panes[0].1, Rect::new(0, 0, 50, 40));
        assert_eq!(panes[1].1, Rect::new(50, 0, 50, 20));
        assert_eq!(panes[2].1, Rect::new(50, 20, 50, 20));
        assert_eq!(divs.len(), 2);
        assert!(divs[0].hit(49, 5) && divs[0].hit(50, 5) && !divs[0].hit(51, 5));
        assert!(divs[1].hit(70, 19) && divs[1].hit(70, 20) && !divs[1].hit(10, 20));
        assert_eq!(divs[0].ratio_at(74, 3), 750);
        assert_eq!(divs[0].ratio_at(0, 3), RATIO_MIN);
        // Tiny areas still give every pane a cell.
        let (mut panes, mut divs) = (Vec::new(), Vec::new());
        tab.root.arrange(area(5, 2), &mut panes, &mut divs);
        assert!(
            panes.iter().all(|(_, r)| r.width > 0 && r.height > 0),
            "{panes:?}"
        );
    }

    #[test]
    fn focus_moves_to_the_adjacent_pane() {
        let mut layout = Layout::default();
        let tab = three(&mut layout);
        let (mut panes, mut divs) = (Vec::new(), Vec::new());
        tab.root.arrange(area(100, 40), &mut panes, &mut divs);
        let id = |s: u64| {
            tab.root
                .leaves()
                .iter()
                .find(|l| l.session == s)
                .unwrap()
                .id
        };
        assert_eq!(neighbour(&panes, id(3), Dir::Left), Some(id(1)));
        assert_eq!(neighbour(&panes, id(3), Dir::Up), Some(id(2)));
        assert_eq!(neighbour(&panes, id(2), Dir::Down), Some(id(3)));
        assert_eq!(neighbour(&panes, id(1), Dir::Right), Some(id(2)));
        assert_eq!(neighbour(&panes, id(1), Dir::Left), None);
        assert_eq!(neighbour(&panes, id(3), Dir::Down), None);
    }

    #[test]
    fn close_collapses_and_moves_focus() {
        let mut layout = Layout::default();
        let mut tab = three(&mut layout);
        let ids: Vec<u64> = tab.root.leaves().iter().map(|l| l.id).collect();
        tab.zoom = true;
        assert!(tab.close(ids[2]));
        assert_eq!(tab.focus, ids[1]);
        assert!(!tab.zoom);
        assert!(matches!(
            &tab.root,
            Node::Split {
                axis: Axis::Right,
                ..
            }
        ));
        assert!(tab.close(ids[0]));
        assert_eq!(
            tab.root,
            Node::Leaf(Leaf {
                id: ids[1],
                session: 2,
                created: 20
            })
        );
        assert!(!tab.close(ids[1]), "the last pane empties the tab");
    }

    #[test]
    fn resize_moves_the_nearest_boundary_on_the_axis() {
        let mut layout = Layout::default();
        let mut tab = three(&mut layout);
        tab.resize(Dir::Up);
        tab.resize(Dir::Left);
        tab.resize(Dir::Left);
        let Node::Split {
            ratio: outer, b, ..
        } = &tab.root
        else {
            panic!()
        };
        let Node::Split { ratio: inner, .. } = b.as_ref() else {
            panic!()
        };
        assert_eq!((*outer, *inner), (400, 450));
        for _ in 0..20 {
            tab.resize(Dir::Right);
        }
        let Node::Split { ratio, .. } = &tab.root else {
            panic!()
        };
        assert_eq!(*ratio, RATIO_MAX);
        tab.root.set_ratio(&[true], 5);
        let Node::Split { b, .. } = &tab.root else {
            panic!()
        };
        let Node::Split { ratio, .. } = b.as_ref() else {
            panic!()
        };
        assert_eq!(*ratio, RATIO_MIN);
        tab.next_pane();
        assert_eq!(tab.focused().session, 1);
    }

    #[test]
    fn saved_layout_round_trips_and_prunes() {
        let mut layout = Layout::default();
        let tab = three(&mut layout);
        let i = layout.space_index("/src/app");
        layout.spaces[i].tabs.push(tab);
        layout.spaces[i].name = Some("App".into());
        let j = layout.space_index("/home/u");
        let l = layout.leaf(4, 40);
        layout.spaces[j].tabs.push(Tab::new(l));
        layout.active = 1;
        let value = serde_json::to_value(layout.save()).unwrap();
        let live: HashMap<u64, u64> = [(1, 10), (2, 20), (3, 30), (4, 40)].into();
        let back = Layout::restore(value.clone(), &live);
        assert_eq!(back.save(), layout.save());
        assert_eq!(back.spaces[1].label(), "~");
        assert_eq!(back.spaces[0].label(), "App");
        // Session 3 is gone, session 2 is a different session now.
        let live: HashMap<u64, u64> = [(1, 10), (2, 99), (4, 40)].into();
        let back = Layout::restore(value, &live);
        let t = &back.spaces[0].tabs[0];
        assert_eq!(t.root.leaves().len(), 1);
        assert_eq!(t.focused().session, 1, "focus falls back to a live pane");
        // Nothing live in a tab drops it.
        let live: HashMap<u64, u64> = [(4, 40)].into();
        let back = Layout::restore(serde_json::to_value(layout.save()).unwrap(), &live);
        assert!(back.spaces[0].tabs.is_empty());
        assert_eq!(back.spaces[1].tabs.len(), 1);
    }

    #[test]
    fn restore_rejects_bad_input() {
        let live: HashMap<u64, u64> = [(1, 1), (2, 2)].into();
        assert_eq!(Layout::restore(json!(null), &live), Layout::default());
        assert_eq!(
            Layout::restore(json!({"version": 2, "active": 0, "spaces": []}), &live),
            Layout::default()
        );
        assert_eq!(Layout::restore(json!("x"), &live), Layout::default());
        // Duplicate sessions, out-of-range indexes and ratios.
        let v = json!({"version": 1, "active": 9, "spaces": [{"project": "/a", "active": 7, "tabs": [
            {"root": {"split": {"dir": "right", "ratio": 5000,
                "a": {"leaf": {"session": 1, "created": 1}},
                "b": {"leaf": {"session": 1, "created": 1}}}}, "focus": 1},
            {"root": {"split": {"dir": "down", "ratio": 1,
                "a": {"leaf": {"session": 2, "created": 2}},
                "b": {"leaf": {"session": 7, "created": 7}}}}, "focus": 7}
        ]}]});
        let l = Layout::restore(v, &live);
        assert_eq!(l.active, 0);
        assert_eq!(l.spaces[0].active, 1);
        assert_eq!(l.spaces[0].tabs.len(), 2);
        assert!(matches!(l.spaces[0].tabs[0].root, Node::Leaf(_)));
        assert_eq!(l.spaces[0].tabs[1].focused().session, 2);
        // Too deep.
        let mut node = json!({"leaf": {"session": 1, "created": 1}});
        for _ in 0..MAX_DEPTH {
            node = json!({"split": {"dir": "right", "ratio": 500, "a": node, "b": {"leaf": {"session": 2, "created": 2}}}});
        }
        let v = json!({"version": 1, "active": 0, "spaces": [{"project": "/a", "tabs": [{"root": node, "focus": 1}]}]});
        assert!(Layout::restore(v, &live).spaces[0].tabs.is_empty());
    }

    #[test]
    fn spaces_follow_projects() {
        let mut layout = Layout::default();
        layout.sync(&["/a", "/b"]);
        assert_eq!(layout.spaces.len(), 2);
        let l = layout.leaf(1, 1);
        layout.spaces[1].tabs.push(Tab::new(l));
        layout.active = 1;
        // /a lost its sessions; /b keeps its tab though its session went too.
        layout.sync(&["/c"]);
        let names: Vec<&str> = layout.spaces.iter().map(|s| s.project.as_str()).collect();
        assert_eq!(names, ["/b", "/c"]);
        assert_eq!(layout.active, 0);
        assert_eq!(layout.find(1).map(|(s, t, _)| (s, t)), Some((0, 0)));
        assert_eq!(project_label("/srv/work/api"), "api");
        assert_eq!(project_label("/Users/ana"), "~");
        assert_eq!(project_label(""), "/");
    }
}
