//! A window's cards in their split arrangement (data-model.md LayoutNode, CardRef). The tree is
//! generic over its leaves: persisted with `CardRef` leaves, and at runtime with the dock's panel
//! ids (layout capture, tear-off of a card's split group).

use serde::{Deserialize, Serialize};

use crate::updater::PaneRef;

/// Splits deeper than this are flattened into their parent at load.
pub const MAX_DEPTH: usize = 8;
/// Cards per window; extra leaves are dropped at load.
pub const MAX_LEAVES: usize = 32;
/// Files in one editor card.
pub const MAX_FILES: usize = 64;

/// `row` = side by side, `column` = stacked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Row,
    Column,
}

/// One child of a split and its relative weight.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Child<L> {
    pub size: f32,
    pub node: Node<L>,
}

/// A split tree with `L` leaves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Node<L> {
    Split {
        axis: Axis,
        children: Vec<Child<L>>,
    },
    Card(L),
    /// Cards dropped onto another card's centre share one tab bar.
    Tabs {
        cards: Vec<L>,
        #[serde(default)]
        active: u32,
    },
}

/// The persisted tree.
pub type LayoutNode = Node<CardRef>;

/// A persisted card (diff, history and replay cards are never written).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardRef {
    /// spec 013's pane reference, matched by `updater::match_pane`.
    Terminal { pane: PaneRef },
    /// Absolute paths on `host`, read fresh at restore (never unsaved text).
    Editor {
        host: String,
        files: Vec<String>,
        #[serde(default)]
        active: u32,
    },
}

impl CardRef {
    /// Limits of one card: ≤ 64 files, `active` in range; an editor card without files is gone.
    fn normalised(mut self) -> Option<Self> {
        if let CardRef::Editor { files, active, .. } = &mut self {
            files.retain(|f| !f.is_empty());
            files.truncate(MAX_FILES);
            if files.is_empty() {
                return None;
            }
            if *active as usize >= files.len() {
                *active = 0;
            }
        }
        Some(self)
    }
}

impl<L> Node<L> {
    /// Leaves depth-first (a tab group's cards in tab order).
    pub fn leaves(&self) -> Vec<&L> {
        let mut out = Vec::new();
        self.walk(&mut |l| out.push(l));
        out
    }

    fn walk<'a>(&'a self, f: &mut impl FnMut(&'a L)) {
        match self {
            Node::Split { children, .. } => children.iter().for_each(|c| c.node.walk(f)),
            Node::Card(l) => f(l),
            Node::Tabs { cards, .. } => cards.iter().for_each(&mut *f),
        }
    }

    #[must_use]
    pub fn leaf_count(&self) -> usize {
        match self {
            Node::Split { children, .. } => children.iter().map(|c| c.node.leaf_count()).sum(),
            Node::Card(_) => 1,
            Node::Tabs { cards, .. } => cards.len(),
        }
    }

    /// The tree with each leaf mapped by `f` (`None` drops it), then normalised.
    pub fn filter_map<M>(self, f: &mut impl FnMut(L) -> Option<M>) -> Option<Node<M>> {
        let node = match self {
            Node::Card(l) => Node::Card(f(l)?),
            Node::Tabs { cards, active } => {
                let mut kept = Vec::new();
                let mut new_active = 0;
                for (i, card) in cards.into_iter().enumerate() {
                    if let Some(m) = f(card) {
                        if i as u32 == active {
                            new_active = kept.len() as u32;
                        }
                        kept.push(m);
                    }
                }
                Node::Tabs {
                    cards: kept,
                    active: new_active,
                }
            }
            Node::Split { axis, children } => Node::Split {
                axis,
                children: children
                    .into_iter()
                    .filter_map(|c| {
                        Some(Child {
                            size: c.size,
                            node: c.node.filter_map(f)?,
                        })
                    })
                    .collect(),
            },
        };
        node.normalised()
    }

    /// Structural rules (data-model.md LayoutNode): weights > 0 summing to 1, no split with
    /// fewer than two children, no tab group with fewer than two cards, `active` in range.
    /// Depth and leaf limits are [`Node::limited`]'s.
    #[must_use]
    pub fn normalised(self) -> Option<Self> {
        match self {
            Node::Card(l) => Some(Node::Card(l)),
            Node::Tabs { mut cards, active } => match cards.len() {
                0 => None,
                1 => cards.pop().map(Node::Card),
                n => Some(Node::Tabs {
                    cards,
                    active: if (active as usize) < n { active } else { 0 },
                }),
            },
            Node::Split { axis, children } => {
                let mut children: Vec<Child<L>> = children
                    .into_iter()
                    .filter_map(|c| {
                        Some(Child {
                            size: c.size,
                            node: c.node.normalised()?,
                        })
                    })
                    .collect();
                match children.len() {
                    0 => None,
                    1 => children.pop().map(|c| c.node),
                    _ => {
                        normalise_sizes(&mut children);
                        Some(Node::Split { axis, children })
                    }
                }
            }
        }
    }

    /// The tree within the depth and leaf limits: deeper splits flattened into one split of
    /// their leaves, leaves after the 32nd dropped.
    #[must_use]
    pub fn limited(self) -> Option<Self> {
        let flat = self.flatten_below(0);
        let mut seen = 0usize;
        flat.filter_map(&mut |l| {
            seen += 1;
            (seen <= MAX_LEAVES).then_some(l)
        })
    }

    fn flatten_below(self, depth: usize) -> Self {
        match self {
            Node::Split { axis, children }
                if depth + 1 >= MAX_DEPTH
                    && children
                        .iter()
                        .any(|c| matches!(c.node, Node::Split { .. })) =>
            {
                let mut leaves = Vec::new();
                for c in children {
                    c.node.into_leaves(&mut leaves);
                }
                let n = leaves.len().max(1) as f32;
                Node::Split {
                    axis,
                    children: leaves
                        .into_iter()
                        .map(|l| Child {
                            size: 1. / n,
                            node: Node::Card(l),
                        })
                        .collect(),
                }
            }
            Node::Split { axis, children } => Node::Split {
                axis,
                children: children
                    .into_iter()
                    .map(|c| Child {
                        size: c.size,
                        node: c.node.flatten_below(depth + 1),
                    })
                    .collect(),
            },
            other => other,
        }
    }

    fn into_leaves(self, out: &mut Vec<L>) {
        match self {
            Node::Split { children, .. } => {
                for c in children {
                    c.node.into_leaves(out);
                }
            }
            Node::Card(l) => out.push(l),
            Node::Tabs { cards, .. } => out.extend(cards),
        }
    }

    /// The split group of the leaf at depth-first `index` (research D1): the smallest split that
    /// holds it, with its arrangement; the leaf alone when no split holds it.
    #[must_use]
    pub fn group_of(&self, index: usize) -> Option<&Node<L>> {
        if index >= self.leaf_count() {
            return None;
        }
        let mut node = self;
        let mut index = index;
        let mut group = None;
        loop {
            match node {
                Node::Split { children, .. } => {
                    group = Some(node);
                    let mut next = None;
                    for c in children {
                        let n = c.node.leaf_count();
                        if index < n {
                            next = Some(&c.node);
                            break;
                        }
                        index -= n;
                    }
                    let Some(next) = next else { return group };
                    match next {
                        Node::Split { .. } => node = next,
                        // The leaf's tab group or card sits directly in this split.
                        _ => return group,
                    }
                }
                _ => return group.or(Some(node)),
            }
        }
    }

    /// The depth-first index of the first leaf matching `f`.
    pub fn position(&self, f: impl Fn(&L) -> bool) -> Option<usize> {
        self.leaves().into_iter().position(f)
    }
}

impl LayoutNode {
    /// The persisted tree after load: card limits, structure, depth and leaf limits.
    #[must_use]
    pub fn load_rules(self) -> Option<Self> {
        self.filter_map(&mut CardRef::normalised)?.limited()
    }
}

/// Weights: non-finite or ≤ 0 → an equal share; then scaled to sum 1.
fn normalise_sizes<L>(children: &mut [Child<L>]) {
    let n = children.len() as f32;
    for c in children.iter_mut() {
        if !c.size.is_finite() || c.size <= 0. {
            c.size = 1. / n;
        }
    }
    let total: f32 = children.iter().map(|c| c.size).sum();
    for c in children.iter_mut() {
        c.size /= total;
    }
}
