//! The scene's materials and their glyph vocabulary tables.
//!
//! The materials are those of `assets/data/glyphs.txt`; a material's id in the G-buffer is its
//! position in that file plus one (id 0 is "no material", `rimedelve_assets::vocab`). The ids below
//! and the file are held together by a test, and the albedo table of `gbuffer.wgsl` lists the same
//! names in the same order (a test holds that too). The first five colour the debug dressing and
//! the figures the game draws; the other eleven are world materials (stone, snow, timber and so
//! on) that the patchwork dressing uses (`MaterialPlan::Courtyard` in `scene::snapshot`).
//!
//! A *fixed* material takes its glyph from its unlit colour, so light only recolours it. A
//! *lit-shape* material takes its glyph from the lit picture, so light and shadow can change it.
//!
//! The vocabulary becomes one `R16Uint` texture row per material for the cell decide pass, and the
//! candidate lists the shape fit chooses among become a second texture, one row per material and
//! weight level.

use rimedelve_assets::vocab::{LEVELS, MAX_GLYPHS_PER_LEVEL};
use rimedelve_assets::{AssetError, GlyphSource, Material, Vocabulary};

/// The vocabulary file, embedded (the same pattern as `rules.txt`).
pub const GLYPHS_TXT: &str = include_str!("../../../../assets/data/glyphs.txt");

/// Floor tiles.
pub const FLOOR: u8 = 1;
/// Walls.
pub const WALL: u8 = 2;
/// The exit tile's marker.
pub const EXIT: u8 = 3;
/// The party's stand-in figure.
pub const PARTY: u8 = 4;
/// An enemy's stand-in figure.
pub const ENEMY: u8 = 5;
/// Stone (lit-shape).
pub const STONE: u8 = 6;
/// Rubble (lit-shape).
pub const RUBBLE: u8 = 7;
/// Ice (lit-shape).
pub const ICE: u8 = 8;
/// Fire (lit-shape).
pub const FIRE: u8 = 9;
/// Snow, glyphs from the lit picture.
pub const SNOW_LIT: u8 = 10;
/// Snow, glyphs from the unlit picture: the same glyphs and knobs as [`SNOW_LIT`].
pub const SNOW_FIXED: u8 = 11;
/// Paving (fixed).
pub const PAVING: u8 = 12;
/// Ground (fixed).
pub const GROUND: u8 = 13;
/// Timber (fixed).
pub const TIMBER: u8 = 14;
/// Cloth (fixed).
pub const CLOTH: u8 = 15;
/// Iron (fixed).
pub const IRON: u8 = 16;

/// The material names in id order, as `glyphs.txt` lists them.
pub const NAMES: [&str; 16] = [
    "floor",
    "wall",
    "exit",
    "party",
    "enemy",
    "stone",
    "rubble",
    "ice",
    "fire",
    "snow-lit",
    "snow-fixed",
    "paving",
    "ground",
    "timber",
    "cloth",
    "iron",
];

/// Glyph variants per level in the table (a level with fewer glyphs repeats them).
pub const VARIANTS: usize = MAX_GLYPHS_PER_LEVEL;
/// Table column of the first outline glyph.
pub const COL_LINES: usize = LEVELS * VARIANTS;
/// Outline glyph slots.
pub const LINE_SLOTS: usize = 16;
/// Table column of the `lo` knob: the luminance at which level 0 starts, in thousandths.
pub const COL_LO: usize = COL_LINES + LINE_SLOTS;
/// Table column of the `hi` knob: the luminance at which level 7 ends, in thousandths.
pub const COL_HI: usize = COL_LO + 1;
/// Table column of the number of outline glyphs.
pub const COL_LINE_COUNT: usize = COL_LO + 2;
/// Table column of the level bias plus 8.
pub const COL_BIAS: usize = COL_LO + 3;
/// Table column of the glyph source: 0 fixed, 1 lit-shape.
pub const COL_SOURCE: usize = COL_LO + 4;
/// Table column of the calm knob, in thousandths: a higher value asks for more contrast inside a
/// cell before its glyph is fitted to the picture.
pub const COL_CALM: usize = COL_LO + 5;
/// Table column of the glyph an outline of kind 1 draws; kinds 2 to 5 follow. 0 when the material
/// has no outline glyphs. Resolved here on the CPU from the material's own line glyphs, so the
/// shader never assumes a fixed position in a sorted list.
pub const COL_EDGE: usize = COL_LO + 6;
/// Outline kinds: 1 horizontal, 2 vertical, 3 backslash, 4 slash, 5 junction.
pub const EDGE_KINDS: usize = 5;
/// Table width.
pub const COLUMNS: usize = COL_EDGE + EDGE_KINDS;

/// Width of a candidate row in texels: the count, then up to 31 glyph ids, padded with zeros.
pub const CAND_WIDTH: usize = 32;

/// The parsed vocabulary the scene uses.
pub fn vocabulary() -> Result<Vocabulary, AssetError> {
    Vocabulary::parse(GLYPHS_TXT)
}

/// Whether the named material takes its glyph from the lit picture.
pub fn is_lit_shape(v: &Vocabulary, id: u8) -> bool {
    id.checked_sub(1)
        .and_then(|i| v.materials.get(usize::from(i)))
        .is_some_and(|m| m.source == GlyphSource::LitShape)
}

/// The characters an outline of each kind prefers, best first (kind 1 to 5). A material draws the
/// first of them it owns, else its first line glyph. The shader draws an outline of unknown kind as
/// kind 5, a junction.
const EDGE_PREFERENCE: [&[char]; EDGE_KINDS] = [
    &['-', '_', '='],
    &['|', 'I', 'l'],
    &['\\'],
    &['/'],
    &['\'', '^', '*'],
];

/// The glyph outline kind `kind` (1 to 5) draws for `m`, or 0 when it has no outline glyphs.
pub fn edge_glyph(m: &Material, kind: usize) -> u16 {
    let Some(first) = m.lines.first().copied() else {
        return 0;
    };
    let Some(prefs) = kind.checked_sub(1).and_then(|k| EDGE_PREFERENCE.get(k)) else {
        return first;
    };
    prefs
        .iter()
        .filter_map(|c| u16::try_from(u32::from(*c)).ok())
        .find(|g| m.lines.contains(g))
        .unwrap_or(first)
}

/// The vocabulary as texels, `COLUMNS` wide and one row per material id (row 0 is empty).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VocabTable {
    /// Row-major `R16Uint` texels.
    pub texels: Vec<u16>,
    /// Rows: the materials plus the empty row 0.
    pub rows: u32,
}

impl VocabTable {
    /// Builds the table. A level's glyphs repeat to fill its eight variant slots.
    pub fn build(v: &Vocabulary) -> VocabTable {
        let rows = v.materials.len() + 1;
        let mut texels = vec![0_u16; rows * COLUMNS];
        for (index, m) in v.materials.iter().enumerate() {
            let row = &mut texels[(index + 1) * COLUMNS..(index + 2) * COLUMNS];
            for (level, glyphs) in m.levels.iter().enumerate() {
                for variant in 0..VARIANTS {
                    if let Some(g) = glyphs.get(variant % glyphs.len().max(1)) {
                        row[level * VARIANTS + variant] = *g;
                    }
                }
            }
            for (slot, g) in m.lines.iter().take(LINE_SLOTS).enumerate() {
                row[COL_LINES + slot] = *g;
            }
            row[COL_LO] = m.lo;
            row[COL_HI] = m.hi;
            row[COL_LINE_COUNT] = u16::try_from(m.lines.len().min(LINE_SLOTS)).unwrap_or(0);
            row[COL_BIAS] = u16::try_from(i16::from(m.level_bias) + 8).unwrap_or(8);
            row[COL_SOURCE] = u16::from(m.source == GlyphSource::LitShape);
            row[COL_CALM] = m.calm;
            for kind in 1..=EDGE_KINDS {
                row[COL_EDGE + kind - 1] = edge_glyph(m, kind);
            }
        }
        VocabTable {
            texels,
            rows: u32::try_from(rows).unwrap_or(0),
        }
    }

    /// The glyph for `material` at `level` (0 to 7), variant `variant`; 0 when absent.
    pub fn glyph(&self, material: u8, level: usize, variant: usize) -> u16 {
        self.texels
            .get(usize::from(material) * COLUMNS + level.min(LEVELS - 1) * VARIANTS + variant)
            .copied()
            .unwrap_or(0)
    }

    /// One knob or column of a material's row; 0 when absent.
    pub fn column(&self, material: u8, col: usize) -> u16 {
        self.texels
            .get(usize::from(material) * COLUMNS + col)
            .copied()
            .unwrap_or(0)
    }
}

/// The glyphs the fit may try for a cell at weight level `level`: the level's own glyphs and those
/// of `fit_levels` levels either side, sorted and unique.
pub fn window(m: &Material, level: usize, fit_levels: usize) -> Vec<u16> {
    let level = level.min(LEVELS - 1);
    let first = level.saturating_sub(fit_levels);
    let last = (level + fit_levels).min(LEVELS - 1);
    let mut out: Vec<u16> = m
        .levels
        .get(first..=last)
        .unwrap_or(&[])
        .iter()
        .flatten()
        .copied()
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The candidate lists as texels: row `material * LEVELS + level` holds the count in column 0
/// and the sorted unique glyph ids after it, `CAND_WIDTH` texels wide. Built for one tier's
/// `fit_levels`. The GPU tests give the same lists to the CPU matcher in `rimedelve_assets::shape`
/// and compare its picks with the shader's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandTable {
    /// Row-major `R16Uint` texels.
    pub texels: Vec<u16>,
    /// Rows: `(materials + 1) * LEVELS`.
    pub rows: u32,
}

impl CandTable {
    /// Builds the table for `fit_levels` levels either side. A **lit-shape material always has a
    /// window of 0**, whatever the tier says: its glyph follows the light, and with a window over
    /// neighbouring weight levels a moving light makes more of its cells change glyph. A fixed
    /// material never changes with the light, so it keeps the tier's window.
    pub fn build(v: &Vocabulary, fit_levels: usize) -> CandTable {
        let rows = (v.materials.len() + 1) * LEVELS;
        let mut texels = vec![0_u16; rows * CAND_WIDTH];
        for (index, m) in v.materials.iter().enumerate() {
            let fit_levels = if m.source == GlyphSource::LitShape {
                0
            } else {
                fit_levels
            };
            for level in 0..LEVELS {
                let ids = window(m, level, fit_levels);
                let at = ((index + 1) * LEVELS + level) * CAND_WIDTH;
                let n = ids.len().min(CAND_WIDTH - 1);
                texels[at] = u16::try_from(n).unwrap_or(0);
                texels[at + 1..at + 1 + n].copy_from_slice(&ids[..n]);
            }
        }
        CandTable {
            texels,
            rows: u32::try_from(rows).unwrap_or(0),
        }
    }

    /// The candidate list of `material` at `level`.
    pub fn list(&self, material: u8, level: usize) -> &[u16] {
        let at = (usize::from(material) * LEVELS + level.min(LEVELS - 1)) * CAND_WIDTH;
        let n = self.texels.get(at).copied().map_or(0, usize::from);
        self.texels.get(at + 1..at + 1 + n).unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glyphs::GlyphAtlas;
    use crate::view::DEFAULT_CELL_SIZE;

    #[test]
    fn the_embedded_file_parses_and_its_materials_match_the_ids_here() {
        let v = vocabulary().expect("glyphs.txt parses");
        let names: Vec<&str> = v.materials.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, NAMES, "ids are file positions plus one");
        assert_eq!(usize::from(IRON), NAMES.len());
        for (id, name) in [
            (FLOOR, "floor"),
            (WALL, "wall"),
            (EXIT, "exit"),
            (PARTY, "party"),
            (ENEMY, "enemy"),
            (STONE, "stone"),
            (RUBBLE, "rubble"),
            (ICE, "ice"),
            (FIRE, "fire"),
            (SNOW_LIT, "snow-lit"),
            (SNOW_FIXED, "snow-fixed"),
            (PAVING, "paving"),
            (GROUND, "ground"),
            (TIMBER, "timber"),
            (CLOTH, "cloth"),
            (IRON, "iron"),
        ] {
            assert_eq!(NAMES[usize::from(id) - 1], name);
        }
    }

    #[test]
    fn the_gbuffer_albedo_table_lists_the_same_materials_in_the_same_order() {
        let source = include_str!("../../shaders/scene/gbuffer.wgsl");
        let start = source.find("fn mat_color").expect("mat_color");
        let body = &source[start..];
        let end = body.find("\n}\n").expect("end of mat_color");
        let names: Vec<&str> = body[..end]
            .lines()
            .filter(|l| l.contains("vec3<f32>(") && l.contains("//"))
            .filter_map(|l| l.rsplit("//").next())
            .map(str::trim)
            .collect();
        // the first row is "no material"
        let want: Vec<&str> = std::iter::once("none").chain(NAMES).collect();
        assert_eq!(names, want);
    }

    #[test]
    fn the_world_atlas_holds_every_glyph_and_five_materials_are_lit_shape() {
        let v = vocabulary().expect("parses");
        v.check_atlas(rimedelve_assets::world_font::GLYPH_COUNT)
            .expect("ids in the world atlas");
        let lit: Vec<&str> = v
            .materials
            .iter()
            .filter(|m| m.source == GlyphSource::LitShape)
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(lit, ["stone", "rubble", "ice", "fire", "snow-lit"]);
        // the interim 8 x 8 atlas has 128 glyphs: only the middle dot (128) is past it, and
        // the interim font draws a stand-in for it
        let interim = GlyphAtlas::builtin(DEFAULT_CELL_SIZE).glyph_count();
        let past: Vec<u16> = v
            .glyph_ids()
            .into_iter()
            .filter(|g| *g >= interim)
            .collect();
        assert_eq!(past, [rimedelve_assets::world_font::MIDDLE_DOT]);
    }

    #[test]
    fn the_two_snows_differ_only_in_source() {
        let v = vocabulary().expect("parses");
        let (a, b) = (
            v.material("snow-lit").expect("snow-lit"),
            v.material("snow-fixed").expect("snow-fixed"),
        );
        assert_eq!(
            (a.source, b.source),
            (GlyphSource::LitShape, GlyphSource::Fixed)
        );
        assert_eq!(
            (&a.levels, &a.lines, a.calm, a.lo, a.hi),
            (&b.levels, &b.lines, b.calm, b.lo, b.hi)
        );
    }

    #[test]
    fn the_table_repeats_short_levels_and_keeps_the_knobs() {
        let v = vocabulary().expect("parses");
        let t = VocabTable::build(&v);
        assert_eq!(t.rows, 17);
        assert_eq!(t.texels.len(), 17 * COLUMNS);
        // wall level 2 has two glyphs, 45 and 58 (sorted): the variants alternate
        assert_eq!(t.glyph(WALL, 2, 0), 45);
        assert_eq!(t.glyph(WALL, 2, 1), 58);
        assert_eq!(t.glyph(WALL, 2, 2), 45);
        // exit is the letter E at every level
        assert!((0..8).all(|l| t.glyph(EXIT, l, 5) == u16::from(b'E')));
        let wall = &t.texels[usize::from(WALL) * COLUMNS..];
        assert_eq!(wall[COL_LINES], 39, "lines are sorted and unique: ' first");
        assert_eq!(wall[COL_LINE_COUNT], 6);
        assert_eq!((wall[COL_LO], wall[COL_HI]), (40, 600));
        assert_eq!(wall[COL_BIAS], 8, "no bias");
        assert_eq!(wall[COL_SOURCE], 0);
        assert!(
            t.texels[..COLUMNS].iter().all(|x| *x == 0),
            "row 0 is empty"
        );
        assert_eq!(t.column(STONE, COL_SOURCE), 1);
        assert_eq!(t.column(SNOW_LIT, COL_CALM), 800);
        assert_eq!(t.column(SNOW_FIXED, COL_SOURCE), 0);
    }

    #[test]
    fn outline_glyphs_resolve_per_kind_from_the_materials_own_lines() {
        let v = vocabulary().expect("parses");
        let t = VocabTable::build(&v);
        let chars = |m: u8| -> Vec<char> {
            (0..EDGE_KINDS)
                .map(|k| char::from_u32(u32::from(t.column(m, COL_EDGE + k))).expect("a char"))
                .collect()
        };
        // the wall owns the first choice of every kind: - | \ / '
        assert_eq!(chars(WALL), ['-', '|', '\\', '/', '\'']);
        // timber has only `| _`: a horizontal outline is `_`, a vertical one `|`, and the
        // kinds it has no glyph for fall back to its first line glyph (`_` is 95, `|` 124)
        let timber = chars(TIMBER);
        assert_eq!(timber[0], '_');
        assert_eq!(timber[1], '|');
        // a material with no lines has no outline glyph at all
        assert_eq!(t.column(EXIT, COL_EDGE), 0);
        assert_eq!(t.column(EXIT, COL_LINE_COUNT), 0);
    }

    #[test]
    fn candidate_lists_are_sorted_unique_windows_of_the_materials_levels() {
        let v = vocabulary().expect("parses");
        let c = CandTable::build(&v, 1);
        assert_eq!(c.rows, 17 * 8);
        for (index, m) in v.materials.iter().enumerate() {
            let id = u8::try_from(index + 1).expect("id");
            for level in 0..LEVELS {
                let list = c.list(id, level);
                assert!(list.windows(2).all(|w| w[0] < w[1]), "{} {level}", m.name);
                // a lit-shape material has no window whatever the tier; a fixed one has the tier's
                let want = if m.source == GlyphSource::LitShape {
                    window(m, level, 0)
                } else {
                    window(m, level, 1)
                };
                assert_eq!(list, want.as_slice(), "{} {level}", m.name);
                assert!(list.len() < CAND_WIDTH);
            }
        }
        // the no-window table has exactly the level's own glyphs
        let own = CandTable::build(&v, 0);
        assert_eq!(own.list(STONE, 5), [35, 37]);
        assert_eq!(own.list(TIMBER, 5), [73, 108]);
        // stone is lit-shape: even with a window of one level it keeps its own glyphs
        assert_eq!(c.list(STONE, 5), [35, 37]);
        // timber is fixed: level 5 with a window of one level is levels 4 to 6
        assert_eq!(c.list(TIMBER, 5), [72, 73, 108, 124]);
    }
}
