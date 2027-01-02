//! Seed only a new, explicitly named scratch database for board-zoom review.
//!
//! The board is placed at the user's reported 175% content zoom with adjacent
//! grid cells and all three silhouettes, so a real window can be checked for
//! rectangle surfaces spilling over their neighbours and for the sidebar
//! staying at its authored width.
use anyhow::{Result, bail};
use quire_core::core::board::BoardShape;
use quire_gpui::session::Session;
use std::path::PathBuf;

fn main() -> Result<()> {
    let path = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("provide a NEW scratch database path"),
    );
    if path.exists() {
        bail!("visual probe refuses an existing database");
    }
    let mut session = Session::open(&path)?;
    session.set_setting("gpui.ui-scale-v2", "1.75");
    session.set_setting("gpui.theme", "midnight");
    session.set_setting("gpui.quick-note-on-start", "false");
    let board_page = session.create_board_page(None);
    let board = session
        .boards
        .board_for_page(board_page)
        .expect("board")
        .uuid
        .clone();
    let cells = [
        (0u32, 0u32, BoardShape::Rectangle),
        (1, 0, BoardShape::Rectangle),
        (2, 0, BoardShape::Rectangle),
        (0, 1, BoardShape::Rectangle),
        (1, 1, BoardShape::Rectangle),
        (2, 1, BoardShape::Rectangle),
        (0, 2, BoardShape::Circle),
        (1, 2, BoardShape::Diamond),
    ];
    for (index, (col, row, shape)) in cells.into_iter().enumerate() {
        session
            .board_add_free_node_at(
                &board,
                format!("节点 {}", index + 1),
                shape,
                Some((col, row)),
            )
            .expect("node");
    }
    session.select_page(board_page);
    session.persistence.force_flush()?;
    println!("seeded board zoom probe: {}", path.display());
    Ok(())
}
