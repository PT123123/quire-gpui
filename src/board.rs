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
/// The rectangle's corner is a superellipse, not a circular arc: the
/// curvature falls continuously to zero where the corner meets the straight
/// edge (the "continuous corner" of iOS/Figma). The exponent and the number
/// of segments are presentation constants; no node stores them.
pub const SQUIRCLE_RADIUS: f32 = 14.;
pub const SQUIRCLE_EXPONENT: f32 = 5.;
pub const SQUIRCLE_SEGMENTS: u32 = 12;

/// Local presentation preference for the same board data. "canvas" is the
/// spatial node graph; "outline" is the Mubu-like text flow derived from the
/// same nodes and directed edges. It is per board page and shell-local; a
/// page's kind, not this preference, decides whether it opens as a document
/// or a board.
pub fn board_layout_key(page: u64) -> String {
    format!("gpui.board.layout.{page}")
}

/// Shell-local sibling order of the derived outline: a flat pre-order list of
/// node UUIDs. The graph still owns hierarchy (edges); this only remembers
/// where the reader put a node among its siblings, because the grid slot is a
/// canvas coordinate and cannot express "between two adjacent cells".
pub fn board_outline_order_key(page: u64) -> String {
    format!("gpui.board.outline.order.{page}")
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

/// The rectangle surface's fill and border outlines in the same logical pixel
/// space as the node's layout box. `zoom` converts the design rect to window
/// pixels; the returned points already carry it, so a canvas painter must map
/// them with raw `gpui::px`, never with the UI-zoom helper again. Doing the
/// latter made the painted surface zoom² wide and overlap neighbouring cells.
#[derive(Debug, Clone, PartialEq)]
pub struct RectSurfaceOutline {
    pub fill: Vec<(f32, f32)>,
    pub border: Vec<(f32, f32)>,
    pub border_width: f32,
}

pub fn rect_surface_outline(rect: NodeRect, zoom: f32, border_width: f32) -> RectSurfaceOutline {
    let zoom = zoom.max(0.);
    let width = rect.width * zoom;
    let height = rect.height * zoom;
    let radius = SQUIRCLE_RADIUS.min(rect.width / 2.).min(rect.height / 2.) * zoom;
    let border_width = border_width * zoom;
    let fill = squircle_points(width, height, radius, SQUIRCLE_EXPONENT, SQUIRCLE_SEGMENTS);
    let inset = border_width / 2.;
    let border = squircle_points(
        (width - inset * 2.).max(0.1),
        (height - inset * 2.).max(0.1),
        (radius - inset).max(0.),
        SQUIRCLE_EXPONENT,
        SQUIRCLE_SEGMENTS,
    )
    .into_iter()
    .map(|(x, y)| (x + inset, y + inset))
    .collect();
    RectSurfaceOutline {
        fill,
        border,
        border_width,
    }
}

/// Sample points of a rectangle whose four corners are superellipse quarters
/// joined by straight edges. `exponent` 2 is a circular corner; values above
/// 2 flatten the curvature at the edge junction and fuller the diagonal (a
/// squircle). Points run clockwise from the end of the top-left corner, so a
/// closed polygon through them is the complete outline.
pub fn squircle_points(
    width: f32,
    height: f32,
    radius: f32,
    exponent: f32,
    segments: u32,
) -> Vec<(f32, f32)> {
    let width = width.max(0.);
    let height = height.max(0.);
    let radius = radius.max(0.).min(width / 2.).min(height / 2.);
    if radius <= f32::EPSILON {
        return vec![(0., 0.), (width, 0.), (width, height), (0., height)];
    }
    let exponent = exponent.max(2.);
    let power = 2. / exponent;
    let segments = segments.max(1);
    let mut points = Vec::with_capacity((segments as usize + 1) * 4);
    // Corner centres, clockwise from top-right. Each quarter sweeps from the
    // end of one straight edge to the start of the next.
    let corners: [(f32, f32, f32, f32, u8); 4] = [
        (width - radius, radius, 1., -1., 0u8),
        (width - radius, height - radius, 1., 1., 1u8),
        (radius, height - radius, -1., 1., 2u8),
        (radius, radius, -1., -1., 3u8),
    ];
    for (cx, cy, sx, sy, corner) in corners {
        for step in 0..=segments {
            let angle = std::f32::consts::FRAC_PI_2 * step as f32 / segments as f32;
            // cos(π/2) is a tiny negative in f32; a fractional power of a
            // negative number is NaN, so clamp the quarter-circle basis first.
            let (sin, cos) = (angle.sin().max(0.), angle.cos().max(0.));
            let (x, y) = match corner {
                // top-right: top edge -> right edge
                0 => (sx * radius * sin.powf(power), sy * radius * cos.powf(power)),
                // bottom-right: right edge -> bottom edge
                1 => (sx * radius * cos.powf(power), sy * radius * sin.powf(power)),
                // bottom-left: bottom edge -> left edge
                2 => (sx * radius * sin.powf(power), sy * radius * cos.powf(power)),
                // top-left: left edge -> top edge
                _ => (sx * radius * cos.powf(power), sy * radius * sin.powf(power)),
            };
            points.push((cx + x, cy + y));
        }
    }
    points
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
            label: String::new(),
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

    #[test]
    fn a_squircle_corner_is_continuous_and_stays_inside_the_rectangle() {
        let points = squircle_points(176., 72., SQUIRCLE_RADIUS, SQUIRCLE_EXPONENT, 12);
        assert_eq!(points.len(), 4 * 13);
        for (x, y) in &points {
            assert!(
                *x >= -0.001 && *x <= 176.001 && *y >= -0.001 && *y <= 72.001,
                "a corner sample escaped the rectangle: ({x}, {y})"
            );
        }
        let first = points[0];
        assert!(
            (first.0 - (176. - SQUIRCLE_RADIUS)).abs() < 0.001 && first.1.abs() < 0.001,
            "the top-right corner starts where the top edge ends"
        );
        let last = points[points.len() - 1];
        assert!(
            (last.0 - SQUIRCLE_RADIUS).abs() < 0.001 && last.1.abs() < 0.001,
            "the top-left corner ends where the top edge starts"
        );

        // At the 45° diagonal a superellipse corner reaches further out than
        // a circular corner of the same radius: that is the continuous curve.
        let corner = points[6.min(points.len() - 1)];
        let dx = corner.0 - (176. - SQUIRCLE_RADIUS);
        let dy = SQUIRCLE_RADIUS - corner.1;
        let circle_diagonal = SQUIRCLE_RADIUS * (1. - 1. / 2f32.sqrt());
        assert!(
            (dx - dy).abs() < 0.001 && dx > circle_diagonal,
            "the squircle must reach closer to the corner than a circular corner at the diagonal"
        );

        let square = squircle_points(176., 72., 0., SQUIRCLE_EXPONENT, 12);
        assert_eq!(square, vec![(0., 0.), (176., 0.), (176., 72.), (0., 72.)]);
    }

    #[test]
    fn a_zoomed_rectangle_surface_fills_its_layout_box_exactly_once() {
        let node = node("a", 2, BoardShape::Rectangle, 0, 0);
        let rect = node_rect(&node);
        for zoom in [0.5, 1.0, 1.75, 2.0, 3.0] {
            let outline = rect_surface_outline(rect, zoom, 1.4);
            let max_x = outline.fill.iter().map(|p| p.0).fold(0., f32::max);
            let max_y = outline.fill.iter().map(|p| p.1).fold(0., f32::max);
            assert!(
                (max_x - rect.width * zoom).abs() < 0.001
                    && (max_y - rect.height * zoom).abs() < 0.001,
                "at {zoom}× the surface must end at the layout box edge, not at zoom²"
            );
            assert!((outline.border_width - 1.4 * zoom).abs() < 0.001);
            let border_max_x = outline.border.iter().map(|p| p.0).fold(0., f32::max);
            assert!(
                border_max_x <= rect.width * zoom + 0.001,
                "the border ring stays inside the node at {zoom}×"
            );
        }
    }
}
