//! Picks the glyph whose shape looks most like a small patch of the 3D picture.
//!
//! The 3D view is drawn as text. The screen is a grid of cells, and each cell shows one glyph in
//! two tones: ink and background. Where two surfaces meet inside a cell, or the edge of a shadow
//! crosses it, the picture looks sharper if the glyph has its ink on the bright side. This file
//! describes glyphs and patches of the picture in the same way, so that they can be compared, and
//! makes that comparison on the CPU. The shader `decide.wgsl` in `rimedelve_render` makes the same
//! comparison on the GPU while the game runs; the CPU version is what the tests check it against.
//!
//! **Six zones.** A cell is cut into six equal rectangles, two columns by three rows, numbered row
//! by row from the top left. A patch of the picture becomes a **zone vector**: the mean brightness
//! of each zone. A glyph becomes a **coverage vector**: the share of each zone that its ink fills,
//! from 0 to 1. A pixel that lies across a border counts for each side by the area it has there, so
//! the cell size does not have to divide by two or three. [`ShapeTable`] holds the coverage vector
//! of every glyph.
//!
//! **The fit.** Suppose a cell shows a glyph with coverage `c`. A zone without ink has the
//! brightness of the background, a zone full of ink has the brightness of the ink, and a
//! half-filled zone lies halfway between: `background + (ink - background) * c`. For one glyph and
//! one patch, [`fit`] finds the two tones that bring these six values as close as possible to the
//! six brightnesses of the patch. That is a least-squares fit, the same as drawing the best
//! straight line through six points. The **score** says how much of the patch's variation the line
//! explains: 1 is a perfect match, and 0 means that the glyph's shape says nothing about the patch.
//!
//! ```text
//! z      the six brightnesses of the patch
//! c      the six coverages of the glyph
//! var    the sum of the squared distances from the mean
//! cov    the sum of (z - mean of z) * (c - mean of c)
//!
//! ink - background = cov / var(c)
//! background       = mean of z - (ink - background) * mean of c
//! score            = cov * cov / (var(c) * var(z))
//! ```
//!
//! Only the score decides which glyph a cell gets. The shader takes the colours of the cell from
//! the lit scene, not from the two fitted tones.
//!
//! Three cases have a fixed answer:
//!
//! - Ink is never darker than the background. A glyph that would need that (`cov` below 0) scores
//!   0, so a glyph and its negative are different shapes.
//! - A glyph with six equal zones (a blank, or a block that fills the cell) has no shape. It scores
//!   0 against a patch that varies.
//! - A patch that does not vary (`var(z)` below [`FLAT_EPS`]) has nothing to explain, so every
//!   glyph scores 1. The shader never fits such a patch, because it asks for a spread of at least
//!   [`MIN_SPREAD`] between the brightest and the darkest zone.
//!
//! **The choice.** [`choose_with_hold`] is the rule the shader follows. A cell keeps the glyph it
//! showed before while that glyph scores nearly as well as the best one, which stops the picture
//! from flickering. Otherwise all glyphs within [`TIE_EPS`] of the best score are tied, and a hash
//! of the cell's place in the world picks one of them. [`best_match`] is the plain form without a
//! previous glyph: the best score wins, and the lowest glyph id wins a tie.
//!
//! The materials that the game uses now are evenly coloured and take their glyphs from the unlit
//! picture. So in play the fit decides only the few cells that a second surface just reaches into.
//! Where the second surface fills about a seventh of the cell or more, the cell counts as an edge
//! and is not fitted; a wall draws an outline glyph there. Materials with a grain, and those whose
//! glyphs follow the light, are drawn by the tests only.
//!
//! **CPU and GPU.** Both use the same formulas, the same limits and the same sorted lists of
//! candidates. A GPU may round `f32` values differently in the last digits, so the two can only
//! disagree about a score that lies right at a limit. `tests/cells_gpu.rs` in `rimedelve_render`
//! draws scenes and compares the glyph of every visible cell with the choice made here. It needs a
//! real graphics adapter and checks nothing by default; the README says how to switch it on.
//!
//! The idea of describing a glyph by six regions and matching a cell to it was published by Alex
//! Harri in January 2026: "ASCII characters are not pixels",
//! <https://alexharri.com/blog/ascii-rendering>. This code uses rectangles and a least-squares fit
//! of ink and background instead.

use crate::error::{AssetError, AssetErrorKind, whole};

/// Zone columns.
pub const ZONE_COLS: u32 = 2;
/// Zone rows.
pub const ZONE_ROWS: u32 = 3;
/// Zones in a cell.
pub const ZONES: usize = 6;
/// Floats per glyph in [`ShapeTable::to_floats`]: two RGBA32F texels.
pub const FLOATS_PER_GLYPH: usize = 8;

/// The lowest score a visible glyph must reach against its own coverage vector. A glyph fitted to
/// its own vector explains all of it, so the score is 1 up to `f32` rounding; this leaves room for
/// that rounding and nothing more.
pub const MIN_SELF_SCORE: f32 = 0.9999;
/// Glyphs whose scores are this close to the best one are tied with it.
pub const TIE_EPS: f32 = 1.0e-5;
/// A variance below this counts as flat.
pub const FLAT_EPS: f32 = 1.0e-6;
/// The smallest spread (brightest zone minus darkest) at which the renderer fits a shape. Below it
/// the cell counts as evenly bright: it keeps its last glyph or takes one that its material names
/// for that brightness. A material's `calm` knob raises the limit. The value must stay far above
/// [`FLAT_EPS`]: a spread `s` has a variance of at least `s^2 / 2`, so 0.05 gives 1.25e-3 against
/// 1e-6.
pub const MIN_SPREAD: f32 = 0.05;

/// One glyph's row of the shape table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// Coverage mean of each zone, 0 to 1.
    pub means: [f32; ZONES],
    /// Sum of squared deviations of the six means from their own mean.
    pub variance: f32,
    /// Sum of the six means.
    pub sum: f32,
}

impl Shape {
    /// Builds a row from six coverage means, measured from a bitmap or made up for a test.
    pub fn from_means(means: [f32; ZONES]) -> Shape {
        let mut sum = 0.0_f32;
        for m in means {
            sum += m;
        }
        let mean = sum / 6.0;
        let mut variance = 0.0_f32;
        for m in means {
            let d = m - mean;
            variance += d * d;
        }
        Shape {
            means,
            variance,
            sum,
        }
    }

    /// Whether the glyph inks anything at all.
    pub fn is_visible(&self) -> bool {
        self.sum > 0.0
    }

    /// Whether all six zones are equal (a blank or a full block).
    pub fn is_flat(&self) -> bool {
        self.variance < FLAT_EPS
    }
}

/// A glyph atlas laid out as in `rimedelve_render::GlyphAtlas`: glyph `g` sits at column
/// `g % columns` and row `g / columns` of `cell_w x cell_h` cells, one byte per pixel (0 empty,
/// 255 inked), rows packed.
#[derive(Debug, Clone, Copy)]
pub struct AtlasView<'a> {
    /// The pixels, `width * height` bytes.
    pub pixels: &'a [u8],
    /// Atlas width in pixels, `columns * cell_w`.
    pub width: u32,
    /// Atlas height in pixels, at least `ceil(glyphs / columns) * cell_h`.
    pub height: u32,
    /// Glyphs per row.
    pub columns: u32,
    /// Glyph cell width in pixels.
    pub cell_w: u32,
    /// Glyph cell height in pixels.
    pub cell_h: u32,
    /// How many glyphs the atlas holds.
    pub glyphs: u32,
}

/// The shape table: one [`Shape`] per glyph id.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShapeTable {
    shapes: Vec<Shape>,
}

fn bad(why: impl Into<String>) -> AssetError {
    whole(AssetErrorKind::BadBitmap(why.into()))
}

/// How much of `[a0, a1)` lies inside `[b0, b1)`.
fn overlap(a0: u64, a1: u64, b0: u64, b1: u64) -> u64 {
    a1.min(b1).saturating_sub(a0.max(b0))
}

/// The six exact zone means of a `w x h` coverage bitmap read through `pixel(x, y)`.
///
/// Units: a pixel is `2 x 3` units (half-pixels across, third-pixels down), a zone is `w x h`
/// units, so a pixel's share of a zone is `overlap_x * overlap_y` units of `w * h`.
fn zone_means(w: u32, h: u32, pixel: impl Fn(u32, u32) -> u8) -> [f32; ZONES] {
    let mut acc = [0_u64; ZONES];
    let (wide, high) = (u64::from(w), u64::from(h));
    for y in 0..h {
        for x in 0..w {
            let coverage = u64::from(pixel(x, y));
            if coverage == 0 {
                continue;
            }
            for row in 0..u64::from(ZONE_ROWS) {
                let oy = overlap(
                    3 * u64::from(y),
                    3 * u64::from(y) + 3,
                    high * row,
                    high * (row + 1),
                );
                if oy == 0 {
                    continue;
                }
                for col in 0..u64::from(ZONE_COLS) {
                    let ox = overlap(
                        2 * u64::from(x),
                        2 * u64::from(x) + 2,
                        wide * col,
                        wide * (col + 1),
                    );
                    if let Some(slot) = acc.get_mut((row * 2 + col) as usize) {
                        *slot += coverage * ox * oy;
                    }
                }
            }
        }
    }
    let denominator = 255.0 * wide as f64 * high as f64;
    let mut out = [0.0_f32; ZONES];
    for (o, a) in out.iter_mut().zip(acc) {
        *o = (a as f64 / denominator) as f32;
    }
    out
}

impl ShapeTable {
    /// The table of an atlas. Fails (never panics) on a zero cell, a layout whose sizes
    /// disagree with the pixel count, or a glyph that falls outside the pixels.
    pub fn from_atlas(atlas: &AtlasView<'_>) -> Result<ShapeTable, AssetError> {
        let AtlasView {
            pixels,
            width,
            height,
            columns,
            cell_w,
            cell_h,
            glyphs,
        } = *atlas;
        if cell_w == 0 || cell_h == 0 || columns == 0 {
            return Err(bad("a zero cell size or column count"));
        }
        if u64::from(width) != u64::from(columns) * u64::from(cell_w) {
            return Err(bad(format!(
                "width {width} is not {columns} columns of {cell_w}"
            )));
        }
        let rows = u64::from(glyphs).div_ceil(u64::from(columns));
        if u64::from(height) < rows * u64::from(cell_h) {
            return Err(bad(format!(
                "height {height} cannot hold {glyphs} glyphs in {columns} columns of {cell_h}"
            )));
        }
        let expected = u64::from(width) * u64::from(height);
        if u64::try_from(pixels.len()).ok() != Some(expected) {
            return Err(bad(format!(
                "{width} x {height} needs {expected} bytes, got {}",
                pixels.len()
            )));
        }
        let mut shapes = Vec::with_capacity(glyphs as usize);
        for g in 0..glyphs {
            let (left, top) = (g % columns * cell_w, g / columns * cell_h);
            let means = zone_means(cell_w, cell_h, |x, y| {
                let at = u64::from(top + y) * u64::from(width) + u64::from(left + x);
                usize::try_from(at)
                    .ok()
                    .and_then(|i| pixels.get(i))
                    .copied()
                    .unwrap_or(0)
            });
            shapes.push(Shape::from_means(means));
        }
        Ok(ShapeTable { shapes })
    }

    /// A table from ready rows.
    pub fn from_shapes(shapes: Vec<Shape>) -> ShapeTable {
        ShapeTable { shapes }
    }

    /// Glyphs in the table.
    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    /// Whether the table holds no glyph.
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// The row of glyph `id`.
    pub fn get(&self, id: u16) -> Option<&Shape> {
        self.shapes.get(usize::from(id))
    }

    /// All rows, in glyph id order.
    pub fn shapes(&self) -> &[Shape] {
        &self.shapes
    }

    /// The table as plain floats, eight per glyph: the six means, the variance, the sum. The
    /// renderer's shape texture keeps the same order in two RGBA32F texels per glyph.
    pub fn to_floats(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.shapes.len() * FLOATS_PER_GLYPH);
        for s in &self.shapes {
            out.extend_from_slice(&s.means);
            out.push(s.variance);
            out.push(s.sum);
        }
        out
    }
}

/// The answer of a match.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// The glyph id.
    pub glyph: u16,
    /// The score, 0 to 1.
    pub score: f32,
    /// Ink tone of the fit. Not clamped, so it can lie outside 0 to 1.
    pub ink: f32,
    /// Background tone of the fit. Not clamped either.
    pub bg: f32,
}

/// Fits one glyph to a zone vector (see the module docs). Returns the score, the ink tone and the
/// background tone.
pub fn fit(z: &[f32; ZONES], shape: &Shape) -> (f32, f32, f32) {
    let mut sum_z = 0.0_f32;
    for v in z {
        sum_z += v;
    }
    let mean_z = sum_z / 6.0;
    let mut var_z = 0.0_f32;
    for v in z {
        let d = v - mean_z;
        var_z += d * d;
    }
    if var_z < FLAT_EPS {
        // Nothing varies, so nothing needs a shape: every glyph is as good as another.
        return (1.0, mean_z, mean_z);
    }
    let mean_c = shape.sum / 6.0;
    if shape.variance < FLAT_EPS {
        return (0.0, mean_z, mean_z);
    }
    let mut cov = 0.0_f32;
    for (v, c) in z.iter().zip(shape.means) {
        cov += (v - mean_z) * (c - mean_c);
    }
    if cov < 0.0 {
        return (0.0, mean_z, mean_z);
    }
    let step = cov / shape.variance;
    let bg = mean_z - step * mean_c;
    let score = (cov * cov / (shape.variance * var_z)).clamp(0.0, 1.0);
    (score, bg + step, bg)
}

/// The best glyph among `candidates` for the zone vector `z`: the lowest id whose score is
/// within [`TIE_EPS`] of the best score. Ids outside the table are skipped. Returns `None`
/// when `z` is not finite, when no candidate is in the table, and when every score is NaN
/// (only an absurd finite `z`, around 1e19 and up, whose squares overflow, can do that).
pub fn best_match(table: &ShapeTable, z: &[f32; ZONES], candidates: &[u16]) -> Option<Fit> {
    if z.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let mut ids: Vec<u16> = candidates.to_vec();
    ids.sort_unstable();
    ids.dedup();
    // First loop: the best score. Second loop: the lowest id within the cutoff of it.
    let fits: Vec<Fit> = ids
        .into_iter()
        .filter_map(|id| {
            let (score, ink, bg) = fit(z, table.get(id)?);
            Some(Fit {
                glyph: id,
                score,
                ink,
                bg,
            })
        })
        .collect();
    let mut top = f32::MIN;
    for f in &fits {
        top = top.max(f.score);
    }
    fits.into_iter().find(|f| f.score >= top - TIE_EPS)
}

/// How much worse than the best a cell's previous glyph may score and still be kept. The renderer
/// uses a larger bonus for cells whose glyph follows the light. A one-pixel shift in the
/// glyph atlas changed about 17% of picks without the bonus and 12% with it.
pub const HOLD_BONUS: f32 = 0.08;

/// What [`choose`] picked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    /// The glyph id.
    pub glyph: u16,
    /// Its fit.
    pub fit: Fit,
    /// Whether the previous glyph was kept by the hold bonus.
    pub held: bool,
}

/// The shader's pick among `candidates`: the scores of [`best_match`] with two changes.
///
/// - **Hold.** When `prev` is a candidate and scores within [`HOLD_BONUS`] of the best, it
///   wins, so a cell whose picture drifts a little keeps its glyph.
/// - **Tied glyphs alternate.** The glyphs within [`TIE_EPS`] of the best, in ascending id
///   order, are the tied group, and `hash % group size` picks one. With the lowest-id rule of
///   [`best_match`], only one of several glyphs with the same shape would ever show. The
///   renderer's hash depends on the cell's place in the world and on the material, not on where
///   the camera is, so a pan changes nothing.
///
/// `candidates` must be sorted and unique (the shader reads the same list). Ids outside the
/// table are skipped. `None` when `z` is not finite or no candidate is in the table.
pub fn choose(
    table: &ShapeTable,
    z: &[f32; ZONES],
    candidates: &[u16],
    prev: Option<u16>,
    hash: u32,
) -> Option<Choice> {
    choose_with_hold(table, z, candidates, prev, hash, HOLD_BONUS)
}

/// [`choose`] with the hold bonus given. The shader sets the bonus per cell: a glyph that follows
/// the light is held harder than one that does not.
pub fn choose_with_hold(
    table: &ShapeTable,
    z: &[f32; ZONES],
    candidates: &[u16],
    prev: Option<u16>,
    hash: u32,
    hold: f32,
) -> Option<Choice> {
    if z.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let fits: Vec<Fit> = candidates
        .iter()
        .filter_map(|&id| {
            let (score, ink, bg) = fit(z, table.get(id)?);
            Some(Fit {
                glyph: id,
                score,
                ink,
                bg,
            })
        })
        .collect();
    let mut top = f32::MIN;
    for f in &fits {
        top = top.max(f.score);
    }
    if let Some(p) = prev
        && let Some(f) = fits.iter().find(|f| f.glyph == p)
        && f.score + hold >= top
    {
        return Some(Choice {
            glyph: p,
            fit: *f,
            held: true,
        });
    }
    let tied: Vec<&Fit> = fits.iter().filter(|f| f.score >= top - TIE_EPS).collect();
    let pick = tied.get(usize::try_from(hash).ok()? % tied.len().max(1))?;
    Some(Choice {
        glyph: pick.glyph,
        fit: **pick,
        held: false,
    })
}

/// Small made-up cases on both sides of [`TIE_EPS`] and [`FLAT_EPS`], each with the glyph that must
/// come back. Every score lies a tenth of a limit or more away from a boundary, which rounding
/// cannot cross.
pub mod parity {
    use super::{FLAT_EPS, Shape, ShapeTable, TIE_EPS, ZONES};

    /// One fixture: a table, a zone vector, the candidates and what must come back.
    #[derive(Debug, Clone)]
    pub struct Case {
        /// What the case pins.
        pub name: &'static str,
        /// The glyph table.
        pub table: ShapeTable,
        /// The zone vector of the cell.
        pub z: [f32; ZONES],
        /// The candidate glyph ids, in any order.
        pub candidates: Vec<u16>,
        /// The glyph that must come back.
        pub glyph: u16,
    }

    fn norm(v: [f32; ZONES]) -> [f32; ZONES] {
        let mean = v.iter().sum::<f32>() / 6.0;
        let c = v.map(|x| x - mean);
        let len = c.iter().map(|x| x * x).sum::<f32>().sqrt();
        c.map(|x| x / len)
    }

    /// The zone vector the chain fixtures use. Its centred part is orthogonal to the
    /// direction [`glyph_at`] turns towards.
    pub const Z: [f32; ZONES] = [0.8, 0.2, 0.2, 0.2, 0.2, 0.2];

    /// A glyph whose score against [`Z`] is about `cos^2(angle)`: its centred vector is `Z`'s
    /// turned by `angle` towards a direction orthogonal to it.
    pub fn glyph_at(angle: f32) -> Shape {
        let u = norm(Z);
        let v = norm([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
        let mut means = [0.0_f32; ZONES];
        for (m, (a, b)) in means.iter_mut().zip(u.iter().zip(&v)) {
            *m = 0.5 + 0.4 * (angle.cos() * a + angle.sin() * b);
        }
        Shape::from_means(means)
    }

    /// The angle whose squared cosine is `1 - gap`.
    fn angle_for_gap(gap: f32) -> f32 {
        gap.sqrt().asin()
    }

    fn chain_of(middle: f32, candidates: Vec<u16>, glyph: u16, name: &'static str) -> Case {
        Case {
            name,
            table: ShapeTable::from_shapes(vec![
                glyph_at(angle_for_gap(1.8 * TIE_EPS)),
                glyph_at(angle_for_gap(middle * TIE_EPS)),
                glyph_at(0.0),
            ]),
            z: Z,
            candidates,
            glyph,
        }
    }

    /// Three glyphs that score about 0.999982, 0.999991 and 1.0, which is 1.8, 0.9 and 0 times
    /// [`TIE_EPS`] below the best. The first is outside the cutoff and the second inside, so the
    /// lowest id within the cutoff is the second. A matcher that compares each candidate with the
    /// leader as it goes picks the third.
    pub fn chain() -> Case {
        chain_of(
            0.9,
            vec![0, 1, 2],
            1,
            "tie chain 1.8, 0.9 and 0 cutoffs from the best",
        )
    }

    /// The same three with the middle one just outside the cutoff (1.1): the best alone wins.
    pub fn chain_outside() -> Case {
        chain_of(
            1.1,
            vec![2, 1, 0],
            2,
            "tie chain 1.8, 1.1 and 0 cutoffs from the best",
        )
    }

    /// A zone vector `[d, 0, 0, 0, 0, 0]` whose variance is `factor * FLAT_EPS`.
    fn flat_edge_z(factor: f32) -> [f32; ZONES] {
        [(factor * FLAT_EPS * 1.2).sqrt(), 0.0, 0.0, 0.0, 0.0, 0.0]
    }

    fn bar_table() -> ShapeTable {
        ShapeTable::from_shapes(vec![
            Shape::from_means([0.0; 6]),
            Shape::from_means([0.0, 0.0, 0.0, 0.0, 1.0, 1.0]),
            Shape::from_means([1.0, 1.0, 0.0, 0.0, 0.0, 0.0]),
        ])
    }

    /// Variance at half the flat cutoff: flat, every glyph scores 1, the lowest id answers.
    pub fn flat_below() -> Case {
        Case {
            name: "variance 0.5 x FLAT_EPS is flat",
            table: bar_table(),
            z: flat_edge_z(0.5),
            candidates: vec![2, 1, 0],
            glyph: 0,
        }
    }

    /// Variance at twice the flat cutoff: the shape counts, the top bar explains it.
    pub fn flat_above() -> Case {
        Case {
            name: "variance 2 x FLAT_EPS is a shape",
            table: bar_table(),
            z: flat_edge_z(2.0),
            candidates: vec![2, 1, 0],
            glyph: 2,
        }
    }

    /// Every fixture.
    pub fn cases() -> Vec<Case> {
        vec![chain(), chain_outside(), flat_below(), flat_above()]
    }
}

/// The spread of a zone vector: its largest minus its smallest zone. The renderer fits a shape only
/// when this is large enough (see [`MIN_SPREAD`]).
pub fn spread(z: &[f32; ZONES]) -> f32 {
    let mut lo = f32::MAX;
    let mut hi = f32::MIN;
    for &v in z {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    hi - lo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_are_exact_area_averages() {
        // A 2 x 3 bitmap has one pixel per zone: the means are the pixels.
        let means = zone_means(2, 3, |x, y| [0, 255, 51, 0, 255, 255][(y * 2 + x) as usize]);
        assert_eq!(means, [0.0, 1.0, 0.2, 0.0, 1.0, 1.0]);
        // All inked: every zone is full whatever the size, including sizes that do not divide.
        for (w, h) in [(8, 8), (6, 12), (7, 5), (1, 1)] {
            for m in zone_means(w, h, |_, _| 255) {
                assert!((m - 1.0).abs() < 1e-6, "{w} x {h}: {m}");
            }
        }
        // 8 x 8, only the top row inked: rows are 8/3 pixels high, so row 0 of zones holds
        // (1 of 8/3) = 0.375 of ink, and the other zone rows none.
        let top = zone_means(8, 8, |_, y| if y == 0 { 255 } else { 0 });
        assert_eq!(top[0], 0.375);
        assert_eq!(top[1], 0.375);
        assert_eq!(&top[2..], &[0.0; 4]);
        // Pixel row 2 straddles zone rows 0 and 1: 2/3 of it is in row 0, 1/3 in row 1.
        let mid = zone_means(8, 8, |_, y| if y == 2 { 255 } else { 0 });
        assert!(
            (mid[0] - 0.25).abs() < 1e-6 && (mid[2] - 0.125).abs() < 1e-6,
            "{mid:?}"
        );
    }

    #[test]
    fn shape_rows_carry_variance_and_sum() {
        let s = Shape::from_means([1.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        assert_eq!(s.sum, 3.0);
        assert!((s.variance - 1.5).abs() < 1e-6);
        assert!(s.is_visible() && !s.is_flat());
        let blank = Shape::from_means([0.0; 6]);
        assert!(!blank.is_visible() && blank.is_flat());
        let block = Shape::from_means([1.0; 6]);
        assert!(block.is_visible() && block.is_flat());
    }

    fn toy_table() -> ShapeTable {
        ShapeTable::from_shapes(vec![
            Shape::from_means([0.0; 6]),                       // 0 blank
            Shape::from_means([1.0, 1.0, 0.0, 0.0, 0.0, 0.0]), // 1 top bar
            Shape::from_means([0.0, 0.0, 0.0, 0.0, 1.0, 1.0]), // 2 bottom bar
            Shape::from_means([1.0, 0.0, 1.0, 0.0, 1.0, 0.0]), // 3 left bar
            Shape::from_means([0.5, 0.0, 0.5, 0.0, 0.5, 0.0]), // 4 faint left bar (same shape as 3)
            Shape::from_means([0.0, 1.0, 0.0, 1.0, 0.0, 1.0]), // 5 right bar
        ])
    }

    #[test]
    fn the_matcher_picks_the_shape_and_the_tones() {
        let t = toy_table();
        let all: Vec<u16> = (0..6).collect();
        // A top-lit cell: background 0.2, ink 0.8.
        let z = [0.8, 0.8, 0.2, 0.2, 0.2, 0.2];
        let m = best_match(&t, &z, &all).expect("a match");
        assert_eq!(m.glyph, 1);
        assert!(m.score > MIN_SELF_SCORE);
        assert!(
            (m.ink - 0.8).abs() < 1e-5 && (m.bg - 0.2).abs() < 1e-5,
            "{m:?}"
        );
        // The dark top over a lit bottom is the negative of the top bar: no glyph explains it
        // with ink at least as bright as the background except the bottom bar.
        let z = [0.2, 0.2, 0.2, 0.2, 0.8, 0.8];
        assert_eq!(best_match(&t, &z, &all).expect("match").glyph, 2);
        let (score, _, _) = fit(&z, &t.shapes()[1]);
        assert_eq!(score, 0.0, "the negative scores 0");
    }

    #[test]
    fn ties_go_to_the_lowest_id_whatever_the_candidate_order() {
        let t = toy_table();
        let z = [1.0, 0.0, 1.0, 0.0, 1.0, 0.0];
        for order in [[3, 4], [4, 3]] {
            let m = best_match(&t, &z, &order).expect("match");
            assert_eq!(m.glyph, 3, "3 and 4 are the same shape: the lowest id wins");
        }
        // Duplicates in the list change nothing.
        assert_eq!(best_match(&t, &z, &[4, 4, 3, 3]).expect("match").glyph, 3);
        // The tie rule never beats a clearly better glyph: only 4 and 5 offered.
        assert_eq!(best_match(&t, &z, &[5, 4]).expect("match").glyph, 4);
    }

    #[test]
    fn flat_and_odd_inputs_have_defined_answers() {
        let t = toy_table();
        let all: Vec<u16> = (0..6).collect();
        // A flat cell needs no shape: the lowest candidate id.
        assert_eq!(best_match(&t, &[0.5; 6], &all).expect("flat").glyph, 0);
        assert_eq!(best_match(&t, &[0.5; 6], &[4, 2]).expect("flat").glyph, 2);
        // Not finite: no answer. No candidate in the table: no answer.
        assert!(best_match(&t, &[f32::NAN; 6], &all).is_none());
        assert!(best_match(&t, &[0.0, 1.0, 0.0, 1.0, 0.0, 0.0], &[99]).is_none());
        // Finite but absurd: the squares overflow, so a glyph that fits the cell scores NaN. When
        // every candidate does (a glyph that is blank or fits negatively scores 0 instead),
        // there is no answer.
        let absurd = [1.0e20, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!(best_match(&t, &absurd, &[1, 3, 4]).is_none());
        assert_eq!(
            best_match(&t, &absurd, &all).expect("blank scores 0").glyph,
            0
        );
        assert!(best_match(&t, &[0.0; 6], &[]).is_none());
        // A varying cell against a blank scores 0 and the tones are the mean.
        let z = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let (s, ink, bg) = fit(&z, &t.shapes()[0]);
        assert_eq!(s, 0.0);
        assert!((ink - 1.0 / 6.0).abs() < 1e-6 && ink == bg);
        assert!((spread(&z) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn atlas_layouts_are_checked() {
        let px = vec![0_u8; 16 * 8];
        let ok = AtlasView {
            pixels: &px,
            width: 16,
            height: 8,
            columns: 2,
            cell_w: 8,
            cell_h: 8,
            glyphs: 2,
        };
        assert_eq!(ShapeTable::from_atlas(&ok).expect("fits").len(), 2);
        for broken in [
            AtlasView { cell_w: 0, ..ok },
            AtlasView { cell_h: 0, ..ok },
            AtlasView { columns: 0, ..ok },
            AtlasView { width: 15, ..ok },
            AtlasView { glyphs: 3, ..ok },
            AtlasView { height: 9, ..ok },
            AtlasView {
                width: u32::MAX,
                ..ok
            },
        ] {
            assert!(ShapeTable::from_atlas(&broken).is_err(), "{broken:?}");
        }
    }

    #[test]
    fn the_float_layout_is_eight_per_glyph() {
        let t = toy_table();
        let f = t.to_floats();
        assert_eq!(f.len(), 6 * FLOATS_PER_GLYPH);
        assert_eq!(&f[8..14], &t.shapes()[1].means);
        assert_eq!(f[14], t.shapes()[1].variance);
        assert_eq!(f[15], t.shapes()[1].sum);
    }

    /// A wrong rule that compares each candidate with the leader as it goes. The fixtures must
    /// tell it apart from the real one.
    fn leader_rule(table: &ShapeTable, z: &[f32; ZONES], ids: &[u16]) -> Option<u16> {
        let mut best: Option<(u16, f32)> = None;
        for &id in ids {
            let (score, _, _) = fit(z, table.get(id)?);
            if best.is_none_or(|(_, b)| score > b + TIE_EPS) {
                best = Some((id, score));
            }
        }
        best.map(|(id, _)| id)
    }

    #[test]
    fn the_chain_fixture_has_the_scores_it_claims() {
        let case = parity::chain();
        let scores: Vec<f32> = case
            .table
            .shapes()
            .iter()
            .map(|s| fit(&case.z, s).0)
            .collect();
        for (got, gap) in scores.iter().zip([1.8_f32, 0.9, 0.0]) {
            let want = 1.0 - gap * TIE_EPS;
            assert!((got - want).abs() < 1.5e-6, "{scores:?}");
        }
    }

    #[test]
    fn the_best_then_lowest_rule_beats_the_leader_rule_on_a_chain() {
        let case = parity::chain();
        let ids = [0, 1, 2];
        assert_eq!(
            leader_rule(&case.table, &case.z, &ids),
            Some(2),
            "the leader rule skips the middle"
        );
        let got = best_match(&case.table, &case.z, &ids).expect("match");
        assert_eq!(got.glyph, 1, "lowest id within the cutoff of the best");
    }

    #[test]
    fn every_parity_fixture_resolves_as_written() {
        for case in parity::cases() {
            let got = best_match(&case.table, &case.z, &case.candidates).expect("match");
            assert_eq!(got.glyph, case.glyph, "{}", case.name);
        }
        // Order of the candidate list never matters.
        let case = parity::chain();
        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]] {
            assert_eq!(
                best_match(&case.table, &case.z, &order)
                    .expect("match")
                    .glyph,
                1
            );
        }
    }

    fn vertical_table() -> ShapeTable {
        // 0: left column inked, 1: the same shape (a copy), 2: right column inked, 3: all inked
        ShapeTable::from_shapes(vec![
            Shape::from_means([1.0, 0.0, 1.0, 0.0, 1.0, 0.0]),
            Shape::from_means([1.0, 0.0, 1.0, 0.0, 1.0, 0.0]),
            Shape::from_means([0.0, 1.0, 0.0, 1.0, 0.0, 1.0]),
            Shape::from_means([1.0; 6]),
        ])
    }

    #[test]
    fn choose_alternates_between_tied_glyphs_by_hash_and_never_picks_a_worse_one() {
        let table = vertical_table();
        let z = [0.9, 0.1, 0.9, 0.1, 0.9, 0.1];
        let cands = [0_u16, 1, 2, 3];
        let picks: Vec<u16> = (0..4)
            .map(|h| choose(&table, &z, &cands, None, h).expect("pick").glyph)
            .collect();
        assert_eq!(picks, vec![0, 1, 0, 1], "ids 0 and 1 tie, in id order");
        // best_match takes the lowest id whatever the hash is
        assert_eq!(best_match(&table, &z, &cands).expect("m").glyph, 0);
        // the same inputs give the same pick, whatever the camera: only the hash matters
        assert_eq!(
            choose(&table, &z, &cands, None, 7),
            choose(&table, &z, &cands, None, 7)
        );
    }

    #[test]
    fn choose_holds_the_previous_glyph_inside_the_bonus_and_drops_it_outside() {
        let table = vertical_table();
        let z = [0.9, 0.1, 0.9, 0.1, 0.9, 0.1];
        let cands = [0_u16, 1, 2, 3];
        // glyph 1 ties glyph 0, so holding it is the same as the best
        let held = choose(&table, &z, &cands, Some(1), 0).expect("pick");
        assert_eq!((held.glyph, held.held), (1, true));
        // glyph 2 is the mirror image and scores 0 (negative step): far outside the bonus
        let dropped = choose(&table, &z, &cands, Some(2), 0).expect("pick");
        assert_eq!((dropped.glyph, dropped.held), (0, false));
        assert!(
            choose(&table, &[f32::NAN; 6], &cands, None, 0).is_none(),
            "a non-finite zone vector has no answer"
        );
    }

    #[test]
    fn the_flat_fixtures_straddle_the_flat_cutoff() {
        let var = |z: &[f32; ZONES]| Shape::from_means(*z).variance;
        let (below, above) = (parity::flat_below(), parity::flat_above());
        assert!(var(&below.z) < FLAT_EPS / 1.5 && var(&above.z) > FLAT_EPS * 1.5);
        assert!(
            spread(&above.z) < MIN_SPREAD,
            "a patch this even is never fitted"
        );
    }
}
