// Cube shadow pass: one face of a distance cube. Geometry is drawn from the light's capture origin
// with a perspective projection a little wider than 90 degrees, and each fragment writes its
// distance to the origin in metres into an `R16Float` face (a `Depth32Float` scratch picks the
// nearest). The face is cleared to 1000 before it is drawn.
//
// As in the moon pass, geometry on a tile the player has not seen is discarded, so it casts no
// shadow.
//
// Uniform slots:
//   0: face right xyz       1: face up xyz       2: face forward xyz
//   3: near, far, k (the tangent of half the field of view), unused
//   4: capture origin xyz   5: level width in tiles, level height in tiles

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
    let rel = w - S.v[4].xyz;
    let near = S.v[3].x;
    let far = S.v[3].y;
    let k = S.v[3].z;
    let a = dot(rel, S.v[2].xyz);
    o.clip = vec4<f32>(
        dot(rel, S.v[0].xyz) / k,
        dot(rel, S.v[1].xyz) / k,
        far / (far - near) * (a - near),
        a,
    );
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
fn fs_main(i: VOut) -> @location(0) vec4<f32> {
    // Tile ownership decides what casts (see the moon pass): a one-tile piece casts if its own
    // tile is seen, whatever lies next to it; a piece that spans tiles is cut by the G-buffer's
    // rule, fragment by fragment.
    let level = vec2<i32>(i32(S.v[5].x), i32(S.v[5].y));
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
    return vec4<f32>(length(i.world - S.v[4].xyz), 0.0, 0.0, 1.0);
}
