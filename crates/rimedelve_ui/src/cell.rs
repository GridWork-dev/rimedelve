//! UI cells and the buffer that holds them.
//!
//! A [`UiCell`] is a 16-bit atlas slot, a width flag, an ink colour and a
//! background colour. A wide glyph takes two cells: a `Lead` (the left tile's
//! slot) and a `Tail` (the right tile's slot, always the lead's slot plus
//! one). A wide glyph that would straddle the right edge leaves a `Head`
//! spacer in the last column instead and is not drawn there. The shader needs
//! no width: it draws each cell's slot as a plain tile.
//!
//! Every write keeps pairs whole: overwriting either half of a wide glyph
//! blanks the other half. Nothing here panics; a position outside the buffer
//! (or past `u16::MAX`) is ignored.

use crate::atlas::{BLANK_SLOT, TOFU_SLOT, UiAtlas};
use crate::layout::Rect;
use rimedelve_game::Fnv1a;

/// The UI colours, as sRGB bytes: the six colours of the flat world view
/// (`rimedelve_render::cells::palette`), and a panel fill equal to the background. A panel takes
/// its colours from here and nowhere else, so they can be changed in one place.
pub mod ink {
    /// The window's background behind panels.
    pub const BACKGROUND: [u8; 3] = [0x0b, 0x10, 0x16];
    /// A panel's fill.
    pub const PANEL: [u8; 3] = [0x0b, 0x10, 0x16];
    /// Ordinary text.
    pub const INK: [u8; 3] = [0x9f, 0xb4, 0xc6];
    /// Frames and secondary text.
    pub const DIM: [u8; 3] = [0x4a, 0x5c, 0x6b];
    /// Titles and the focused row.
    pub const ICE: [u8; 3] = [0xbf, 0xe6, 0xff];
    /// Warnings.
    pub const EMBER: [u8; 3] = [0xff, 0x9a, 0x4d];
    /// Heat.
    pub const HOT: [u8; 3] = [0xff, 0xd3, 0x8a];
}

/// The most cells one buffer holds, the same as the renderer's limit on a frame
/// (`rimedelve_render::MAX_VIEW_CELLS`).
pub const MAX_CELLS: usize = 4_194_304;

/// What part of a glyph a cell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// A glyph one cell wide.
    Narrow,
    /// The left half of a wide glyph.
    Lead,
    /// The right half of a wide glyph; its slot is the lead's plus one.
    Tail,
    /// The blank last column of a row where a wide glyph did not fit.
    Head,
}

impl Width {
    fn code(self) -> u8 {
        match self {
            Width::Narrow => 0,
            Width::Lead => 1,
            Width::Tail => 2,
            Width::Head => 3,
        }
    }
}

/// One cell of the UI layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiCell {
    pub slot: u16,
    pub width: Width,
    pub ink: [u8; 3],
    pub bg: [u8; 3],
}

impl UiCell {
    /// A blank cell (a space) on `bg`.
    pub const fn blank(ink: [u8; 3], bg: [u8; 3]) -> UiCell {
        UiCell {
            slot: BLANK_SLOT,
            width: Width::Narrow,
            ink,
            bg,
        }
    }

    /// The cell a new buffer is filled with.
    pub const BLANK: UiCell = UiCell::blank(ink::INK, ink::BACKGROUND);

    /// A cell that draws nothing: the world shows through it. It is the blank tile with a black
    /// ink and a black background; the CPU rasteriser gives it alpha 0 and the GPU pass skips
    /// it. The UI grid is filled with it and panels draw opaque cells over it, so only the HUD
    /// and the modals cover the world. A blank cell with black ink on a black background is
    /// therefore always clear; no panel can want one, since `ink` has no black.
    pub const CLEAR: UiCell = UiCell::blank([0; 3], [0; 3]);

    /// Whether this cell is clear (see [`UiCell::CLEAR`]); the width flag does not matter.
    pub fn is_clear(&self) -> bool {
        self.slot == BLANK_SLOT && self.ink == [0; 3] && self.bg == [0; 3]
    }
}

/// `cols x rows` UI cells, row-major.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiBuffer {
    cols: u16,
    rows: u16,
    cells: Vec<UiCell>,
    clip: Rect,
    tofu: u32,
}

impl UiBuffer {
    /// A buffer of blank cells. A size over [`MAX_CELLS`] loses rows until it fits.
    pub fn new(cols: u16, rows: u16) -> UiBuffer {
        let mut rows = rows;
        while usize::from(cols) * usize::from(rows) > MAX_CELLS {
            rows /= 2;
        }
        UiBuffer {
            cols,
            rows,
            cells: vec![UiCell::BLANK; usize::from(cols) * usize::from(rows)],
            clip: Rect::new(0, 0, cols, rows),
            tofu: 0,
        }
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// The whole buffer as a rectangle.
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.cols, self.rows)
    }

    /// The cell at (`col`, `row`), if inside the buffer.
    pub fn get(&self, col: u16, row: u16) -> Option<UiCell> {
        self.index(col, row).map(|i| self.cells[i])
    }

    /// Every cell, row-major.
    pub fn cells(&self) -> &[UiCell] {
        &self.cells
    }

    /// How many characters drew as tofu since the buffer was made (or the count reset).
    pub fn tofu_count(&self) -> u32 {
        self.tofu
    }

    pub fn reset_tofu_count(&mut self) {
        self.tofu = 0;
    }

    /// Limits every later write to `rect` (cut to the buffer). A write outside it is ignored.
    pub fn clip(&mut self, rect: Rect) {
        self.clip = rect.intersect(self.bounds());
    }

    /// Lifts the clip: writes may land anywhere in the buffer again.
    pub fn unclip(&mut self) {
        self.clip = self.bounds();
    }

    fn index(&self, col: u16, row: u16) -> Option<usize> {
        (col < self.cols && row < self.rows)
            .then(|| usize::from(row) * usize::from(self.cols) + usize::from(col))
    }

    /// Whether a write at (`col`, `row`) lands: inside the buffer and the clip.
    fn writable(&self, col: u16, row: u16) -> Option<usize> {
        if self.clip.contains(col, row) {
            self.index(col, row)
        } else {
            None
        }
    }

    /// The clip rectangle in force.
    pub fn clip_rect(&self) -> Rect {
        self.clip
    }

    /// Whether the cell at (`col`, `row`) may be overwritten without touching a cell outside the
    /// clip: it is not half of a wide pair, or its partner is inside the clip too. A write that
    /// would split a pair across the clip edge is refused, so a clipped panel never erases
    /// cells outside its area.
    fn can_overwrite(&self, col: u16, row: u16) -> bool {
        let Some(i) = self.index(col, row) else {
            return false;
        };
        let partner = match self.cells[i].width {
            Width::Lead => col.checked_add(1),
            Width::Tail => col.checked_sub(1),
            Width::Narrow | Width::Head => return true,
        };
        partner.is_some_and(|p| self.clip.contains(p, row))
    }

    /// Blanks the other half of the pair the cell at `i` belongs to, if any.
    fn break_pair(&mut self, col: u16, row: u16) {
        let Some(i) = self.index(col, row) else {
            return;
        };
        let other = match self.cells[i].width {
            Width::Lead => col.checked_add(1),
            Width::Tail => col.checked_sub(1),
            Width::Narrow | Width::Head => None,
        };
        if let Some(j) = other.and_then(|c| self.index(c, row)) {
            let c = self.cells[j];
            self.cells[j] = UiCell::blank(c.ink, c.bg);
        }
    }

    /// Writes one cell. A `Narrow` or `Head` cell only: a `Lead` or `Tail` is refused,
    /// because a wide glyph is written whole by [`UiBuffer::put_char`]. Overwriting half of
    /// a wide glyph blanks the other half.
    pub fn put(&mut self, col: u16, row: u16, cell: UiCell) {
        if matches!(cell.width, Width::Lead | Width::Tail) {
            return;
        }
        let Some(i) = self.writable(col, row) else {
            return;
        };
        if !self.can_overwrite(col, row) {
            return;
        }
        self.break_pair(col, row);
        self.cells[i] = cell;
    }

    /// Draws the character `c` at (`col`, `row`) and returns the cells it used: 1 or 2, or 0
    /// when nothing was drawn. A character the atlas lacks draws as tofu and is counted. A wide
    /// glyph whose second cell is outside the buffer or the clip leaves a `Head` spacer at
    /// `col` and returns 0.
    pub fn put_char(
        &mut self,
        atlas: &UiAtlas,
        col: u16,
        row: u16,
        c: char,
        ink: [u8; 3],
        bg: [u8; 3],
    ) -> u16 {
        let Some(i) = self.writable(col, row) else {
            return 0;
        };
        if !self.can_overwrite(col, row) {
            return 0;
        }
        let glyph = match atlas.lookup(c) {
            Some(g) => g,
            None => {
                self.tofu = self.tofu.saturating_add(1);
                crate::atlas::Glyph {
                    slot: TOFU_SLOT,
                    cells: 1,
                }
            }
        };
        if glyph.cells == 2 {
            let second = col
                .checked_add(1)
                .filter(|&c2| self.can_overwrite(c2, row))
                .and_then(|c2| self.writable(c2, row));
            let Some(j) = second else {
                self.break_pair(col, row);
                self.cells[i] = UiCell {
                    slot: BLANK_SLOT,
                    width: Width::Head,
                    ink,
                    bg,
                };
                return 0;
            };
            self.break_pair(col, row);
            self.break_pair(col + 1, row);
            self.cells[i] = UiCell {
                slot: glyph.slot,
                width: Width::Lead,
                ink,
                bg,
            };
            self.cells[j] = UiCell {
                slot: glyph.slot.saturating_add(1),
                width: Width::Tail,
                ink,
                bg,
            };
            2
        } else {
            self.break_pair(col, row);
            self.cells[i] = UiCell {
                slot: glyph.slot,
                width: Width::Narrow,
                ink,
                bg,
            };
            1
        }
    }

    /// Draws `text` left to right from (`col`, `row`) on one row and returns the columns the
    /// drawn glyphs used (a head spacer is written but not counted). Drawing stops at the right
    /// edge of the buffer or the clip; a wide glyph that does not fit ends it with a head
    /// spacer. Newlines and other control characters draw as tofu: wrap the text first.
    pub fn put_text(
        &mut self,
        atlas: &UiAtlas,
        col: u16,
        row: u16,
        text: &str,
        ink: [u8; 3],
        bg: [u8; 3],
    ) -> u16 {
        let mut at = u32::from(col);
        for c in text.chars() {
            let Ok(x) = u16::try_from(at) else {
                break;
            };
            if self.writable(x, row).is_none() {
                break;
            }
            let used = self.put_char(atlas, x, row, c, ink, bg);
            if used == 0 {
                break;
            }
            at += u32::from(used);
        }
        u16::try_from(at - u32::from(col)).unwrap_or(u16::MAX)
    }

    /// Fills `rect` (cut to the buffer and the clip) with `cell`, which must be `Narrow`.
    pub fn fill(&mut self, rect: Rect, cell: UiCell) {
        if cell.width != Width::Narrow {
            return;
        }
        let area = rect.intersect(self.clip);
        for row in u32::from(area.y)..area.bottom() {
            for col in u32::from(area.x)..area.right() {
                let (Ok(col), Ok(row)) = (u16::try_from(col), u16::try_from(row)) else {
                    continue;
                };
                if !self.can_overwrite(col, row) {
                    continue;
                }
                self.break_pair(col, row);
                if let Some(i) = self.index(col, row) {
                    self.cells[i] = cell;
                }
            }
        }
    }

    /// Draws the one-cell border of `rect` with `cell` (a `Narrow` cell).
    pub fn rect(&mut self, rect: Rect, cell: UiCell) {
        if rect.is_empty() {
            return;
        }
        let right = rect.x.saturating_add(rect.w - 1);
        let bottom = rect.y.saturating_add(rect.h - 1);
        for col in rect.x..=right {
            self.put(col, rect.y, cell);
            self.put(col, bottom, cell);
        }
        for row in rect.y..=bottom {
            self.put(rect.x, row, cell);
            self.put(right, row, cell);
        }
    }

    /// The buffer as text: rows joined by `\n`, no trailing newline, trailing spaces kept. A
    /// wide glyph prints once (its tail prints nothing), a head spacer prints a space, and tofu
    /// prints U+FFFD.
    pub fn to_text(&self, atlas: &UiAtlas) -> String {
        let cols = usize::from(self.cols).max(1);
        let mut out = String::with_capacity(self.cells.len() + usize::from(self.rows));
        for (r, row) in self.cells.chunks(cols).enumerate() {
            if r > 0 {
                out.push('\n');
            }
            for cell in row {
                match cell.width {
                    Width::Tail => {}
                    Width::Head => out.push(' '),
                    Width::Narrow | Width::Lead => out.push(atlas.char_of(cell.slot)),
                }
            }
        }
        out
    }

    /// FNV-1a 64 over the size and every cell's slot, width, ink and background.
    pub fn checksum(&self) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u16(self.cols);
        h.write_u16(self.rows);
        for c in &self.cells {
            h.write_u16(c.slot);
            h.write_u8(c.width.code());
            h.write(&c.ink);
            h.write(&c.bg);
        }
        h.finish()
    }
}
