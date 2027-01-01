//! GPUI's board geometry. The shared model and persistence live in
//! `quire-core::core::board`; this module owns only the pixels GPUI chooses:
//! fixed node sizes, grid pitch and the straight edge between two silhouettes.
//!
//! None of these sizes is persisted or editable. A node stores its shape and a
//! grid slot; changing GPUI's size constants changes every rendering at once.

use quire_core::core::board::{Board, BoardEdge, BoardNode, BoardShape};

pub const NODE_CELL_WIDTH: f32 = 236.;
pub const NODE_CELL_HEIGHT: f32 = 156.;
pub const BOARD_MARGIN: f32 = 64.;
pub const BOARD_MIN_WIDTH: f32 = 960.;
pub const BOARD_MIN_HEIGHT: f32 = 600.;
pub const EDGE_HIT_DISTANCE: f32 = 9.;

/// The local "show this page as a board" preference. It is deliberately a
/// shell setting, not shared board data: the board itself lives in core and the
/// default is to open it whenever a page owns one. A user who chose the
/// document view keeps that choice on this device; another device opens the
/// board, which is the data every device agrees on.
pub fn board_view_key(page: u64) -> String {
    format!("gpui.board.view.{page}")
}

/// Local presentation preference for the same board data. "canvas" is the
/// spatial node graph; "outline" is the Mubu-like text flow derived from the
/// same nodes and directed edges. It is per page and shell-local, like the
/// show-as-board preference above.
pub fn board_layout_key(page: u64) -> String {
    format!("gpui.board.layout.{page}")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl NodeRect {
    pub fn center(self) -> (f32, f32) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeLine {
    pub start: (f32, f32),
    pub end: (f32, f32),
}

impl NodeRect {
    /// The fixed rendered size of a silhouette. The board model deliberately has
    /// no width/height fields to disagree with this.
    pub fn size(shape: BoardShape) -> (f32, f32) {
        match shape {
            BoardShape::Rectangle => (176., 72.),
            BoardShape::Circle => (116., 116.),
            BoardShape::Diamond => (112., 112.),
        }
    }
}

pub fn node_rect(node: &BoardNode) -> NodeRect {
    let (width, height) = NodeRect::size(node.shape);
    NodeRect {
        x: BOARD_MARGIN + node.col as f32 * NODE_CELL_WIDTH + (NODE_CELL_WIDTH - width) / 2.,
        y: BOARD_MARGIN + node.row as f32 * NODE_CELL_HEIGHT + (NODE_CELL_HEIGHT - height) / 2.,
        width,
        height,
    }
}

pub fn surface_size(board: &Board) -> (f32, f32) {
    let columns = board.nodes.iter().map(|node| node.col).max().unwrap_or(0) + 1;
    let rows = board.nodes.iter().map(|node| node.row).max().unwrap_or(0) + 1;
    (
        (BOARD_MARGIN * 2. + columns as f32 * NODE_CELL_WIDTH).max(BOARD_MIN_WIDTH),
        (BOARD_MARGIN * 2. + rows as f32 * NODE_CELL_HEIGHT).max(BOARD_MIN_HEIGHT),
    )
}

pub fn node_by_page<'a>(board: &'a Board, page: u64) -> Option<&'a BoardNode> {
    board.nodes.iter().find(|node| node.page.0 == page)
}

/// The straight line between the two nodes' silhouettes. Edges name node UUIDs
/// in the shared model, so a page renumber never breaks a relationship.
pub fn edge_line(board: &Board, edge: &BoardEdge) -> Option<EdgeLine> {
    let a = board.nodes.iter().find(|node| node.uuid == edge.from)?;
    let b = board.nodes.iter().find(|node| node.uuid == edge.to)?;
    let rect_a = node_rect(a);
    let rect_b = node_rect(b);
    let (ax, ay) = rect_a.center();
    let (bx, by) = rect_b.center();
    let (dx, dy) = (bx - ax, by - ay);
    if dx.abs() < f32::EPSILON && dy.abs() < f32::EPSILON {
        return None;
    }
    let ta = boundary_scale(a.shape, dx, dy);
    let tb = boundary_scale(b.shape, dx, dy);
    Some(EdgeLine {
        start: (ax + dx * ta, ay + dy * ta),
        end: (bx - dx * tb, by - dy * tb),
    })
}

fn boundary_scale(shape: BoardShape, dx: f32, dy: f32) -> f32 {
    let (width, height) = NodeRect::size(shape);
    let (hw, hh) = (width / 2., height / 2.);
    match shape {
        BoardShape::Rectangle => (hw / dx.abs()).min(hh / dy.abs()),
        BoardShape::Diamond => 1. / (dx.abs() / hw + dy.abs() / hh),
        BoardShape::Circle => 1. / ((dx / hw).powi(2) + (dy / hh).powi(2)).sqrt(),
    }
}

/// Closest edge within the click corridor, as the edge UUID the catalog uses.
pub fn hit_edge(board: &Board, x: f32, y: f32) -> Option<String> {
    let mut best: Option<(f32, &str)> = None;
    for edge in &board.edges {
        let Some(line) = edge_line(board, edge) else {
            continue;
        };
        let distance = point_segment_distance((x, y), line.start, line.end);
        if distance <= EDGE_HIT_DISTANCE
            && best.is_none_or(|(best_distance, _)| distance < best_distance)
        {
            best = Some((distance, edge.uuid.as_str()));
        }
    }
    best.map(|(_, uuid)| uuid.to_owned())
}

fn point_segment_distance(point: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py) = point;
    let (ax, ay) = a;
    let (bx, by) = b;
    let (dx, dy) = (bx - ax, by - ay);
    let length_squared = dx * dx + dy * dy;
    if length_squared <= f32::EPSILON {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / length_squared).clamp(0., 1.);
    let (cx, cy) = (ax + dx * t, ay + dy * t);
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Board {
        Board {
            uuid: "board".into(),
            page: quire_core::core::PageId(1),
            rev: "0000000000001-desk".into(),
            nodes: Vec::new(),
            edges: Vec::new(),
        }
    }

    fn node(uuid: &str, page: u64, shape: BoardShape, col: u32, row: u32) -> BoardNode {
        BoardNode {
            uuid: uuid.into(),
            board: "board".into(),
            page: quire_core::core::PageId(page),
            shape,
            col,
            row,
            rev: "0000000000002-desk".into(),
        }
    }

    fn edge(uuid: &str, from: &str, to: &str) -> BoardEdge {
        BoardEdge {
            uuid: uuid.into(),
            board: "board".into(),
            from: from.into(),
            to: to.into(),
            dashed: true,
            arrow: true,
            rev: "0000000000003-desk".into(),
        }
    }

    #[test]
    fn the_three_shapes_have_fixed_rendered_sizes() {
        assert_eq!(NodeRect::size(BoardShape::Rectangle), (176., 72.));
        assert_eq!(NodeRect::size(BoardShape::Circle), (116., 116.));
        assert_eq!(NodeRect::size(BoardShape::Diamond), (112., 112.));
    }

    #[test]
    fn edges_attach_to_shape_boundaries_through_node_uuids() {
        let mut board = board();
        board.nodes.push(node("a", 2, BoardShape::Rectangle, 0, 0));
        board.nodes.push(node("b", 3, BoardShape::Rectangle, 1, 0));
        let edge = edge("e", "a", "b");
        let line = edge_line(&board, &edge).unwrap();
        assert!((line.start.0 - 270.).abs() < 0.001);
        assert!((line.end.0 - 330.).abs() < 0.001);
        assert!((line.start.1 - line.end.1).abs() < 0.001);

        board.nodes[0].shape = BoardShape::Circle;
        board.nodes[1].shape = BoardShape::Diamond;
        let line = edge_line(&board, &edge).unwrap();
        let a = node_rect(&board.nodes[0]);
        let b = node_rect(&board.nodes[1]);
        assert!(line.start.0 >= a.x && line.start.0 <= a.x + a.width);
        assert!(line.end.0 >= b.x && line.end.0 <= b.x + b.width);
    }

    #[test]
    fn an_edge_has_a_click_corridor_and_is_selected_by_its_uuid() {
        let mut board = board();
        board.nodes.push(node("a", 2, BoardShape::Rectangle, 0, 0));
        board.nodes.push(node("b", 3, BoardShape::Rectangle, 1, 0));
        board.edges.push(edge("edge-id", "a", "b"));
        let line = edge_line(&board, &board.edges[0]).unwrap();
        let mid = (
            (line.start.0 + line.end.0) / 2.,
            (line.start.1 + line.end.1) / 2.,
        );
        assert_eq!(hit_edge(&board, mid.0, mid.1), Some("edge-id".to_owned()));
        assert_eq!(hit_edge(&board, mid.0, mid.1 + 100.), None);
    }

    #[test]
    fn a_renumbered_target_page_does_not_break_the_edge() {
        // The edge names the node UUID, not the target page id; the renderer
        // resolves the target page only when painting the label/hit action.
        let mut board = board();
        board.nodes.push(node("a", 2, BoardShape::Circle, 0, 0));
        board.nodes.push(node("b", 3, BoardShape::Diamond, 1, 0));
        board.edges.push(edge("e", "a", "b"));
        board.nodes[0].page = quire_core::core::PageId(902);
        assert!(edge_line(&board, &board.edges[0]).is_some());
        assert_eq!(hit_edge(&board, 1000., 1000.), None);
    }
}
