// Cell gather: one fragment per glyph cell reads SSX x SSY G-buffer samples, picks the front-most
// covered sample as the reference surface, splits the samples into the same surface and others
// (outline and joint detection), and reduces the picture to a 2 x 3 zone luminance vector. The
// picture is the unlit albedo for a fixed material (the glyph never depends on the light) and for
// every remembered cell, and the tone-mapped lit radiance for a lit-shape material on a live cell.
// The previous frame plays no part here: the smooth pass blends it in.
//
// The three targets, 32 bytes a cell:
//   za (Rgba16Float): zones 0 to 3
//   zb (Rgba16Float): zones 4 and 5, the albedo mean, the zone tag
//   pos (Rgba32Float): the world position of the reference sample, the packed flags
//
// The zone tag is `kind + 4 * live + 8 * material`, or -1 for no surface. Kind is 0 for zones from
// the albedo and 1 for zones from the lit picture; live is 1 on a live tile and 0 on a remembered
// one. The smooth pass keeps history only across the same tag, and adds 2 when it seeds the cell.
//
// The flags are 0 for a cell no surface covers, and else 1 plus these bits:
//   0 to 6: the reference sample's index in the cell
//   7 to 14: its material
//   15: the cell is an edge; 16: it is a joint
//   17 to 19: the edge kind: 1 horizontal, 2 vertical, 3 leaning like a backslash, 4 leaning like a
//             slash, 5 a junction of three or more surfaces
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

@group(1) @binding(0) var t_nm: texture_2d<f32>;
// The exact view distance of each sample in metres. The gather reads this, not the depth buffer, so
// a pan does not change one bit of a position built from it.
@group(1) @binding(1) var t_exact: texture_2d<f32>;
@group(1) @binding(2) var t_alb: texture_2d<f32>;
// The lit radiance (alpha: 0 nothing, 0.25 remembered, 1 live) and the vocabulary: a lit-shape
// material's zones come from the lit picture on a live cell.
@group(1) @binding(3) var t_lit: texture_2d<f32>;
@group(1) @binding(4) var t_vocab: texture_2d<u32>;

override SSX: u32 = 6u;
override SSY: u32 = 12u;

const LW: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
const PI: f32 = 3.14159265;
// The vocabulary table's column of the glyph source (scene::materials::COL_SOURCE).
const COL_SOURCE: u32 = 84u;

struct GOut {
    @location(0) za: vec4<f32>,
    @location(1) zb: vec4<f32>,
    @location(2) pos: vec4<f32>,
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

fn oct_decode(e: vec2<f32>) -> vec3<f32> {
    let f = e * 2.0 - 1.0;
    var n = vec3<f32>(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    let t = max(-n.z, 0.0);
    n.x = n.x + select(t, -t, n.x >= 0.0);
    n.y = n.y + select(t, -t, n.y >= 0.0);
    return normalize(n);
}

// The absolute sample index of a G-buffer sample: lattice cell times samples per cell, plus the
// sample's place in the cell. Rows count up the screen.
fn sample_index(px: vec2<i32>) -> vec2<i32> {
    let gb = G.v[U_GB];
    let ss = vec2<i32>(i32(gb.z), i32(gb.w));
    let lat = vec2<i32>(i32(G.v[U_LATTICE].x), i32(G.v[U_LATTICE].y));
    return vec2<i32>(lat.x * ss.x + px.x, (lat.y + 1) * ss.y - px.y);
}

// The world position of a sample from its absolute index and its exact view distance: the same code
// as light.wgsl's `world_exact`. `camera::sample_world` is the CPU twin.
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

// The face of a normal: 0 and 1 for plus and minus x, 2 and 3 for y, 4 and 5 for z, by the axis
// the normal leans on most.


@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> GOut {
    var o: GOut;
    o.za = vec4<f32>(0.0);
    o.zb = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    o.pos = vec4<f32>(0.0);
    let c = vec2<i32>(frag.xy);
    let base = c * vec2<i32>(i32(SSX), i32(SSY));
    // 1. the front-most covered sample is the reference surface
    var best_d = 1.0e30;
    var bi = -1;
    for (var j = 0u; j < SSY; j++) {
        for (var i = 0u; i < SSX; i++) {
            let p = base + vec2<i32>(i32(i), i32(j));
            if (textureLoad(t_nm, p, 0).w < 0.5) {
                continue;
            }
            let d = textureLoad(t_exact, p, 0).r;
            if (d < best_d) {
                best_d = d;
                bi = i32(j * SSX + i);
            }
        }
    }
    if (bi < 0) {
        return o;
    }
    let pr = base + vec2<i32>(bi % i32(SSX), bi / i32(SSX));
    let nr4 = textureLoad(t_nm, pr, 0);
    let nr = oct_decode(nr4.xy);
    let matr = u32(nr4.z * 255.0 + 0.5);
    let posr = world_exact(pr, best_d);
    // A lit-shape material's live cell takes its zones from the lit picture; a fixed material, and
    // every remembered cell, from the unlit albedo. A lit-shape material can be told to do the same
    // while the camera turns, so a shadow edge sliding over a cell cannot change its glyph.
    let use_lit = textureLoad(t_vocab, vec2<i32>(i32(COL_SOURCE), i32(matr)), 0).r == 1u
        && textureLoad(t_lit, pr, 0).a >= 0.5
        && G.v[U_TURN + 2u].z < 0.5;
    let cam_r = G.v[U_CAM_R];
    let cam_u = G.v[U_CAM_U];
    let cam_f = G.v[U_CAM_F];
    let tol = 0.03 + 0.15 * cam_u.w * f32(SSY);
    let tol_joint = 0.17;

    var zs = array<f32, 6>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    var za_sum = array<f32, 6>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    var zc = array<f32, 6>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    var c_a = vec2<f32>(0.0);
    var c_b = vec2<f32>(0.0);
    var n_a = 0.0;
    var n_b = 0.0;
    var n_q = 0.0;
    var o1n = vec3<f32>(0.0);
    var o1m = 0u;
    var have_o1 = false;
    var c_c = vec2<f32>(0.0);
    var n_c = 0.0;
    for (var j = 0u; j < SSY; j++) {
        for (var i = 0u; i < SSX; i++) {
            let p = base + vec2<i32>(i32(i), i32(j));
            let n4 = textureLoad(t_nm, p, 0);
            let lc = (vec2<f32>(f32(i), f32(j)) + 0.5) / vec2<f32>(f32(SSX), f32(SSY)) - 0.5;
            if (n4.w < 0.5) {
                c_b += lc;
                n_b += 1.0;
                continue;
            }
            let zi = ((j * 3u) / SSY) * 2u + (i * 2u) / SSX;
            let d = textureLoad(t_exact, p, 0).r;
            let dn = oct_decode(n4.xy);
            let m = u32(n4.z * 255.0 + 0.5);
            // this sample's world offset from the reference, analytically (orthographic)
            let dx = f32(p.x - pr.x) * cam_r.w;
            let dy = -f32(p.y - pr.y) * cam_u.w;
            let dz = d - best_d;
            let dw = cam_r.xyz * dx + cam_u.xyz * dy + cam_f.xyz * dz;
            let same = (m == matr) && dot(dn, nr) > 0.5 && abs(dot(dw, nr)) < tol;
            let alb_l = dot(textureLoad(t_alb, p, 0).rgb, LW);
            var pic_l = alb_l;
            if (use_lit) {
                let l4 = textureLoad(t_lit, p, 0);
                if (l4.a >= 0.5) {
                    pic_l = dot(tone(l4.rgb), LW);
                }
            }
            zs[zi] += pic_l;
            za_sum[zi] += alb_l;
            zc[zi] += 1.0;
            if (same) {
                c_a += lc;
                n_a += 1.0;
            } else {
                if (m == matr && dot(dn, nr) > 0.85 && abs(dot(dw, nr)) < tol_joint) {
                    n_q += 1.0;
                }
                c_b += lc;
                n_b += 1.0;
                if (!have_o1) {
                    have_o1 = true;
                    o1n = dn;
                    o1m = m;
                } else if (m != o1m || dot(dn, o1n) < 0.5) {
                    c_c += lc;
                    n_c += 1.0;
                }
            }
        }
    }
    let n_total = f32(SSX * SSY);
    let edge_min = max(1.0, floor(n_total * 0.14 + 0.5));
    var is_edge = n_b >= edge_min && n_a >= 1.0;
    let is_joint = is_edge && (n_b - n_q) < edge_min && nr.y > 0.75;
    if (is_joint) {
        is_edge = false;
    }
    var edge_kind = 0u;
    if (is_edge) {
        let cam = c_a / max(n_a, 1.0);
        // the direction from the reference surface to the rest, in cell pixels, and its
        // tangent: the line the edge draws
        let d = (c_b / max(n_b, 1.0) - cam) * G.v[U_DEV].xy;
        let t = vec2<f32>(-d.y, d.x);
        var ang = atan2(t.y, t.x);
        if (ang < 0.0) {
            ang += PI;
        }
        if (n_c >= 2.0 && n_b - n_c >= 2.0) {
            edge_kind = 5u;
        } else if (ang < 0.38 || ang > 2.76) {
            edge_kind = 1u;
        } else if (ang > 1.18 && ang < 1.96) {
            edge_kind = 2u;
        } else if (ang < 1.57) {
            edge_kind = 3u;
        } else {
            edge_kind = 4u;
        }
    }
    // a zone no covered sample reaches (a cell cut by the edge of the picture) takes the mean
    // of the zones that are covered, so it never reads as a dark band to the shape fit
    var lz = array<f32, 6>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    var sum_pic = 0.0;
    var sum_alb = 0.0;
    var covered = 0.0;
    for (var k = 0; k < 6; k++) {
        if (zc[k] > 0.0) {
            lz[k] = zs[k] / zc[k];
            sum_pic += lz[k];
            sum_alb += za_sum[k] / zc[k];
            covered += 1.0;
        }
    }
    let mean_pic = sum_pic / max(covered, 1.0);
    let mean_alb = sum_alb / max(covered, 1.0);
    for (var k = 0; k < 6; k++) {
        if (zc[k] == 0.0) {
            lz[k] = mean_pic;
        }
    }
    o.za = vec4<f32>(lz[0], lz[1], lz[2], lz[3]);
    // the tag: the surface and its visibility, so history never crosses a change of either
    let live = textureLoad(t_lit, pr, 0).a >= 0.5;
    let tag = select(0u, 1u, use_lit) + select(0u, 4u, live) + (matr << 3u);
    o.zb = vec4<f32>(lz[4], lz[5], mean_alb, f32(tag));
    let packed = u32(bi) | (matr << 7u) | (select(0u, 1u, is_edge) << 15u) | (select(0u, 1u, is_joint) << 16u) | (edge_kind << 17u);
    o.pos = vec4<f32>(posr, f32(packed) + 1.0);
    return o;
}
