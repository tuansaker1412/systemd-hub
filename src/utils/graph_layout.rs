//! Geometry of the three-column dependency graph.

pub const NODE_WIDTH: f64 = 270.0;
pub const NODE_HEIGHT: f64 = 52.0;
const ROW_GAP: f64 = 12.0;
const COLUMN_GAP: f64 = 120.0;
const MARGIN: f64 = 24.0;

/// Nodes shown per column before the rest is folded.
pub const MAX_ROWS: usize = 12;

/// Top-left corner of a node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone)]
pub struct GraphLayout {
    pub width: f64,
    pub height: f64,
    pub center: Point,
    pub left: Vec<Point>,
    pub right: Vec<Point>,
}

/// Place `left` and `right` nodes in columns around one centre node, each
/// column centred vertically.
pub fn graph_layout(left: usize, right: usize) -> GraphLayout {
    let column_height =
        |rows: usize| (rows as f64 * (NODE_HEIGHT + ROW_GAP) - ROW_GAP).max(NODE_HEIGHT);
    let inner_height = column_height(left).max(column_height(right));
    let column = |index: usize, rows: usize| -> Vec<Point> {
        let x = MARGIN + index as f64 * (NODE_WIDTH + COLUMN_GAP);
        let top = MARGIN + (inner_height - column_height(rows)) / 2.0;
        (0..rows)
            .map(|row| Point {
                x,
                y: top + row as f64 * (NODE_HEIGHT + ROW_GAP),
            })
            .collect()
    };
    GraphLayout {
        width: 2.0 * MARGIN + 3.0 * NODE_WIDTH + 2.0 * COLUMN_GAP,
        height: 2.0 * MARGIN + inner_height,
        center: column(1, 1)[0],
        left: column(0, left),
        right: column(2, right),
    }
}

/// How many of `total` nodes to show, and how many the "more" node stands for.
/// Never folds a single node, since the "more" node takes the same space.
pub fn fold(total: usize, expanded: bool) -> (usize, usize) {
    if expanded || total <= MAX_ROWS + 1 {
        (total, 0)
    } else {
        (MAX_ROWS, total - MAX_ROWS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_do_not_overlap_and_stay_inside() {
        for (left, right) in [(0, 0), (1, 5), (13, 2), (0, 97)] {
            let layout = graph_layout(left, right);
            assert_eq!((layout.left.len(), layout.right.len()), (left, right));
            for column in [&layout.left, &layout.right] {
                for pair in column.windows(2) {
                    assert!(pair[1].y >= pair[0].y + NODE_HEIGHT);
                }
            }
            let nodes = layout.left.iter().chain(&layout.right);
            for node in nodes.chain([&layout.center]) {
                assert!(node.x >= 0.0 && node.x + NODE_WIDTH <= layout.width);
                assert!(node.y >= 0.0 && node.y + NODE_HEIGHT <= layout.height);
            }
        }
    }

    #[test]
    fn columns_do_not_touch() {
        let layout = graph_layout(1, 1);
        assert!(layout.left[0].x + NODE_WIDTH < layout.center.x);
        assert!(layout.center.x + NODE_WIDTH < layout.right[0].x);
    }

    #[test]
    fn long_columns_are_folded_until_expanded() {
        assert_eq!(fold(5, false), (5, 0));
        assert_eq!(fold(MAX_ROWS + 1, false), (MAX_ROWS + 1, 0));
        assert_eq!(fold(97, false), (MAX_ROWS, 97 - MAX_ROWS));
        assert_eq!(fold(97, true), (97, 0));
    }
}
