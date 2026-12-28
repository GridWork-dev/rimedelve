//! The client's side of the UI: the strings and atlas a locale needs, and the docked frame, a world
//! grid plus a UI grid over the same window.
//!
//! The HUD is docked: the UI grid covers the whole window and the HUD takes its last [`HUD_ROWS`]
//! rows, so the world's rows are the window minus the HUD. The UI never touches the game: it reads
//! a [`rimedelve_ui::views::HudView`] copied out of it, so drawing cannot change the game's state.
//! The cell view of a descent is this frame everywhere: in the window, on the page, in offscreen
//! pictures and in the headless dump. The GPU scene (`--scene`, `?scene=1`) has no docked UI: it
//! draws three rows of panel text below the world.

use rimedelve_game::Game;
use rimedelve_render::{
    Camera, CellBuffer, CellSize, UiLayer, compose_world, view_within_limits, viewport_cells,
    world_view_for,
};
use rimedelve_ui::cell::{UiBuffer, UiCell};
use rimedelve_ui::gallery::Env;
use rimedelve_ui::grid::{PxRect, UiGrid, ui_grid};
use rimedelve_ui::layout::Rect;
use rimedelve_ui::panels::hud::{HUD_ROWS, draw_hud};
use rimedelve_ui::text::Strings;
use rimedelve_ui::ui::Ui;
use rimedelve_ui::views::{RuinViews, hud_with};
use rimedelve_ui::{UiAtlas, embedded};

/// What a locale needs to draw text: its table and the atlas of its font.
pub struct UiHost {
    pub strings: Strings,
    pub atlas: UiAtlas,
    /// Names this atlas to the UI pass, which uploads a new generation afresh and appends to a
    /// known one (see `rimedelve_render::UiLayer::atlas_generation`).
    generation: u64,
}

/// The next atlas generation: every host built gets its own.
fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl UiHost {
    /// The embedded English text and font: it cannot fail, so the game always has text.
    pub fn english() -> UiHost {
        UiHost {
            strings: Strings::english(),
            atlas: UiAtlas::from_pack(&embedded::pack_en()),
            generation: next_generation(),
        }
    }

    /// The UI layer of `frame` for the UI pass: its cells, this host's atlas, drawn from the
    /// window's top-left at the frame's pixel scale.
    pub fn layer<'a>(&'a self, frame: &'a Frame) -> UiLayer<'a> {
        UiLayer {
            buffer: &frame.ui,
            atlas: &self.atlas,
            atlas_generation: self.generation,
            pixel_scale: frame.grid.pixel_scale(),
            origin: (0, 0),
        }
    }

    /// Locale `tag` read from `text_dir` and `font_dir` (native only: the page has no files).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(
        text_dir: &std::path::Path,
        font_dir: &std::path::Path,
        tag: &str,
    ) -> Result<UiHost, String> {
        let locale =
            rimedelve_ui::files::load_locale(text_dir, font_dir, tag).map_err(|e| e.to_string())?;
        Ok(UiHost {
            strings: locale.strings,
            atlas: UiAtlas::from_pack(&locale.pack),
            generation: next_generation(),
        })
    }
}

/// A world grid and the UI grid over the same window.
pub struct Frame {
    /// Every row is world (no panel rows).
    pub world: CellBuffer,
    /// The whole UI grid; the HUD is its last [`HUD_ROWS`] rows.
    pub ui: UiBuffer,
    pub grid: UiGrid,
    /// The world's rectangle in window pixels (the window above the HUD).
    pub world_px: PxRect,
    /// What the HUD's climb and rescue buttons open: the views of the state drawn.
    pub ruin: RuinViews,
}

/// The whole-number multiplier from a window's logical points to its pixels: the display scale
/// factor rounded, from 1 to 8. A NaN, an infinity or a value below 1 reads as 1. The float stays
/// at the window's or the page's boundary: frame composition sees whole pixels only.
pub fn pixel_scale(scale_factor: f64) -> u32 {
    if scale_factor.is_finite() {
        scale_factor.round().clamp(1.0, 8.0) as u32
    } else {
        1
    }
}

/// `cell` as pixels on a display with whole-number scale `scale`. The cell sizes the player picks
/// (`--cell`, the zoom list) are in logical points, so a scale-2 window draws every cell twice as
/// many pixels wide and high and shows the same grid as the headless dump.
pub fn physical_cell(cell: CellSize, scale: u32) -> CellSize {
    CellSize {
        w: cell.w.saturating_mul(scale),
        h: cell.h.saturating_mul(scale),
    }
}

/// Whether a docked frame can be made for a window: the one rule the page's draw and its report
/// share, so a window too large for its cell size composes nothing, drawn or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockedFit {
    /// No whole cell fits (a zero side, a cell larger than the window).
    Empty,
    /// More cells than a frame may hold ([`view_within_limits`]).
    TooLarge,
    /// A frame can be made.
    Fits,
}

/// [`DockedFit`] of a window of `window_px` pixels at world cell size `cell`: the cells that fit
/// in the whole window are counted, which is at least the world's (the HUD takes some rows).
pub fn docked_fit(window_px: (u32, u32), cell: CellSize) -> DockedFit {
    let (cols, rows) = viewport_cells(window_px, cell);
    if cols == 0 || rows == 0 {
        DockedFit::Empty
    } else if !view_within_limits(cols, rows) {
        DockedFit::TooLarge
    } else {
        DockedFit::Fits
    }
}

/// The rows of the UI grid the HUD takes: [`HUD_ROWS`], or all of a smaller grid, and none when
/// the grid has no drawable cell (no columns or no rows): reserving rows no cell can show would
/// take the world's room for an invisible HUD.
fn hud_rows(grid: &UiGrid) -> u16 {
    if grid.cols == 0 || grid.rows == 0 {
        return 0;
    }
    HUD_ROWS.min(grid.rows)
}

/// The window pixel row where the HUD's top row starts: `(rows - band) * cell height` of the UI
/// grid, which is where the UI cells really are. A window is rarely a whole number of UI rows, so
/// the spare pixels sit below the HUD, never between the world and it. A grid with no HUD (it has
/// no drawable cell) leaves the world the whole window.
fn hud_top_px(grid: &UiGrid, window_h: u32) -> u32 {
    let band = hud_rows(grid);
    if band == 0 {
        return window_h;
    }
    let top = u32::from(grid.rows - band).saturating_mul(grid.cell_px().1);
    top.min(window_h)
}

/// The world's size in cells in a window of `window_px` pixels at world cell size `cell`: the
/// window's width, and the height down to the HUD's top pixel, each whole cells.
pub fn world_cells(window_px: (u32, u32), cell: CellSize) -> (u16, u16) {
    world_cells_at(window_px, 1, cell)
}

/// [`world_cells`] on a display whose scale factor is `factor` (2 on a Retina screen): the UI
/// grid is computed in logical pixels and drawn `factor` times larger, so the HUD's height in
/// window pixels grows with it. `cell` is in window pixels, as the world is drawn.
pub fn world_cells_at(window_px: (u32, u32), factor: u32, cell: CellSize) -> (u16, u16) {
    world_cells_sized(window_px, factor, cell, None)
}

/// [`world_cells_at`] with the player's text size: the HUD's height, and so the world's, follow
/// the grid the HUD is drawn on. `None` is automatic.
pub fn world_cells_sized(
    window_px: (u32, u32),
    factor: u32,
    cell: CellSize,
    text_size: Option<u8>,
) -> (u16, u16) {
    let grid = ui_grid(window_px, factor, text_size);
    let world_h = hud_top_px(&grid, window_px.1);
    let cells = |px: u32, per: u32| u16::try_from(px / per.max(1)).unwrap_or(u16::MAX);
    (cells(window_px.0, cell.w), cells(world_h, cell.h))
}

/// The frame of `game` in a window of `window_px` pixels: the world above the HUD, and the UI
/// grid with the HUD drawn on it in `host`'s locale. `camera` pins the camera as `--camera` does.
pub fn frame_with_ui(
    host: &UiHost,
    game: &Game,
    window_px: (u32, u32),
    cell: CellSize,
    camera: Option<(i32, i32)>,
) -> Frame {
    frame_for_window(host, &mut Ui::new(), game, window_px, 1, cell, camera)
}

/// [`frame_with_ui`] for a live window: `ui` is the window's own UI state (its open modals,
/// hover and press), drawn over the world after the HUD, and `factor` the display scale factor.
/// The HUD's buttons and the modals' rows are registered with `ui` as part of the draw, so the
/// pointer is looked up in this frame's layout.
pub fn frame_for_window(
    host: &UiHost,
    ui: &mut Ui,
    game: &Game,
    window_px: (u32, u32),
    factor: u32,
    cell: CellSize,
    camera: Option<(i32, i32)>,
) -> Frame {
    frame_for_window_sized(host, ui, game, window_px, factor, cell, camera, None)
}

/// [`frame_for_window`] with the player's text size: `None` is automatic, and a size the window
/// cannot hold is refused by the scale rule (the grid is the automatic one). The HUD's thaw hint
/// names the fallback key; a live window uses [`frame_for_window_keyed`].
#[allow(clippy::too_many_arguments)]
pub fn frame_for_window_sized(
    host: &UiHost,
    ui: &mut Ui,
    game: &Game,
    window_px: (u32, u32),
    factor: u32,
    cell: CellSize,
    camera: Option<(i32, i32)>,
    text_size: Option<u8>,
) -> Frame {
    frame_for_window_keyed(
        host,
        ui,
        game,
        window_px,
        factor,
        cell,
        camera,
        text_size,
        rimedelve_ui::keys::FALLBACK_THAW_KEY,
    )
}

/// [`frame_for_window_sized`] with the label of the key bound to Thaw, for the HUD's thaw hint.
#[allow(clippy::too_many_arguments)]
pub fn frame_for_window_keyed(
    host: &UiHost,
    ui: &mut Ui,
    game: &Game,
    window_px: (u32, u32),
    factor: u32,
    cell: CellSize,
    camera: Option<(i32, i32)>,
    text_size: Option<u8>,
    thaw_key: &str,
) -> Frame {
    let grid = ui_grid(window_px, factor, text_size);
    // The world's rows end where the HUD of this same grid begins, at every text size.
    let (cols, rows) = world_cells_sized(window_px, factor, cell, text_size);
    let mut view = world_view_for(game, cols, rows);
    if let Some((x, y)) = camera {
        view.camera = Camera { x, y };
    }
    let world = compose_world(game, &view);

    let mut ui_buf = UiBuffer::new(grid.cols, grid.rows);
    // Clear cells: the world shows through wherever no panel draws.
    ui_buf.fill(ui_buf.bounds(), UiCell::CLEAR);
    let band = hud_rows(&grid);
    let area = Rect::new(0, grid.rows - band, grid.cols, band);
    ui.begin_frame();
    let env = Env {
        strings: &host.strings,
        atlas: &host.atlas,
    };
    let hud_view = hud_with(game, game.rules(), thaw_key);
    // Only the game is known here, not a campaign, so the Rescue prompt has no running cost
    // (`Campaign::running_cost`) to show.
    let ruin = RuinViews::of(game, &hud_view, None);
    // A grid with no drawable cell has no HUD to draw.
    if band > 0 {
        draw_hud(ui, &mut ui_buf, &env, area, &hud_view);
    }
    ui.draw(&env, &mut ui_buf);

    let world_px = PxRect {
        x: 0,
        y: 0,
        w: window_px.0,
        h: hud_top_px(&grid, window_px.1),
    };
    Frame {
        world,
        ui: ui_buf,
        grid,
        world_px,
        ruin,
    }
}

/// Draws `game` as the docked window frame on `gpu`, offscreen: the world at the window's
/// top-left, the HUD over the rest, in a picture of exactly `window` pixels. Every offscreen
/// picture of the cell view comes from here. Native only.
#[cfg(not(target_arch = "wasm32"))]
pub fn render_docked(
    gpu: &mut rimedelve_render::OffscreenRenderer,
    host: &UiHost,
    game: &Game,
    window: (u32, u32),
    cell: CellSize,
    camera: Option<(i32, i32)>,
) -> Result<(u32, u32, Vec<u8>), String> {
    // Refused before any grid is built: a window the device cannot draw and read back (a side
    // past the texture limit, a readback past the largest buffer) is an error here, not a
    // million-cell allocation first.
    gpu.check_window(window).map_err(|e| e.to_string())?;
    let frame = frame_with_ui(host, game, window, cell, camera);
    gpu.render_window(&frame.world, cell, Some(&host.layer(&frame)), window)
        .map_err(|e| e.to_string())
}

/// The text frame of a docked frame, as the dump and the page print it: the world's rows (none for
/// a window with no world rows, and no blank line in their place), then the UI block. Every line
/// ends with a newline.
pub fn dump_text(host: &UiHost, frame: &Frame) -> String {
    let mut out = String::new();
    let world = frame.world.to_text();
    if !world.is_empty() {
        out.push_str(&world);
        out.push('\n');
    }
    out.push_str(&ui_block(host, frame));
    out
}

/// The dump's UI block: `ui <cols>x<rows> scale <n> locale <tag>`, the UI rows, then
/// `ui_cells <16 hex>`. Every line ends with a newline.
pub fn ui_block(host: &UiHost, frame: &Frame) -> String {
    let mut out = format!(
        "ui {}x{} scale {} locale {}\n",
        frame.grid.cols,
        frame.grid.rows,
        frame.grid.scale,
        host.strings.locale()
    );
    // Trailing blanks are cut: the world's part of the grid is empty and the rows would be mostly
    // spaces. The checksum below covers every cell.
    for line in frame.ui.to_text(&host.atlas).lines() {
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push_str(&format!("ui_cells {:016x}\n", frame.ui.checksum()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_game::{PROVING_LEVEL, parse_level};
    use rimedelve_render::cells::palette;

    fn game() -> Game {
        crate::play_script(
            parse_level(PROVING_LEVEL).expect("the proving level parses"),
            "sssdd.t",
        )
        .expect("plays")
    }

    #[test]
    fn the_hud_is_docked_and_the_world_rows_are_the_window_minus_the_hud() {
        let host = UiHost::english();
        let game = game();
        // (window, world cell, expected world cells, UI grid)
        for (window, cell, world, ui) in [
            ((640, 480), CellSize { w: 8, h: 16 }, (80, 27), (106, 40)),
            ((960, 576), CellSize { w: 6, h: 12 }, (160, 40), (80, 24)),
            ((1280, 800), CellSize { w: 12, h: 24 }, (106, 29), (106, 33)),
            ((480, 288), CellSize { w: 6, h: 12 }, (80, 20), (80, 24)),
            // 800 is not a whole number of 24-pixel UI rows (792 are), so the HUD starts at pixel
            // 696 and the world is 43 rows of 16 pixels (688), not the 44 a window-minus-four-rows
            // sum would give: 44 rows reach pixel 704 and overlap the HUD's top row.
            ((1280, 800), CellSize { w: 8, h: 16 }, (160, 43), (106, 33)),
        ] {
            let frame = frame_with_ui(&host, &game, window, cell, None);
            assert_eq!((frame.world.cols, frame.world.rows), world, "{window:?}");
            assert_eq!((frame.ui.cols(), frame.ui.rows()), ui, "{window:?}");
            // The HUD is the last four rows of the UI grid and starts where the world ends.
            let (_, ch) = frame.grid.cell_px();
            let hud_top = u32::from(frame.grid.rows - HUD_ROWS) * ch;
            assert_eq!(
                frame.world_px.h, hud_top,
                "{window:?}: the world ends where the HUD starts"
            );
            assert!(
                u32::from(frame.world.rows) * cell.h <= hud_top,
                "{window:?}: no overlap"
            );
            assert!((u32::from(frame.world.rows) + 1) * cell.h > hud_top);
            let text = frame.ui.to_text(&host.atlas);
            let lines: Vec<&str> = text.lines().collect();
            let first_hud = lines.len() - usize::from(HUD_ROWS);
            assert!(lines[first_hud].starts_with("torch "), "{window:?}");
            assert!(
                lines[..first_hud].iter().all(|l| l.trim().is_empty()),
                "{window:?}: nothing above the HUD"
            );
        }
    }

    #[test]
    fn world_cells_leave_the_hud_out_for_every_window() {
        let cell = CellSize { w: 8, h: 16 };
        for w in (480..=1920).step_by(37) {
            for h in (288..=1080).step_by(41) {
                let grid = ui_grid((w, h), 1, None);
                let (cols, rows) = world_cells((w, h), cell);
                // The HUD's top row starts at this pixel, odd window or not, and the world
                // never reaches it: the regions meet at that pixel with the world's last whole
                // cell above it and the spare pixels below the HUD.
                let hud_top = u32::from(grid.rows - HUD_ROWS) * grid.cell_px().1;
                let frame_px = {
                    let host = UiHost::english();
                    frame_with_ui(&host, &game(), (w, h), cell, None).world_px
                };
                assert_eq!(frame_px.h, hud_top, "{w}x{h}: the regions meet exactly");
                assert!(
                    hud_top + u32::from(HUD_ROWS) * grid.cell_px().1 <= h,
                    "{w}x{h}"
                );
                assert_eq!(u32::from(cols), w / cell.w);
                assert!(u32::from(rows) * cell.h <= hud_top, "{w}x{h}: no overlap");
                assert!((u32::from(rows) + 1) * cell.h > hud_top, "{w}x{h}");
            }
        }
    }

    #[test]
    fn the_world_meets_the_hud_at_every_text_size() {
        // A text size below automatic changes the HUD's grid, so the world's rows must follow it:
        // no blank band between the world and the HUD, no overlap.
        let host = UiHost::english();
        let game = game();
        let cell = CellSize { w: 8, h: 16 };
        for (w, h) in [
            (1280, 800),
            (1920, 1080),
            (2560, 1440),
            (1000, 700),
            (1283, 811),
        ] {
            let largest = u8::try_from(rimedelve_ui::grid::largest_scale((w, h))).expect("small");
            for size in std::iter::once(None).chain((1..=largest).map(Some)) {
                let frame = frame_for_window_sized(
                    &host,
                    &mut Ui::new(),
                    &game,
                    (w, h),
                    1,
                    cell,
                    None,
                    size,
                );
                let (_, ch) = frame.grid.cell_px();
                let hud_top = u32::from(frame.grid.rows - HUD_ROWS) * ch;
                assert_eq!(frame.world_px.h, hud_top, "{w}x{h} size {size:?}");
                assert!(
                    u32::from(frame.world.rows) * cell.h <= hud_top,
                    "{w}x{h} size {size:?}: no overlap"
                );
                assert!(
                    (u32::from(frame.world.rows) + 1) * cell.h > hud_top,
                    "{w}x{h} size {size:?}: no blank band"
                );
            }
        }
    }

    #[test]
    fn a_window_too_large_for_its_cell_size_makes_no_frame() {
        let cell = |w, h| CellSize { w, h };
        assert_eq!(docked_fit((1280, 800), cell(8, 16)), DockedFit::Fits);
        assert_eq!(docked_fit((0, 800), cell(8, 16)), DockedFit::Empty);
        assert_eq!(docked_fit((1280, 800), cell(0, 16)), DockedFit::Empty);
        assert_eq!(docked_fit((7, 800), cell(8, 16)), DockedFit::Empty);
        // A side may have 4096 cells and a frame 4096 times 1024: both limits hold exactly, and one
        // more column or row is too many.
        assert_eq!(docked_fit((4096, 100), cell(1, 1)), DockedFit::Fits);
        assert_eq!(docked_fit((4097, 100), cell(1, 1)), DockedFit::TooLarge);
        assert_eq!(docked_fit((4096, 1024), cell(1, 1)), DockedFit::Fits);
        assert_eq!(docked_fit((4096, 1025), cell(1, 1)), DockedFit::TooLarge);
        // The page's largest canvas makes no frame with cells of one pixel, but does with 6 by 12.
        assert_eq!(docked_fit((8192, 8192), cell(1, 1)), DockedFit::TooLarge);
        assert_eq!(docked_fit((8192, 8192), cell(6, 12)), DockedFit::Fits);
    }

    #[test]
    fn the_dump_text_is_the_world_rows_then_the_ui_block() {
        let host = UiHost::english();
        let game = game();
        let frame = frame_with_ui(&host, &game, (640, 480), CellSize { w: 8, h: 16 }, None);
        let text = dump_text(&host, &frame);
        let world = frame.world.to_text();
        assert!(text.starts_with(&format!("{world}\nui 106x40 scale 1 locale en\n")));
        assert!(text.ends_with(&format!("ui_cells {:016x}\n", frame.ui.checksum())));
        assert_eq!(text.lines().count(), 27 + 1 + 40 + 1);
        // A window with no world rows has no world text and no blank line in its place.
        let flat = frame_with_ui(&host, &game, (960, 40), CellSize { w: 8, h: 16 }, None);
        assert!(dump_text(&host, &flat).starts_with("ui "));
    }

    #[test]
    fn the_world_frame_has_no_panel_rows() {
        let host = UiHost::english();
        let game = game();
        let frame = frame_with_ui(&host, &game, (640, 480), CellSize { w: 8, h: 16 }, None);
        // Every cell is on the world's background colour, and no row holds the panel's text.
        assert!(
            frame
                .world
                .cells
                .iter()
                .all(|c| c.bg == palette::BACKGROUND)
        );
        let text = frame.world.to_text();
        assert!(!text.contains("torch"), "{text}");
        assert!(!text.contains("home"), "{text}");
        // The combined frame of `frame_cells` does have a panel: its last three rows.
        let combined = crate::frame_cells(&game, 80, 30);
        assert!(combined.cells.iter().any(|c| c.bg != palette::BACKGROUND));
        // The docked frame's world is the combined frame's world rows, cell for cell, when the
        // camera is pinned to the same cell and the grids are the same width.
        let old = crate::frame_cells_at(&game, 80, 30, Some((0, 0)));
        let new = frame_with_ui(
            &host,
            &game,
            (640, 480),
            CellSize { w: 8, h: 16 },
            Some((0, 0)),
        )
        .world;
        let cols = usize::from(new.cols);
        let rows = usize::from(new.rows);
        assert_eq!(&old.cells[..cols * rows], &new.cells[..cols * rows]);
    }
}
