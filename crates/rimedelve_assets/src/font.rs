// Canvas::line is adapted from font-rs and is licensed under Apache-2.0.
// Copyright 2015 Google Inc. All rights reserved.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     https://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! A small TrueType reader and an exact-coverage glyph rasteriser, for the world font.
//!
//! **What it reads.** A static TrueType file with `glyf` outlines (JetBrains Mono 2.304 is
//! one): the tables `head`, `maxp`, `hhea`, `hmtx`, `cmap` (formats 4 and 12), `loca` and
//! `glyf`, simple and composite glyphs. It never panics: a short file, an offset outside the
//! file or a loop of composite glyphs is an [`AssetError`]. It ignores hinting, kerning and
//! every OpenType layout table, on purpose: the world atlas is drawn unhinted, as in FreeType
//! with hinting disabled.
//!
//! **What it draws.** [`Font::rasterize`] fills the outline into one cell of 8-bit coverage
//! (0 empty, 255 inked). Coverage is the exact area of the pixel the outline covers, found
//! with a signed-area accumulation buffer (the method FreeType's smooth rasteriser and
//! `font-rs` use): each edge deposits the signed area it sweeps into the pixels it crosses,
//! and a running sum along the row gives each pixel's coverage. The fill rule is non-zero,
//! applied as `min(|sum|, 1)` per pixel, which is what FreeType does too; where two filled
//! contours overlap inside one pixel the two disagree only by rounding.
//!
//! **Determinism.** Everything is `f64` addition, subtraction, multiplication, division,
//! `sqrt`, `floor` and `ceil`, which IEEE 754 defines exactly, and Rust does not fuse or
//! reorder them. No `sin`, `cos`, `powf` or other library function is called, so the same
//! font and the same fit give the same bytes on every target. A test pins the atlas hash.
//!
//! The atlas baker and the renderer share this rasterizer. Regular with a vertical stretch
//! of 1200 thousandths is the default.
//!
//! **Bounds.** Each table is kept as a slice of its declared length and every read is checked
//! against that slice, so a damaged file cannot read outside the table it names. A `cmap`
//! subtable is cut to its declared length and checked before use.

use crate::error::{AssetError, AssetErrorKind, whole};

/// The most contours and points a glyph may have, and the deepest composite nesting. A real
/// font is far below them; they keep a hostile file from running long.
const MAX_POINTS: usize = 20_000;
const MAX_COMPONENTS: usize = 64;
const MAX_DEPTH: usize = 4;
/// Largest rasterised area, in pixels, of one glyph (a cell is at most a few hundred a side).
const MAX_AREA: f64 = 4_194_304.0;
/// Longest side, in pixels, of the buffer one glyph is drawn into. With the point cap it
/// bounds the work of a damaged outline: no edge crosses more than this many rows.
const MAX_SIDE: f64 = 4096.0;
/// How far a flattened curve may stray from the true quadratic, in pixels.
const FLATNESS: f64 = 0.01;

fn bad(why: impl Into<String>) -> AssetError {
    whole(AssetErrorKind::BadFont(why.into()))
}

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    let end = at.checked_add(N)?;
    <[u8; N]>::try_from(data.get(at..end)?).ok()
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    bytes::<2>(data, at).map(u16::from_be_bytes)
}

fn be16s(data: &[u8], at: usize) -> Option<i16> {
    bytes::<2>(data, at).map(i16::from_be_bytes)
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    bytes::<4>(data, at).map(u32::from_be_bytes)
}

/// A point of an outline, in font units or (after [`Font::rasterize`] maps them) pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pt {
    x: f64,
    y: f64,
    on: bool,
}

/// How a glyph is placed in its cell (see [`Font::rasterize`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Pixels per font unit across.
    pub scale_x: f64,
    /// Pixels per font unit up. Larger than `scale_x` stretches the glyph vertically.
    pub scale_y: f64,
    /// The pixel row (counted from the top of the cell) of the baseline.
    pub baseline: f64,
}

/// A parsed font. It borrows the file's bytes. Every table is kept as a slice of exactly its
/// declared length, so no read can leave the table it belongs to.
#[derive(Debug, Clone)]
pub struct Font<'a> {
    units_per_em: u16,
    ascender: i16,
    descender: i16,
    num_glyphs: u16,
    num_h_metrics: u16,
    long_loca: bool,
    hmtx: &'a [u8],
    loca: &'a [u8],
    glyf: &'a [u8],
    /// The chosen `cmap` subtable, cut to its declared length and validated by `pick_cmap`.
    cmap: &'a [u8],
    cmap_format: u16,
}

impl<'a> Font<'a> {
    /// Reads the tables the baker needs. Fails on anything that is not a static TrueType
    /// outline font with a Unicode `cmap` of format 4 or 12.
    pub fn parse(data: &'a [u8]) -> Result<Font<'a>, AssetError> {
        let magic = bytes::<4>(data, 0).ok_or_else(|| bad("shorter than a header"))?;
        if magic != [0, 1, 0, 0] && &magic != b"true" {
            return Err(bad("not a TrueType outline font (sfnt version)"));
        }
        let count = usize::from(be16(data, 4).ok_or_else(|| bad("no table directory"))?);
        let table = |tag: &[u8; 4]| -> Result<&'a [u8], AssetError> {
            let name = String::from_utf8_lossy(tag).into_owned();
            for i in 0..count {
                let rec = 12 + i * 16;
                if bytes::<4>(data, rec).as_ref() == Some(tag) {
                    let offset = be32(data, rec + 8).map(|v| v as usize);
                    let length = be32(data, rec + 12).map(|v| v as usize);
                    return match (offset, length) {
                        (Some(o), Some(l)) => o
                            .checked_add(l)
                            .and_then(|end| data.get(o..end))
                            .ok_or_else(|| bad(format!("table {name} lies outside the file"))),
                        _ => Err(bad(format!("table {name} has a cut-off record"))),
                    };
                }
            }
            Err(bad(format!("table {name} is missing")))
        };
        let head = table(b"head")?;
        let maxp = table(b"maxp")?;
        let hhea = table(b"hhea")?;
        let hmtx = table(b"hmtx")?;
        let loca = table(b"loca")?;
        let glyf = table(b"glyf")?;
        let cmap = table(b"cmap")?;
        let cut = |what: &str| bad(format!("{what} is cut off"));
        let units_per_em = be16(head, 18).ok_or_else(|| cut("head"))?;
        if units_per_em == 0 {
            return Err(bad("units per em is zero"));
        }
        let long_loca = match be16s(head, 50) {
            Some(0) => false,
            Some(1) => true,
            _ => return Err(bad("unknown loca format")),
        };
        let num_glyphs = be16(maxp, 4).ok_or_else(|| cut("maxp"))?;
        let ascender = be16s(hhea, 4).ok_or_else(|| cut("hhea"))?;
        let descender = be16s(hhea, 6).ok_or_else(|| cut("hhea"))?;
        let num_h_metrics = be16(hhea, 34).ok_or_else(|| cut("hhea"))?;
        let entry = if long_loca { 4 } else { 2 };
        if loca.len() < (usize::from(num_glyphs) + 1) * entry {
            return Err(bad("loca is shorter than the glyph count"));
        }
        // Each long metric is 4 bytes (advance, left side bearing); the advances are all
        // this reader uses, so the table must hold at least that many metrics, and no more
        // than one per glyph may be declared.
        if num_h_metrics > num_glyphs || hmtx.len() < 4 * usize::from(num_h_metrics) {
            return Err(bad("hmtx is shorter than the metric count says"));
        }
        let (cmap, cmap_format) = pick_cmap(cmap)?;
        Ok(Font {
            units_per_em,
            ascender,
            descender,
            num_glyphs,
            num_h_metrics,
            long_loca,
            hmtx,
            loca,
            glyf,
            cmap,
            cmap_format,
        })
    }

    /// Font units per em.
    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    /// The `hhea` ascender, in font units (above the baseline, positive).
    pub fn ascender(&self) -> i16 {
        self.ascender
    }

    /// The `hhea` descender, in font units (below the baseline, negative).
    pub fn descender(&self) -> i16 {
        self.descender
    }

    /// Glyphs in the file.
    pub fn glyph_count(&self) -> u16 {
        self.num_glyphs
    }

    /// The glyph index of `c`, if the font maps it.
    pub fn glyph_index(&self, c: char) -> Option<u16> {
        let code = u32::from(c);
        let d = self.cmap;
        let found = match self.cmap_format {
            4 => {
                let seg_x2 = usize::from(be16(d, 6)?);
                let ends = 14;
                let starts = ends + seg_x2 + 2;
                let deltas = starts + seg_x2;
                let ranges = deltas + seg_x2;
                let code16 = u16::try_from(code).ok()?;
                (0..seg_x2 / 2).find_map(|i| {
                    let end = be16(d, ends + 2 * i)?;
                    if code16 > end {
                        return None;
                    }
                    let start = be16(d, starts + 2 * i)?;
                    if code16 < start {
                        return Some(0);
                    }
                    let delta = be16(d, deltas + 2 * i)?;
                    let range = be16(d, ranges + 2 * i)?;
                    if range == 0 {
                        Some(code16.wrapping_add(delta))
                    } else {
                        let at =
                            ranges + 2 * i + usize::from(range) + 2 * usize::from(code16 - start);
                        match be16(d, at)? {
                            0 => Some(0),
                            g => Some(g.wrapping_add(delta)),
                        }
                    }
                })?
            }
            12 => {
                // `pick_cmap` has checked that the groups fit the subtable and that no group
                // runs past u32; the sums here are checked anyway.
                let groups = be32(d, 12)? as usize;
                (0..groups).find_map(|i| {
                    let rec = 16 + 12 * i;
                    let (start, end, first) = (be32(d, rec)?, be32(d, rec + 4)?, be32(d, rec + 8)?);
                    (start..=end).contains(&code).then(|| {
                        first
                            .checked_add(code - start)
                            .and_then(|g| u16::try_from(g).ok())
                            .unwrap_or(0)
                    })
                })?
            }
            _ => return None,
        };
        (found != 0 && found < self.num_glyphs).then_some(found)
    }

    /// The advance width of glyph `gid`, in font units.
    pub fn advance(&self, gid: u16) -> Option<u16> {
        if gid >= self.num_glyphs || self.num_h_metrics == 0 {
            return None;
        }
        let last = self.num_h_metrics - 1;
        be16(self.hmtx, 4 * usize::from(gid.min(last)))
    }

    fn loca_entry(&self, i: usize) -> Option<usize> {
        if self.long_loca {
            be32(self.loca, 4 * i).map(|v| v as usize)
        } else {
            be16(self.loca, 2 * i).map(|v| 2 * usize::from(v))
        }
    }

    /// The bytes of glyph `gid`'s `glyf` record; empty for a blank glyph.
    fn glyph_data(&self, gid: u16) -> Result<&'a [u8], AssetError> {
        let i = usize::from(gid);
        let (Some(a), Some(b)) = (self.loca_entry(i), self.loca_entry(i + 1)) else {
            return Err(bad(format!("loca is cut off at glyph {gid}")));
        };
        if b < a {
            return Err(bad(format!("glyph {gid} has a negative length")));
        }
        self.glyf
            .get(a..b)
            .ok_or_else(|| bad(format!("glyph {gid} lies outside glyf")))
    }

    /// The contours of glyph `gid` in font units, composites resolved.
    fn outline(
        &self,
        gid: u16,
        depth: usize,
        budget: &mut usize,
    ) -> Result<Vec<Vec<Pt>>, AssetError> {
        if depth > MAX_DEPTH {
            return Err(bad("composite glyphs nest too deep"));
        }
        let g = self.glyph_data(gid)?;
        if g.is_empty() {
            return Ok(Vec::new());
        }
        let cut = || bad(format!("glyph {gid} is cut off"));
        let contours = be16s(g, 0).ok_or_else(cut)?;
        if contours >= 0 {
            return simple_outline(g, usize::try_from(contours).unwrap_or(0)).ok_or_else(cut);
        }
        // Composite: components follow the 10-byte header.
        let mut out = Vec::new();
        let mut at = 10;
        loop {
            *budget = budget
                .checked_sub(1)
                .ok_or_else(|| bad("too many components"))?;
            let flags = be16(g, at).ok_or_else(cut)?;
            let child = be16(g, at + 2).ok_or_else(cut)?;
            at += 4;
            let (dx, dy) = if flags & 0x0001 != 0 {
                let v = (
                    be16s(g, at).ok_or_else(cut)?,
                    be16s(g, at + 2).ok_or_else(cut)?,
                );
                at += 4;
                v
            } else {
                let v = bytes::<2>(g, at).ok_or_else(cut)?;
                at += 2;
                (i16::from(v[0] as i8), i16::from(v[1] as i8))
            };
            if flags & 0x0002 == 0 {
                return Err(bad(format!(
                    "glyph {gid}: a component placed by matching points is not supported"
                )));
            }
            let f2dot14 = |at: usize| be16s(g, at).map(|v| f64::from(v) / 16_384.0);
            let (mut a, mut b, mut c, mut d) = (1.0, 0.0, 0.0, 1.0);
            if flags & 0x0008 != 0 {
                a = f2dot14(at).ok_or_else(cut)?;
                d = a;
                at += 2;
            } else if flags & 0x0040 != 0 {
                a = f2dot14(at).ok_or_else(cut)?;
                d = f2dot14(at + 2).ok_or_else(cut)?;
                at += 4;
            } else if flags & 0x0080 != 0 {
                a = f2dot14(at).ok_or_else(cut)?;
                b = f2dot14(at + 2).ok_or_else(cut)?;
                c = f2dot14(at + 4).ok_or_else(cut)?;
                d = f2dot14(at + 6).ok_or_else(cut)?;
                at += 8;
            }
            for mut contour in self.outline(child, depth + 1, budget)? {
                for p in &mut contour {
                    let (x, y) = (p.x, p.y);
                    p.x = a * x + c * y + f64::from(dx);
                    p.y = b * x + d * y + f64::from(dy);
                }
                out.push(contour);
            }
            if flags & 0x0020 == 0 {
                break;
            }
        }
        Ok(out)
    }

    /// Draws glyph `gid` into a `cell_w x cell_h` cell of 8-bit coverage (row by row, 255
    /// fully inked) and clips it to the cell. A blank glyph gives an empty cell.
    pub fn rasterize(
        &self,
        gid: u16,
        place: Placement,
        cell_w: u32,
        cell_h: u32,
    ) -> Result<Vec<u8>, AssetError> {
        let (w, h) = (cell_w as usize, cell_h as usize);
        let mut cell = vec![0_u8; w * h];
        let mut budget = MAX_COMPONENTS;
        let mut contours = self.outline(gid, 0, &mut budget)?;
        if contours.iter().map(Vec::len).sum::<usize>() > MAX_POINTS {
            return Err(bad(format!("glyph {gid} has too many points")));
        }
        for p in contours.iter_mut().flatten() {
            let (x, y) = (p.x, p.y);
            p.x = x * place.scale_x;
            p.y = place.baseline - y * place.scale_y;
        }
        // The buffer covers the cell and everything the outline reaches past it, so edges left
        // of or above the cell still deposit their cover into the pixels the cell shows.
        let (mut x0, mut y0, mut x1, mut y1) = (0.0_f64, 0.0_f64, cell_w as f64, cell_h as f64);
        let mut any = false;
        for p in contours.iter().flatten() {
            if !(p.x.is_finite() && p.y.is_finite()) {
                return Err(bad("an outline point is not finite"));
            }
            any = true;
            x0 = x0.min(p.x.floor());
            y0 = y0.min(p.y.floor());
            x1 = x1.max(p.x.ceil());
            y1 = y1.max(p.y.ceil());
        }
        if !any {
            return Ok(cell);
        }
        let (bw, bh) = (x1 - x0 + 2.0, y1 - y0 + 1.0);
        if bw * bh > MAX_AREA || bw > MAX_SIDE || bh > MAX_SIDE {
            return Err(bad("the glyph is too large to draw"));
        }
        let (bw, bh) = (bw as usize, bh as usize);
        let mut canvas = Canvas {
            w: bw,
            h: bh,
            acc: vec![0.0; bw * bh],
        };
        for contour in &contours {
            flatten(contour, &mut |p, q| {
                canvas.line((p.0 - x0, p.1 - y0), (q.0 - x0, q.1 - y0));
            });
        }
        let (ox, oy) = ((-x0) as usize, (-y0) as usize);
        for row in 0..h {
            let mut sum = 0.0_f64;
            let base = (row + oy) * bw;
            // Running sum from the buffer's left edge to the cell's left edge, then across.
            for col in 0..ox {
                sum += canvas.acc.get(base + col).copied().unwrap_or(0.0);
            }
            for col in 0..w {
                sum += canvas.acc.get(base + ox + col).copied().unwrap_or(0.0);
                let coverage = sum.abs().min(1.0);
                if let Some(px) = cell.get_mut(row * w + col) {
                    *px = (coverage * 255.0 + 0.5) as u8;
                }
            }
        }
        Ok(cell)
    }
}

/// The preferred Unicode subtable: format 12 of (3, 10) or (0, 4 to 6), else format 4 of
/// (3, 1) or (0, any).
fn pick_cmap(cmap: &[u8]) -> Result<(&[u8], u16), AssetError> {
    let count = usize::from(be16(cmap, 2).ok_or_else(|| bad("cmap is cut off"))?);
    let mut best: Option<(u8, &[u8], u16)> = None;
    for i in 0..count {
        let rec = 4 + 8 * i;
        let (Some(platform), Some(encoding), Some(offset)) =
            (be16(cmap, rec), be16(cmap, rec + 2), be32(cmap, rec + 4))
        else {
            return Err(bad("cmap is cut off"));
        };
        // A record that points outside the table is not one this reader would use.
        let Some(sub) = cmap.get(offset as usize..) else {
            continue;
        };
        let Some(format) = be16(sub, 0) else {
            continue;
        };
        let rank = match (platform, encoding, format) {
            (3, 10, 12) | (0, 4..=6, 12) => 4,
            (3, 1, 4) | (0, _, 4) => 3,
            _ => continue,
        };
        if best.is_none_or(|(r, _, _)| rank > r) {
            best = Some((rank, checked_subtable(sub, format)?, format));
        }
    }
    best.map(|(_, sub, format)| (sub, format))
        .ok_or_else(|| bad("no Unicode cmap of format 4 or 12"))
}

/// Cuts a format 4 or 12 subtable to its declared length and checks what the lookups will
/// read: that the arrays fit that length and that no format 12 group overflows.
fn checked_subtable(sub: &[u8], format: u16) -> Result<&[u8], AssetError> {
    let cut = || bad(format!("a format {format} cmap subtable is cut off"));
    match format {
        4 => {
            let length = usize::from(be16(sub, 2).ok_or_else(cut)?);
            let sub = sub.get(..length).ok_or_else(cut)?;
            let seg_x2 = usize::from(be16(sub, 6).ok_or_else(cut)?);
            // Header 14 bytes, then four arrays of seg_x2 bytes and the 2-byte pad.
            if seg_x2 % 2 != 0 || length < 16 + 4 * seg_x2 {
                return Err(bad("a format 4 cmap subtable is shorter than its segments"));
            }
            Ok(sub)
        }
        12 => {
            let length = be32(sub, 4).ok_or_else(cut)? as usize;
            let sub = sub.get(..length).ok_or_else(cut)?;
            let groups = be32(sub, 12).ok_or_else(cut)? as usize;
            let need = groups
                .checked_mul(12)
                .and_then(|n| n.checked_add(16))
                .ok_or_else(|| bad("a format 12 cmap subtable declares too many groups"))?;
            if length < need {
                return Err(bad("a format 12 cmap subtable is shorter than its groups"));
            }
            for i in 0..groups {
                let rec = 16 + 12 * i;
                let (Some(start), Some(end), Some(first)) =
                    (be32(sub, rec), be32(sub, rec + 4), be32(sub, rec + 8))
                else {
                    return Err(cut());
                };
                // A group must not run backwards, and its last glyph id must not pass u32.
                if end < start || first.checked_add(end - start).is_none() {
                    return Err(bad("a format 12 cmap group is invalid"));
                }
            }
            Ok(sub)
        }
        _ => Err(cut()),
    }
}

/// A simple glyph's contours (the header is 10 bytes, then the end points).
fn simple_outline(g: &[u8], contours: usize) -> Option<Vec<Vec<Pt>>> {
    let mut ends = Vec::with_capacity(contours);
    for i in 0..contours {
        ends.push(usize::from(be16(g, 10 + 2 * i)?));
    }
    let count = ends.last().map_or(0, |&e| e + 1);
    if count > MAX_POINTS || ends.windows(2).any(|w| w[1] < w[0]) {
        return None;
    }
    let instructions = usize::from(be16(g, 10 + 2 * contours)?);
    let mut at = 12 + 2 * contours + instructions;
    let mut flags = Vec::with_capacity(count);
    while flags.len() < count {
        let f = *g.get(at)?;
        at += 1;
        flags.push(f);
        if f & 0x08 != 0 {
            let repeat = usize::from(*g.get(at)?);
            at += 1;
            for _ in 0..repeat {
                if flags.len() < count {
                    flags.push(f);
                }
            }
        }
    }
    let mut read_axis = |short: u8, same: u8| -> Option<Vec<f64>> {
        let mut values = Vec::with_capacity(count);
        let mut v = 0_i32;
        for &f in &flags {
            if f & short != 0 {
                let d = i32::from(*g.get(at)?);
                at += 1;
                v += if f & same != 0 { d } else { -d };
            } else if f & same == 0 {
                v += i32::from(be16s(g, at)?);
                at += 2;
            }
            values.push(f64::from(v));
        }
        Some(values)
    };
    let xs = read_axis(0x02, 0x10)?;
    let ys = read_axis(0x04, 0x20)?;
    let mut out = Vec::with_capacity(contours);
    let mut first = 0;
    for &end in &ends {
        let contour = (first..=end)
            .map(|i| {
                Some(Pt {
                    x: *xs.get(i)?,
                    y: *ys.get(i)?,
                    on: flags.get(i)? & 0x01 != 0,
                })
            })
            .collect::<Option<Vec<Pt>>>()?;
        out.push(contour);
        first = end + 1;
    }
    Some(out)
}

/// Emits the straight pieces of a closed contour of on and off-curve points (TrueType
/// quadratics), flattened to within [`FLATNESS`] pixels.
fn flatten(contour: &[Pt], emit: &mut impl FnMut((f64, f64), (f64, f64))) {
    let n = contour.len();
    if n < 2 {
        return;
    }
    // Two off-curve points in a row imply an on-curve point at their midpoint.
    let mut ring: Vec<Pt> = Vec::with_capacity(n * 2);
    for (i, p) in contour.iter().enumerate() {
        ring.push(*p);
        let next = contour[(i + 1) % n];
        if !p.on && !next.on {
            ring.push(Pt {
                x: (p.x + next.x) / 2.0,
                y: (p.y + next.y) / 2.0,
                on: true,
            });
        }
    }
    let Some(first_on) = ring.iter().position(|p| p.on) else {
        return;
    };
    ring.rotate_left(first_on);
    let m = ring.len();
    let mut cur = ring[0];
    let mut i = 1;
    while i <= m {
        let p = ring[i % m];
        if p.on {
            emit((cur.x, cur.y), (p.x, p.y));
            cur = p;
            i += 1;
        } else {
            let end = ring[(i + 1) % m];
            quad(cur, p, end, emit);
            cur = end;
            i += 2;
        }
    }
}

fn quad(p0: Pt, p1: Pt, p2: Pt, emit: &mut impl FnMut((f64, f64), (f64, f64))) {
    let (ddx, ddy) = (p0.x - 2.0 * p1.x + p2.x, p0.y - 2.0 * p1.y + p2.y);
    let dev = (ddx * ddx + ddy * ddy).sqrt();
    // The chord of a quadratic split into n pieces strays at most dev / (4 n^2) from it.
    let pieces = (dev / (4.0 * FLATNESS)).sqrt().ceil().clamp(1.0, 64.0) as u32;
    let mut prev = (p0.x, p0.y);
    for k in 1..=pieces {
        let t = f64::from(k) / f64::from(pieces);
        let s = 1.0 - t;
        let at = (
            s * s * p0.x + 2.0 * s * t * p1.x + t * t * p2.x,
            s * s * p0.y + 2.0 * s * t * p1.y + t * t * p2.y,
        );
        emit(prev, at);
        prev = at;
    }
}

/// The signed-area accumulation buffer.
struct Canvas {
    w: usize,
    h: usize,
    acc: Vec<f64>,
}

impl Canvas {
    fn add(&mut self, x: usize, y: usize, v: f64) {
        if x < self.w
            && y < self.h
            && let Some(slot) = self.acc.get_mut(y * self.w + x)
        {
            *slot += v;
        }
    }

    /// Deposits the signed area an edge from `p0` to `p1` sweeps to its right, row by row.
    ///
    /// Adapted from `font-rs`'s `Raster::draw_line` (Apache-2.0). This version uses
    /// f64 coordinate tuples, explicit vertical clipping and checked per-row writes
    /// instead of directly indexing a padded f32 buffer.
    fn line(&mut self, p0: (f64, f64), p1: (f64, f64)) {
        if p0.1 == p1.1 {
            return;
        }
        let (dir, a, b) = if p0.1 < p1.1 {
            (1.0, p0, p1)
        } else {
            (-1.0, p1, p0)
        };
        let dxdy = (b.0 - a.0) / (b.1 - a.1);
        let mut x = a.0;
        let first = a.1.max(0.0).floor() as usize;
        if a.1 < 0.0 {
            x -= a.1 * dxdy;
        }
        let last = (b.1.ceil().max(0.0) as usize).min(self.h);
        for y in first..last {
            let top = (y as f64).max(a.1);
            let bottom = ((y + 1) as f64).min(b.1);
            let dy = bottom - top;
            let x_next = x + dxdy * dy;
            let d = dy * dir;
            let (lo, hi) = if x < x_next { (x, x_next) } else { (x_next, x) };
            let lo_floor = lo.floor();
            let lo_i = lo_floor as usize;
            let hi_ceil = hi.ceil();
            let hi_i = hi_ceil as usize;
            if hi_i <= lo_i + 1 {
                let mid = 0.5 * (x + x_next) - lo_floor;
                self.add(lo_i, y, d - d * mid);
                self.add(lo_i + 1, y, d * mid);
            } else {
                let s = 1.0 / (hi - lo);
                let lo_frac = lo - lo_floor;
                let a0 = 0.5 * s * (1.0 - lo_frac) * (1.0 - lo_frac);
                let hi_frac = hi - hi_ceil + 1.0;
                let am = 0.5 * s * hi_frac * hi_frac;
                self.add(lo_i, y, d * a0);
                if hi_i == lo_i + 2 {
                    self.add(lo_i + 1, y, d * (1.0 - a0 - am));
                } else {
                    let a1 = s * (1.5 - lo_frac);
                    self.add(lo_i + 1, y, d * (a1 - a0));
                    for xi in lo_i + 2..hi_i - 1 {
                        self.add(xi, y, d * s);
                    }
                    let a2 = a1 + (hi_i - lo_i - 3) as f64 * s;
                    self.add(hi_i - 1, y, d * (1.0 - a2 - am));
                }
                self.add(hi_i, y, d * am);
            }
            x = x_next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-glyph square font built by hand: unit 1000, a 400 x 400 box at (100, 100).
    /// It exercises the table reader, a format 4 cmap and a short loca.
    fn square_font() -> Vec<u8> {
        font_with(false)
    }

    /// The same font with a format 12 `cmap` (platform 3, encoding 10) and a third glyph that
    /// is a composite: glyph 1 moved 200 units right. `A` is glyph 1 and `B` glyph 2.
    fn composite_font() -> Vec<u8> {
        font_with(true)
    }

    fn font_with(format12: bool) -> Vec<u8> {
        fn push16(v: &mut Vec<u8>, x: u16) {
            v.extend_from_slice(&x.to_be_bytes());
        }
        fn push32(v: &mut Vec<u8>, x: u32) {
            v.extend_from_slice(&x.to_be_bytes());
        }
        // glyph 1: a 4-point square, all on-curve.
        let mut glyph = Vec::new();
        push16(&mut glyph, 1); // contours
        for v in [100_u16, 100, 500, 500] {
            push16(&mut glyph, v);
        } // bbox
        push16(&mut glyph, 3); // end point
        push16(&mut glyph, 0); // instructions
        glyph.extend_from_slice(&[0x01; 4]); // flags: on curve, long coordinates
        for dx in [100_i16, 0, 400, 0] {
            glyph.extend_from_slice(&dx.to_be_bytes());
        }
        for dy in [100_i16, 400, 0, -400] {
            glyph.extend_from_slice(&dy.to_be_bytes());
        }
        while glyph.len() % 2 == 1 {
            glyph.push(0);
        }
        // glyph 2 (format 12 font only): a composite of glyph 1 shifted by (200, 0), the
        // offset given as two 16-bit words (flags 0x0003: words, x and y values).
        let mut composite = Vec::new();
        if format12 {
            push16(&mut composite, 0xFFFF); // contours: -1
            for v in [300_u16, 100, 700, 500] {
                push16(&mut composite, v);
            }
            push16(&mut composite, 0x0003);
            push16(&mut composite, 1);
            push16(&mut composite, 200);
            push16(&mut composite, 0);
        }
        let glyphs = if format12 { 3_u16 } else { 2 };
        let mut head = vec![0; 54];
        head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
        let mut maxp = vec![0; 6];
        maxp[4..6].copy_from_slice(&glyphs.to_be_bytes());
        let mut hhea = vec![0; 36];
        hhea[4..6].copy_from_slice(&800_i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200_i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&glyphs.to_be_bytes());
        let mut hmtx = Vec::new();
        for _ in 0..glyphs {
            push16(&mut hmtx, 600);
            push16(&mut hmtx, 0);
        }
        let mut loca = Vec::new();
        let first_end = (glyph.len() / 2) as u16;
        for off in [0_u16, 0, first_end] {
            push16(&mut loca, off);
        }
        if format12 {
            push16(&mut loca, first_end + (composite.len() / 2) as u16);
        }
        glyph.extend_from_slice(&composite);
        let mut cmap = Vec::new();
        if format12 {
            // One (3, 10) format 12 subtable with one group: 'A'..='B' to glyphs 1..=2.
            for v in [0_u16, 1, 3, 10] {
                push16(&mut cmap, v);
            }
            push32(&mut cmap, 12);
            push16(&mut cmap, 12);
            push16(&mut cmap, 0);
            push32(&mut cmap, 16 + 12); // length
            push32(&mut cmap, 0); // language
            push32(&mut cmap, 1); // groups
            push32(&mut cmap, 65);
            push32(&mut cmap, 66);
            push32(&mut cmap, 1);
        } else {
            // One (3, 1) format 4 subtable mapping 'A' (65) to glyph 1.
            let mut sub = Vec::new();
            for v in [4_u16, 32, 0, 4, 4, 1, 0] {
                push16(&mut sub, v);
            }
            for v in [
                65_u16,
                0xFFFF,
                0,
                65,
                0xFFFF,
                (1_u16).wrapping_sub(65),
                1,
                0,
                0,
            ] {
                push16(&mut sub, v);
            }
            for v in [0_u16, 1, 3, 1] {
                push16(&mut cmap, v);
            }
            push32(&mut cmap, 12);
            cmap.extend_from_slice(&sub);
        }
        let tables: [(&[u8; 4], Vec<u8>); 7] = [
            (b"cmap", cmap),
            (b"glyf", glyph),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
        ];
        let mut out = vec![0, 1, 0, 0];
        push16(&mut out, tables.len() as u16);
        out.extend_from_slice(&[0; 6]);
        let mut offset = 12 + 16 * tables.len();
        for (tag, body) in &tables {
            out.extend_from_slice(*tag);
            push32(&mut out, 0);
            push32(&mut out, offset as u32);
            push32(&mut out, body.len() as u32);
            offset += body.len();
        }
        for (_, body) in &tables {
            out.extend_from_slice(body);
        }
        out
    }

    #[test]
    fn a_hand_built_font_reads_and_draws_an_exact_square() {
        let data = square_font();
        let font = Font::parse(&data).expect("parses");
        assert_eq!(font.units_per_em(), 1000);
        assert_eq!((font.ascender(), font.descender()), (800, -200));
        assert_eq!(font.glyph_index('A'), Some(1));
        assert_eq!(font.glyph_index('B'), None);
        assert_eq!(font.advance(1), Some(600));
        // 1 pixel per 100 units: the square covers x 1..5, y 1..5 above a baseline at row 8,
        // so rows 3..7 (8 - 5 to 8 - 1), columns 1..5, every pixel exactly full.
        let place = Placement {
            scale_x: 0.01,
            scale_y: 0.01,
            baseline: 8.0,
        };
        let cell = font.rasterize(1, place, 6, 10).expect("draws");
        for y in 0..10 {
            for x in 0..6 {
                let inside = (3..7).contains(&y) && (1..5).contains(&x);
                assert_eq!(cell[y * 6 + x], if inside { 255 } else { 0 }, "({x}, {y})");
            }
        }
        // Half a pixel to the right: the edge columns are half covered.
        let shifted = font
            .rasterize(
                1,
                Placement {
                    scale_x: 0.005,
                    ..place
                },
                6,
                10,
            )
            .expect("draws");
        // x 100..500 at 0.005 px per unit is 0.5..2.5 px: columns 0 and 2 half, column 1 full.
        assert_eq!(&shifted[4 * 6..4 * 6 + 4], &[128, 255, 128, 0]);
        assert_eq!(font.rasterize(0, place, 6, 10).expect("blank"), vec![0; 60]);
    }

    #[test]
    fn a_square_cut_by_the_cell_keeps_the_part_inside() {
        let data = square_font();
        let font = Font::parse(&data).expect("parses");
        // The outline reaches above the cell and past its right side.
        let place = Placement {
            scale_x: 0.02,
            scale_y: 0.02,
            baseline: 6.0,
        };
        let cell = font.rasterize(1, place, 4, 4).expect("draws");
        // x 2..10 and y -4..4 (rows 6 - 10 to 6 - 2): columns 2 and 3 of every row are full.
        for y in 0..4 {
            assert_eq!(&cell[y * 4..y * 4 + 4], &[0, 0, 255, 255], "row {y}");
        }
    }

    #[test]
    fn a_damaged_font_is_an_error_never_a_panic() {
        let data = square_font();
        assert!(Font::parse(&[]).is_err());
        assert!(Font::parse(&data[..40]).is_err());
        for end in 0..data.len() {
            // Any prefix: either an error, or a font that draws without panicking.
            if let Ok(font) = Font::parse(&data[..end]) {
                let place = Placement {
                    scale_x: 0.01,
                    scale_y: 0.01,
                    baseline: 8.0,
                };
                let _ = font.rasterize(1, place, 6, 10);
                let _ = font.glyph_index('A');
            }
        }
        let mut junk = data.clone();
        for i in (0..junk.len()).step_by(7) {
            junk[i] ^= 0x5a;
            if let Ok(font) = Font::parse(&junk) {
                let place = Placement {
                    scale_x: 0.01,
                    scale_y: 0.01,
                    baseline: 8.0,
                };
                let _ = font.rasterize(1, place, 6, 10);
                let _ = font.glyph_index('A');
            }
        }
    }

    /// The (offset, length) of table `tag` in a font built here.
    fn table_range(font: &[u8], tag: &[u8; 4]) -> (usize, usize) {
        let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
        for i in 0..count {
            let rec = 12 + 16 * i;
            if &font[rec..rec + 4] == tag {
                let at = |o: usize| {
                    u32::from_be_bytes([
                        font[rec + o],
                        font[rec + o + 1],
                        font[rec + o + 2],
                        font[rec + o + 3],
                    ]) as usize
                };
                return (at(8), at(12));
            }
        }
        panic!("no table {tag:?}");
    }

    #[test]
    fn a_format_12_cmap_and_a_composite_glyph_read_and_draw() {
        let data = composite_font();
        let font = Font::parse(&data).expect("parses");
        assert_eq!(font.glyph_index('A'), Some(1));
        assert_eq!(font.glyph_index('B'), Some(2));
        assert_eq!(font.glyph_index('C'), None);
        let place = Placement {
            scale_x: 0.01,
            scale_y: 0.01,
            baseline: 8.0,
        };
        // Glyph 1 covers columns 1..5; the composite is the same square 200 units (2 px)
        // to the right, columns 3..7.
        let square = font.rasterize(1, place, 8, 10).expect("draws");
        let moved = font
            .rasterize(2, place, 8, 10)
            .expect("draws the composite");
        for y in 0..10 {
            for x in 0..8 {
                let inside = (3..7).contains(&y);
                assert_eq!(
                    square[y * 8 + x],
                    if inside && (1..5).contains(&x) {
                        255
                    } else {
                        0
                    }
                );
                assert_eq!(
                    moved[y * 8 + x],
                    if inside && (3..7).contains(&x) {
                        255
                    } else {
                        0
                    }
                );
            }
        }
    }

    #[test]
    fn a_format_12_group_that_overflows_or_runs_backwards_is_an_error() {
        let data = composite_font();
        let (cmap, _) = table_range(&data, b"cmap");
        // The subtable starts 12 bytes into the table; its group is at +16 (start, end, first).
        let group = cmap + 12 + 16;
        let patch = |start: u32, end: u32, first: u32| {
            let mut d = data.clone();
            d[group..group + 4].copy_from_slice(&start.to_be_bytes());
            d[group + 4..group + 8].copy_from_slice(&end.to_be_bytes());
            d[group + 8..group + 12].copy_from_slice(&first.to_be_bytes());
            d
        };
        // first + (end - start) passes u32: the sum the lookup used to wrap or panic on.
        let overflow = patch(65, 66, u32::MAX);
        let e = Font::parse(&overflow).expect_err("an overflowing group");
        assert!(matches!(e.kind, AssetErrorKind::BadFont(_)), "{e}");
        // A group that runs backwards.
        assert!(Font::parse(&patch(70, 65, 1)).is_err());
        // The very last code point and the biggest glyph id that still fits are fine.
        let last = patch(0x10_FFFE, 0x10_FFFF, u32::MAX - 1);
        let font = Font::parse(&last).expect("a group that just fits");
        assert_eq!(font.glyph_index('A'), None);
        // Group count larger than the subtable holds, or so large that 12 * n overflows.
        let count_at = cmap + 12 + 12;
        for groups in [2_u32, 1_000, u32::MAX] {
            let mut d = data.clone();
            d[count_at..count_at + 4].copy_from_slice(&groups.to_be_bytes());
            assert!(Font::parse(&d).is_err(), "{groups} groups");
        }
    }

    #[test]
    fn a_subtable_longer_than_its_table_or_a_short_hmtx_is_an_error() {
        let data = composite_font();
        let (cmap, _) = table_range(&data, b"cmap");
        // A declared subtable length that runs past the cmap table.
        let mut d = data.clone();
        d[cmap + 12 + 4..cmap + 12 + 8].copy_from_slice(&0x1000_u32.to_be_bytes());
        assert!(Font::parse(&d).is_err());
        // A format 4 subtable whose segment count claims more than its length holds.
        let square = square_font();
        let (cmap, _) = table_range(&square, b"cmap");
        let mut d = square.clone();
        d[cmap + 12 + 6..cmap + 12 + 8].copy_from_slice(&0x0100_u16.to_be_bytes());
        assert!(Font::parse(&d).is_err());
        // numberOfHMetrics says more metrics than the hmtx table holds.
        let (hhea, _) = table_range(&square, b"hhea");
        let mut d = square.clone();
        d[hhea + 34..hhea + 36].copy_from_slice(&2_u16.to_be_bytes());
        // Cut hmtx's declared length in the directory to 4 bytes (one metric).
        let count = usize::from(u16::from_be_bytes([d[4], d[5]]));
        for i in 0..count {
            let rec = 12 + 16 * i;
            if &d[rec..rec + 4] == b"hmtx" {
                d[rec + 12..rec + 16].copy_from_slice(&4_u32.to_be_bytes());
            }
        }
        assert!(Font::parse(&d).is_err());
    }

    #[test]
    fn a_curve_is_flattened_close_to_the_circle_it_stands_for() {
        // A circle made of eight quadratic arcs (on-curve points every 45 degrees, off-curve
        // points at the tangent corners) has an area close to pi r^2.
        let r = 100.0;
        let k = r * (2.0_f64.sqrt() - 1.0);
        let on = |x: f64, y: f64| Pt { x, y, on: true };
        let off = |x: f64, y: f64| Pt { x, y, on: false };
        let contour = [
            on(r, 0.0),
            off(r, k),
            on(r * 0.5_f64.sqrt(), r * 0.5_f64.sqrt()),
            off(k, r),
            on(0.0, r),
            off(-k, r),
            on(-r * 0.5_f64.sqrt(), r * 0.5_f64.sqrt()),
            off(-r, k),
            on(-r, 0.0),
            off(-r, -k),
            on(-r * 0.5_f64.sqrt(), -r * 0.5_f64.sqrt()),
            off(-k, -r),
            on(0.0, -r),
            off(k, -r),
            on(r * 0.5_f64.sqrt(), -r * 0.5_f64.sqrt()),
            off(r, -k),
        ];
        let mut canvas = Canvas {
            w: 260,
            h: 260,
            acc: vec![0.0; 260 * 260],
        };
        flatten(&contour, &mut |p, q| {
            canvas.line((p.0 + 130.0, p.1 + 130.0), (q.0 + 130.0, q.1 + 130.0));
        });
        let mut area = 0.0;
        for row in 0..260 {
            let mut sum = 0.0_f64;
            for col in 0..260 {
                sum += canvas.acc[row * 260 + col];
                area += sum.abs().min(1.0);
            }
        }
        let want = std::f64::consts::PI * r * r;
        // The eight-arc construction itself bulges 0.3% past the circle (a quadratic through
        // the tangent corner of a 45 degree arc), so the bound is 0.4%, not the flattening's.
        assert!((area - want).abs() / want < 0.004, "{area} against {want}");
    }
}
