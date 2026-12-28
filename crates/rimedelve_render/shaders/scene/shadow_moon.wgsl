// Moon map pass: the kit geometry and the visible figures into one oblique orthographic depth map
// fitted to the level, projected along the moon's direction onto the ground. A point's map
// coordinates are the ground point its moon ray reaches, `u = x - y * kx`, `v = z - y * kz`, and
// its depth is `(wmax - p.L) / (wmax - wmin)`.
//
// The map's origin sits on a multiple of its (power of two) texel, and `u` and `v` are computed
// from the world position alone, then the origin is subtracted: so the clip position of every
// vertex, and the texel a surface point lands in, do not depend on the camera at all.
//
// Geometry on a tile the player has not seen is discarded, so an unseen wall casts no shadow onto a
// tile that is shown (`fs_main` says which tile a piece is on).
//
// Uniform slots (shadow passes have their own block; they do not read the scene prelude):
//   0: u0, v0, 2 / s, kx      1: kz, wmax, 1 / (wmax - wmin), level width in tiles
//   2: moon direction xyz, level height in tiles
// `u0` and `v0` are the map's low corner and `s` is its side, in metres.

struct SU { v: array<vec4<f32>, 8> }
@group(0) @binding(0) var<uniform> S: SU;

// Per tile: r = sim light level, g = seen, b = ice, a = heat; this pass reads g alone.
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
    @location(1) world: vec3<f32>,
    // The tile that owns the instance (the one its position is in) and 1 when the instance spans
    // more than a tile.
    @location(2) @interpolate(flat) owner: vec3<i32>,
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

@vertex
fn vs_main(v: VIn) -> VOut {
    var o: VOut;
    let w = place(v);
    let a = S.v[0];
    let b = S.v[1];
    let u = w.x - w.y * a.w;
    let vv = w.z - w.y * b.x;
    let d = (b.y - dot(w, S.v[2].xyz)) * b.z;
    o.clip = vec4<f32>((u - a.x) * a.z - 1.0, 1.0 - (vv - a.y) * a.z, d, 1.0);
    o.nrm = turn(v.nrm, v.yaw);
    o.world = w;
    o.owner = owner_of(v.ipos, v.iscale);
    return o;
}

fn owner_of(ipos: vec3<f32>, iscale: vec3<f32>) -> vec3<i32> {
    let span = select(0, 1, max(iscale.x, iscale.z) > 1.001);
    return vec3<i32>(i32(floor(ipos.x)), i32(floor(-ipos.z)), span);
}

// Whether a tile is one the player has seen. Outside the level is not.
fn seen_tile(tile: vec2<i32>, level: vec2<i32>) -> bool {
    if (tile.x < 0 || tile.y < 0 || tile.x >= level.x || tile.y >= level.y) {
        return false;
    }
    return textureLoad(t_tiles, tile, 0).g != 0u;
}

// Whether a point is on a tile the player has seen.
fn seen_at(x: f32, z: f32, level: vec2<i32>) -> bool {
    return seen_tile(vec2<i32>(i32(floor(x)), i32(floor(-z))), level);
}

@fragment
fn fs_main(i: VOut) {
    // Tile ownership: a piece that fits one tile belongs to the tile its position is in, and
    // casts exactly when that tile is seen. No fragment is attributed to a neighbour by
    // rounding, so a seen wall keeps every face's shadow next to unseen space or the level's
    // edge, and an unseen box (a diagonal one too) casts nothing. A piece that spans tiles is
    // cut by the G-buffer's own rule, the point nudged 1 cm inwards along the normal.
    let level = vec2<i32>(i32(S.v[1].w), i32(S.v[2].w));
    var keep: bool;
    if (i.owner.z == 0) {
        keep = seen_tile(i.owner.xy, level);
    } else {
        let q = i.world - normalize(i.nrm) * 0.01;
        keep = seen_at(q.x, q.z, level);
    }
    if (!keep) {
        discard;
    }
}
