//! The vocabulary file, `assets/data/glyphs.txt`: for each material, where its glyph comes from
//! (fixed or lit-shape), the glyphs it may use at each of 8 weight levels, its outline glyphs and
//! its tuning knobs.
//!
//! Same style as `rules.txt`: `#` starts a comment, `[section]` headers, `key = value`
//! lines, whole numbers only (knobs are in thousandths, so no float is ever parsed). The
//! first line is `glyphs 0`.
//!
//! ```text
//! glyphs 0
//! [material stone]
//! source = lit-shape        # fixed | lit-shape
//! level0 = 32               # 1 to 8 glyph ids per level; ids are atlas glyph ids
//! level1 = 46 39
//! # ... level2 to level7
//! lines = 124 45 47 92      # outline glyphs, 0 to 16 (optional)
//! lo = 100                  # albedo range, thousandths (defaults 0 and 1000)
//! hi = 900
//! level_bias = -1           # whole levels, -7 to 7 (default 0)
//! ```
//!
//! Knobs and defaults: `lo` 0, `hi` 1000, `tilt` 0 (-1000 to 1000), `text_gain` 1000 (0 to
//! 8000), `calm` 0, `hero_weight` 0, `gloss` 0 (each 0 to 1000), `level_bias` 0. The file may set
//! `tilt`, `text_gain`, `hero_weight` and `gloss`, but the renderer does not read them.

use crate::error::{AssetError, AssetErrorKind, at, whole};
use crate::text::{self, Line};

/// Weight levels in a material's vocabulary.
pub const LEVELS: usize = 8;
/// Most glyphs in one level.
pub const MAX_GLYPHS_PER_LEVEL: usize = 8;
/// Most outline glyphs.
pub const MAX_LINE_GLYPHS: usize = 16;
/// Most materials in one file: 255. The renderer stores a material's id in one 8-bit channel of its
/// G-buffer, and id 0 means "no material".
pub const MAX_MATERIALS: usize = 255;

/// Where a material's glyph comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphSource {
    /// From the unlit albedo and geometry only; light recolours but never reshapes.
    Fixed,
    /// From the lit picture, so shadow edges and light pools can shape the glyph.
    LitShape,
}

/// One material's vocabulary and knobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Material {
    /// The material's name.
    pub name: String,
    /// Fixed or lit-shape.
    pub source: GlyphSource,
    /// Glyph ids at each weight level, lightest first; each list is sorted and unique.
    pub levels: [Vec<u16>; LEVELS],
    /// Outline glyphs, sorted and unique; may be empty.
    pub lines: Vec<u16>,
    /// Albedo at the bottom of level 0, in thousandths. Anything darker is level 0 too.
    pub lo: u16,
    /// Albedo at the top of level 7, in thousandths. Anything lighter is level 7 too.
    pub hi: u16,
    /// Tilt knob, thousandths. The renderer does not read it.
    pub tilt: i16,
    /// Text gain knob, thousandths. The renderer does not read it.
    pub text_gain: u16,
    /// Calm knob, thousandths: a higher value asks for more contrast inside a cell before its glyph
    /// is fitted to the picture, so an even surface stays even.
    pub calm: u16,
    /// Hero weight knob, thousandths. The renderer does not read it.
    pub hero_weight: u16,
    /// Gloss knob, thousandths. The renderer does not read it.
    pub gloss: u16,
    /// Shift of the picked level, in whole levels.
    pub level_bias: i8,
}

impl Material {
    /// The glyphs of `level` and of one level either side, plus the outline glyphs when `outline`
    /// is set. Sorted and unique. A level past the top is clamped. The renderer builds its own
    /// lists, because there the number of levels depends on the quality tier and on the material.
    pub fn candidates(&self, level: usize, outline: bool) -> Vec<u16> {
        let level = level.min(LEVELS - 1);
        let first = level.saturating_sub(1);
        let last = (level + 1).min(LEVELS - 1);
        let mut out: Vec<u16> = self
            .levels
            .get(first..=last)
            .unwrap_or(&[])
            .iter()
            .flatten()
            .copied()
            .collect();
        if outline {
            out.extend_from_slice(&self.lines);
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// The parsed vocabulary file: materials in file order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Vocabulary {
    /// The materials, in the order the file lists them.
    pub materials: Vec<Material>,
}

impl Vocabulary {
    /// The material called `name`.
    pub fn material(&self, name: &str) -> Option<&Material> {
        self.materials.iter().find(|m| m.name == name)
    }

    /// Fails with the first glyph id that an atlas of `glyph_count` glyphs does not hold.
    pub fn check_atlas(&self, glyph_count: u16) -> Result<(), AssetError> {
        for m in &self.materials {
            for &g in m.levels.iter().flatten().chain(&m.lines) {
                if g >= glyph_count {
                    return Err(whole(AssetErrorKind::GlyphOutsideAtlas {
                        glyph: u32::from(g),
                        glyphs: u32::from(glyph_count),
                    }));
                }
            }
        }
        Ok(())
    }

    /// Every glyph id any material uses, sorted and unique.
    pub fn glyph_ids(&self) -> Vec<u16> {
        let mut ids: Vec<u16> = self
            .materials
            .iter()
            .flat_map(|m| m.levels.iter().flatten().chain(&m.lines))
            .copied()
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Parses a vocabulary file. Every mistake names its line.
    pub fn parse(source: &str) -> Result<Vocabulary, AssetError> {
        let all = text::lines(source)?;
        let body = text::version(&all, "glyphs", 0)?;
        let mut vocab = Vocabulary::default();
        let mut i = 0;
        while let Some(header) = body.get(i) {
            let Some(inner) = header
                .text
                .strip_prefix('[')
                .and_then(|t| t.strip_suffix(']'))
            else {
                let kind = if header.text.contains('=') {
                    AssetErrorKind::KeyBeforeSection
                } else {
                    AssetErrorKind::BadLine(header.text.to_string())
                };
                return Err(at(header.number, kind));
            };
            let mut words = inner.split_whitespace();
            let (Some("material"), Some(raw_name), None) =
                (words.next(), words.next(), words.next())
            else {
                return Err(at(
                    header.number,
                    AssetErrorKind::UnknownSection(inner.to_string()),
                ));
            };
            let name = text::name(header.number, raw_name)?;
            let end = body
                .iter()
                .skip(i + 1)
                .position(|l| l.text.starts_with('['))
                .map_or(body.len(), |p| i + 1 + p);
            let entries = body.get(i + 1..end).unwrap_or(&[]);
            if vocab.materials.len() >= MAX_MATERIALS {
                return Err(at(
                    header.number,
                    AssetErrorKind::TooLarge {
                        what: "materials",
                        limit: MAX_MATERIALS,
                    },
                ));
            }
            if vocab.material(name).is_some() {
                return Err(at(
                    header.number,
                    AssetErrorKind::DuplicateName(name.to_string()),
                ));
            }
            vocab
                .materials
                .push(parse_material(header.number, name, entries)?);
            i = end;
        }
        if vocab.materials.is_empty() {
            return Err(at(0, AssetErrorKind::NoMaterials));
        }
        Ok(vocab)
    }
}

/// `key = value` of a line.
fn split_pair<'a>(line: &Line<'a>) -> Result<(&'a str, &'a str), AssetError> {
    let Some((key, value)) = line.text.split_once('=') else {
        return Err(at(
            line.number,
            AssetErrorKind::BadLine(line.text.to_string()),
        ));
    };
    Ok((key.trim(), value.trim()))
}

fn glyph_list(
    line: usize,
    key: &str,
    value: &str,
    min: usize,
    max: usize,
) -> Result<Vec<u16>, AssetError> {
    let mut ids = Vec::new();
    for word in value.split_whitespace() {
        // Stop at the first id past the cap instead of reading the rest of the line.
        if ids.len() == max {
            return Err(at(
                line,
                AssetErrorKind::BadGlyphList(format!(
                    "`{key}` needs {min} to {max} glyph ids, found more"
                )),
            ));
        }
        let id = text::int(line, key, word, 0, i64::from(u16::MAX))?;
        ids.push(u16::try_from(id).unwrap_or(u16::MAX));
    }
    if ids.len() < min {
        return Err(at(
            line,
            AssetErrorKind::BadGlyphList(format!(
                "`{key}` needs {min} to {max} glyph ids, found {}",
                ids.len()
            )),
        ));
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn parse_material(
    header_line: usize,
    name: &str,
    entries: &[Line<'_>],
) -> Result<Material, AssetError> {
    let mut seen: Vec<&str> = Vec::new();
    let mut source = None;
    let mut levels: [Option<Vec<u16>>; LEVELS] = Default::default();
    let mut lines = Vec::new();
    let (mut lo, mut hi, mut tilt, mut text_gain) = (0_i64, 1000_i64, 0_i64, 1000_i64);
    let (mut calm, mut hero_weight, mut gloss, mut level_bias) = (0_i64, 0_i64, 0_i64, 0_i64);
    let mut lo_hi_line = header_line;
    for entry in entries {
        let (key, value) = split_pair(entry)?;
        if seen.contains(&key) {
            return Err(at(
                entry.number,
                AssetErrorKind::DuplicateKey(key.to_string()),
            ));
        }
        let n = entry.number;
        match key {
            "source" => {
                source = Some(match value {
                    "fixed" => GlyphSource::Fixed,
                    "lit-shape" => GlyphSource::LitShape,
                    other => {
                        return Err(at(
                            n,
                            AssetErrorKind::BadWord {
                                key: key.to_string(),
                                text: other.to_string(),
                            },
                        ));
                    }
                });
            }
            "lines" => lines = glyph_list(n, key, value, 0, MAX_LINE_GLYPHS)?,
            "lo" => {
                lo = text::int(n, key, value, 0, 1000)?;
                lo_hi_line = n;
            }
            "hi" => {
                hi = text::int(n, key, value, 0, 1000)?;
                lo_hi_line = n;
            }
            "tilt" => tilt = text::int(n, key, value, -1000, 1000)?,
            "text_gain" => text_gain = text::int(n, key, value, 0, 8000)?,
            "calm" => calm = text::int(n, key, value, 0, 1000)?,
            "hero_weight" => hero_weight = text::int(n, key, value, 0, 1000)?,
            "gloss" => gloss = text::int(n, key, value, 0, 1000)?,
            "level_bias" => level_bias = text::int(n, key, value, -7, 7)?,
            _ => {
                let index = key
                    .strip_prefix("level")
                    .and_then(|d| d.parse::<usize>().ok())
                    .filter(|&d| d < LEVELS && key.len() == 6);
                let Some(index) = index else {
                    return Err(at(n, AssetErrorKind::UnknownKey(key.to_string())));
                };
                if let Some(slot) = levels.get_mut(index) {
                    *slot = Some(glyph_list(n, key, value, 1, MAX_GLYPHS_PER_LEVEL)?);
                }
            }
        }
        seen.push(key);
    }
    if lo >= hi {
        return Err(at(
            lo_hi_line,
            AssetErrorKind::OutOfRange {
                key: "lo (must be below hi)".to_string(),
                min: 0,
                max: hi.saturating_sub(1),
            },
        ));
    }
    let missing = |key: String| at(header_line, AssetErrorKind::MissingKey(key));
    let source = source.ok_or_else(|| missing("source".to_string()))?;
    let mut out: [Vec<u16>; LEVELS] = Default::default();
    for (index, (slot, level)) in out.iter_mut().zip(levels).enumerate() {
        *slot = level.ok_or_else(|| missing(format!("level{index}")))?;
    }
    // The ranges above were checked, so these conversions cannot fail; the fallbacks keep
    // the code free of panics all the same.
    Ok(Material {
        name: name.to_string(),
        source,
        levels: out,
        lines,
        lo: u16::try_from(lo).unwrap_or(0),
        hi: u16::try_from(hi).unwrap_or(1000),
        tilt: i16::try_from(tilt).unwrap_or(0),
        text_gain: u16::try_from(text_gain).unwrap_or(1000),
        calm: u16::try_from(calm).unwrap_or(0),
        hero_weight: u16::try_from(hero_weight).unwrap_or(0),
        gloss: u16::try_from(gloss).unwrap_or(0),
        level_bias: i8::try_from(level_bias).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# a vocabulary
glyphs 0
[material stone]
source = lit-shape
level0 = 32
level1 = 46 39 46      # a repeated id collapses
level2 = 58
level3 = 59
level4 = 43
level5 = 42
level6 = 35
level7 = 64
lines = 124 45 47 92
lo = 100
hi = 900
level_bias = -1

[material snow]
source = fixed
level0 = 32
level1 = 46
level2 = 46
level3 = 46
level4 = 46
level5 = 46
level6 = 46
level7 = 46
";

    fn err(text: &str) -> AssetError {
        Vocabulary::parse(text).expect_err(text)
    }

    #[test]
    fn a_sample_file_parses() {
        let v = Vocabulary::parse(SAMPLE).expect("parses");
        assert_eq!(v.materials.len(), 2);
        let stone = v.material("stone").expect("stone");
        assert_eq!(stone.source, GlyphSource::LitShape);
        assert_eq!(stone.levels[1], vec![39, 46]);
        assert_eq!((stone.lo, stone.hi, stone.level_bias), (100, 900, -1));
        assert_eq!(stone.text_gain, 1000, "default");
        let snow = v.material("snow").expect("snow");
        assert_eq!(snow.source, GlyphSource::Fixed);
        assert!(snow.lines.is_empty());
        assert_eq!(v.glyph_ids().first(), Some(&32));
        assert!(v.check_atlas(128).is_ok());
        assert_eq!(
            v.check_atlas(60).expect_err("past").kind,
            AssetErrorKind::GlyphOutsideAtlas {
                glyph: 64,
                glyphs: 60
            }
        );
    }

    #[test]
    fn candidates_are_one_level_either_side_and_clamped() {
        let v = Vocabulary::parse(SAMPLE).expect("parses");
        let stone = v.material("stone").expect("stone");
        assert_eq!(stone.candidates(0, false), vec![32, 39, 46]);
        assert_eq!(stone.candidates(3, false), vec![43, 58, 59]);
        assert_eq!(stone.candidates(7, false), vec![35, 64]);
        assert_eq!(
            stone.candidates(99, false),
            vec![35, 64],
            "clamped to the top"
        );
        assert_eq!(stone.candidates(7, true), vec![35, 45, 47, 64, 92, 124]);
    }

    #[test]
    fn mistakes_name_their_line() {
        assert_eq!(err("").kind, AssetErrorKind::MissingVersion);
        assert_eq!(err("source = fixed\n").kind, AssetErrorKind::MissingVersion);
        let e = err("glyphs 0\nsource = fixed\n");
        assert_eq!((e.line, e.kind), (2, AssetErrorKind::KeyBeforeSection));
        let e = err("glyphs 0\n[mat stone]\n");
        assert!(matches!(e.kind, AssetErrorKind::UnknownSection(_)));
        assert_eq!(e.line, 2);
        let e = err("glyphs 0\n[material Stone]\n");
        assert!(matches!(e.kind, AssetErrorKind::BadName(_)));
        let e = err(&SAMPLE.replace("source = lit-shape", "source = lit"));
        assert!(matches!(e.kind, AssetErrorKind::BadWord { .. }));
        assert_eq!(e.line, 4);
        let e = err(&SAMPLE.replace("level3 = 59\n", ""));
        assert_eq!(e.kind, AssetErrorKind::MissingKey("level3".to_string()));
        assert_eq!(e.line, 3, "a missing key points at the section header");
        let e = err(&SAMPLE.replace("level3 = 59", "level3 = 59\nlevel3 = 60"));
        assert!(matches!(e.kind, AssetErrorKind::DuplicateKey(_)));
        let e = err(&SAMPLE.replace("lines =", "level8 = 1\nlines ="));
        assert!(matches!(e.kind, AssetErrorKind::UnknownKey(_)));
        let e = err(&SAMPLE.replace("level2 = 58", "level2 = 1 2 3 4 5 6 7 8 9"));
        assert!(matches!(e.kind, AssetErrorKind::BadGlyphList(_)));
        let e = err(&SAMPLE.replace("level2 = 58", "level2 ="));
        assert!(matches!(e.kind, AssetErrorKind::BadGlyphList(_)));
        let e = err(&SAMPLE.replace("level2 = 58", "level2 = 70000"));
        assert!(matches!(e.kind, AssetErrorKind::OutOfRange { .. }));
        let e = err(&SAMPLE.replace("lo = 100", "lo = 950"));
        assert!(matches!(e.kind, AssetErrorKind::OutOfRange { .. }));
        let e = err(&SAMPLE.replace("[material snow]", "[material stone]"));
        assert!(matches!(e.kind, AssetErrorKind::DuplicateName(_)));
        let e = err(&SAMPLE.replace("level_bias = -1", "level_bias = 8"));
        assert!(matches!(e.kind, AssetErrorKind::OutOfRange { .. }));
        let e = err(&SAMPLE.replace("level_bias = -1", "level_bias"));
        assert!(matches!(e.kind, AssetErrorKind::BadLine(_)));
    }

    #[test]
    fn no_input_makes_the_parser_panic() {
        // Cut the sample at every byte and feed every prefix; each must be Ok or an error.
        for end in 0..=SAMPLE.len() {
            if let Some(prefix) = SAMPLE.get(..end) {
                let _ = Vocabulary::parse(prefix);
            }
        }
        for junk in [
            "[",
            "]",
            "[]",
            "[material",
            "=",
            "= =",
            "glyphs 0\n[material a]\n=\n",
            "\u{0}\u{1}",
        ] {
            let _ = Vocabulary::parse(junk);
        }
    }

    /// A one-material file whose name is `name`.
    fn one(name: &str) -> String {
        let body: String = (0..LEVELS).map(|n| format!("level{n} = 32\n")).collect();
        format!("[material {name}]\nsource = fixed\n{body}")
    }

    #[test]
    fn a_file_with_no_material_is_an_error() {
        for text in ["glyphs 0\n", "glyphs 0\n# nothing else\n\n"] {
            let e = err(text);
            assert_eq!(e.kind, AssetErrorKind::NoMaterials, "{text:?}");
        }
    }

    #[test]
    fn materials_are_capped_at_what_the_gbuffer_id_holds() {
        let file = |count: usize| {
            let mut s = String::from("glyphs 0\n");
            for n in 0..count {
                s.push_str(&one(&format!("m{n}")));
            }
            s
        };
        assert_eq!(
            Vocabulary::parse(&file(MAX_MATERIALS))
                .expect("at the cap")
                .materials
                .len(),
            MAX_MATERIALS
        );
        let e = err(&file(MAX_MATERIALS + 1));
        assert_eq!(
            e.kind,
            AssetErrorKind::TooLarge {
                what: "materials",
                limit: MAX_MATERIALS
            }
        );
        // The line of the first material over the cap: 1 + 10 lines per material.
        assert_eq!(e.line, 2 + 10 * MAX_MATERIALS);
    }

    #[test]
    fn a_glyph_list_stops_at_its_cap_and_never_reads_the_rest() {
        // The ninth id trips the cap; the garbage after it is never looked at, so the error is
        // the cap's and not a bad number.
        let e = err(&SAMPLE.replace("level2 = 58", "level2 = 1 2 3 4 5 6 7 8 9 zzz"));
        assert!(matches!(e.kind, AssetErrorKind::BadGlyphList(_)), "{e}");
        // A whole megabyte of ids on one line is refused by the input cap first.
        let huge = format!(
            "glyphs 0\n[material a]\nlevel0 = {}\n",
            "1 ".repeat(600_000)
        );
        assert!(matches!(err(&huge).kind, AssetErrorKind::TooLarge { .. }));
        // And a line of many ids that fits the input cap stops at the glyph cap.
        let long = format!(
            "glyphs 0\n[material a]\nlevel0 = {}\n",
            "1 ".repeat(100_000)
        );
        assert!(matches!(err(&long).kind, AssetErrorKind::BadGlyphList(_)));
    }

    #[test]
    fn a_byte_order_mark_and_the_size_cap_reach_the_parser() {
        let bom = format!("\u{feff}glyphs 0\n{}", one("stone"));
        assert_eq!(Vocabulary::parse(&bom).expect("bom").materials.len(), 1);
        let big = format!("glyphs 0\n{}\n", "# padding\n".repeat(120_000));
        assert!(big.len() > crate::text::MAX_INPUT_BYTES);
        assert!(matches!(err(&big).kind, AssetErrorKind::TooLarge { .. }));
    }
}
