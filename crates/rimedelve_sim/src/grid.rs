//! Grid geometry: dimensions, positions and facings.

/// Size of the simulation volume in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dims {
    pub w: u16,
    pub h: u16,
    pub d: u16,
}

/// A cell coordinate. `x` grows east, `y` grows south, `z` grows upward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pos {
    pub x: u16,
    pub y: u16,
    pub z: u16,
}

/// A compass facing on the horizontal plane. `N` is `y - 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Facing {
    N,
    E,
    S,
    W,
}

impl Dims {
    /// Number of cells, computed without overflow.
    pub fn len(self) -> u64 {
        u64::from(self.w) * u64::from(self.h) * u64::from(self.d)
    }

    /// True when the volume holds no cells.
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Whether `p` lies inside the volume.
    pub fn contains(self, p: Pos) -> bool {
        p.x < self.w && p.y < self.h && p.z < self.d
    }

    /// Storage index `x + w * (y + h * z)`, or `None` when `p` is outside.
    pub fn index(self, p: Pos) -> Option<usize> {
        if !self.contains(p) {
            return None;
        }
        let (w, h) = (usize::from(self.w), usize::from(self.h));
        Some(usize::from(p.x) + w * (usize::from(p.y) + h * usize::from(p.z)))
    }
}

impl Pos {
    /// The cell one step away in `facing`, or `None` when it would leave `dims`.
    pub fn neighbour(self, facing: Facing, dims: Dims) -> Option<Pos> {
        let next = match facing {
            Facing::N => Pos {
                y: self.y.checked_sub(1)?,
                ..self
            },
            Facing::S => Pos {
                y: self.y.checked_add(1)?,
                ..self
            },
            Facing::E => Pos {
                x: self.x.checked_add(1)?,
                ..self
            },
            Facing::W => Pos {
                x: self.x.checked_sub(1)?,
                ..self
            },
        };
        dims.contains(next).then_some(next)
    }
}

impl Facing {
    pub fn left(self) -> Facing {
        match self {
            Facing::N => Facing::W,
            Facing::W => Facing::S,
            Facing::S => Facing::E,
            Facing::E => Facing::N,
        }
    }

    pub fn right(self) -> Facing {
        match self {
            Facing::N => Facing::E,
            Facing::E => Facing::S,
            Facing::S => Facing::W,
            Facing::W => Facing::N,
        }
    }

    pub fn opposite(self) -> Facing {
        self.left().left()
    }

    /// `N` = 0, `E` = 1, `S` = 2, `W` = 3.
    pub fn index(self) -> u8 {
        match self {
            Facing::N => 0,
            Facing::E => 1,
            Facing::S => 2,
            Facing::W => 3,
        }
    }

    /// Inverse of [`Facing::index`]; values above 3 read as `W`.
    pub fn from_index(i: u8) -> Facing {
        match i {
            0 => Facing::N,
            1 => Facing::E,
            2 => Facing::S,
            _ => Facing::W,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facing_turns_and_deltas() {
        assert_eq!(Facing::N.right(), Facing::E);
        assert_eq!(Facing::N.left(), Facing::W);
        assert_eq!(Facing::W.right(), Facing::N);
        assert_eq!(Facing::E.opposite(), Facing::W);
        assert_eq!(Facing::N.index(), 0);
        assert_eq!(Facing::from_index(3), Facing::W);
        assert_eq!(Facing::from_index(7), Facing::W);
    }

    #[test]
    fn north_is_y_minus_one_and_edges_return_none() {
        let dims = Dims { w: 3, h: 3, d: 1 };
        let mid = Pos { x: 1, y: 1, z: 0 };
        assert_eq!(
            mid.neighbour(Facing::N, dims),
            Some(Pos { x: 1, y: 0, z: 0 })
        );
        assert_eq!(
            mid.neighbour(Facing::S, dims),
            Some(Pos { x: 1, y: 2, z: 0 })
        );
        assert_eq!(
            mid.neighbour(Facing::E, dims),
            Some(Pos { x: 2, y: 1, z: 0 })
        );
        assert_eq!(
            mid.neighbour(Facing::W, dims),
            Some(Pos { x: 0, y: 1, z: 0 })
        );
        let corner = Pos { x: 0, y: 0, z: 0 };
        assert_eq!(corner.neighbour(Facing::N, dims), None);
        assert_eq!(corner.neighbour(Facing::W, dims), None);
        let far = Pos { x: 2, y: 2, z: 0 };
        assert_eq!(far.neighbour(Facing::S, dims), None);
        assert_eq!(far.neighbour(Facing::E, dims), None);
        let max = Pos {
            x: u16::MAX,
            y: 0,
            z: 0,
        };
        assert_eq!(
            max.neighbour(
                Facing::E,
                Dims {
                    w: u16::MAX,
                    h: 1,
                    d: 1
                }
            ),
            None
        );
    }

    #[test]
    fn index_is_x_plus_w_times_y_plus_h_times_z() {
        let dims = Dims { w: 4, h: 3, d: 2 };
        assert_eq!(dims.index(Pos { x: 0, y: 0, z: 0 }), Some(0));
        assert_eq!(dims.index(Pos { x: 3, y: 0, z: 0 }), Some(3));
        assert_eq!(dims.index(Pos { x: 0, y: 1, z: 0 }), Some(4));
        assert_eq!(dims.index(Pos { x: 0, y: 0, z: 1 }), Some(12));
        assert_eq!(dims.index(Pos { x: 3, y: 2, z: 1 }), Some(23));
        assert_eq!(dims.index(Pos { x: 4, y: 0, z: 0 }), None);
        assert_eq!(dims.index(Pos { x: 0, y: 3, z: 0 }), None);
        assert_eq!(dims.index(Pos { x: 0, y: 0, z: 2 }), None);
    }
}
