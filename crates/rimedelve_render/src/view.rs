//! What part of the world the grid shows: cell sizes, the viewport, zoom and
//! the camera. Pure functions of integers; no GPU and no floats, so native and
//! wasm agree.

/// A cell's size in whole pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSize {
    pub w: u32,
    pub h: u32,
}

/// The zoom steps, smallest first: two base sizes and their doubles.
pub const CELL_SIZES: [CellSize; 4] = [
    CellSize { w: 6, h: 12 },
    CellSize { w: 8, h: 16 },
    CellSize { w: 12, h: 24 },
    CellSize { w: 16, h: 32 },
];

/// The cell size a client starts at.
pub const DEFAULT_CELL_SIZE: CellSize = CellSize { w: 8, h: 16 };

/// The size of the first window, in logical pixels, and the size in pixels that a frame fills when
/// nobody says how many cells it has.
pub const DEFAULT_TARGET: (u32, u32) = (640, 480);

/// The most columns or rows a frame may have. The farthest zoom out is 6x12;
/// a 16K display (15360 x 8640 pixels) at that size is 2560 x 720 cells, so this
/// leaves 1.6x margin on the wider side.
pub const MAX_VIEW_SIDE: u16 = 4096;

/// The most cells a frame may have: the sim's own limit of `1 << 22`, 2.3x a 16K
/// display at the farthest zoom out (1.84 million cells). A full frame of this
/// size is about 34 MB of cells and 4 MB of text.
pub const MAX_VIEW_CELLS: u32 = 1 << 22;

/// Whether a `cols x rows` frame is within [`MAX_VIEW_SIDE`] and
/// [`MAX_VIEW_CELLS`]. Callers that take a frame size from outside (a flag, a
/// window) check it before they build a buffer, so a typo or an absurd window
/// is an error or a skipped frame, not a multi-gigabyte allocation.
pub fn view_within_limits(cols: u16, rows: u16) -> bool {
    cols <= MAX_VIEW_SIDE
        && rows <= MAX_VIEW_SIDE
        && u32::from(cols) * u32::from(rows) <= MAX_VIEW_CELLS
}

/// The whole cells of size `cell` that fit in `target` pixels, each axis capped
/// at `u16::MAX`. `(0, 0)` when the target or the cell has a zero.
pub fn viewport_cells(target: (u32, u32), cell: CellSize) -> (u16, u16) {
    if target.0 == 0 || target.1 == 0 || cell.w == 0 || cell.h == 0 {
        return (0, 0);
    }
    let fit = |pixels: u32, cell: u32| u16::try_from(pixels / cell).unwrap_or(u16::MAX);
    (fit(target.0, cell.w), fit(target.1, cell.h))
}

/// Where a grid of `view` cells starts inside `target`: the leftover pixels
/// split evenly. `None` when the view is empty or does not fit.
pub fn target_offset(target: (u32, u32), cell: CellSize, view: (u16, u16)) -> Option<(u32, u32)> {
    if view.0 == 0 || view.1 == 0 {
        return None;
    }
    let grid_w = u64::from(view.0) * u64::from(cell.w);
    let grid_h = u64::from(view.1) * u64::from(cell.h);
    let left_x = u64::from(target.0).checked_sub(grid_w)?;
    let left_y = u64::from(target.1).checked_sub(grid_h)?;
    Some((
        u32::try_from(left_x / 2).ok()?,
        u32::try_from(left_y / 2).ok()?,
    ))
}

/// The zoom step `delta` places from `current` in [`CELL_SIZES`], clamped to
/// the list. A size that is not in the list counts as [`DEFAULT_CELL_SIZE`].
pub fn zoom_step(current: CellSize, delta: i32) -> CellSize {
    let index = |size: CellSize| CELL_SIZES.iter().position(|&s| s == size);
    let from = index(current)
        .or_else(|| index(DEFAULT_CELL_SIZE))
        .unwrap_or(0);
    let last = CELL_SIZES.len() - 1;
    let to = i64::try_from(from)
        .unwrap_or(0)
        .saturating_add(i64::from(delta))
        .clamp(0, i64::try_from(last).unwrap_or(0));
    CELL_SIZES
        .get(usize::try_from(to).unwrap_or(0))
        .copied()
        .unwrap_or(DEFAULT_CELL_SIZE)
}

/// The world cell at the viewport's top-left. Whole cells only, so the glyph
/// grid stays locked to the world. Negative when a small world is centred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Camera {
    pub x: i32,
    pub y: i32,
}

impl Camera {
    /// The camera that keeps `focus` in the middle of a `viewport` of cells over
    /// a `world` of cells, without showing past the world's edges. Per axis: a
    /// world no larger than the viewport is centred; a larger one follows the
    /// focus, clamped to `0..=world - viewport`.
    pub fn follow(world: (i32, i32), focus: (i32, i32), viewport: (u16, u16)) -> Camera {
        Camera {
            x: follow_axis(world.0, focus.0, viewport.0),
            y: follow_axis(world.1, focus.1, viewport.1),
        }
    }
}

fn follow_axis(world: i32, focus: i32, viewport: u16) -> i32 {
    let (world, focus, viewport) = (i64::from(world), i64::from(focus), i64::from(viewport));
    let camera = if world <= viewport {
        -((viewport - world) / 2)
    } else {
        (focus - viewport / 2).clamp(0, world - viewport)
    };
    i32::try_from(camera).unwrap_or(if camera < 0 { i32::MIN } else { i32::MAX })
}

/// What the world view draws: a grid of `cols x rows` cells, with `camera` at the top-left of the
/// world area and each world tile drawn as a block of `tile_cells` cells. In a frame with the
/// panel, the last three rows are the panel and the rest are the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub cols: u16,
    pub rows: u16,
    pub camera: Camera,
    pub tile_cells: (u16, u16),
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn size(w: u32, h: u32) -> CellSize {
        CellSize { w, h }
    }

    #[test]
    fn viewport_cells_floors_and_handles_zero() {
        assert_eq!(viewport_cells((640, 480), size(8, 16)), (80, 30));
        assert_eq!(viewport_cells((640, 480), size(6, 12)), (106, 40));
        assert_eq!(viewport_cells((10, 10), size(16, 32)), (0, 0));
        assert_eq!(viewport_cells((0, 480), size(8, 16)), (0, 0));
        assert_eq!(viewport_cells((640, 0), size(8, 16)), (0, 0));
        assert_eq!(viewport_cells((640, 480), size(0, 16)), (0, 0));
        assert_eq!(viewport_cells((640, 480), size(8, 0)), (0, 0));
        assert_eq!(
            viewport_cells((u32::MAX, u32::MAX), size(1, 1)),
            (65535, 65535)
        );
    }

    #[test]
    fn view_limits_hold_the_largest_real_use_with_margin() {
        // The farthest zoom out is 6x12. A 16K display (15360 x 8640 pixels) at that
        // size is 2560 x 720 cells: well inside both limits.
        let (cols, rows) = viewport_cells((15360, 8640), size(6, 12));
        assert_eq!((cols, rows), (2560, 720));
        assert!(view_within_limits(cols, rows));
        assert!(
            u32::from(cols) * u32::from(rows) * 2 < MAX_VIEW_CELLS,
            "the cell limit has at least 2x margin over a 16K display"
        );
        assert!(
            u32::from(MAX_VIEW_SIDE) * 5 > u32::from(cols) * 3,
            "and the side limit 1.6x"
        );
        // At 640 x 480, the default target, even 1x1 cells stay inside.
        assert!(view_within_limits(640, 480));
    }

    #[test]
    fn view_within_limits_is_exact_at_the_boundary() {
        assert_eq!(MAX_VIEW_SIDE, 4096);
        assert_eq!(MAX_VIEW_CELLS, 1 << 22);
        // Both limits hold at the edge and fail one past it.
        assert!(
            view_within_limits(4096, 1024),
            "4096 x 1024 is exactly the cell limit"
        );
        assert!(
            !view_within_limits(4096, 1025),
            "one row over the cell limit"
        );
        assert!(view_within_limits(1024, 4096));
        assert!(!view_within_limits(1025, 4096));
        assert!(view_within_limits(4096, 1), "a side at the limit");
        assert!(!view_within_limits(4097, 1), "one past the side limit");
        assert!(!view_within_limits(1, 4097));
        assert!(
            !view_within_limits(4096, 4096),
            "each side is within its limit, the total is not"
        );
        assert!(!view_within_limits(u16::MAX, u16::MAX));
        assert!(!view_within_limits(u16::MAX, 1));
        // Empty views are within limits: they draw nothing.
        assert!(view_within_limits(0, 0));
        assert!(
            !view_within_limits(0, 4097),
            "the side limit holds for an empty view too"
        );
    }

    #[test]
    fn target_offset_splits_the_leftover() {
        assert_eq!(
            target_offset((700, 500), size(8, 16), (80, 30)),
            Some((30, 10))
        );
        assert_eq!(
            target_offset((640, 480), size(8, 16), (80, 30)),
            Some((0, 0)),
            "an exact fit"
        );
        assert_eq!(target_offset((639, 480), size(8, 16), (80, 30)), None);
        assert_eq!(target_offset((640, 479), size(8, 16), (80, 30)), None);
        assert_eq!(target_offset((640, 480), size(8, 16), (0, 30)), None);
        assert_eq!(target_offset((640, 480), size(8, 16), (80, 0)), None);
        assert_eq!(
            target_offset(
                (u32::MAX, u32::MAX),
                size(u32::MAX, u32::MAX),
                (u16::MAX, u16::MAX)
            ),
            None,
            "no overflow"
        );
    }

    #[test]
    fn zoom_step_clamps_at_both_ends() {
        assert_eq!(zoom_step(size(16, 32), 1), size(16, 32));
        assert_eq!(zoom_step(size(6, 12), -1), size(6, 12));
        assert_eq!(zoom_step(size(8, 16), 1), size(12, 24));
        assert_eq!(zoom_step(size(8, 16), -5), size(6, 12));
        assert_eq!(zoom_step(size(8, 16), 5), size(16, 32));
        assert_eq!(
            zoom_step(size(7, 7), 1),
            size(12, 24),
            "unknown reads as 8 x 16"
        );
        assert_eq!(zoom_step(size(8, 16), 0), size(8, 16));
        assert_eq!(zoom_step(size(8, 16), i32::MAX), size(16, 32));
        assert_eq!(zoom_step(size(8, 16), i32::MIN), size(6, 12));
    }

    #[test]
    fn follow_centres_a_world_smaller_than_the_view() {
        assert_eq!(
            Camera::follow((24, 12), (3, 3), (80, 29)),
            Camera { x: -28, y: -8 },
            "a 24 x 12 world sits in the middle of the view"
        );
    }

    #[test]
    fn follow_clamps_at_the_world_edges() {
        let world = (120, 60);
        let view = (80, 29);
        assert_eq!(Camera::follow(world, (0, 0), view), Camera { x: 0, y: 0 });
        assert_eq!(
            Camera::follow(world, (119, 59), view),
            Camera { x: 40, y: 31 }
        );
        assert_eq!(
            Camera::follow(world, (104, 29), view),
            Camera { x: 40, y: 15 }
        );
    }

    #[test]
    fn follow_keeps_the_focus_inside_the_viewport() {
        let world = (120, 60);
        for view in [(80, 29), (1, 1), (7, 3), (106, 39), (120, 60), (200, 100)] {
            for fx in 0..120 {
                for fy in 0..60 {
                    let cam = Camera::follow(world, (fx, fy), view);
                    let (sx, sy) = (fx - cam.x, fy - cam.y);
                    assert!(
                        (0..i32::from(view.0)).contains(&sx)
                            && (0..i32::from(view.1)).contains(&sy),
                        "focus ({fx}, {fy}) in view {view:?} lands at ({sx}, {sy})"
                    );
                }
            }
        }
    }

    #[test]
    fn follow_never_overflows_at_extremes() {
        let extremes = [i32::MIN, i32::MIN + 1, -1, 0, 1, i32::MAX - 1, i32::MAX];
        let views = [0, 1, 2, u16::MAX];
        for &wx in &extremes {
            for &wy in &extremes {
                for &fx in &extremes {
                    for &fy in &extremes {
                        for &vx in &views {
                            for &vy in &views {
                                let _ = Camera::follow((wx, wy), (fx, fy), (vx, vy));
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn camera_moves_in_whole_cells() {
        let world = (120, 60);
        for view in [(80, 29), (7, 3), (106, 39)] {
            for fy in [0, 29, 59] {
                let mut previous = Camera::follow(world, (0, fy), view);
                for fx in 1..120 {
                    let cam = Camera::follow(world, (fx, fy), view);
                    assert!(
                        (0..=1).contains(&(cam.x - previous.x)),
                        "x jumped from {} to {} at focus {fx}",
                        previous.x,
                        cam.x
                    );
                    assert_eq!(cam.y, previous.y, "y does not follow x");
                    previous = cam;
                }
            }
        }
    }
}
