//! Distance rules: how far apart two cells are for noticing, shooting and
//! thermal sight (`range`), what stands on the line between them
//! (`line_walls`, `shot_clear`), and how far a walker must go (`PathField`).
//!
//! Integers only. Nothing here panics at the edge of the grid or at
//! `u16::MAX` coordinates.

use std::collections::VecDeque;

use rimedelve_proto::Compass;
use rimedelve_sim::{Pos, Sim};

use crate::game::{lane, lane_by};

/// Chebyshev distance: a diagonal counts 1. Cells on different floors are
/// `u32::MAX` apart.
pub fn range(a: Pos, b: Pos) -> u32 {
    if a.z != b.z {
        return u32::MAX;
    }
    u32::from(a.x.abs_diff(b.x)).max(u32::from(a.y.abs_diff(b.y)))
}

/// The integer Bresenham line from one cell to another, one cell per call,
/// the first cell excluded and the last included. Coordinates stay in `i32`,
/// so a line between `u16::MAX` corners cannot overflow.
struct Line {
    x: i32,
    y: i32,
    x1: i32,
    y1: i32,
    dx: i32,
    sx: i32,
    dy: i32,
    sy: i32,
    err: i32,
}

impl Line {
    fn new(from: Pos, to: Pos) -> Line {
        let (x, y) = (i32::from(from.x), i32::from(from.y));
        let (x1, y1) = (i32::from(to.x), i32::from(to.y));
        let dx = (x1 - x).abs();
        let sx = if x < x1 { 1 } else { -1 };
        let dy = -(y1 - y).abs();
        let sy = if y < y1 { 1 } else { -1 };
        Line {
            x,
            y,
            x1,
            y1,
            dx,
            sx,
            dy,
            sy,
            err: dx + dy,
        }
    }
}

impl Iterator for Line {
    type Item = (i32, i32);

    fn next(&mut self) -> Option<(i32, i32)> {
        if (self.x, self.y) == (self.x1, self.y1) {
            return None;
        }
        let e2 = 2 * self.err;
        if e2 >= self.dy {
            self.err += self.dy;
            self.x += self.sx;
        }
        if e2 <= self.dx {
            self.err += self.dx;
            self.y += self.sy;
        }
        Some((self.x, self.y))
    }
}

/// The cell at `(x, y)` on floor `z`, or `None` when it is outside `u16`.
fn cell(x: i32, y: i32, z: u16) -> Option<Pos> {
    Some(Pos {
        x: u16::try_from(x).ok()?,
        y: u16::try_from(y).ok()?,
        z,
    })
}

/// The compass direction of a single step `(dx, dy)`, or `None` for anything
/// that is not one step.
fn compass_of_step(dx: i32, dy: i32) -> Option<Compass> {
    Compass::ALL.iter().copied().find(|c| c.delta() == (dx, dy))
}

/// Solid cells strictly between `from` and `to` on the integer Bresenham line
/// from the first to the second. A cell outside the grid counts as solid.
/// Different floors are `u32::MAX`.
pub fn line_walls(sim: &Sim, from: Pos, to: Pos) -> u32 {
    if from.z != to.z {
        return u32::MAX;
    }
    let mut walls: u32 = 0;
    for (x, y) in Line::new(from, to) {
        if (x, y) == (i32::from(to.x), i32::from(to.y)) {
            break;
        }
        let solid = cell(x, y, from.z).is_none_or(|p| sim.is_solid(p));
        if solid {
            walls = walls.saturating_add(1);
        }
    }
    walls
}

/// The line of fire: the same line as [`line_walls`], clear only when no solid
/// cell lies strictly between and no step of it is a diagonal past the corner
/// of a wall. Different floors are not clear. The line is not symmetric, so
/// callers always ask from the party to the shooter.
pub fn shot_clear(sim: &Sim, from: Pos, to: Pos) -> bool {
    if from.z != to.z {
        return false;
    }
    let mut previous = from;
    for (x, y) in Line::new(from, to) {
        let Some(next) = cell(x, y, from.z) else {
            return false;
        };
        if next != to && sim.is_solid(next) {
            return false;
        }
        let dx = i32::from(next.x) - i32::from(previous.x);
        let dy = i32::from(next.y) - i32::from(previous.y);
        if dx != 0 && dy != 0 {
            let Some(dir) = compass_of_step(dx, dy) else {
                return false;
            };
            if lane(sim, previous, dir).is_none() {
                return false;
            }
        }
        previous = next;
    }
    true
}

/// Walking distances to a goal, over the cells a move can reach (the corner
/// rule applies), kept in a `(2 * depth + 1)` square window around the goal so
/// its size does not depend on the level.
pub struct PathField {
    goal: Pos,
    depth: u8,
    side: usize,
    /// Steps to the goal, `NONE` where unreached.
    steps: Vec<u16>,
}

const NONE: u16 = u16::MAX;

impl PathField {
    /// Breadth-first from `goal`, in compass order, out to `depth` steps.
    pub fn new(sim: &Sim, goal: Pos, depth: u8) -> PathField {
        PathField::with_walk(sim, goal, depth, &|p| sim.is_solid(p), &|_| false)
    }

    /// [`PathField::new`] for a walker with its own rules. A `blocked` cell is like
    /// a wall: the walker cannot enter it or cut its corner (for an enemy, solid
    /// cells and liquid water). It cannot enter a `no_stand` cell either, but it can
    /// cut its corner (for an enemy, stairs). The search starts at the goal whatever
    /// that cell is, so a party that stands on a stair can still be reached.
    pub fn with_walk(
        sim: &Sim,
        goal: Pos,
        depth: u8,
        blocked: &dyn Fn(Pos) -> bool,
        no_stand: &dyn Fn(Pos) -> bool,
    ) -> PathField {
        let side = 2 * usize::from(depth) + 1;
        let mut field = PathField {
            goal,
            depth,
            side,
            steps: vec![NONE; side * side],
        };
        if let Some(i) = field.slot(goal) {
            field.steps[i] = 0;
        }
        let mut queue = VecDeque::new();
        queue.push_back((goal, 0u16));
        while let Some((at, steps)) = queue.pop_front() {
            if steps >= u16::from(depth) {
                continue;
            }
            for dir in Compass::ALL {
                let Some(next) = lane_by(sim.dims(), blocked, at, dir) else {
                    continue;
                };
                if blocked(next) || no_stand(next) {
                    continue;
                }
                let Some(i) = field.slot(next) else {
                    continue;
                };
                if field.steps[i] == NONE {
                    field.steps[i] = steps + 1;
                    queue.push_back((next, steps + 1));
                }
            }
        }
        field
    }

    /// The window slot of `p`, or `None` outside the window or on another floor.
    fn slot(&self, p: Pos) -> Option<usize> {
        if p.z != self.goal.z {
            return None;
        }
        let depth = i32::from(self.depth);
        let dx = i32::from(p.x) - i32::from(self.goal.x);
        let dy = i32::from(p.y) - i32::from(self.goal.y);
        if dx.abs() > depth || dy.abs() > depth {
            return None;
        }
        let column = usize::try_from(dx + depth).ok()?;
        let row = usize::try_from(dy + depth).ok()?;
        Some(row * self.side + column)
    }

    /// Steps from `p` to the goal: the goal itself is `Some(0)`; `None` beyond
    /// the depth, outside the window or when no walk reaches it.
    pub fn get(&self, p: Pos) -> Option<u8> {
        let steps = *self.steps.get(self.slot(p)?)?;
        if steps == NONE {
            None
        } else {
            u8::try_from(steps).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::AMBIENT;
    use rimedelve_world::parse_level;

    fn sim_of(text: &str) -> Sim {
        parse_level(text)
            .expect("level parses")
            .to_sim(AMBIENT)
            .expect("sim builds")
    }

    fn at(x: u16, y: u16) -> Pos {
        Pos { x, y, z: 0 }
    }

    /// `testkit::LBEND` without its Spitter: the corridor turns south at x = 5.
    const BEND: &str = "#######\n#...@.#\n#####.#\n#####E#\n#######\n";
    const OPEN: &str = "#######\n#@....#\n#.....#\n#....E#\n#######\n";

    #[test]
    fn range_is_chebyshev() {
        assert_eq!(range(at(0, 0), at(3, 3)), 3);
        assert_eq!(range(at(0, 0), at(5, 2)), 5);
        assert_eq!(range(at(4, 4), at(4, 4)), 0);
        assert_eq!(
            range(Pos { x: 0, y: 0, z: 0 }, Pos { x: 0, y: 0, z: 1 }),
            u32::MAX
        );
        let max = Pos {
            x: u16::MAX,
            y: u16::MAX,
            z: 0,
        };
        assert_eq!(range(at(0, 0), max), u32::from(u16::MAX));
        assert_eq!(range(max, at(0, 0)), u32::from(u16::MAX));
    }

    #[test]
    fn range_is_symmetric() {
        let points = [
            at(0, 0),
            at(3, 1),
            at(1, 7),
            at(9, 9),
            at(u16::MAX, 2),
            Pos { x: 2, y: 2, z: 1 },
        ];
        for a in points {
            for b in points {
                assert_eq!(range(a, b), range(b, a), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn line_walls_counts_cells_strictly_between() {
        let corridor = sim_of("#######\n#@...E#\n#######\n");
        assert_eq!(line_walls(&corridor, at(1, 1), at(5, 1)), 0);
        let one = sim_of("#######\n#@.#.E#\n#######\n");
        assert_eq!(line_walls(&one, at(1, 1), at(5, 1)), 1);
        let two = sim_of("#######\n#@##.E#\n#######\n");
        assert_eq!(line_walls(&two, at(1, 1), at(5, 1)), 2);
        // The endpoints are not counted even when they are solid.
        assert_eq!(line_walls(&corridor, at(0, 1), at(6, 1)), 0);
        assert_eq!(line_walls(&corridor, at(0, 0), at(6, 0)), 5);
        // A diagonal line: the pillar at (2, 2) is on it.
        let pillar = sim_of("#####\n#@..#\n#.#.#\n#..E#\n#####\n");
        assert_eq!(line_walls(&pillar, at(1, 1), at(3, 3)), 1);
        assert_eq!(line_walls(&pillar, at(3, 3), at(1, 1)), 1);
        // A steep line: (1, 1) to (2, 4) passes (1, 2) and (2, 3).
        let steep = sim_of("####\n#@..\n#...\n#.#.\n#.E.\n####\n");
        assert_eq!(line_walls(&steep, at(1, 1), at(2, 4)), 1);
        // From equals to.
        assert_eq!(line_walls(&corridor, at(0, 0), at(0, 0)), 0);
        // Cells off the grid count as solid: (4..=6, 0) are outside.
        let short = sim_of("@..E\n");
        assert_eq!(line_walls(&short, at(0, 0), at(7, 0)), 3);
        // Different floors.
        assert_eq!(
            line_walls(&corridor, at(1, 1), Pos { x: 1, y: 1, z: 1 }),
            u32::MAX
        );
    }

    #[test]
    fn line_walls_never_panics_at_the_edges() {
        let sim = sim_of("@..E\n");
        let max = u16::MAX;
        let corners = [
            at(0, 0),
            at(max, 0),
            at(0, max),
            at(max, max),
            at(max - 1, 3),
        ];
        for a in corners {
            for b in corners {
                let _ = line_walls(&sim, a, b);
                let _ = shot_clear(&sim, a, b);
            }
        }
    }

    #[test]
    fn shot_clear_needs_no_wall_and_no_cornered_step() {
        let bend = sim_of(BEND);
        assert!(shot_clear(&bend, at(5, 1), at(1, 1)));
        assert!(shot_clear(&bend, at(5, 2), at(5, 1)));
        assert!(shot_clear(&bend, at(5, 3), at(5, 1)));
        // A wall on the line.
        assert!(!shot_clear(&bend, at(5, 2), at(1, 1)));
        // One diagonal step cornered by the wall at (4, 2), no wall between.
        assert!(!shot_clear(&bend, at(5, 2), at(4, 1)));
        assert_eq!(line_walls(&bend, at(5, 2), at(4, 1)), 0);
        // The first step of the line is that same cornered diagonal.
        assert!(!shot_clear(&bend, at(5, 2), at(3, 1)));
        assert_eq!(line_walls(&bend, at(5, 2), at(3, 1)), 0);

        let squeeze = sim_of("#####\n#@.##\n##..E\n#####\n");
        assert!(!shot_clear(&squeeze, at(1, 1), at(3, 2)));
        assert_eq!(line_walls(&squeeze, at(1, 1), at(3, 2)), 0);

        let open = sim_of(OPEN);
        assert!(shot_clear(&open, at(1, 1), at(5, 3)));
        assert!(shot_clear(&open, at(5, 3), at(1, 1)));

        // The endpoints are not counted even when solid.
        assert!(shot_clear(&open, at(0, 1), at(6, 1)));
        // From equals to is clear; different floors never are.
        assert!(shot_clear(&open, at(2, 2), at(2, 2)));
        assert!(!shot_clear(&open, at(2, 2), Pos { x: 2, y: 2, z: 1 }));
    }

    #[test]
    fn shot_clear_is_not_symmetric_so_the_direction_is_fixed() {
        let bend = sim_of(BEND);
        assert_eq!(line_walls(&bend, at(5, 2), at(3, 1)), 0);
        assert_eq!(line_walls(&bend, at(3, 1), at(5, 2)), 1);
        assert!(!shot_clear(&bend, at(3, 1), at(5, 2)));
    }

    #[test]
    fn shot_clear_never_panics_at_the_edges() {
        let sim = sim_of(OPEN);
        let max = u16::MAX;
        let points = [
            at(0, 0),
            at(max, max),
            at(max, 0),
            at(0, max),
            at(3, 3),
            Pos {
                x: max,
                y: max,
                z: max,
            },
        ];
        for a in points {
            for b in points {
                let _ = shot_clear(&sim, a, b);
            }
        }
        assert!(!shot_clear(&sim, at(1, 1), at(max, max)));
    }

    #[test]
    fn path_field_counts_walking_steps() {
        let corridor = sim_of("#######\n#@...E#\n#######\n");
        let field = PathField::new(&corridor, at(5, 1), 8);
        assert_eq!(field.get(at(5, 1)), Some(0));
        assert_eq!(field.get(at(4, 1)), Some(1));
        assert_eq!(field.get(at(1, 1)), Some(4));
        assert_eq!(field.get(at(0, 1)), None, "a wall is not a place to stand");

        // A diagonal across open floor equals the Chebyshev distance.
        let open = sim_of(OPEN);
        let field = PathField::new(&open, at(5, 3), 8);
        assert_eq!(field.get(at(1, 1)), Some(4));
        assert_eq!(
            u32::from(field.get(at(1, 1)).unwrap_or(0)),
            range(at(1, 1), at(5, 3))
        );

        // A pillar at (2, 2): the diagonals around it are cornered, so the
        // walk from (1, 1) to (3, 3) is 4 steps where the range is 2.
        let pillar = sim_of("#####\n#@..#\n#.#.#\n#..E#\n#####\n");
        let field = PathField::new(&pillar, at(3, 3), 8);
        assert_eq!(field.get(at(1, 1)), Some(4));
        assert_eq!(range(at(1, 1), at(3, 3)), 2);
        assert_eq!(field.get(at(2, 1)), Some(3));
    }

    #[test]
    fn path_field_respects_depth_and_walls() {
        let corridor = sim_of("#########\n#@.....E#\n#########\n");
        let field = PathField::new(&corridor, at(1, 1), 4);
        assert_eq!(field.get(at(5, 1)), Some(4));
        assert_eq!(field.get(at(6, 1)), None, "5 away at depth 4");
        let walled = sim_of("#####\n#@#.E\n#####\n");
        let field = PathField::new(&walled, at(1, 1), 8);
        assert_eq!(field.get(at(3, 1)), None, "walled off");
        assert_eq!(field.get(at(1, 1)), Some(0));
        assert_eq!(field.get(Pos { x: 1, y: 1, z: 1 }), None, "another floor");
    }

    #[test]
    fn path_field_goal_on_the_edge() {
        let tiny = sim_of("@.E\n");
        let field = PathField::new(&tiny, at(0, 0), 3);
        assert_eq!(field.get(at(0, 0)), Some(0));
        assert_eq!(field.get(at(2, 0)), Some(2));
        let far = Pos {
            x: u16::MAX - 1,
            y: 0,
            z: 0,
        };
        let field = PathField::new(&tiny, far, 3);
        assert_eq!(field.get(far), Some(0));
        assert_eq!(field.get(at(0, 0)), None);
        let field = PathField::new(&tiny, at(0, 0), u8::MAX);
        assert_eq!(field.get(at(2, 0)), Some(2));
        let corner = Pos {
            x: u16::MAX,
            y: u16::MAX,
            z: 0,
        };
        let field = PathField::new(&tiny, corner, 2);
        assert_eq!(field.get(corner), Some(0));
    }
}
