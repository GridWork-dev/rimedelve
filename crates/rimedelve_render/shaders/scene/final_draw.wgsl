// Final draw: device pixels from the cell textures and the glyph atlas, with the grid shifted left
// and up by the camera's sub-cell residual and by the one cell of margin the grid is rendered
// with. A glyph is found in the atlas the way the glyph grid pass finds it. The colour bytes are
// written straight through to a non-sRGB target.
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

@group(1) @binding(0) var t_fg: texture_2d<u32>;
@group(1) @binding(1) var t_bg: texture_2d<u32>;
@group(1) @binding(2) var t_atlas: texture_2d<f32>;
// The clarity gain per cell: how far ink and background are pushed apart about their mean. A 1 x 1
// texture of 1.0 when the tier has no clarity. It acts on colour only: a glyph is never changed
// here.
@group(1) @binding(3) var t_gain: texture_2d<f32>;

// Glyphs per atlas row (rimedelve_render::ATLAS_COLUMNS).
const ATLAS_COLUMNS: u32 = 64u;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dev = G.v[U_DEV];
    let cell_px = vec2<i32>(i32(dev.x), i32(dev.y));
    // grid pixel: the margin cell is cell 0, and the shift moves the grid up and left
    let gp = vec2<i32>(frag.xy) + cell_px + vec2<i32>(i32(dev.z), i32(dev.w));
    let cell = gp / cell_px;
    let inside = gp - cell * cell_px;
    let size = vec2<i32>(textureDimensions(t_fg));
    if (cell.x >= size.x || cell.y >= size.y) {
        return vec4<f32>(G.v[U_BACKGROUND].rgb, 1.0);
    }
    let fg = textureLoad(t_fg, cell, 0);
    let bg = textureLoad(t_bg, cell, 0);
    // Bit 15 of the glyph id is the reserved double-width flag: masked off here
    let glyph = (fg.r | (bg.a << 8u)) & 0x7fffu;
    let texel = vec2<i32>(i32(glyph % ATLAS_COLUMNS) * cell_px.x + inside.x, i32(glyph / ATLAS_COLUMNS) * cell_px.y + inside.y);
    let atlas_size = vec2<i32>(textureDimensions(t_atlas));
    // The world glyph's anti-aliased coverage, from 0 to 1.
    var cov = 0.0;
    if (texel.x < atlas_size.x && texel.y < atlas_size.y) {
        cov = textureLoad(t_atlas, texel, 0).r;
    }
    var fgc = vec3<f32>(f32(fg.g), f32(fg.b), f32(fg.a)) / 255.0;
    var bgc = vec3<f32>(f32(bg.r), f32(bg.g), f32(bg.b)) / 255.0;
    let gsize = vec2<i32>(textureDimensions(t_gain));
    let gain = textureLoad(t_gain, min(cell, gsize - vec2<i32>(1)), 0).r;
    if (gain != 1.0) {
        let mid = (fgc + bgc) * 0.5;
        fgc = clamp(mid + (fgc - mid) * gain, vec3<f32>(0.0), vec3<f32>(1.0));
        bgc = clamp(mid + (bgc - mid) * gain, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return vec4<f32>(mix(bgc, fgc, cov), 1.0);
}
