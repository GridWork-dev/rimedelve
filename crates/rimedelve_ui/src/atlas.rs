//! The UI atlas on the CPU, and the CPU rasteriser.
//!
//! The atlas is a list of 6 by 12 tiles addressed by a 16-bit slot. Slots 0 and 1 are reserved: 0
//! is the blank tile, 1 is tofu (drawn for a character the atlas lacks). The tiles of the first
//! pack follow, then every appended pack. **A slot never moves**: a pack only ever appends tiles
//! after the last one, so a running renderer uploads only the new rectangle. A wide glyph takes
//! two consecutive slots, left then right.
//!
//! On the GPU the atlas is one 2048 by 2048 R8 texture of tiles; [`TILES_PER_ROW`] and
//! [`TILE_ROWS`] give the grid, and [`UiAtlas::dirty`] the rectangles to upload, in tile units. A
//! glyph that does not fit is dropped and counted, never a panic, and draws as tofu.

use crate::cell::{UiBuffer, Width};
use crate::font::{FontPack, TILE_BYTES, TILE_H, TILE_W, set_tile_pixel, tile_pixel};
use std::collections::BTreeMap;
use std::ops::Range;

/// The blank tile: a space.
pub const BLANK_SLOT: u16 = 0;
/// The tile drawn for a character with no glyph.
pub const TOFU_SLOT: u16 = 1;
/// Slots before the first pack's tiles.
pub const RESERVED_SLOTS: u16 = 2;
/// The atlas texture is this many pixels on a side.
pub const ATLAS_PX: u32 = 2048;
/// Tiles per atlas row.
pub const TILES_PER_ROW: u32 = ATLAS_PX / TILE_W as u32;
/// Tile rows in the atlas.
pub const TILE_ROWS: u32 = ATLAS_PX / TILE_H as u32;
/// How many tiles the default atlas holds (57,970, under the 16-bit slot limit).
pub const DEFAULT_CAPACITY: u32 = TILES_PER_ROW * TILE_ROWS;

/// A glyph of the atlas: its first slot and its width in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub slot: u16,
    pub cells: u8,
}

/// A rectangle of the atlas grid, in tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRect {
    pub col: u32,
    pub row: u32,
    pub w: u32,
    pub h: u32,
}

/// An appended pack did not fit; nothing was appended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasFull {
    pub needed: u32,
    pub free: u32,
}

/// The tile atlas.
#[derive(Debug, Clone)]
pub struct UiAtlas {
    capacity: u32,
    tiles: Vec<[u8; TILE_BYTES]>,
    /// The character a slot is the (first) tile of; `None` for a tail tile.
    chars: Vec<Option<char>>,
    map: BTreeMap<char, Glyph>,
    fixed: usize,
    dirty_from: usize,
    overflow: u32,
}

fn tofu_tile() -> [u8; TILE_BYTES] {
    let mut t = [0u8; TILE_BYTES];
    // A hollow box 5 wide, 8 high, standing on the baseline like a capital letter.
    for y in 2..10u8 {
        for x in 0..5u8 {
            if y == 2 || y == 9 || x == 0 || x == 4 {
                set_tile_pixel(&mut t, x, y);
            }
        }
    }
    t
}

impl UiAtlas {
    /// An atlas holding `pack` (the fixed low region), with the default capacity.
    pub fn from_pack(pack: &FontPack) -> UiAtlas {
        UiAtlas::with_capacity(pack, DEFAULT_CAPACITY)
    }

    /// As [`UiAtlas::from_pack`] with room for `capacity` tiles (at least the two reserved
    /// ones, at most [`DEFAULT_CAPACITY`]). Glyphs that do not fit are dropped and counted in
    /// [`UiAtlas::overflow`].
    pub fn with_capacity(pack: &FontPack, capacity: u32) -> UiAtlas {
        let capacity = capacity.clamp(u32::from(RESERVED_SLOTS), DEFAULT_CAPACITY);
        let mut atlas = UiAtlas {
            capacity,
            tiles: vec![[0; TILE_BYTES], tofu_tile()],
            chars: vec![Some(' '), Some('\u{FFFD}')],
            map: BTreeMap::new(),
            fixed: 0,
            dirty_from: 0,
            overflow: 0,
        };
        atlas.append_lenient(pack);
        atlas.fixed = atlas.tiles.len();
        atlas
    }

    fn free(&self) -> u32 {
        self.capacity
            .saturating_sub(u32::try_from(self.tiles.len()).unwrap_or(u32::MAX))
    }

    /// Whether the glyph is all blank (a space): it shares the blank slot.
    fn is_blank(tiles: &[u8]) -> bool {
        tiles.iter().all(|&b| b == 0)
    }

    /// Appends what fits, in code point order, and counts what does not.
    fn append_lenient(&mut self, pack: &FontPack) {
        for c in pack.chars() {
            if self.map.contains_key(&c) {
                continue;
            }
            let Some(g) = pack.glyph(c) else { continue };
            let cells = pack.cells(g);
            let tiles = pack.tiles(g);
            if cells == 1 && Self::is_blank(tiles) {
                self.map.insert(
                    c,
                    Glyph {
                        slot: BLANK_SLOT,
                        cells: 1,
                    },
                );
                continue;
            }
            if self.free() < u32::from(cells) {
                self.overflow = self.overflow.saturating_add(1);
                continue;
            }
            let Ok(slot) = u16::try_from(self.tiles.len()) else {
                self.overflow = self.overflow.saturating_add(1);
                continue;
            };
            for (n, chunk) in tiles.chunks_exact(TILE_BYTES).enumerate() {
                let mut tile = [0u8; TILE_BYTES];
                tile.copy_from_slice(chunk);
                self.tiles.push(tile);
                self.chars.push(if n == 0 { Some(c) } else { None });
            }
            self.map.insert(c, Glyph { slot, cells });
        }
    }

    /// Appends the glyphs of `pack` that the atlas does not have yet, after the last tile, and
    /// returns the slots they took. No earlier slot or byte changes. When they do not all fit,
    /// nothing is appended, all of them are counted in [`UiAtlas::overflow`] and the error says
    /// how many tiles were needed.
    pub fn append_pack(&mut self, pack: &FontPack) -> Result<Range<u16>, AtlasFull> {
        let mut needed: u32 = 0;
        let mut glyphs: u32 = 0;
        for c in pack.chars() {
            if self.map.contains_key(&c) {
                continue;
            }
            let Some(g) = pack.glyph(c) else { continue };
            if pack.cells(g) == 1 && Self::is_blank(pack.tiles(g)) {
                continue;
            }
            needed = needed.saturating_add(u32::from(pack.cells(g)));
            glyphs += 1;
        }
        let free = self.free();
        if needed > free {
            self.overflow = self.overflow.saturating_add(glyphs);
            return Err(AtlasFull { needed, free });
        }
        let start = u16::try_from(self.tiles.len()).unwrap_or(u16::MAX);
        self.append_lenient(pack);
        let end = u16::try_from(self.tiles.len()).unwrap_or(u16::MAX);
        Ok(start..end)
    }

    /// The glyph for `c`, if the atlas has it.
    pub fn lookup(&self, c: char) -> Option<Glyph> {
        self.map.get(&c).copied()
    }

    /// The slot for `c`: its first slot, or [`TOFU_SLOT`] when the atlas has no glyph for it.
    pub fn slot_for(&self, c: char) -> u16 {
        self.lookup(c).map_or(TOFU_SLOT, |g| g.slot)
    }

    /// The character a slot shows, for the text frame: a space for the blank, U+FFFD for tofu, the
    /// glyph's character for its first tile, and `?` for the second tile of a wide glyph or a slot
    /// past the end.
    pub fn char_of(&self, slot: u16) -> char {
        self.chars
            .get(usize::from(slot))
            .copied()
            .flatten()
            .unwrap_or('?')
    }

    /// The 9 bytes of a tile. A slot past the end gives the blank tile.
    pub fn tile(&self, slot: u16) -> &[u8] {
        self.tiles
            .get(usize::from(slot))
            .map_or(&[0u8; TILE_BYTES][..], |t| &t[..])
    }

    /// How many tiles the atlas holds, the reserved two included.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Never empty: the reserved tiles are always there. (Kept for the `len` convention.)
    pub fn is_empty(&self) -> bool {
        false
    }

    /// How many tiles the first pack took, the reserved two included.
    pub fn fixed_len(&self) -> usize {
        self.fixed
    }

    /// How many glyphs did not fit so far.
    pub fn overflow(&self) -> u32 {
        self.overflow
    }

    /// The atlas rectangles (in tiles) that changed since the last [`UiAtlas::clear_dirty`]:
    /// at most three, covering exactly the new tiles. A new atlas is dirty from slot 0.
    pub fn dirty(&self) -> Vec<TileRect> {
        let from = u32::try_from(self.dirty_from).unwrap_or(u32::MAX);
        let to = u32::try_from(self.tiles.len()).unwrap_or(u32::MAX);
        if from >= to {
            return Vec::new();
        }
        let first_row = from / TILES_PER_ROW;
        let last_row = (to - 1) / TILES_PER_ROW;
        let mut out = Vec::new();
        if first_row == last_row {
            out.push(TileRect {
                col: from % TILES_PER_ROW,
                row: first_row,
                w: to - from,
                h: 1,
            });
            return out;
        }
        out.push(TileRect {
            col: from % TILES_PER_ROW,
            row: first_row,
            w: TILES_PER_ROW - from % TILES_PER_ROW,
            h: 1,
        });
        if last_row > first_row + 1 {
            out.push(TileRect {
                col: 0,
                row: first_row + 1,
                w: TILES_PER_ROW,
                h: last_row - first_row - 1,
            });
        }
        out.push(TileRect {
            col: 0,
            row: last_row,
            w: (to - 1) % TILES_PER_ROW + 1,
            h: 1,
        });
        out
    }

    /// Marks everything uploaded.
    pub fn clear_dirty(&mut self) {
        self.dirty_from = self.tiles.len();
    }
}

/// The RGBA pixels of a buffer at an integer scale. `width` and `height` are in pixels; `rgba`
/// is `width * height * 4` bytes, or empty when the picture would pass [`MAX_PIXELS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The most pixels [`rasterise`] draws: 64 Mi, which is 256 MiB of RGBA.
pub const MAX_PIXELS: u64 = 64 * 1024 * 1024;

/// The largest scale [`rasterise`] takes: the largest UI scale (64) times the largest display
/// factor (16). A larger value is clamped; a picture that would pass [`MAX_PIXELS`] is empty.
pub const MAX_PIXEL_SCALE: u32 = crate::grid::MAX_SCALE * crate::grid::MAX_FACTOR;

/// The CPU reference for the UI pass: each cell is its background, with its tile's set pixels in
/// its ink, every pixel repeated `scale` by `scale` times. A scale of 0 draws as 1. A clear cell
/// ([`crate::UiCell::CLEAR`]) is four zero bytes per pixel: alpha 0, the world shows through; every
/// other pixel has alpha 255.
pub fn rasterise(buf: &UiBuffer, atlas: &UiAtlas, scale: u32) -> Raster {
    let scale = scale.clamp(1, MAX_PIXEL_SCALE);
    let cell_w = u32::from(TILE_W) * scale;
    let cell_h = u32::from(TILE_H) * scale;
    // Sizes are computed wide (cols and rows are u16 and the scale is at most 1024, so nothing
    // here can overflow u64) and checked before anything is allocated or narrowed.
    let width64 = u64::from(buf.cols()) * u64::from(cell_w);
    let height64 = u64::from(buf.rows()) * u64::from(cell_h);
    let too_big = || Raster {
        width: 0,
        height: 0,
        rgba: Vec::new(),
    };
    let (Ok(width), Ok(height)) = (u32::try_from(width64), u32::try_from(height64)) else {
        return too_big();
    };
    if width64 * height64 > MAX_PIXELS {
        return too_big();
    }
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    let cols = usize::from(buf.cols()).max(1);
    for (i, cell) in buf.cells().iter().enumerate() {
        // A clear cell draws nothing: its pixels stay zero, alpha included.
        if cell.is_clear() {
            continue;
        }
        let col = (i % cols) as u32;
        let row = (i / cols) as u32;
        // A head spacer is blank by construction; draw the tile the cell names otherwise.
        let tile: &[u8] = if cell.width == Width::Head {
            &[0u8; TILE_BYTES]
        } else {
            atlas.tile(cell.slot)
        };
        for py in 0..cell_h {
            for px in 0..cell_w {
                let on = tile_pixel(
                    tile,
                    0,
                    u8::try_from(px / scale).unwrap_or(u8::MAX),
                    u8::try_from(py / scale).unwrap_or(u8::MAX),
                );
                let rgb = if on { cell.ink } else { cell.bg };
                let x = col * cell_w + px;
                let y = row * cell_h + py;
                let at = (y as usize * width as usize + x as usize) * 4;
                rgba[at] = rgb[0];
                rgba[at + 1] = rgb[1];
                rgba[at + 2] = rgb[2];
                rgba[at + 3] = 255;
            }
        }
    }
    Raster {
        width,
        height,
        rgba,
    }
}
