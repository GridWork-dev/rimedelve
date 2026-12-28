//! The UI grid and the scale rule, and the pure function that turns a pixel into a UI cell.
//!
//! A UI cell is 6 by 12 pixels at scale 1. **The scale is the largest integer `s` for which the
//! window still holds at least 80 columns and 24 rows**, on both dimensions: the columns are
//! `floor(w / (6 s))` and the rows `floor(h / (12 s))`, in logical pixels (the window's physical
//! size divided by the display factor). The pixels drawn per UI pixel are `s * factor`.
//!
//! Two different limits:
//! - Scale 2 needs 960 by 576, the smallest canvas of the browser page ([`PAGE_CANVAS_MIN`]). In a
//!   smaller native window the rule picks scale 1, where capital letters are only eight pixels
//!   tall.
//! - `below_minimum` is set only under 480 by 288, where even scale 1 holds fewer than 80 by 24.
//!
//! A text-size setting can only lower the scale; a larger value is refused and the automatic
//! scale is used. The scale is clamped to [`MAX_SCALE`] and the display factor to
//! [`MAX_FACTOR`], so no product here can overflow, whatever the window reports. All integer.

use crate::font::{TILE_H, TILE_W};

/// The smallest grid the UI is designed for.
pub const MIN_COLS: u32 = 80;
pub const MIN_ROWS: u32 = 24;
/// The largest UI scale the rule gives (a 4K window at scale 64 holds a handful of cells).
pub const MAX_SCALE: u32 = 64;
/// The largest display factor taken from the platform; a larger one is clamped to this.
pub const MAX_FACTOR: u32 = 16;

/// The browser page's canvas before the page knows its window, in CSS pixels: 1280 by 800, which
/// the scale rule turns into a 106 by 33 grid at scale 2.
pub const PAGE_CANVAS_DEFAULT: (u32, u32) = (1280, 800);
/// The smallest canvas the page draws, in CSS pixels: 960 by 576 is exactly 80 by 24 cells at
/// scale 2. A window smaller than this gets this canvas and the page scrolls.
pub const PAGE_CANVAS_MIN: (u32, u32) = (960, 576);
/// The largest side of the canvas, in CSS pixels: a window that reports an absurd size cannot ask
/// for a texture no device has.
pub const PAGE_CANVAS_MAX: u32 = 8192;

/// The page's canvas in CSS pixels for a window of `window_css` CSS pixels (its `innerWidth` and
/// `innerHeight`): the whole window, but never under [`PAGE_CANVAS_MIN`] nor over
/// [`PAGE_CANVAS_MAX`] a side, so the UI always holds 80 by 24 cells. `None`, or a window that
/// reports no size on a side (a page not yet laid out), gives [`PAGE_CANVAS_DEFAULT`]. The drawing
/// size, which [`ui_grid`] takes, comes from [`page_canvas_drawing`].
pub fn page_canvas(window_css: Option<(u32, u32)>) -> (u32, u32) {
    match window_css {
        Some((w, h)) if w > 0 && h > 0 => (
            w.clamp(PAGE_CANVAS_MIN.0, PAGE_CANVAS_MAX),
            h.clamp(PAGE_CANVAS_MIN.1, PAGE_CANVAS_MAX),
        ),
        _ => PAGE_CANVAS_DEFAULT,
    }
}

/// The page's canvas for a window of `window_css` CSS pixels at the display's whole-number pixel
/// ratio `factor`: the CSS size ([`page_canvas`]) and the ratio the drawing is made at. The drawing
/// size is the CSS size times that ratio, and it is never over [`PAGE_CANVAS_MAX`] a side: a ratio
/// that would pass it is lowered (to 1 at the lowest; the CSS size is at most [`PAGE_CANVAS_MAX`]
/// itself), so the surface asked of the device is always a size every device has, and the canvas
/// is stretched to its CSS size.
pub fn page_canvas_drawing(window_css: Option<(u32, u32)>, factor: u32) -> ((u32, u32), u32) {
    let css = page_canvas(window_css);
    let longest = css.0.max(css.1).max(1);
    let fits = (PAGE_CANVAS_MAX / longest).max(1);
    (css, factor.clamp(1, MAX_FACTOR).min(fits))
}

/// The grid the UI draws on, and the scale it draws at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiGrid {
    pub cols: u16,
    pub rows: u16,
    /// UI pixels per tile pixel, from the rule (or the setting): 1, 2, 3, ...
    pub scale: u32,
    /// The display scale factor (2 on a Retina screen).
    pub factor: u32,
    /// The window is under 80 by 24 cells even at scale 1.
    pub below_minimum: bool,
    /// The text-size setting asked for more than the window allows (or for 0) and was not used.
    pub setting_refused: bool,
}

impl UiGrid {
    /// Physical pixels per tile pixel: the scale times the display factor (saturating, so a
    /// grid built by hand with absurd numbers cannot overflow).
    pub fn pixel_scale(&self) -> u32 {
        self.scale.saturating_mul(self.factor)
    }

    /// One cell in physical pixels.
    pub fn cell_px(&self) -> (u32, u32) {
        let s = self.pixel_scale();
        (
            u32::from(TILE_W).saturating_mul(s),
            u32::from(TILE_H).saturating_mul(s),
        )
    }

    /// The grid in physical pixels (a window may be a few pixels larger).
    pub fn size_px(&self) -> (u32, u32) {
        let (cw, ch) = self.cell_px();
        (
            u32::from(self.cols).saturating_mul(cw),
            u32::from(self.rows).saturating_mul(ch),
        )
    }
}

/// The largest scale that keeps 80 by 24 cells in a window of `logical` pixels, at most
/// [`MAX_SCALE`], or 0 when even scale 1 does not.
pub fn largest_scale(logical: (u32, u32)) -> u32 {
    // floor(w / (6 s)) >= 80  <=>  w >= 480 s;  floor(h / (12 s)) >= 24  <=>  h >= 288 s.
    let by_w = logical.0 / (u32::from(TILE_W) * MIN_COLS);
    let by_h = logical.1 / (u32::from(TILE_H) * MIN_ROWS);
    by_w.min(by_h).min(MAX_SCALE)
}

/// The UI grid for a window of `window_px` physical pixels at display factor `factor` (clamped to
/// 1 to [`MAX_FACTOR`]), with the player's text-size `setting` (`None` is automatic).
pub fn ui_grid(window_px: (u32, u32), factor: u32, setting: Option<u8>) -> UiGrid {
    let factor = factor.clamp(1, MAX_FACTOR);
    let logical = (window_px.0 / factor, window_px.1 / factor);
    let largest = largest_scale(logical);
    let below_minimum = largest == 0;
    let auto = largest.max(1);
    let (scale, setting_refused) = match setting {
        None => (auto, false),
        Some(s) if s >= 1 && u32::from(s) <= auto => (u32::from(s), false),
        Some(_) => (auto, true),
    };
    let cols = logical.0 / (u32::from(TILE_W) * scale);
    let rows = logical.1 / (u32::from(TILE_H) * scale);
    UiGrid {
        cols: u16::try_from(cols).unwrap_or(u16::MAX),
        rows: u16::try_from(rows).unwrap_or(u16::MAX),
        scale,
        factor,
        below_minimum,
        setting_refused,
    }
}

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl PxRect {
    fn contains(self, px: (i32, i32)) -> bool {
        let dx = i64::from(px.0) - i64::from(self.x);
        let dy = i64::from(px.1) - i64::from(self.y);
        (0..i64::from(self.w)).contains(&dx) && (0..i64::from(self.h)).contains(&dy)
    }
}

/// What a pixel is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The UI cell (`col`, `row`). A wide glyph's two cells are two cells here; the UI maps both
    /// to the same widget.
    Ui(u16, u16),
    /// The world view. The pointer does nothing there.
    World,
    /// Outside the window's UI grid and the world rectangle (the few pixels past the last cell).
    Outside,
}

/// The pixel (`px`, physical, from the window's top left) as a UI cell, the world, or neither.
/// The world rectangle wins where it overlaps the grid: the grid covers the whole window, but the
/// HUD stays below that rectangle. While a modal panel is open the caller passes an empty rectangle
/// ([`crate::Ui::world_rect`]). The cell size and the division are computed wide, so any grid,
/// however it was built, gives a hit or `Outside` and never panics.
pub fn pointer_cell(px: (i32, i32), grid: &UiGrid, world: PxRect) -> Hit {
    if world.contains(px) {
        return Hit::World;
    }
    let (Ok(x), Ok(y)) = (u64::try_from(px.0), u64::try_from(px.1)) else {
        return Hit::Outside;
    };
    let s = u64::from(grid.scale).saturating_mul(u64::from(grid.factor));
    let cw = u64::from(TILE_W).saturating_mul(s).max(1);
    let ch = u64::from(TILE_H).saturating_mul(s).max(1);
    let (col, row) = (x / cw, y / ch);
    if col < u64::from(grid.cols)
        && row < u64::from(grid.rows)
        && let (Ok(col), Ok(row)) = (u16::try_from(col), u16::try_from(row))
    {
        return Hit::Ui(col, row);
    }
    Hit::Outside
}
