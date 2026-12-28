// Cell decide: glyph, ink and background per cell, written to two Rgba8Uint cell textures in the
// layout the glyph grid pass uses too (target 0: r = glyph low byte, gba = ink; target 1: rgb =
// background, a = glyph high byte).
//
// The glyph. The material's vocabulary (assets/data/glyphs.txt) names it. The albedo mean picks the
// weight level (`lo`, `hi`, bias) and the first guess is the level's glyph, with a variant chosen
// by a hash of the absolute lattice cell and the material, so a pan does not change it. In the fit
// mode (full and reduced tiers) a cell whose smoothed zone vector varies enough (its spread
// reaches the gate, which the material's `calm` raises) is fitted instead: every candidate of the
// level's window is scored by the share of the zone vector's variance its shape explains (the
// least-squares fit of rimedelve_assets::shape, which this file ports; a GPU test compares the
// two), the previous glyph is kept when it scores within the hold bonus of the best, and among
// glyphs tied with the best a world-locked hash picks one; below the gate a lit-shape cell with
// history keeps its last glyph if the level still offers it. Outlines come from geometry: the
// gather's edge kind picks the glyph the vocabulary names for it. The low tier runs the first guess
// and the outlines only.
//
// The colour is the reference sample's lit radiance, tone mapped here, once, to sRGB bytes. A
// remembered cell takes its glyph from its albedo zones, whatever its material, and is drawn in the
// one remembered colour.
//
// ---- scene prelude (identical in every pass file under scene/; a test holds the copies) ----
struct Globals { v: array<vec4<f32>, 28> }
@group(0) @binding(0) var<uniform> G: Globals;

const U_VP: u32 = 0u;          // 4 slots: world to clip
const U_INVVP: u32 = 4u;       // 4 slots: clip to world
const U_MOON_DIR: u32 = 8u;    // xyz: unit vector towards the moon
const U_MOON_COL: u32 = 9u;    // rgb: moon radiance
const U_AMBIENT: u32 = 10u;    // rgb: sky ambient radiance
const U_GB: u32 = 11u;         // xy: G-buffer size in samples; zw: samples per cell
const U_CAM_R: u32 = 12u;      // xyz: camera right; w: metres per sample along it
const U_CAM_U: u32 = 13u;      // xyz: up the screen; w: metres per sample along it
const U_CAM_F: u32 = 14u;      // xyz: forward; w: the full depth range in metres
const U_LATTICE: u32 = 15u;    // xy: absolute lattice cell of grid column 0, row 0 (as a float)
const U_LEVEL: u32 = 16u;      // xy: level size in tiles
const U_TEXT: u32 = 17u;       // x: text strength
const U_DEV: u32 = 18u;        // xy: cell size in pixels; zw: grid shift in pixels
const U_REMEMBERED: u32 = 19u; // rgb: the remembered layer's ink, 0 to 1
const U_BACKGROUND: u32 = 20u; // rgb: the palette background, 0 to 1
const U_INK: u32 = 21u;        // rgb: the palette ink, 0 to 1
const U_LIGHT_SCALE: u32 = 22u; // 2 slots: the scale of sim light levels 0 to 6, then a 1
// U_TURN: 4 slots for a quarter turn of the camera. A and B are the resting orientations on either
// side of the camera's yaw.
//   +0, +1: the axes of A, then of B (right x z, up x z)
//   +2: x 1 while the camera turns; y the blend from A to B; z 1 when lit-shape materials (whose
//       glyph follows the lit picture) take it from the unlit albedo, as fixed materials do; w 1
//       when the grain and the glyph variant are keyed to the world
//   +3: x 1 when the albedo mean is smoothed too; yz the shift of the lattice in cells (right,
//       up); w unused
const U_TURN: u32 = 24u;
// ---- end of prelude ----

@group(1) @binding(0) var t_za: texture_2d<f32>;
@group(1) @binding(1) var t_zb: texture_2d<f32>;
@group(1) @binding(2) var t_pos: texture_2d<f32>;
@group(1) @binding(3) var t_lit: texture_2d<f32>;
// The vocabulary: one row per material id. Columns 0 to 63 are the glyphs by level * 8 +
// variant, 64 to 79 the outline glyphs (sorted), 80 and 81 the albedo range in thousandths,
// 82 the outline count, 83 the level bias plus 8, 84 the glyph source (0 fixed, 1 lit-shape),
// 85 the calm knob in thousandths, 86 to 90 the outline glyph of edge kind 1 to 5.
@group(1) @binding(4) var t_vocab: texture_2d<u32>;
// The candidate lists: row material * 8 + level, column 0 the count, then the sorted unique
// glyph ids of the level's window.
@group(1) @binding(5) var t_cand: texture_2d<u32>;
// The shape table: two RGBA32F texels per glyph (six coverage means, variance, sum); glyph g is
// texels 2 * (g % 64) and 2 * (g % 64) + 1 of row g / 64.
@group(1) @binding(6) var t_shape: texture_2d<f32>;
// The previous frame's cell textures, for the hold bonus.
@group(1) @binding(7) var t_pfg: texture_2d<u32>;
@group(1) @binding(8) var t_pbg: texture_2d<u32>;
// The cell stage's parameters (passes::cell::CellParams):
//   [0]: the smoothing's blend factor k, the hold bonus, the least spread that is fitted, how much
//        `calm` raises it
//   [1]: the history's shift dx, dy in cells, 1 when there is a history, 1 in the fit mode
//   [2]: the clarity strength, the hold bonus of a live lit-shape cell
@group(1) @binding(9) var<uniform> B: array<vec4<f32>, 3>;


const LW: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
const COL_LO: u32 = 80u;
const COL_HI: u32 = 81u;
const COL_LINE_COUNT: u32 = 82u;
const COL_BIAS: u32 = 83u;
const COL_CALM: u32 = 85u;
const COL_EDGE: u32 = 86u;
const FLAT_EPS: f32 = 1.0e-6;
const TIE_EPS: f32 = 1.0e-5;
const ATLAS_COLUMNS: u32 = 64u;

struct DOut {
    @location(0) @interpolate(flat) fg: vec4<u32>,
    @location(1) @interpolate(flat) bg: vec4<u32>,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

fn vocab_at(mat: u32, col: u32) -> u32 {
    return textureLoad(t_vocab, vec2<i32>(i32(col), i32(mat)), 0).r;
}

// A hash of three whole numbers. The steps after the first statement are `prospector32`, found by
// Chris Wellons (hash-prospector); the factors of y and z are those of the 32-bit finaliser of
// MurmurHash3 by Austin Appleby.
fn hash3(p: vec3<i32>) -> u32 {
    // (parenthesised: the browser's compiler refuses `*` mixed with `^`, naga accepts it)
    var h = (u32(p.x) * 0x9e3779b1u) ^ (u32(p.y) * 0x85ebca6bu) ^ (u32(p.z) * 0xc2b2ae35u);
    h = h ^ (h >> 15u);
    h = h * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    h = h * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return h;
}

// ---- tone (identical in gather.wgsl and decide.wgsl; a test holds the copies) ----
// Extended Reinhard on luminance, display gamma, value contrast about a pivot. The one
// place radiance becomes sRGB-referred values; the gather reads its luminance for a lit-shape
// cell's zones and the decide pass writes its colour as bytes.
fn tone(c0: vec3<f32>) -> vec3<f32> {
    let c = c0 * 0.72;
    let l = dot(c, LW);
    let lt = l * (1.0 + l / 4.0) / (1.0 + l);
    var x = c * (lt / max(l, 1e-5));
    x = x / max(1.0, max(x.r, max(x.g, x.b)));
    x = mix(vec3<f32>(lt), x, 1.12);
    x = mix(x, vec3<f32>(1.0, 0.96, 0.86), smoothstep(1.4, 4.0, l) * 0.5);
    x = clamp(x, vec3<f32>(0.0), vec3<f32>(1.0));
    var gx = pow(x, vec3<f32>(1.0 / 2.2));
    let lg = dot(gx, LW);
    let l2 = clamp(0.32 + (lg - 0.32) * 1.35, 0.0, 1.0);
    gx = gx * (l2 / max(lg, 1e-3));
    return min(gx, vec3<f32>(1.0));
}
// ---- end of tone ----

fn pack(glyph: u32, ink: vec3<f32>, bg: vec3<f32>) -> DOut {
    var o: DOut;
    let i8 = vec3<u32>(clamp(ink, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0 + 0.5);
    let b8 = vec3<u32>(clamp(bg, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0 + 0.5);
    o.fg = vec4<u32>(glyph & 255u, i8.x, i8.y, i8.z);
    o.bg = vec4<u32>(b8.x, b8.y, b8.z, glyph >> 8u);
    return o;
}

// The blank cell: a space on the palette background (what the CPU view draws for nothing).
fn blank() -> DOut {
    return pack(32u, G.v[U_INK].rgb, G.v[U_BACKGROUND].rgb);
}

// The score of glyph g against the zone vector: the share of the vector's variance the glyph's
// shape explains (rimedelve_assets::shape::fit; mz is the vector's mean, vz the sum of its squared
// deviations from it, which is what the shape table calls the variance).
fn score(z: array<f32, 6>, mz: f32, vz: f32, g: u32) -> f32 {
    if (vz < FLAT_EPS) {
        return 1.0;
    }
    let col = i32((g % ATLAS_COLUMNS) * 2u);
    let row = i32(g / ATLAS_COLUMNS);
    let t0 = textureLoad(t_shape, vec2<i32>(col, row), 0);
    let t1 = textureLoad(t_shape, vec2<i32>(col + 1, row), 0);
    if (t1.z < FLAT_EPS) {
        return 0.0;
    }
    let mc = t1.w / 6.0;
    var c = array<f32, 6>(t0.x, t0.y, t0.z, t0.w, t1.x, t1.y);
    var cov = 0.0;
    for (var k = 0; k < 6; k++) {
        cov += (z[k] - mz) * (c[k] - mc);
    }
    if (cov < 0.0) {
        return 0.0;
    }
    return clamp(cov * cov / (t1.z * vz), 0.0, 1.0);
}

fn cand_at(row: u32, i: u32) -> u32 {
    return textureLoad(t_cand, vec2<i32>(i32(i), i32(row)), 0).r;
}



@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> DOut {
    let c = vec2<i32>(frag.xy);
    let pos4 = textureLoad(t_pos, c, 0);
    if (pos4.w < 0.5) {
        return blank();
    }
    let packed = u32(pos4.w + 0.5) - 1u;
    let ref_i = packed & 127u;
    let matr = (packed >> 7u) & 255u;
    let is_edge = ((packed >> 15u) & 1u) == 1u;
    let edge_kind = (packed >> 17u) & 7u;
    let pr = c * vec2<i32>(i32(G.v[U_GB].z), i32(G.v[U_GB].w)) + vec2<i32>(i32(ref_i) % i32(G.v[U_GB].z), i32(ref_i) / i32(G.v[U_GB].z));
    let lit4 = textureLoad(t_lit, pr, 0);
    if (lit4.a < 0.125) {
        return blank();
    }

    let za = textureLoad(t_za, c, 0);
    let zb = textureLoad(t_zb, c, 0);
    // the level, from the albedo mean
    let lum = zb.z;
    let lo = f32(vocab_at(matr, COL_LO)) / 1000.0;
    let hi = max(f32(vocab_at(matr, COL_HI)) / 1000.0, lo + 0.001);
    let bias = i32(vocab_at(matr, COL_BIAS)) - 8;
    let level = u32(clamp(i32(floor(clamp((lum - lo) / (hi - lo), 0.0, 0.999) * 8.0)) + bias, 0, 7));
    // the variant is a pure function of the absolute lattice cell and the material
    let cell = vec2<i32>(i32(G.v[U_LATTICE].x), i32(G.v[U_LATTICE].y)) + vec2<i32>(c.x, -c.y);
    var h = hash3(vec3<i32>(cell, i32(matr)));
    if (G.v[U_TURN + 2u].w > 0.5) {
        // While the camera turns the variant is keyed to the reference point's cell at the nearest
        // resting orientation (the cell a camera at rest there would put it in), and switches from
        // orientation A's to B's over the dissolve window, each world cell at its own moment; at
        // rest this is the line above
        let p = pos4.xyz;
        let wc = vec3<i32>(vec3<f32>(floor(p.x * 16.0), floor(p.y * 16.0), floor(p.z * 16.0)));
        let thr = f32(hash3(vec3<i32>(wc.x + 31 * wc.y, wc.z, 77)) >> 8u) / 16777215.0;
        var axes = G.v[U_TURN];
        if (thr < G.v[U_TURN + 2u].y) {
            axes = G.v[U_TURN + 1u];
        }
        let cp = G.v[U_CAM_U].y;
        let sp = -G.v[U_CAM_F].y;
        let kx = i32(floor(dot(vec3<f32>(axes.x, 0.0, axes.y), p) / (G.v[U_CAM_R].w * G.v[U_GB].z)));
        let ky = i32(floor(dot(vec3<f32>(sp * axes.z, cp, sp * axes.w), p) / (G.v[U_CAM_U].w * G.v[U_GB].w)));
        h = hash3(vec3<i32>(kx, ky, i32(matr)));
    }
    var glyph = vocab_at(matr, level * 8u + (h & 7u));

    if (B[1].w > 0.5 && !is_edge) {
        var z = array<f32, 6>(za.x, za.y, za.z, za.w, zb.x, zb.y);
        var zmin = z[0];
        var zmax = z[0];
        var zsum = 0.0;
        for (var k = 0; k < 6; k++) {
            zmin = min(zmin, z[k]);
            zmax = max(zmax, z[k]);
            zsum += z[k];
        }
        let calm = f32(vocab_at(matr, COL_CALM)) / 1000.0;
        let row = matr * 8u + level;
        let n = cand_at(row, 0u);
        // the previous glyph, when this cell has history
        var prev = 0u;
        var have_prev = false;
        // (the zone tag, smooth.wgsl: bit 1 set means the cell was seeded; bit 0 is the
        // zone kind; the smooth pass kept history only across the same material and
        // visibility, so the previous glyph here is this material's own)
        let tag = u32(zb.w);
        // (a remembered cell reads no previous glyph while the camera turns)
        let turn_forgets = G.v[U_TURN + 2u].x > 0.5 && (tag & 4u) == 0u;
        if (B[1].z > 0.5 && (tag & 2u) == 0u && !turn_forgets) {
            let p = c + vec2<i32>(i32(B[1].x), i32(B[1].y));
            let dims = vec2<i32>(textureDimensions(t_pfg));
            if (p.x >= 0 && p.y >= 0 && p.x < dims.x && p.y < dims.y) {
                prev = (textureLoad(t_pfg, p, 0).r | (textureLoad(t_pbg, p, 0).a << 8u)) & 0x7fffu;
                have_prev = true;
            }
        }
        if (zmax - zmin < B[0].z * (1.0 + B[0].w * calm)) {
            // Below the gate a lit-shape cell on a live tile (zone kind 1) that has history keeps
            // its last glyph while that glyph is one of its current level's candidates, whatever
            // drew it last: a glyph that an outline and the level share (stone's / and \) or that
            // two levels share (stone's %) may be kept, and one that only an outline uses may not.
            // So a light's edge sliding across the gate does not swap a fitted glyph for the first
            // guess and back. A cell with no history, and every fixed or remembered cell, takes the
            // first guess.
            if (have_prev && (tag & 1u) == 1u) {
                for (var i = 1u; i <= n; i++) {
                    if (cand_at(row, i) == prev) {
                        glyph = prev;
                    }
                }
            }
        } else {
            let mz = zsum / 6.0;
            var vz = 0.0;
            for (var k = 0; k < 6; k++) {
                let d = z[k] - mz;
                vz += d * d;
            }
            var top = -1.0;
            var prev_score = -1.0;
            for (var i = 1u; i <= n; i++) {
                let g = cand_at(row, i);
                let s = score(z, mz, vz, g);
                top = max(top, s);
                if (have_prev && g == prev) {
                    prev_score = s;
                }
            }
            if (n > 0u) {
                // a lit-shape cell on a live tile (zone kind 1) holds its glyph harder
                let hold = select(B[0].y, B[2].y, (tag & 1u) == 1u);
                if (have_prev && prev_score >= 0.0 && prev_score + hold >= top) {
                    glyph = prev;
                } else {
                    var tied = 0u;
                    for (var i = 1u; i <= n; i++) {
                        if (score(z, mz, vz, cand_at(row, i)) >= top - TIE_EPS) {
                            tied += 1u;
                        }
                    }
                    var want = h % max(tied, 1u);
                    for (var i = 1u; i <= n; i++) {
                        let g = cand_at(row, i);
                        if (score(z, mz, vz, g) >= top - TIE_EPS) {
                            if (want == 0u) {
                                glyph = g;
                                break;
                            }
                            want -= 1u;
                        }
                    }
                }
            }
        }
    }
    if (is_edge && vocab_at(matr, COL_LINE_COUNT) > 0u && edge_kind >= 1u) {
        glyph = vocab_at(matr, COL_EDGE + edge_kind - 1u);
    } else if (is_edge && vocab_at(matr, COL_LINE_COUNT) > 0u) {
        glyph = vocab_at(matr, COL_EDGE + 4u);
    }

    if (lit4.a < 0.5) {
        // the remembered layer: a glyph from the unlit albedo, one fixed colour, no light
        return pack(glyph, G.v[U_REMEMBERED].rgb, G.v[U_BACKGROUND].rgb);
    }
    // live: the picture first, then split around it by the text strength
    let col = tone(lit4.rgb);
    let lc = dot(col, LW);
    let s = clamp(G.v[U_TEXT].x * mix(0.3, 1.0, smoothstep(0.10, 0.5, lc)), 0.0, 1.15);
    return pack(glyph, col * (1.0 + 0.95 * s), col * (1.0 - 0.78 * s));
}
