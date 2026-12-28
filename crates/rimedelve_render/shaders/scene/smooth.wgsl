// Zone smoothing with history: one fragment per glyph cell blends the gather's raw zone vector
// into the previous frame's smoothed one, at the same absolute lattice cell. The previous frame's
// grid may sit a whole number of cells away (the camera panned), so the read is shifted by the
// integer lattice move; a cell with no history seeds from the raw value. History is kept only when
// the previous cell had the same tag (the gather's: zone kind, live or remembered, and material).
// So a cell whose light just went out does not carry its lit shape into the remembered layer, which
// must show the glyph of the unlit albedo, and a cell a figure just left does not blend the
// figure's zones.
//
// The blend is `prev + k * (raw - prev)`, so a static input is a bit-exact fixed point: where
// raw equals prev the result is prev, whatever k is.
//
// Writes the smoothed zones in the gather's own layout: Rgba16Float zones 0..3 and Rgba16Float
// zones 4 and 5, the albedo mean (smoothed only while the camera turns: at rest albedo is static)
// and the tag plus 2 when the cell was seeded (bit 1 set: seeded; bit 0 the zone kind; bit 2 live;
// the rest the material; negative: no surface).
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
@group(1) @binding(2) var t_pza: texture_2d<f32>;
@group(1) @binding(3) var t_pzb: texture_2d<f32>;
// The cell stage's parameters (passes::cell::CellParams):
//   [0]: the smoothing's blend factor k, the hold bonus, the least spread that is fitted, how much
//        `calm` raises it
//   [1]: the history's shift dx, dy in cells, 1 when there is a history, 1 in the fit mode
//   [2]: the clarity strength, the hold bonus of a live lit-shape cell
@group(1) @binding(4) var<uniform> B: array<vec4<f32>, 3>;

struct SOut {
    @location(0) za: vec4<f32>,
    @location(1) zb: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> SOut {
    var o: SOut;
    let c = vec2<i32>(frag.xy);
    let raw_a = textureLoad(t_za, c, 0);
    let raw_b = textureLoad(t_zb, c, 0);
    o.za = raw_a;
    o.zb = raw_b;
    // the tag: kind + 4 * live + 8 * material (the gather); negative for no surface
    let tag = raw_b.w;
    if (tag < -0.5) {
        return o;
    }
    var seeded = true;
    // (while the camera turns a remembered cell, tag bit 2 clear, reads no history: rotation can
    // bring another surface of the same material under the cell, and a remembered cell must show
    // its own glyph, so it is drawn from this frame's unlit gather)
    let turning = G.v[U_TURN + 2u].x > 0.5;
    let remembered = (u32(tag) & 4u) == 0u;
    if (B[1].z > 0.5 && !(turning && remembered)) {
        let p = c + vec2<i32>(i32(B[1].x), i32(B[1].y));
        let dims = vec2<i32>(textureDimensions(t_pza));
        if (p.x >= 0 && p.y >= 0 && p.x < dims.x && p.y < dims.y) {
            let pa = textureLoad(t_pza, p, 0);
            let pb = textureLoad(t_pzb, p, 0);
            // history only across the same kind, visibility and material (bit 1 is the seeded
            // flag the previous frame added): a figure that left or a tile that fell back from
            // live to remembered starts the cell afresh
            if (pb.w > -0.5 && (u32(pb.w) & 0xfffffffdu) == u32(tag)) {
                let k = B[0].x;
                o.za = pa + k * (raw_a - pa);
                // while the camera turns the surface moves under the cell and the albedo mean is
                // not static, so it can be smoothed too (slot 3 of `U_TURN`, x)
                var level = raw_b.z;
                if (G.v[U_TURN + 3u].x > 0.5) {
                    level = pb.z + k * (raw_b.z - pb.z);
                }
                o.zb = vec4<f32>(pb.xy + k * (raw_b.xy - pb.xy), level, tag);
                seeded = false;
            }
        }
    }
    if (seeded) {
        o.zb.w = tag + 2.0;
    }
    return o;
}
