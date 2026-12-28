//! Kit geometry: instanced meshes and the per-instance data the G-buffer pass reads.
//!
//! One vertex buffer per mesh (position and normal, interleaved), one instance-rate vertex buffer
//! (transform and material). The kit has one piece, the unit box, which the debug dressing scales
//! into floor slabs, walls and figure stand-ins.

use super::math::V3;

/// Floats per vertex: position then normal.
pub const VERTEX_FLOATS: usize = 6;
/// Bytes per vertex.
pub const VERTEX_STRIDE: u64 = 24;
/// Bytes per instance: position (12), yaw (4), scale (12), packed material and tint (4).
pub const INSTANCE_STRIDE: u64 = 32;

/// A triangle mesh, indexed.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    /// Position (3) and normal (3), interleaved.
    pub verts: Vec<f32>,
    /// Triangle list.
    pub indices: Vec<u32>,
}

impl Mesh {
    /// Triangles in the mesh.
    pub fn tris(&self) -> u32 {
        u32::try_from(self.indices.len() / 3).unwrap_or(0)
    }
}

/// A unit cube centred on the origin, each face cut into `n x n` quads.
pub fn box_mesh(n: u32) -> Mesh {
    let n = n.max(1);
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    // (normal, tangent a, tangent b) per face, wound so the normal is the front side
    let axes: [(V3, V3, V3); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    for (nrm, a, b) in axes {
        let base = u32::try_from(verts.len() / VERTEX_FLOATS).unwrap_or(0);
        for j in 0..=n {
            for i in 0..=n {
                let s = i as f32 / n as f32 - 0.5;
                let t = j as f32 / n as f32 - 0.5;
                for k in 0..3 {
                    verts.push(nrm[k] * 0.5 + a[k] * s + b[k] * t);
                }
                verts.extend_from_slice(&nrm);
            }
        }
        for j in 0..n {
            for i in 0..n {
                let i0 = base + j * (n + 1) + i;
                let i1 = i0 + 1;
                let i2 = i0 + n + 1;
                let i3 = i2 + 1;
                indices.extend_from_slice(&[i0, i1, i2, i1, i3, i2]);
            }
        }
    }
    Mesh { verts, indices }
}

/// The piece id of the unit box, the only kit piece.
pub const KIT_BOX: u8 = 0;
/// How many kit meshes there are.
pub const KINDS: usize = 1;

/// The kit's meshes, indexed by piece id.
pub fn kit_meshes() -> Vec<Mesh> {
    vec![box_mesh(1)]
}

/// One placed kit piece.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inst {
    /// World position of the piece's centre.
    pub pos: V3,
    /// Rotation about the vertical axis, radians.
    pub yaw: f32,
    /// Extent along each axis (the unit mesh is scaled by it).
    pub scale: V3,
    /// Material id (`scene::materials`).
    pub mat: u8,
    /// A brightness variation byte; 128 leaves the albedo as it is.
    pub tint: u8,
    /// Kit piece id.
    pub kind: u8,
}

impl Inst {
    /// An axis-aligned box piece.
    pub fn boxed(mat: u8, tint: u8, pos: V3, scale: V3) -> Inst {
        Inst {
            pos,
            yaw: 0.0,
            scale,
            mat,
            tint,
            kind: KIT_BOX,
        }
    }

    /// A conservative bounding-sphere radius, for culling on the CPU.
    pub fn radius(&self) -> f32 {
        0.5 * (self.scale[0] * self.scale[0]
            + self.scale[1] * self.scale[1]
            + self.scale[2] * self.scale[2])
            .sqrt()
    }

    /// Appends the instance's `INSTANCE_STRIDE` bytes.
    pub fn write(&self, out: &mut Vec<u8>) {
        for v in self.pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.yaw.to_le_bytes());
        for v in self.scale {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let packed = u32::from(self.mat) | (u32::from(self.tint) << 8);
        out.extend_from_slice(&packed.to_le_bytes());
    }
}

/// Instances grouped by kit piece into one byte stream, with the draw ranges.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Batch {
    /// Instance data, `INSTANCE_STRIDE` bytes each.
    pub bytes: Vec<u8>,
    /// `(kit piece, first instance, instance count)`, one draw each.
    pub ranges: Vec<(u8, u32, u32)>,
}

impl Batch {
    /// Groups `insts` by kit piece; within a piece the order is the input's.
    pub fn new(insts: &[Inst]) -> Batch {
        let mut bytes = Vec::with_capacity(insts.len() * INSTANCE_STRIDE as usize);
        let mut ranges = Vec::new();
        let mut first = 0_u32;
        for kind in 0..KINDS {
            let kind = u8::try_from(kind).unwrap_or(0);
            let mut n = 0_u32;
            for inst in insts.iter().filter(|i| i.kind == kind) {
                inst.write(&mut bytes);
                n += 1;
            }
            if n > 0 {
                ranges.push((kind, first, n));
                first += n;
            }
        }
        Batch { bytes, ranges }
    }

    /// Draw calls.
    pub fn draws(&self) -> u32 {
        u32::try_from(self.ranges.len()).unwrap_or(0)
    }

    /// Triangles drawn, over all instances.
    pub fn tris(&self, meshes: &[Mesh]) -> u64 {
        self.ranges
            .iter()
            .map(|(k, _, n)| {
                u64::from(*n) * u64::from(meshes.get(usize::from(*k)).map_or(0, Mesh::tris))
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_has_twelve_triangles_and_unit_extent() {
        let m = box_mesh(1);
        assert_eq!(m.tris(), 12);
        assert_eq!(m.verts.len(), 24 * VERTEX_FLOATS);
        for v in m.verts.chunks(VERTEX_FLOATS) {
            assert!(v[..3].iter().all(|c| c.abs() <= 0.5 + 1e-6));
            let n = (v[3] * v[3] + v[4] * v[4] + v[5] * v[5]).sqrt();
            assert!((n - 1.0).abs() < 1e-6, "unit normals");
        }
        assert_eq!(box_mesh(3).tris(), 6 * 9 * 2);
    }

    #[test]
    fn box_faces_wind_counter_clockwise_outwards() {
        // The geometric normal of every triangle points the way its vertex normals do.
        let m = box_mesh(2);
        for t in m.indices.chunks(3) {
            let p = |i: u32| {
                let o = i as usize * VERTEX_FLOATS;
                [m.verts[o], m.verts[o + 1], m.verts[o + 2]]
            };
            let n = |i: u32| {
                let o = i as usize * VERTEX_FLOATS + 3;
                [m.verts[o], m.verts[o + 1], m.verts[o + 2]]
            };
            let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
            let g = super::super::math::cross(
                super::super::math::sub(b, a),
                super::super::math::sub(c, a),
            );
            assert!(super::super::math::dot(g, n(t[0])) > 0.0, "{t:?}");
        }
    }

    #[test]
    fn a_batch_is_one_range_per_piece_and_stride_exact() {
        let insts = [
            Inst::boxed(1, 128, [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
            Inst::boxed(2, 128, [1.0, 0.0, 0.0], [1.0, 2.0, 1.0]),
        ];
        let b = Batch::new(&insts);
        assert_eq!(b.bytes.len(), 2 * INSTANCE_STRIDE as usize);
        assert_eq!(b.ranges, vec![(KIT_BOX, 0, 2)]);
        assert_eq!(b.draws(), 1);
        assert_eq!(b.tris(&kit_meshes()), 24);
        assert_eq!(Batch::new(&[]).draws(), 0);
        let mut one = Vec::new();
        insts[1].write(&mut one);
        assert_eq!(&b.bytes[32..], &one[..]);
        // the packed word: material in the low byte, tint in the second
        assert_eq!(
            u32::from_le_bytes([one[28], one[29], one[30], one[31]]),
            2 | (128 << 8)
        );
    }
}
