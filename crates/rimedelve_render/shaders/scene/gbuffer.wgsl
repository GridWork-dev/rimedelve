// G-buffer pass: instanced kit geometry (scene::geometry) into three targets and depth. Target 0 is
// albedo (Rgba8UnormSrgb, so the hardware encodes it; alpha is 0 and not read). Target 1 is the
// octahedral normal in rg, the material id in b and the covered flag in a (Rgba8Unorm). Target 2 is
// the exact view distance (R32Float), from which the later passes rebuild the position.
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

// Per tile: r = sim light level, g = seen, b = ice, a = heat; this pass reads g alone. Geometry on
// a tile the player has not seen is discarded in this pass, so it neither shows nor hides what
// stands behind it. A later pass could not bring that back, because the G-buffer keeps only the
// nearest surface of each sample.
@group(1) @binding(0) var t_tiles: texture_2d<u32>;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) ipos: vec3<f32>,
    @location(3) yaw: f32,
    @location(4) iscale: vec3<f32>,
    @location(5) @interpolate(flat) imat: u32,
}

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) nrm: vec3<f32>,
    @location(1) @interpolate(flat) imat: u32,
    @location(2) world: vec3<f32>,
    // The face's plane from the first vertex: normal xyz and `n . p`. Flat, so every sample of a
    // triangle gets the same bits whatever the rasteriser's rounding does (see `exact` below).
    @location(3) @interpolate(flat) plane: vec4<f32>,
}

fn turn(n: vec3<f32>, yaw: f32) -> vec3<f32> {
    let c = cos(yaw);
    let s = sin(yaw);
    return vec3<f32>(n.x * c + n.z * s, n.y, -n.x * s + n.z * c);
}

fn place(v: VIn) -> vec3<f32> {
    let c = cos(v.yaw);
    let s = sin(v.yaw);
    let l = v.pos * v.iscale;
    return v.ipos + vec3<f32>(l.x * c + l.z * s, l.y, -l.x * s + l.z * c);
}

fn oct_encode(n: vec3<f32>) -> vec2<f32> {
    let a = n / (abs(n.x) + abs(n.y) + abs(n.z));
    var e = a.xy;
    if (a.z < 0.0) {
        e = (1.0 - abs(a.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), a.xy >= vec2<f32>(0.0));
    }
    return e * 0.5 + 0.5;
}

// The scene's materials, linear albedo, indexed by material id (the order of glyphs.txt; a test
// compares the names below with `scene::materials::NAMES`). The first five colour the levels and
// figures of the game; the rest are flat colours for the other materials of that file.
fn mat_color(m: u32) -> vec3<f32> {
    var c = array<vec3<f32>, 17>(
        vec3<f32>(0.0, 0.0, 0.0), // none
        vec3<f32>(0.30, 0.31, 0.34), // floor
        vec3<f32>(0.42, 0.43, 0.46), // wall
        vec3<f32>(0.90, 0.60, 0.16), // exit
        vec3<f32>(0.95, 0.45, 0.14), // party
        vec3<f32>(0.80, 0.24, 0.20), // enemy
        vec3<f32>(0.30, 0.31, 0.34), // stone
        vec3<f32>(0.26, 0.25, 0.24), // rubble
        vec3<f32>(0.34, 0.50, 0.58), // ice
        vec3<f32>(0.95, 0.50, 0.12), // fire
        vec3<f32>(0.62, 0.66, 0.72), // snow-lit
        vec3<f32>(0.62, 0.66, 0.72), // snow-fixed
        vec3<f32>(0.28, 0.28, 0.30), // paving
        vec3<f32>(0.22, 0.18, 0.14), // ground
        vec3<f32>(0.30, 0.20, 0.12), // timber
        vec3<f32>(0.45, 0.20, 0.18), // cloth
        vec3<f32>(0.22, 0.23, 0.26), // iron
    );
    return c[min(m, 16u)];
}

// How much a material's albedo varies from sample to sample, in place of a painted texture: 0 for
// the first five materials.
fn mat_grain(m: u32) -> f32 {
    var g = array<f32, 17>(
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.45, // stone
        0.55, // rubble
        0.35, // ice
        0.30, // fire
        0.30, // snow-lit
        0.30, // snow-fixed
        0.40, // paving
        0.45, // ground
        0.40, // timber
        0.40, // cloth
        0.35, // iron
    );
    return g[min(m, 16u)];
}

// A hash of a point and a material. The steps after the first statement are `prospector32`, found
// by Chris Wellons (hash-prospector); the factors of y and m are those of the 32-bit finaliser of
// MurmurHash3 by Austin Appleby.
fn hash2(x: i32, y: i32, m: u32) -> u32 {
    var h = (u32(x) * 0x9e3779b1u) ^ (u32(y) * 0x85ebca6bu) ^ (m * 0xc2b2ae35u);
    h = h ^ (h >> 15u);
    h = h * 0x2c1b3c6du;
    h = h ^ (h >> 12u);
    h = h * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return h;
}

fn floor_div(a: i32, b: i32) -> i32 {
    return (a - ((a % b) + b) % b) / b;
}

// The grain at a G-buffer sample: a hash of the sample's ABSOLUTE lattice coordinates (the
// grid's lattice origin times the samples per cell, plus the sample's own offset), in texels of
// 2 x 4 samples. Integers only, so a camera pan, which moves the window by whole cells, leaves
// every sample's grain exactly as it was. For a ground surface at a fixed pitch the absolute
// sample coordinates and the world point are the same thing, so the grain is world-locked for a
// given orientation.
fn grain(frag: vec2<f32>, m: u32) -> f32 {
    let ss = vec2<i32>(i32(G.v[U_GB].z), i32(G.v[U_GB].w));
    let origin = vec2<i32>(i32(G.v[U_LATTICE].x), i32(G.v[U_LATTICE].y));
    let ax = origin.x * ss.x + i32(frag.x);
    let ay = origin.y * ss.y - i32(frag.y);
    let h = hash2(floor_div(ax, 2), floor_div(ay, 4), m);
    return (f32(h >> 8u) / 16777215.0 - 0.5) * 2.0;
}

// The same grain, keyed to the WORLD at one resting orientation instead of to the frame's own
// lattice. `axes` are that orientation's right and up axes (`x z x z`, a slot of `U_TURN`); the
// sample lattice of that orientation is the one a camera at rest there would use, so for a point
// the camera at rest at that orientation samples, this is the grain above, bit for bit. While the
// camera turns it lets the surface carry its texture round with it.
fn grain_key(p: vec3<f32>, axes: vec4<f32>) -> vec2<i32> {
    let ss = vec2<f32>(G.v[U_GB].z, G.v[U_GB].w);
    let c = G.v[U_CAM_U].y;
    let s = -G.v[U_CAM_F].y;
    let r = vec3<f32>(axes.x, 0.0, axes.y);
    let u = vec3<f32>(s * axes.z, c, s * axes.w);
    let kx = i32(floor(dot(r, p) / G.v[U_CAM_R].w));
    let ky = i32(floor(dot(u, p) / G.v[U_CAM_U].w)) - (i32(ss.y) - 1);
    return vec2<i32>(kx, ky);
}

fn grain_at(k: vec2<i32>, m: u32) -> u32 {
    return hash2(floor_div(k.x, 2), floor_div(k.y, 4), m);
}

// The keys switch from orientation A's to orientation B's over the turn's dissolve window: each
// world cell (1/16 m) switches at its own moment, so no frame changes more than a share of them.
fn grain_world(p: vec3<f32>, m: u32) -> f32 {
    let t = G.v[U_TURN + 2u];
    let wc = vec3<i32>(vec3<f32>(floor(p.x * 16.0), floor(p.y * 16.0), floor(p.z * 16.0)));
    let thr = f32(hash2(wc.x + 31 * wc.y, wc.z, 77u) >> 8u) / 16777215.0;
    var h: u32;
    if (thr < t.y) {
        h = grain_at(grain_key(p, G.v[U_TURN + 1u]), m);
    } else {
        h = grain_at(grain_key(p, G.v[U_TURN]), m);
    }
    return (f32(h >> 8u) / 16777215.0 - 0.5) * 2.0;
}

@vertex
fn vs_main(v: VIn) -> VOut {
    var o: VOut;
    let w = place(v);
    o.world = w;
    o.clip = mat4x4<f32>(G.v[U_VP], G.v[U_VP + 1u], G.v[U_VP + 2u], G.v[U_VP + 3u]) * vec4<f32>(w, 1.0);
    o.nrm = turn(v.nrm, v.yaw);
    o.imat = v.imat;
    o.plane = vec4<f32>(o.nrm, dot(o.nrm, w));
    return o;
}

struct FOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal: vec4<f32>,
    // The sample's distance along the view direction, `f . p` in metres, solved from the face's
    // plane and the sample's absolute lattice position, so a pan does not change one bit of it.
    @location(2) exact: f32,
}

@fragment
fn fs_main(i: VOut) -> FOut {
    // The tile the surface belongs to: the point nudged 1 cm inwards along the normal, so a
    // wall's face belongs to the wall (tile rows grow south, world z grows north). The same rule
    // as the lighting pass; outside the level is nothing too.
    let n = normalize(i.nrm);
    let q = i.world - n * 0.01;
    let tile = vec2<i32>(i32(floor(q.x)), i32(floor(-q.z)));
    let level = vec2<i32>(i32(G.v[U_LEVEL].x), i32(G.v[U_LEVEL].y));
    if (tile.x < 0 || tile.y < 0 || tile.x >= level.x || tile.y >= level.y) {
        discard;
    }
    if (textureLoad(t_tiles, tile, 0).g == 0u) {
        discard;
    }
    let m = i.imat & 255u;
    let tint = f32((i.imat >> 8u) & 255u) / 255.0;
    // The exact view distance. The sample's screen position is exact (its absolute lattice index)
    // and the face's plane is flat per triangle, so no interpolation enters. A face seen edge-on
    // falls back to the depth buffer's value. The distance is computed before the grain, because
    // the grain of a turning camera is keyed to the sample's exact world position.
    let px = vec2<i32>(i.clip.xy);
    let gb = G.v[U_GB];
    let ss = vec2<i32>(i32(gb.z), i32(gb.w));
    let lat = vec2<i32>(i32(G.v[U_LATTICE].x), i32(G.v[U_LATTICE].y));
    // (plus the lattice phase of a turning camera, in cells, zero at rest)
    let ph = G.v[U_TURN + 3u];
    let sx = f32(lat.x * ss.x + px.x) + 0.5 + ph.y * f32(ss.x);
    let sy = f32((lat.y + 1) * ss.y - px.y) - 0.5 + ph.z * f32(ss.y);
    // (along the camera's own right vector, which is (1, 0, 0) at `Orientation::Deg0`)
    let base = G.v[U_CAM_R].xyz * (sx * G.v[U_CAM_R].w) + G.v[U_CAM_U].xyz * (sy * G.v[U_CAM_U].w);
    let pn = i.plane.xyz;
    let nf = dot(pn, G.v[U_CAM_F].xyz);
    let range = G.v[U_CAM_F].w;
    var d: f32;
    if (abs(nf) > 0.05) {
        d = (i.plane.w - dot(pn, base)) / nf;
    } else {
        d = i.clip.z * range - range * 0.5;
    }
    var g = grain(i.clip.xy, m);
    if (G.v[U_TURN + 2u].w > 0.5) {
        g = grain_world(base + G.v[U_CAM_F].xyz * d, m);
    }
    let alb = clamp(mat_color(m) * (0.85 + 0.3 * tint) * (1.0 + mat_grain(m) * g), vec3<f32>(0.0), vec3<f32>(1.0));
    var o: FOut;
    o.albedo = vec4<f32>(alb, 0.0);
    let e = oct_encode(n);
    o.normal = vec4<f32>(e.x, e.y, f32(m) / 255.0, 1.0);
    o.exact = d;
    return o;
}
