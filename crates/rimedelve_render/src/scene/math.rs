//! Plain `f32` vector and matrix maths for the scene, with no maths crate. Matrices are
//! column-major, as WGSL reads them. The game and its sim use whole numbers only, and nothing
//! computed here flows back to them.

/// A 4 x 4 matrix, column-major.
pub type Mat4 = [f32; 16];
/// A 3-vector.
pub type V3 = [f32; 3];

/// The identity matrix.
pub const IDENTITY: Mat4 = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// Dot product.
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `a - b`.
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `a + b`.
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// `a * s`.
pub fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// The unit vector along `a`; the zero vector stays zero.
pub fn norm(a: V3) -> V3 {
    let len = dot(a, a).sqrt();
    if len < 1e-9 {
        return [0.0; 3];
    }
    scale(a, 1.0 / len)
}

/// Cross product.
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// An orthographic view-projection from a basis. Row-wise, with `o` the origin:
/// `x' = r.(p - o) * sx`, `y' = u.(p - o) * sy`, `z' = (f.(p - o) + dz) * sz`, `w' = 1`.
pub fn ortho_basis(basis: [V3; 3], o: V3, scales: [f32; 3], dz: f32) -> Mat4 {
    let [r, u, f] = basis;
    let [sx, sy, sz] = scales;
    from_rows([
        [r[0] * sx, r[1] * sx, r[2] * sx, -dot(r, o) * sx],
        [u[0] * sy, u[1] * sy, u[2] * sy, -dot(u, o) * sy],
        [f[0] * sz, f[1] * sz, f[2] * sz, (-dot(f, o) + dz) * sz],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// The exact inverse of [`ortho_basis`] for an orthonormal basis: from clip space back to the
/// world, with no general matrix inverse (so no rounding from a cofactor expansion).
pub fn ortho_basis_inverse(basis: [V3; 3], o: V3, scales: [f32; 3], dz: f32) -> Mat4 {
    let [r, u, f] = basis;
    let [sx, sy, sz] = scales;
    // p = o + r * (x / sx) + u * (y / sy) + f * (z / sz - dz)
    let (ix, iy, iz) = (1.0 / sx, 1.0 / sy, 1.0 / sz);
    from_rows([
        [r[0] * ix, u[0] * iy, f[0] * iz, o[0] - f[0] * dz],
        [r[1] * ix, u[1] * iy, f[1] * iz, o[1] - f[1] * dz],
        [r[2] * ix, u[2] * iy, f[2] * iz, o[2] - f[2] * dz],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// A column-major matrix from four rows.
pub fn from_rows(rows: [[f32; 4]; 4]) -> Mat4 {
    let mut m = [0.0; 16];
    for (r, row) in rows.iter().enumerate() {
        for (c, value) in row.iter().enumerate() {
            m[c * 4 + r] = *value;
        }
    }
    m
}

/// `m * (p, 1)`, dropping `w`.
pub fn transform_point(m: &Mat4, p: V3) -> V3 {
    let at = |row: usize| m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row];
    [at(0), at(1), at(2)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ortho_inverse_undoes_the_ortho_matrix() {
        let ph = 50.0_f32.to_radians();
        let basis = [
            [1.0, 0.0, 0.0],
            [0.0, ph.cos(), ph.sin()],
            [0.0, -ph.sin(), ph.cos()],
        ];
        let o = [3.0, 0.5, -7.0];
        let scales = [0.25, 0.5, 1.0 / 120.0];
        let m = ortho_basis(basis, o, scales, 60.0);
        let inv = ortho_basis_inverse(basis, o, scales, 60.0);
        for p in [[0.0, 0.0, 0.0], [10.0, 2.0, -3.0], [-4.5, 1.25, 9.0]] {
            let back = transform_point(&inv, transform_point(&m, p));
            for k in 0..3 {
                assert!((back[k] - p[k]).abs() < 1e-4, "{p:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn vectors_behave() {
        assert_eq!(cross([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
        assert!((dot(norm([3.0, 4.0, 0.0]), [1.0, 0.0, 0.0]) - 0.6).abs() < 1e-6);
        assert_eq!(norm([0.0; 3]), [0.0; 3], "no NaN from a zero vector");
    }
}
