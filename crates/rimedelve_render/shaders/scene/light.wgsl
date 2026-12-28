// Lighting pass. One fragment per G-buffer sample writes Rgba16Float radiance:
//
//   radiance = albedo * (ambient + moon * moon shadow + torch * cube shadow + furnace * cube
//              shadows + accents + fire bounce) * ramp
//
// - The furnace is the one static fire that casts shadows, as a rule the one nearest the party. Up
//   to six other fires are the accents.
// - The rules come first: a tile the party has not seen is nothing, a seen tile with sim light 0 is
//   the remembered layer (no live light at all), a tile with sim light above 0 is live-lit. The
//   alpha channel says which: 0 not seen, 0.25 remembered, 1 live; a sample no surface covers is
//   all zero.
// - On a live tile the analytic light is multiplied by a smoothed ramp of the sim's light level
//   (the CPU view's scale table, interpolated between tile centres), so the pool's edge follows
//   the rules to the tile.
// - The world position of a sample is rebuilt from its absolute lattice index and its exact view
//   distance, not from the camera matrices, so a pan does not change a lit colour that depends on
//   position. Tap noise is keyed to the same absolute sample index (never to the screen pixel).
// - Shadows: the moon map (contact hardening), the torch cube, and the furnace's static and
//   characters cubes (the minimum of the two), each read with hand-written taps (`textureLoad`,
//   no sampler). A cube is measured from the point it was captured at, not from the live light, and
//   it is published (read here) only when all six of its faces are drawn.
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

// The light list (this pass's own block; slots below).
struct Lights { v: array<vec4<f32>, 32> }
@group(1) @binding(0) var t_alb: texture_2d<f32>;
@group(1) @binding(1) var t_nm: texture_2d<f32>;
// The sample's exact distance along the view direction (`f . p`, metres), from the G-buffer pass.
@group(1) @binding(2) var t_exact: texture_2d<f32>;
// Per tile: r = sim light level 0 to 6, g = seen, b = ice, a = heat. This pass reads r and g: ice
// and heat do not change the picture.
@group(1) @binding(3) var t_tiles: texture_2d<u32>;
@group(1) @binding(4) var<uniform> LU: Lights;
@group(1) @binding(5) var t_moon: texture_depth_2d;
@group(1) @binding(6) var t_torch: texture_2d_array<f32>;
@group(1) @binding(7) var t_fstatic: texture_2d_array<f32>;
@group(1) @binding(8) var t_fchars: texture_2d_array<f32>;

const L_MOON_DIR: u32 = 0u;   // xyz: towards the moon; w: flags (below)
const L_MOON_COL: u32 = 1u;   // rgb: moon radiance; w: 1 when the moon map is soft
const L_SKY: u32 = 2u;        // rgb: flat sky ambient; w: the moon's angular radius
const L_MAP0: u32 = 3u;       // u0, v0, texel in metres, size in texels
const L_MAP1: u32 = 4u;       // kx, kz, wmax, 1 / (wmax - wmin)
const L_TORCH: u32 = 5u;      // xyz: position; w: radius
const L_TORCH_COL: u32 = 6u;  // rgb: radiance; w: cube face size
const L_TORCH_ORG: u32 = 7u;  // xyz: capture origin of the published cube
const L_FURN: u32 = 8u;       // xyz: position; w: radius
const L_FURN_COL: u32 = 9u;   // rgb: radiance; w: static cube face size
const L_FURN_ORG: u32 = 10u;  // xyz: static capture origin; w: characters cube face size
const L_FURN_CORG: u32 = 11u; // xyz: characters cube capture origin
const L_ACC: u32 = 12u;       // 6 x 2 slots: (xyz position, w radius), (rgb radiance)
const F_TORCH_CUBE: u32 = 2u;
const F_FURN_STATIC: u32 = 4u;
const F_FURN_CHARS: u32 = 8u;
const F_TORCH_ON: u32 = 16u;
const F_FURN_ON: u32 = 32u;
const F_MOON_SHADOW: u32 = 64u;
const F_CUBE_SHADOWS: u32 = 128u;

const FOV_K: f32 = 1.0724;
// The least radiance of a live sample (starlight): keeps the dimmest live ink above the
// remembered layer's (luma 39) however deep the shadow.
const LIVE_FLOOR: vec3<f32> = vec3<f32>(0.040, 0.046, 0.062);

fn oct_decode(e: vec2<f32>) -> vec3<f32> {
    let f = e * 2.0 - 1.0;
    var n = vec3<f32>(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    let t = max(-n.z, 0.0);
    n.x = n.x + select(t, -t, n.x >= 0.0);
    n.y = n.y + select(t, -t, n.y >= 0.0);
    return normalize(n);
}

// The absolute sample index of a G-buffer sample: lattice cell times samples per cell, plus the
// sample's place in the cell. Rows count up the screen, as the lattice does.
fn sample_index(px: vec2<i32>) -> vec2<i32> {
    let gb = G.v[U_GB];
    let ss = vec2<i32>(i32(gb.z), i32(gb.w));
    let lat = vec2<i32>(i32(G.v[U_LATTICE].x), i32(G.v[U_LATTICE].y));
    return vec2<i32>(lat.x * ss.x + px.x, (lat.y + 1) * ss.y - px.y);
}

// The world position of a sample from its absolute index and its exact view distance: nothing here
// depends on where the camera is, or on how the rasteriser rounded. (`camera::sample_world` is the
// CPU twin.)
fn world_exact(px: vec2<i32>, d: f32) -> vec3<f32> {
    let si = sample_index(px);
    // (a turning camera's lattice is shifted from the world-locked one by a phase in cells, zero
    // at rest)
    let ph = G.v[U_TURN + 3u];
    let x = (f32(si.x) + 0.5 + ph.y * G.v[U_GB].z) * G.v[U_CAM_R].w;
    let u = (f32(si.y) - 0.5 + ph.z * G.v[U_GB].w) * G.v[U_CAM_U].w;
    // (along the camera's own right vector, which is (1, 0, 0) at `Orientation::Deg0`)
    return G.v[U_CAM_R].xyz * x + G.v[U_CAM_U].xyz * u + G.v[U_CAM_F].xyz * d;
}

fn light_scale(level: u32) -> f32 {
    let l = min(level, 7u);
    let s = G.v[U_LIGHT_SCALE + (l >> 2u)];
    return s[l & 3u];
}

fn tile_scale(t: vec2<i32>, level: vec2<i32>) -> f32 {
    if (t.x < 0 || t.y < 0 || t.x >= level.x || t.y >= level.y) {
        return 0.0;
    }
    return light_scale(textureLoad(t_tiles, t, 0).r);
}

// The sim's light level as a smooth ramp: the scale table interpolated between the centres of
// the four nearest tiles, never below the tile's own scale, so a dark neighbour does not dim it.
fn ramp_at(q: vec3<f32>, own: f32, level: vec2<i32>) -> f32 {
    let tf = vec2<f32>(q.x - 0.5, -q.z - 0.5);
    let t0 = vec2<i32>(i32(floor(tf.x)), i32(floor(tf.y)));
    let fr = tf - vec2<f32>(f32(t0.x), f32(t0.y));
    let a = tile_scale(t0, level);
    let b = tile_scale(t0 + vec2<i32>(1, 0), level);
    let c = tile_scale(t0 + vec2<i32>(0, 1), level);
    let d = tile_scale(t0 + vec2<i32>(1, 1), level);
    let r = mix(mix(a, b, fr.x), mix(c, d, fr.x), fr.y);
    return max(r, own);
}

// A hash of one 32-bit word: a step of the generator and the RXS-M-XS output function of the PCG
// family of random number generators by Melissa O'Neill.
fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

// A rotation angle for the taps of one sample, from its absolute index and a salt.
fn tap_rot(si: vec2<i32>, salt: u32) -> f32 {
    let h = pcg(pcg(bitcast<u32>(si.x) ^ salt) + bitcast<u32>(si.y));
    return f32(h & 65535u) * (6.2831853 / 65536.0);
}

// Tap `i` of `n` on the unit disc (a Vogel spiral), turned by `rot`.
fn disc(i: u32, n: u32, rot: f32) -> vec2<f32> {
    let r = sqrt((f32(i) + 0.5) / f32(n));
    let a = f32(i) * 2.3999632 + rot;
    return vec2<f32>(cos(a), sin(a)) * r;
}

fn moon_vis(p: vec3<f32>, n: vec3<f32>, rot: f32) -> f32 {
    let m0 = LU.v[L_MAP0];
    let m1 = LU.v[L_MAP1];
    let dir = LU.v[L_MOON_DIR].xyz;
    let pp = p + n * 0.03;
    let u = pp.x - pp.y * m1.x;
    let v = pp.z - pp.y * m1.y;
    let tc = vec2<f32>((u - m0.x) / m0.z, (v - m0.y) / m0.z);
    let size = i32(m0.w);
    let dref = (m1.z - dot(pp, dir)) * m1.w;
    let bias = 0.02 * m1.w;
    var radius_t = 1.5;
    if (LU.v[L_MOON_COL].w > 0.5) {
        // blocker search over about 0.25 m, then a penumbra that grows with the blocker's distance
        var sum = 0.0;
        var cnt = 0.0;
        let reach = 0.25 / m0.z;
        for (var i = 0u; i < 6u; i++) {
            let c = vec2<i32>(floor(tc + disc(i, 6u, rot) * reach));
            if (c.x < 0 || c.y < 0 || c.x >= size || c.y >= size) {
                continue;
            }
            let d = textureLoad(t_moon, c, 0);
            if (d < dref - bias) {
                sum += d;
                cnt += 1.0;
            }
        }
        if (cnt < 0.5) {
            return 1.0;
        }
        let pen = (dref - sum / cnt) / m1.w * LU.v[L_SKY].w;
        radius_t = clamp(pen / m0.z, 1.5, 14.0);
    }
    var lit = 0.0;
    for (var i = 0u; i < 12u; i++) {
        let c = vec2<i32>(floor(tc + disc(i, 12u, rot + 1.1) * radius_t));
        if (c.x < 0 || c.y < 0 || c.x >= size || c.y >= size) {
            lit += 1.0;
            continue;
        }
        lit += select(0.0, 1.0, textureLoad(t_moon, c, 0) >= dref - bias);
    }
    return lit / 12.0;
}

// The face of a cube that a direction lands on, in the order of `shadow::CUBE_FACES`: +x, -x, +y,
// -y, +z, -z.
fn cube_face(v: vec3<f32>) -> i32 {
    let a = abs(v);
    if (a.x >= a.y && a.x >= a.z) {
        return select(1, 0, v.x >= 0.0);
    }
    if (a.y >= a.z) {
        return select(3, 2, v.y >= 0.0);
    }
    return select(5, 4, v.z >= 0.0);
}

// Where `v` lands on `face`: x across and y up, each from -1 to 1 over the face, and the distance
// along the face's axis.
fn face_uv(v: vec3<f32>, face: i32) -> vec3<f32> {
    var right = vec3<f32>(1.0, 0.0, 0.0);
    var up = vec3<f32>(0.0, 1.0, 0.0);
    var fwd = vec3<f32>(0.0, 0.0, 1.0);
    switch (face) {
        case 0: { right = vec3<f32>(0.0, 0.0, -1.0); fwd = vec3<f32>(1.0, 0.0, 0.0); }
        case 1: { right = vec3<f32>(0.0, 0.0, 1.0); fwd = vec3<f32>(-1.0, 0.0, 0.0); }
        case 2: { up = vec3<f32>(0.0, 0.0, -1.0); fwd = vec3<f32>(0.0, 1.0, 0.0); }
        case 3: { up = vec3<f32>(0.0, 0.0, 1.0); fwd = vec3<f32>(0.0, -1.0, 0.0); }
        case 4: { }
        default: { right = vec3<f32>(-1.0, 0.0, 0.0); fwd = vec3<f32>(0.0, 0.0, -1.0); }
    }
    let along = max(dot(v, fwd), 0.000001);
    return vec3<f32>(dot(v, right) / (along * FOV_K), dot(v, up) / (along * FOV_K), along);
}

// Visibility of `p` from a cube light whose published cube was captured at `origin`: the share
// of eight taps that see no nearer surface than the receiver.
fn cube_vis(cube: texture_2d_array<f32>, size: f32, origin: vec3<f32>, p: vec3<f32>, n: vec3<f32>, rot: f32) -> f32 {
    let pp = p + n * 0.04;
    let v = pp - origin;
    let dist = length(v);
    let face = cube_face(v);
    let uv = face_uv(v, face);
    let base = vec2<f32>((uv.x * 0.5 + 0.5) * size, (0.5 - uv.y * 0.5) * size);
    let bias = 0.03 + 0.012 * dist;
    let hi = i32(size) - 1;
    var lit = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let c = vec2<i32>(floor(base + disc(i, 8u, rot) * 1.3));
        let cc = vec2<i32>(clamp(c.x, 0, hi), clamp(c.y, 0, hi));
        let d = textureLoad(cube, cc, face, 0).r;
        lit += select(0.0, 1.0, dist - bias <= d);
    }
    return lit / 8.0;
}

// Radiance of a point light at `p`, before its shadow.
fn point_term(pos: vec3<f32>, radius: f32, col: vec3<f32>, p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let d = pos - p;
    let dist = length(d);
    if (dist >= radius || dist < 0.0001) {
        return vec3<f32>(0.0);
    }
    let ndl = max(dot(n, d / dist), 0.0);
    let a = 1.0 - (dist / radius) * (dist / radius);
    return col * ndl * a * a;
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(frag.xy);
    let nm = textureLoad(t_nm, c, 0);
    if (nm.w < 0.5) {
        return vec4<f32>(0.0);
    }
    let n = oct_decode(nm.xy);
    let p = world_exact(c, textureLoad(t_exact, c, 0).r);
    // The tile a surface point belongs to: nudged a little inwards along the normal, so a
    // wall's face belongs to the wall's own tile. Tile rows grow south, world z grows north.
    let q = p - n * 0.01;
    let tile = vec2<i32>(i32(floor(q.x)), i32(floor(-q.z)));
    let level = vec2<i32>(i32(G.v[U_LEVEL].x), i32(G.v[U_LEVEL].y));
    if (tile.x < 0 || tile.y < 0 || tile.x >= level.x || tile.y >= level.y) {
        return vec4<f32>(0.0);
    }
    let t = textureLoad(t_tiles, tile, 0);
    if (t.g == 0u) {
        return vec4<f32>(0.0);
    }
    if (t.r == 0u) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.25);
    }
    let alb = textureLoad(t_alb, c, 0).rgb;
    let flags = u32(LU.v[L_MOON_DIR].w);
    let si = sample_index(c);

    var irr = LU.v[L_SKY].rgb;

    // The moon.
    let ndm = max(dot(n, LU.v[L_MOON_DIR].xyz), 0.0);
    if (ndm > 0.0) {
        var vis = 1.0;
        if ((flags & F_MOON_SHADOW) != 0u) {
            vis = moon_vis(p, n, tap_rot(si, 1u));
        }
        irr += LU.v[L_MOON_COL].rgb * ndm * vis;
    }

    // The torch: its published cube, measured from the origin it was captured at.
    if ((flags & F_TORCH_ON) != 0u) {
        let tl = point_term(LU.v[L_TORCH].xyz, LU.v[L_TORCH].w, LU.v[L_TORCH_COL].rgb, p, n);
        if (dot(tl, tl) > 0.0) {
            var vis = 1.0;
            if ((flags & F_TORCH_CUBE) != 0u && (flags & F_CUBE_SHADOWS) != 0u) {
                vis = cube_vis(t_torch, LU.v[L_TORCH_COL].w, LU.v[L_TORCH_ORG].xyz, p, n, tap_rot(si, 2u));
            }
            irr += tl * vis;
        }
    }

    // The furnace: the minimum of its static cube and its characters cube.
    if ((flags & F_FURN_ON) != 0u) {
        let fl = point_term(LU.v[L_FURN].xyz, LU.v[L_FURN].w, LU.v[L_FURN_COL].rgb, p, n);
        if (dot(fl, fl) > 0.0) {
            var vis = 1.0;
            if ((flags & F_CUBE_SHADOWS) != 0u) {
                if ((flags & F_FURN_STATIC) != 0u) {
                    vis = cube_vis(t_fstatic, LU.v[L_FURN_COL].w, LU.v[L_FURN_ORG].xyz, p, n, tap_rot(si, 3u));
                }
                if ((flags & F_FURN_CHARS) != 0u) {
                    vis = min(vis, cube_vis(t_fchars, LU.v[L_FURN_ORG].w, LU.v[L_FURN_CORG].xyz, p, n, tap_rot(si, 4u)));
                }
            }
            irr += fl * vis;
        }
    }

    // Accent lights: unshadowed, up to six.
    for (var i = 0u; i < 6u; i++) {
        let a = LU.v[L_ACC + 2u * i];
        if (a.w > 0.0) {
            irr += point_term(a.xyz, a.w, LU.v[L_ACC + 2u * i + 1u].rgb, p, n);
        }
    }

    // A live tile never reads dimmer than the remembered layer: a shadowed tile that the rules
    // light is still a lit tile.
    let ramp = ramp_at(q, light_scale(t.r), level);
    return vec4<f32>(max(alb * irr * ramp, LIVE_FLOOR), 1.0);
}
