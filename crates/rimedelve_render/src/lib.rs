//! Everything that draws the game: the flat text view (the cell buffer, the view and camera, the
//! world view and the wgpu glyph pass), the 3D scene drawn as glyphs, and the UI pass.

// The manual clock, the frame source and the settled capture (no GPU code).
pub mod capture;
pub mod cells;
pub mod glyphs;
pub mod gpu;
pub mod panel;
// The settlement's surface map as text cells, with six panel rows of its own.
pub mod settlement_frame;
// The UI pass: draws `rimedelve_ui`'s cells over the world.
pub mod ui_pass;
pub mod view;
pub mod world_view;
// The 3D scene: its GPU passes, and its camera, geometry and snapshot. The flat text view above
// does not use them.
pub mod passes;
pub mod scene;

pub use cells::{BLANK_GLYPH, Cell, CellBuffer, luma, palette};
pub use glyphs::{ATLAS_COLUMNS, GlyphAtlas};
pub use gpu::{GridLayout, RenderError, Renderer, grid_layout, placed_layout};
#[cfg(not(target_arch = "wasm32"))]
pub use gpu::{OffscreenRenderer, render_to_rgba};
pub use panel::{panel_lines, panel_lines_fit};
pub use ui_pass::{UiLayer, UiPass};
pub use view::{
    CELL_SIZES, Camera, CellSize, DEFAULT_CELL_SIZE, DEFAULT_TARGET, MAX_VIEW_CELLS, MAX_VIEW_SIDE,
    View, target_offset, view_within_limits, viewport_cells, zoom_step,
};
pub use world_view::{
    ENEMY_INK, PANEL_ROWS, compose_world, compose_world_view, view_for, world_view_for,
};
