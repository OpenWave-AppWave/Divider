//! Pane layout arithmetic for the dock's split tree (no GPUI, so the build host tests it): which
//! border a keyboard resize moves and by how much, equal sizes, the neighbouring card in a
//! direction, the split under the pointer, and the width a dragged side card edge gives.

/// A direction from the focused card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Dir {
    /// Left and right act on side-by-side splits.
    #[must_use]
    pub fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    /// Right and down point to growing coordinates.
    #[must_use]
    pub fn forward(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }

    /// The unit vector (x, y), y growing downwards.
    #[must_use]
    pub fn vector(self) -> (f32, f32) {
        match self {
            Self::Left => (-1., 0.),
            Self::Right => (1., 0.),
            Self::Up => (0., -1.),
            Self::Down => (0., 1.),
        }
    }
}

/// The split tree reduced to what the arithmetic needs: node ids and split axes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Leaf(u64),
    Split {
        id: u64,
        /// Children side by side (left to right) rather than stacked.
        horizontal: bool,
        children: Vec<Node>,
    },
}

/// A rectangle in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn center(self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }

    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

/// How far one Alt+Shift+arrow press moves a border, px.
pub const RESIZE_STEP: f32 = 40.;
/// The smallest a card gets from the keyboard, px (the dock's own drag minimum).
pub const MIN_PANE: f32 = 100.;

/// The path from `root` to the leaf `leaf`: each split on the way and the child index taken.
fn path_to<'a>(root: &'a Node, leaf: u64, path: &mut Vec<(&'a Node, usize)>) -> bool {
    match root {
        Node::Leaf(id) => *id == leaf,
        Node::Split { children, .. } => {
            for (ix, child) in children.iter().enumerate() {
                path.push((root, ix));
                if path_to(child, leaf, path) {
                    return true;
                }
                path.pop();
            }
            false
        }
    }
}

/// What Alt+Shift+`dir` on `leaf` moves (Windows Terminal): the nearest enclosing split along
/// `dir`'s axis, and its border `b` (between children `b` and `b + 1`). The border on the
/// arrow's side is preferred; an edge card moves its only border.
#[must_use]
pub fn resize_target(root: &Node, leaf: u64, dir: Dir) -> Option<(u64, usize)> {
    let mut path = Vec::new();
    if !path_to(root, leaf, &mut path) {
        return None;
    }
    path.into_iter().rev().find_map(|(node, ix)| match node {
        Node::Split {
            id,
            horizontal,
            children,
        } if *horizontal == dir.horizontal() && children.len() > 1 => {
            let last = children.len() - 1;
            let border = match (dir.forward(), ix) {
                (true, ix) if ix < last => ix,
                (true, ix) => ix - 1,
                (false, 0) => 0,
                (false, ix) => ix - 1,
            };
            Some((*id, border))
        }
        _ => None,
    })
}

/// `sizes` with border `b` moved by `delta` px (positive: right or down); neither side goes
/// under `min` (a side already under it does not shrink further).
#[must_use]
pub fn move_border(sizes: &[f32], b: usize, delta: f32, min: f32) -> Vec<f32> {
    let mut out = sizes.to_vec();
    if b + 1 >= sizes.len() {
        return out;
    }
    let shrink_left = (sizes[b] - min).max(0.);
    let shrink_right = (sizes[b + 1] - min).max(0.);
    let d = delta.clamp(-shrink_left, shrink_right);
    out[b] += d;
    out[b + 1] -= d;
    out
}

/// The same total split evenly.
#[must_use]
pub fn equalize(sizes: &[f32]) -> Vec<f32> {
    if sizes.is_empty() {
        return Vec::new();
    }
    #[allow(clippy::cast_precision_loss)]
    let each = sizes.iter().sum::<f32>() / sizes.len() as f32;
    vec![each; sizes.len()]
}

/// The card nearest to `from` in `dir`: its centre lies that way, and closeness weighs the
/// sideways offset twice (so the card straight across wins over a nearer diagonal one).
#[must_use]
pub fn neighbour(rects: &[(u64, Rect)], from: u64, dir: Dir) -> Option<u64> {
    let (_, current) = rects.iter().find(|(id, _)| *id == from)?;
    let (x0, y0) = current.center();
    let (dx, dy) = dir.vector();
    rects
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, r)| {
            let (x, y) = r.center();
            let along = (x - x0) * dx + (y - y0) * dy;
            let across = ((x - x0) * dy - (y - y0) * dx).abs();
            (along > 1.).then_some((along + 2. * across, *id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id)
}

/// The split whose border was double-clicked at (`x`, `y`): the smallest split along that
/// border's axis that contains the point.
#[must_use]
pub fn split_at(splits: &[(u64, bool, Rect)], x: f32, y: f32, horizontal: bool) -> Option<u64> {
    splits
        .iter()
        .filter(|(_, h, r)| *h == horizontal && r.contains(x, y))
        .min_by(|a, b| (a.2.w * a.2.h).total_cmp(&(b.2.w * b.2.h)))
        .map(|(id, _, _)| *id)
}

/// The width a side card gets when its trailing edge is dragged to `pointer` (window x), the
/// card starting at `start`; clamped to `min..=max`.
#[must_use]
pub fn edge_width(pointer: f32, start: f32, min: u16, max: u16) -> u16 {
    let width = (pointer - start)
        .round()
        .clamp(f32::from(min), f32::from(max));
    // Clamped to a u16 range above.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let width = width as u16;
    width
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// [ 1 | [ 2 / 3 ] | 4 ]: a row of three, the middle one stacked.
    fn tree() -> Node {
        Node::Split {
            id: 10,
            horizontal: true,
            children: vec![
                Node::Leaf(1),
                Node::Split {
                    id: 11,
                    horizontal: false,
                    children: vec![Node::Leaf(2), Node::Leaf(3)],
                },
                Node::Leaf(4),
            ],
        }
    }

    #[test]
    fn resize_moves_the_border_on_the_arrow_side_of_the_nearest_split_on_that_axis() {
        let t = tree();
        // The middle column has borders on both sides: the arrow picks one.
        assert_eq!(resize_target(&t, 2, Dir::Right), Some((10, 1)));
        assert_eq!(resize_target(&t, 2, Dir::Left), Some((10, 0)));
        // Edge cards move their only border, whichever way.
        assert_eq!(resize_target(&t, 1, Dir::Left), Some((10, 0)));
        assert_eq!(resize_target(&t, 4, Dir::Right), Some((10, 1)));
        // Up/down skips the row and finds the stack.
        assert_eq!(resize_target(&t, 3, Dir::Up), Some((11, 0)));
        assert_eq!(resize_target(&t, 2, Dir::Down), Some((11, 0)));
        // No split on that axis, or a card not in the tree.
        assert_eq!(resize_target(&t, 1, Dir::Up), None);
        assert_eq!(resize_target(&t, 9, Dir::Left), None);
        assert_eq!(resize_target(&Node::Leaf(1), 1, Dir::Left), None);
    }

    #[test]
    fn a_border_moves_by_the_step_and_stops_at_the_minimum() {
        let sizes = [300., 300., 300.];
        assert_eq!(move_border(&sizes, 0, 40., MIN_PANE), [340., 260., 300.]);
        assert_eq!(move_border(&sizes, 1, -40., MIN_PANE), [300., 260., 340.]);
        // Clamped so the shrinking side keeps its minimum; the total never changes.
        assert_eq!(move_border(&[120., 500.], 0, -40., MIN_PANE), [100., 520.]);
        assert_eq!(move_border(&[500., 110.], 0, 40., MIN_PANE), [510., 100.]);
        // A side already under the minimum does not shrink further.
        assert_eq!(move_border(&[80., 500.], 0, -40., MIN_PANE), [80., 500.]);
        assert_eq!(move_border(&[80., 500.], 3, 40., MIN_PANE), [80., 500.]);
    }

    #[test]
    fn equalize_keeps_the_total() {
        assert_eq!(equalize(&[100., 500.]), [300., 300.]);
        assert_eq!(equalize(&[90., 90., 120.]), [100., 100., 100.]);
        assert!(equalize(&[]).is_empty());
    }

    #[test]
    fn the_neighbour_is_the_card_straight_across_in_that_direction() {
        // 1 left; 2 top right; 3 bottom right.
        let rects = [
            (1, rect(0., 0., 400., 800.)),
            (2, rect(400., 0., 400., 400.)),
            (3, rect(400., 400., 400., 400.)),
        ];
        assert_eq!(neighbour(&rects, 2, Dir::Down), Some(3));
        assert_eq!(neighbour(&rects, 3, Dir::Up), Some(2));
        assert_eq!(neighbour(&rects, 2, Dir::Left), Some(1));
        assert!(matches!(neighbour(&rects, 1, Dir::Right), Some(2 | 3)));
        assert_eq!(neighbour(&rects, 1, Dir::Left), None);
        assert_eq!(neighbour(&rects, 2, Dir::Up), None);
        assert_eq!(neighbour(&rects, 7, Dir::Up), None);
    }

    #[test]
    fn a_double_click_finds_the_innermost_split_on_the_border_axis() {
        let splits = [
            (10, true, rect(0., 0., 1200., 800.)),
            (11, false, rect(400., 0., 400., 800.)),
        ];
        // The stack's border inside the middle column.
        assert_eq!(split_at(&splits, 600., 400., false), Some(11));
        // The row's border between the first and second column.
        assert_eq!(split_at(&splits, 400., 300., true), Some(10));
        assert_eq!(split_at(&splits, 1300., 300., true), None);
    }

    #[test]
    fn a_dragged_edge_gives_a_clamped_width() {
        assert_eq!(edge_width(318.4, 8., 240, 480), 310);
        assert_eq!(edge_width(100., 8., 240, 480), 240);
        assert_eq!(edge_width(2000., 8., 240, 480), 480);
    }
}
