//! A grid of characters with colours: what the flat view, the panel rows and the settlement frame
//! are made of.

use rimedelve_game::Fnv1a;

/// The six palette colours, as sRGB bytes.
pub mod palette {
    /// `#0b1016`
    pub const BACKGROUND: [u8; 3] = [0x0b, 0x10, 0x16];
    /// `#9fb4c6`
    pub const INK: [u8; 3] = [0x9f, 0xb4, 0xc6];
    /// `#4a5c6b`
    pub const DIM: [u8; 3] = [0x4a, 0x5c, 0x6b];
    /// `#bfe6ff`
    pub const ICE: [u8; 3] = [0xbf, 0xe6, 0xff];
    /// `#ff9a4d`
    pub const EMBER: [u8; 3] = [0xff, 0x9a, 0x4d];
    /// `#ffd38a`
    pub const HOT: [u8; 3] = [0xff, 0xd3, 0x8a];
}

/// The glyph index of a space, the blank cell.
pub const BLANK_GLYPH: u16 = 0x20;

/// One cell. `glyph` is an index into the glyph atlas; indices `0x20..=0x7e`
/// are printable ASCII and every other index shows as `?` in the text frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub glyph: u16,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
}

impl Cell {
    /// A space on the background colour.
    pub const BLANK: Cell = Cell {
        glyph: BLANK_GLYPH,
        fg: palette::INK,
        bg: palette::BACKGROUND,
    };

    /// A cell showing the ASCII character `ch`.
    pub fn ascii(ch: u8, fg: [u8; 3], bg: [u8; 3]) -> Cell {
        Cell {
            glyph: u16::from(ch),
            fg,
            bg,
        }
    }
}

/// Brightness of an sRGB byte colour, 0 to 255, in integers:
/// `(2126 r + 7152 g + 722 b) / 10000`.
pub fn luma(rgb: [u8; 3]) -> u8 {
    let [r, g, b] = rgb.map(u32::from);
    u8::try_from((2126 * r + 7152 * g + 722 * b) / 10000).unwrap_or(u8::MAX)
}

/// Maps a byte outside printable ASCII to `?`.
fn printable(byte: u8) -> u8 {
    if (0x20..=0x7e).contains(&byte) {
        byte
    } else {
        b'?'
    }
}

/// The text character for a glyph index: itself when printable ASCII, else `?`.
fn text_char(glyph: u16) -> char {
    match u8::try_from(glyph) {
        Ok(byte) if (0x20..=0x7e).contains(&byte) => char::from(byte),
        _ => '?',
    }
}

/// `cols x rows` cells in row-major order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellBuffer {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<Cell>,
}

impl CellBuffer {
    /// Spaces on the background colour.
    pub fn new(cols: u16, rows: u16) -> CellBuffer {
        CellBuffer {
            cols,
            rows,
            cells: vec![Cell::BLANK; usize::from(cols) * usize::from(rows)],
        }
    }

    fn index(&self, col: u16, row: u16) -> Option<usize> {
        (col < self.cols && row < self.rows)
            .then(|| usize::from(row) * usize::from(self.cols) + usize::from(col))
    }

    /// Writes one cell, keeping its glyph index as given. Out of range is ignored.
    pub fn put(&mut self, col: u16, row: u16, cell: Cell) {
        if let Some(i) = self.index(col, row) {
            self.cells[i] = cell;
        }
    }

    /// Writes `s` left to right from `(col, row)` in `fg`, keeping each cell's
    /// background. Characters past the right edge are dropped, and anything
    /// that is not printable ASCII is written as `?`.
    pub fn put_str(&mut self, col: u16, row: u16, s: &str, fg: [u8; 3]) {
        for (offset, ch) in s.chars().enumerate() {
            let Some(c) = u16::try_from(offset).ok().and_then(|o| col.checked_add(o)) else {
                break;
            };
            let Some(i) = self.index(c, row) else {
                continue;
            };
            let glyph = u16::from(u8::try_from(u32::from(ch)).map_or(b'?', printable));
            self.cells[i] = Cell {
                glyph,
                fg,
                bg: self.cells[i].bg,
            };
        }
    }

    /// Rows joined by `\n`, no trailing newline, trailing spaces kept.
    pub fn to_text(&self) -> String {
        let cols = usize::from(self.cols).max(1);
        let mut out = String::with_capacity(self.cells.len() + usize::from(self.rows));
        for (i, row) in self.cells.chunks(cols).enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.extend(row.iter().map(|c| text_char(c.glyph)));
        }
        out
    }

    /// The colour as text: the shape of [`CellBuffer::to_text`], one lowercase
    /// hex digit per cell. The digit is `luma / 16` of the ink for a cell whose
    /// glyph is not [`BLANK_GLYPH`] and of the background for one that is.
    pub fn to_luma_text(&self) -> String {
        let cols = usize::from(self.cols).max(1);
        let mut out = String::with_capacity(self.cells.len() + usize::from(self.rows));
        for (i, row) in self.cells.chunks(cols).enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.extend(row.iter().map(|c| {
                let shown = if c.glyph == BLANK_GLYPH { c.bg } else { c.fg };
                char::from_digit(u32::from(luma(shown) / 16), 16).unwrap_or('0')
            }));
        }
        out
    }

    /// FNV-1a 64 over glyph (two little-endian bytes), fg and bg of every cell
    /// in row order.
    pub fn checksum(&self) -> u64 {
        let mut hasher = Fnv1a::new();
        for cell in &self.cells {
            hasher.write(&cell.glyph.to_le_bytes());
            hasher.write(&cell.fg);
            hasher.write(&cell.bg);
        }
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(glyph: u8) -> Cell {
        Cell {
            glyph: u16::from(glyph),
            fg: palette::EMBER,
            bg: palette::DIM,
        }
    }

    #[test]
    fn new_buffer_is_spaces_on_the_background() {
        let buf = CellBuffer::new(4, 3);
        assert_eq!(buf.cells.len(), 12);
        assert!(
            buf.cells
                .iter()
                .all(|c| c.glyph == u16::from(b' ') && c.bg == palette::BACKGROUND)
        );
    }

    #[test]
    fn buffer_put_out_of_range_is_ignored() {
        let mut buf = CellBuffer::new(4, 3);
        let before = buf.clone();
        buf.put(4, 0, cell(b'X'));
        buf.put(0, 3, cell(b'X'));
        buf.put(u16::MAX, u16::MAX, cell(b'X'));
        buf.put_str(0, 3, "nope", palette::INK);
        buf.put_str(u16::MAX, 0, "nope", palette::INK);
        assert_eq!(buf, before);

        // Text running off the right edge is cut, not wrapped.
        buf.put_str(2, 1, "abcd", palette::HOT);
        assert_eq!(buf.to_text(), "    \n  ab\n    ");
        assert_eq!(buf.cells[4 + 3].fg, palette::HOT);

        buf.put(1, 2, cell(b'X'));
        assert_eq!(buf.cells[2 * 4 + 1], cell(b'X'));
    }

    #[test]
    fn put_keeps_glyphs_printable() {
        let mut buf = CellBuffer::new(2, 1);
        buf.put(0, 0, cell(0));
        buf.put(1, 0, cell(0xff));
        assert_eq!(buf.to_text(), "??");
        buf.put_str(0, 0, "é\n", palette::INK);
        assert_eq!(buf.to_text(), "??");
    }

    #[test]
    fn to_text_has_rows_times_cols_characters() {
        let mut buf = CellBuffer::new(7, 5);
        buf.put_str(0, 0, "ab", palette::INK);
        let text = buf.to_text();
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(lines.len(), 5);
        assert!(
            lines.iter().all(|l| l.chars().count() == 7),
            "trailing spaces kept"
        );
        assert_eq!(
            text.chars().count(),
            7 * 5 + 4,
            "rows joined by newlines, none trailing"
        );
        assert_eq!(lines[0], "ab     ");
        assert_eq!(CellBuffer::new(0, 0).to_text(), "");
    }

    #[test]
    fn checksum_changes_when_a_cell_changes() {
        let mut buf = CellBuffer::new(5, 4);
        let base = buf.checksum();
        assert_eq!(base, buf.clone().checksum(), "stable");

        let mut glyph = buf.clone();
        glyph.put(
            1,
            1,
            Cell {
                glyph: u16::from(b'#'),
                ..glyph.cells[5]
            },
        );
        assert_ne!(glyph.checksum(), base);

        let mut fg = buf.clone();
        fg.put(
            1,
            1,
            Cell {
                fg: palette::ICE,
                ..fg.cells[5]
            },
        );
        assert_ne!(fg.checksum(), base);

        let mut bg = buf.clone();
        bg.put(
            4,
            3,
            Cell {
                bg: palette::EMBER,
                ..bg.cells[19]
            },
        );
        assert_ne!(bg.checksum(), base);
        buf.put(0, 0, buf.cells[0]);
        assert_eq!(
            buf.checksum(),
            base,
            "rewriting the same cell changes nothing"
        );
    }

    #[test]
    fn checksum_is_fnv1a_over_glyph_fg_bg_in_row_order() {
        let mut buf = CellBuffer::new(2, 1);
        buf.put(
            0,
            0,
            Cell {
                glyph: u16::from(b'a'),
                fg: [1, 2, 3],
                bg: [4, 5, 6],
            },
        );
        buf.put(
            1,
            0,
            Cell {
                glyph: u16::from(b'b'),
                fg: [7, 8, 9],
                bg: [10, 11, 12],
            },
        );
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        // Each glyph is two bytes, low then high.
        for b in [b'a', 0, 1, 2, 3, 4, 5, 6, b'b', 0, 7, 8, 9, 10, 11, 12] {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        assert_eq!(buf.checksum(), h);
    }

    #[test]
    fn glyph_index_is_kept_and_text_maps_non_ascii_to_a_question_mark() {
        let mut buf = CellBuffer::new(2, 1);
        buf.put(
            0,
            0,
            Cell {
                glyph: 0x0100,
                ..Cell::BLANK
            },
        );
        buf.put(
            1,
            0,
            Cell {
                glyph: 0xffff,
                ..Cell::BLANK
            },
        );
        assert_eq!(buf.cells[0].glyph, 0x0100, "the index is kept as given");
        assert_eq!(buf.cells[1].glyph, 0xffff);
        assert_eq!(buf.to_text(), "??");
    }

    #[test]
    fn luma_of_known_colours() {
        assert_eq!(luma([0, 0, 0]), 0);
        assert_eq!(luma([255, 255, 255]), 255);
        assert_eq!(luma([255, 0, 0]), 54);
        assert_eq!(luma([0, 255, 0]), 182);
    }

    #[test]
    fn luma_plane_reads_ink_for_glyph_cells_and_background_for_blank_cells() {
        let mut buf = CellBuffer::new(3, 1);
        buf.put(0, 0, Cell::ascii(b'#', [255, 255, 255], [0, 0, 0]));
        buf.put(
            1,
            0,
            Cell {
                fg: [255, 255, 255],
                bg: [0x40, 0x40, 0x40],
                ..Cell::BLANK
            },
        );
        buf.put(2, 0, Cell::ascii(b'#', [255, 0, 0], [0, 0, 0]));
        assert_eq!(buf.to_luma_text(), "f43");
    }

    #[test]
    fn luma_text_has_the_shape_of_the_text_frame() {
        let mut buf = CellBuffer::new(7, 5);
        buf.put_str(0, 0, "ab", palette::INK);
        let text = buf.to_text();
        let luma_text = buf.to_luma_text();
        let shape = |t: &str| t.split('\n').map(|l| l.chars().count()).collect::<Vec<_>>();
        assert_eq!(shape(&luma_text), shape(&text));
        assert!(
            luma_text
                .chars()
                .all(|c| c == '\n' || c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "one lowercase hex digit per cell: {luma_text:?}"
        );
        assert_eq!(CellBuffer::new(0, 0).to_luma_text(), "");
    }

    #[test]
    fn palette_matches_its_documented_hex_values() {
        assert_eq!(palette::BACKGROUND, [0x0b, 0x10, 0x16]);
        assert_eq!(palette::INK, [0x9f, 0xb4, 0xc6]);
        assert_eq!(palette::DIM, [0x4a, 0x5c, 0x6b]);
        assert_eq!(palette::ICE, [0xbf, 0xe6, 0xff]);
        assert_eq!(palette::EMBER, [0xff, 0x9a, 0x4d]);
        assert_eq!(palette::HOT, [0xff, 0xd3, 0x8a]);
    }
}
