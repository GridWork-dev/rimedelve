//! The font pack: baked 1-bit tiles, 6 by 12 pixels each.
//!
//! A pack is a little-endian byte string with deterministic contents:
//!
//! | bytes | what |
//! |---|---|
//! | 4 | magic `RDFP` |
//! | 2 | format version (1) |
//! | 1 + 1 | tile width and height (6 and 12) |
//! | 4 | ascent, descent, cap height, x-height (one byte each) |
//! | 4 | glyph count |
//! | 9 each | the index, sorted by code point: `u32` code point, `u8` width in cells (1 or 2), `u32` byte offset into the tile data |
//! | rest | tile data: row-major bits, 9 bytes per 6 by 12 tile, most significant bit first, 6 bits per row |
//!
//! A wide glyph is two consecutive tiles, left then right. Nothing is compressed,
//! so no decoder is needed. Widths come from the pack, never from a Unicode
//! table: a font may draw a character wider than its Unicode class suggests
//! (Fusion Pixel 12px draws the box-drawing lines two cells wide).
//!
//! [`FontPack::parse`] never panics: any byte string is either a pack or a
//! typed [`FontError`].

use std::collections::BTreeMap;
use std::fmt;

/// Pixels per tile, left to right.
pub const TILE_W: u8 = 6;
/// Pixels per tile, top to bottom.
pub const TILE_H: u8 = 12;
/// Bytes of one tile: 12 rows of 6 bits is 72 bits.
pub const TILE_BYTES: usize = 9;
/// The pack's format version.
pub const FORMAT_VERSION: u16 = 1;

const MAGIC: &[u8; 4] = b"RDFP";
const HEADER_LEN: usize = 16;
const INDEX_ENTRY_LEN: usize = 9;
/// The most glyphs a pack may list: every Unicode scalar value (0 to 0x10FFFF, less the
/// surrogates). A larger count is an error before any allocation.
pub const MAX_GLYPHS: usize = 0x11_0000 - 0x800;
/// The largest pack file the loader reads. A pack that fills the whole atlas is about 1 MB.
pub const MAX_PACK_BYTES: u64 = 8 * 1024 * 1024;

/// Why bytes are not a font pack, or why a glyph cannot be added to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontError {
    /// Fewer bytes than the header needs.
    TooShort,
    /// The first four bytes are not `RDFP`.
    BadMagic,
    /// A format version this code does not read.
    Version(u16),
    /// A tile size other than 6 by 12.
    TileSize { width: u8, height: u8 },
    /// The index is not strictly ascending by code point: one is listed twice or out of order.
    IndexOrder,
    /// A code point that is not a Unicode scalar value.
    CodePoint(u32),
    /// A glyph width other than 1 or 2 cells.
    Width(u8),
    /// A glyph whose tiles lie (partly) outside the tile data.
    Offset,
    /// A glyph count over [`MAX_GLYPHS`], or one whose index the bytes cannot hold.
    Count,
    /// A glyph's tile bytes are not `cells * 9` long (builder only).
    TileLength,
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FontError::TooShort => write!(f, "font pack is too short"),
            FontError::BadMagic => write!(f, "font pack does not start with RDFP"),
            FontError::Version(v) => write!(f, "font pack format version {v} is not supported"),
            FontError::TileSize { width, height } => {
                write!(f, "font pack tile size {width}x{height} is not 6x12")
            }
            FontError::IndexOrder => write!(f, "font pack index is not sorted by code point"),
            FontError::CodePoint(c) => write!(f, "font pack lists U+{c:04X}, not a character"),
            FontError::Width(w) => write!(f, "font pack glyph width {w} is not 1 or 2 cells"),
            FontError::Offset => write!(f, "font pack glyph lies outside the tile data"),
            FontError::Count => write!(f, "font pack glyph count does not fit its bytes"),
            FontError::TileLength => write!(f, "glyph tiles are not 9 bytes per cell"),
        }
    }
}

impl std::error::Error for FontError {}

/// What the font says about itself, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    /// Width of one cell (the tile width).
    pub advance: u8,
    /// Height of one cell (the tile height).
    pub cell_height: u8,
    /// Rows above the baseline.
    pub ascent: u8,
    /// Rows below the baseline.
    pub descent: u8,
    /// Ink height of a capital letter.
    pub cap_height: u8,
    /// Ink height of a small letter without ascender.
    pub x_height: u8,
}

/// A glyph of a pack: an index into its table. Only [`FontPack::glyph`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlyphRef(u32);

impl GlyphRef {
    /// The glyph's position in its pack, in code point order.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    code: u32,
    cells: u8,
    offset: u32,
}

/// A parsed font pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontPack {
    metrics: Metrics,
    entries: Vec<Entry>,
    tiles: Vec<u8>,
}

fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

impl FontPack {
    /// Reads a pack. Every byte string gives a pack or an error.
    pub fn parse(bytes: &[u8]) -> Result<FontPack, FontError> {
        if bytes.len() < HEADER_LEN {
            return Err(FontError::TooShort);
        }
        if &bytes[0..4] != MAGIC {
            return Err(FontError::BadMagic);
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != FORMAT_VERSION {
            return Err(FontError::Version(version));
        }
        let (width, height) = (bytes[6], bytes[7]);
        if width != TILE_W || height != TILE_H {
            return Err(FontError::TileSize { width, height });
        }
        let metrics = Metrics {
            advance: width,
            cell_height: height,
            ascent: bytes[8],
            descent: bytes[9],
            cap_height: bytes[10],
            x_height: bytes[11],
        };
        let count = le_u32(bytes, 12).ok_or(FontError::TooShort)? as usize;
        // No pack can name more glyphs than there are Unicode scalar values, and the index
        // must fit in the bytes: both are checked before anything is allocated.
        if count > MAX_GLYPHS {
            return Err(FontError::Count);
        }
        let index_len = count.checked_mul(INDEX_ENTRY_LEN).ok_or(FontError::Count)?;
        let tiles_at = HEADER_LEN.checked_add(index_len).ok_or(FontError::Count)?;
        if bytes.len() < tiles_at {
            return Err(FontError::Count);
        }
        let tile_len = bytes.len() - tiles_at;
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(count)
            .map_err(|_| FontError::Count)?;
        let mut last: Option<u32> = None;
        for i in 0..count {
            let at = HEADER_LEN + i * INDEX_ENTRY_LEN;
            let code = le_u32(bytes, at).ok_or(FontError::TooShort)?;
            let cells = *bytes.get(at + 4).ok_or(FontError::TooShort)?;
            let offset = le_u32(bytes, at + 5).ok_or(FontError::TooShort)?;
            if char::from_u32(code).is_none() {
                return Err(FontError::CodePoint(code));
            }
            if last.is_some_and(|l| code <= l) {
                return Err(FontError::IndexOrder);
            }
            last = Some(code);
            if cells != 1 && cells != 2 {
                return Err(FontError::Width(cells));
            }
            let end = (offset as usize)
                .checked_add(usize::from(cells) * TILE_BYTES)
                .ok_or(FontError::Offset)?;
            if end > tile_len {
                return Err(FontError::Offset);
            }
            entries.push(Entry {
                code,
                cells,
                offset,
            });
        }
        // Only a pack whose whole index is valid has its tile data copied.
        let mut tiles = Vec::new();
        tiles
            .try_reserve_exact(tile_len)
            .map_err(|_| FontError::Count)?;
        tiles.extend_from_slice(&bytes[tiles_at..]);
        Ok(FontPack {
            metrics,
            entries,
            tiles,
        })
    }

    /// The pack as bytes. `parse(encode())` gives the same pack back.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            HEADER_LEN + self.entries.len() * INDEX_ENTRY_LEN + self.tiles.len(),
        );
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&[
            TILE_W,
            TILE_H,
            self.metrics.ascent,
            self.metrics.descent,
            self.metrics.cap_height,
            self.metrics.x_height,
        ]);
        let count = u32::try_from(self.entries.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&count.to_le_bytes());
        for e in &self.entries {
            out.extend_from_slice(&e.code.to_le_bytes());
            out.push(e.cells);
            out.extend_from_slice(&e.offset.to_le_bytes());
        }
        out.extend_from_slice(&self.tiles);
        out
    }

    /// The font's own numbers.
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// How many glyphs the pack holds.
    pub fn glyph_count(&self) -> usize {
        self.entries.len()
    }

    /// The glyph for `c`, if the pack has one.
    pub fn glyph(&self, c: char) -> Option<GlyphRef> {
        let code = u32::from(c);
        let i = self.entries.binary_search_by_key(&code, |e| e.code).ok()?;
        Some(GlyphRef(u32::try_from(i).ok()?))
    }

    /// The character of a glyph.
    pub fn char_of(&self, g: GlyphRef) -> Option<char> {
        char::from_u32(self.entries.get(g.index())?.code)
    }

    /// How many cells wide the glyph is: 1 or 2.
    pub fn cells(&self, g: GlyphRef) -> u8 {
        self.entries.get(g.index()).map_or(1, |e| e.cells)
    }

    /// The glyph's tiles, `cells * 9` bytes, left tile first. Empty for a
    /// reference that is not from this pack.
    pub fn tiles(&self, g: GlyphRef) -> &[u8] {
        let Some(e) = self.entries.get(g.index()) else {
            return &[];
        };
        let start = e.offset as usize;
        self.tiles
            .get(start..start + usize::from(e.cells) * TILE_BYTES)
            .unwrap_or(&[])
    }

    /// Every character in the pack, in code point order.
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        self.entries.iter().filter_map(|e| char::from_u32(e.code))
    }

    /// Whether the pixel (`x`, `y`) of tile `tile` (0 or 1 within the glyph)
    /// is set. Out of range is unset.
    pub fn pixel(&self, g: GlyphRef, tile: u8, x: u8, y: u8) -> bool {
        tile_pixel(self.tiles(g), tile, x, y)
    }
}

/// Whether pixel (`x`, `y`) of tile number `tile` in `tiles` is set.
pub fn tile_pixel(tiles: &[u8], tile: u8, x: u8, y: u8) -> bool {
    if x >= TILE_W || y >= TILE_H {
        return false;
    }
    let base = usize::from(tile) * TILE_BYTES;
    let bit = usize::from(y) * usize::from(TILE_W) + usize::from(x);
    tiles
        .get(base + bit / 8)
        .is_some_and(|b| b & (0x80 >> (bit % 8)) != 0)
}

/// Sets pixel (`x`, `y`) in one 9-byte tile. Out of range does nothing.
pub fn set_tile_pixel(tile: &mut [u8; TILE_BYTES], x: u8, y: u8) {
    if x >= TILE_W || y >= TILE_H {
        return;
    }
    let bit = usize::from(y) * usize::from(TILE_W) + usize::from(x);
    tile[bit / 8] |= 0x80 >> (bit % 8);
}

/// Builds a pack glyph by glyph, for tools and tests. The game parses finished
/// packs and needs this only for the empty pack that [`crate::embedded::pack_en`]
/// falls back to.
#[derive(Debug, Clone)]
pub struct FontPackBuilder {
    metrics: Metrics,
    glyphs: BTreeMap<u32, (u8, Vec<u8>)>,
}

impl FontPackBuilder {
    /// A builder for a font with these vertical metrics.
    pub fn new(ascent: u8, descent: u8, cap_height: u8, x_height: u8) -> FontPackBuilder {
        FontPackBuilder {
            metrics: Metrics {
                advance: TILE_W,
                cell_height: TILE_H,
                ascent,
                descent,
                cap_height,
                x_height,
            },
            glyphs: BTreeMap::new(),
        }
    }

    /// Adds (or replaces) the glyph for `c`: `cells` is 1 or 2 and `tiles` is
    /// `cells * 9` bytes.
    pub fn add(&mut self, c: char, cells: u8, tiles: Vec<u8>) -> Result<(), FontError> {
        if cells != 1 && cells != 2 {
            return Err(FontError::Width(cells));
        }
        if tiles.len() != usize::from(cells) * TILE_BYTES {
            return Err(FontError::TileLength);
        }
        self.glyphs.insert(u32::from(c), (cells, tiles));
        Ok(())
    }

    /// The pack. The tile data is laid out in code point order, so the bytes
    /// depend only on the glyphs, not on the order they were added.
    pub fn build(&self) -> FontPack {
        let mut entries = Vec::with_capacity(self.glyphs.len());
        let mut tiles = Vec::new();
        for (&code, (cells, bytes)) in &self.glyphs {
            let offset = u32::try_from(tiles.len()).unwrap_or(u32::MAX);
            tiles.extend_from_slice(bytes);
            entries.push(Entry {
                code,
                cells: *cells,
                offset,
            });
        }
        FontPack {
            metrics: self.metrics,
            entries,
            tiles,
        }
    }
}
