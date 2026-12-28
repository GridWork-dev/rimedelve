// Clarity (full tier only): a gain per cell that pushes ink and background further apart about
// their mean where the picture around the cell is dark, so glyphs stay legible in the shade. It
// reads the cell colours the decide pass wrote and writes one number per cell; the final draw
// applies it. It never reads or writes a glyph, so the glyphs are the same with clarity on or off
// (a GPU test compares them).
//
// A cell on the palette background (an unseen cell, and every remembered cell, whose ink is the
// fixed remembered colour on that background) keeps a gain of 1: the remembered layer must stay
// darker than the dimmest lit colour, and an unseen cell is nothing.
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
// The cell stage's parameters (passes::cell::CellParams): [2].x is the clarity strength.
@group(1) @binding(2) var<uniform> B: array<vec4<f32>, 3>;

const LW: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

fn mean_lum(c: vec2<i32>, size: vec2<i32>) -> f32 {
    let q = clamp(c, vec2<i32>(0), size - vec2<i32>(1));
    let f = textureLoad(t_fg, q, 0);
    let b = textureLoad(t_bg, q, 0);
    let m = (vec3<f32>(f32(f.g), f32(f.b), f32(f.a)) + vec3<f32>(f32(b.r), f32(b.g), f32(b.b))) / 510.0;
    return dot(m, LW);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) f32 {
    let c = vec2<i32>(frag.xy);
    let size = vec2<i32>(textureDimensions(t_fg));
    let b = textureLoad(t_bg, c, 0);
    let bgc = vec3<u32>(b.r, b.g, b.b);
    let back = vec3<u32>(G.v[U_BACKGROUND].rgb * 255.0 + 0.5);
    if (all(bgc == back)) {
        return 1.0;
    }
    var l = 0.0;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            l += mean_lum(c + vec2<i32>(i, j), size);
        }
    }
    l = l / 9.0;
    return 1.0 + B[2].x * clamp((0.30 - l) / 0.30, 0.0, 1.0);
}
