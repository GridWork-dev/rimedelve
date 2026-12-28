//! Reachability over a [`Level`], shared by the game and the validator.
//!
//! The party moves eight ways under the corner rule, and reachability uses that same rule
//! ([`step_landing`]), not a four-way approximation: next to a stair the two differ, because a
//! legal diagonal can reach a cell whose orthogonal approaches are stairs that carry the party
//! away. A move onto a stair cell is an ordinary move that puts the party on the paired stair
//! cell; arriving does not trigger the stair. So the edges are step-on transitions, never a direct
//! stair-to-stair link: a neighbour of a stair cell reaches the pair's landing, and the landing
//! then reaches only its own neighbours. A landing with no passable neighbour can be arrived at
//! but never left.
//!
//! What is passable beyond plain floor is a [`Passable`]: which doors are open, which water is
//! walkable ice, which ice blocks are thawed. Every other door, water or ice block cell is closed.
//! The ruin validator and the rule that places a frozen party work with the worst case
//! ([`worst_case`]), where only what was opened for good is open.

use std::collections::VecDeque;

use rimedelve_sim::Pos;

use crate::ids::{BlockId, DoorId};
use crate::level::Level;

/// What is passable beyond plain floor. A door, water or ice block cell not
/// listed here is closed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Passable {
    pub door_open: Vec<Pos>,
    pub water_walkable: Vec<Pos>,
    pub blocks_open: Vec<Pos>,
}

/// Whether a party can stand on `p` (not a wall, a slab, a closed door, liquid
/// water or a closed ice block).
pub fn is_passable(level: &Level, passable: &Passable, p: Pos) -> bool {
    let Some(i) = level.dims.index(p) else {
        return false;
    };
    if level.solid.get(i).copied().unwrap_or(true) {
        return false;
    }
    if level.doors.contains(&p) && !passable.door_open.contains(&p) {
        return false;
    }
    if level.water.contains(&p) && !passable.water_walkable.contains(&p) {
        return false;
    }
    if level.ice_blocks.contains(&p) && !passable.blocks_open.contains(&p) {
        return false;
    }
    true
}

/// The paired stair cell of `p`, when `p` is a stair cell.
pub fn stair_pair(level: &Level, p: Pos) -> Option<Pos> {
    level.stairs.iter().find(|s| s.from == p).map(|s| s.to)
}

/// The cell a party stands on after stepping onto `p`: the pair when `p` is a
/// stair cell, else `p`.
pub fn arrival(level: &Level, p: Pos) -> Pos {
    stair_pair(level, p).unwrap_or(p)
}

/// The eight steps of the party, `(dx, dy)`: the compass of the game.
pub const STEPS: [(i32, i32); 8] = [
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
];

/// Which cells a party can stand on, by `Dims::index`, computed once: not a wall,
/// a slab, a closed door, liquid water or a closed ice block.
pub fn open_mask(level: &Level, passable: &Passable) -> Vec<bool> {
    let mut open: Vec<bool> = level.solid.iter().map(|solid| !*solid).collect();
    let mut close = |cells: &[Pos], keep: &[Pos]| {
        for p in cells {
            if !keep.contains(p)
                && let Some(slot) = level.dims.index(*p).and_then(|i| open.get_mut(i))
            {
                *slot = false;
            }
        }
    };
    close(&level.doors, &passable.door_open);
    close(&level.water, &passable.water_walkable);
    close(&level.ice_blocks, &passable.blocks_open);
    open
}

/// The cell a party on `from` stands on after one step by `(dx, dy)`, by the
/// party's own rule, which `rimedelve_game` shares (`Game::step_landing`): the target
/// is inside the level and open; a diagonal is blocked when either orthogonal cell
/// it passes between is not open (a wall, a closed door or block, liquid water or
/// off the grid: the corner rule); and a stair cell puts the party on its pair,
/// which must itself be open. `open` is [`open_mask`].
pub fn step_landing(level: &Level, open: &[bool], from: Pos, (dx, dy): (i32, i32)) -> Option<Pos> {
    let dims = level.dims;
    let cell = |x: i32, y: i32| -> Option<Pos> {
        let p = Pos {
            x: u16::try_from(x).ok()?,
            y: u16::try_from(y).ok()?,
            z: from.z,
        };
        dims.contains(p).then_some(p)
    };
    let is_open = |p: Pos| dims.index(p).and_then(|i| open.get(i)).copied() == Some(true);
    let (x, y) = (i32::from(from.x), i32::from(from.y));
    let target = cell(x + dx, y + dy)?;
    if dx != 0 && dy != 0 {
        let along_x = cell(x + dx, y)?;
        let along_y = cell(x, y + dy)?;
        if !is_open(along_x) || !is_open(along_y) {
            return None;
        }
    }
    if !is_open(target) {
        return None;
    }
    let landing = arrival(level, target);
    is_open(landing).then_some(landing)
}

/// The forward step graph: for each cell index, the indices of the cells a
/// party standing there can step to (the party's own eight-way rule, see
/// [`step_landing`]). A cell that is not passable has none.
fn edges(level: &Level, passable: &Passable) -> Vec<Vec<usize>> {
    let dims = level.dims;
    let open = open_mask(level, passable);
    let cells = usize::try_from(dims.len()).unwrap_or(0);
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); cells];
    for z in 0..dims.d {
        for y in 0..dims.h {
            for x in 0..dims.w {
                let from = Pos { x, y, z };
                let Some(i) = dims.index(from) else { continue };
                if open.get(i).copied() != Some(true) {
                    continue;
                }
                for step in STEPS {
                    if let Some(to) = step_landing(level, &open, from, step)
                        && let Some(j) = dims.index(to)
                        && let Some(list) = out.get_mut(i)
                    {
                        list.push(j);
                    }
                }
            }
        }
    }
    out
}

/// Cells a party standing on `from` can reach (itself included), indexed by
/// `Dims::index`.
pub fn reachable(level: &Level, passable: &Passable, from: Pos) -> Vec<bool> {
    let graph = edges(level, passable);
    let mut seen = vec![false; graph.len()];
    let Some(start) = level.dims.index(from) else {
        return seen;
    };
    if !is_passable(level, passable, from) {
        return seen;
    }
    if let Some(slot) = seen.get_mut(start) {
        *slot = true;
    }
    let mut queue = VecDeque::from([start]);
    while let Some(i) = queue.pop_front() {
        for &j in graph.get(i).map_or(&[][..], Vec::as_slice) {
            if let Some(slot) = seen.get_mut(j)
                && !*slot
            {
                *slot = true;
                queue.push_back(j);
            }
        }
    }
    seen
}

/// Cells from which a party can reach `to`, indexed by `Dims::index`: the
/// reverse flood over the same step graph.
pub fn can_reach(level: &Level, passable: &Passable, to: Pos) -> Vec<bool> {
    let graph = edges(level, passable);
    let mut reverse: Vec<Vec<usize>> = vec![Vec::new(); graph.len()];
    for (i, list) in graph.iter().enumerate() {
        for &j in list {
            if let Some(back) = reverse.get_mut(j) {
                back.push(i);
            }
        }
    }
    let mut seen = vec![false; graph.len()];
    let Some(goal) = level.dims.index(to) else {
        return seen;
    };
    if !is_passable(level, passable, to) {
        return seen;
    }
    if let Some(slot) = seen.get_mut(goal) {
        *slot = true;
    }
    let mut queue = VecDeque::from([goal]);
    while let Some(i) = queue.pop_front() {
        for &j in reverse.get(i).map_or(&[][..], Vec::as_slice) {
            if let Some(slot) = seen.get_mut(j)
                && !*slot
            {
                *slot = true;
                queue.push_back(j);
            }
        }
    }
    seen
}

/// The worst-case set: doors sealed except `melted`, ice blocks solid except `thawed_blocks`,
/// water liquid. A cell is in it when the party can reach it from the start **and** can get back
/// to the entrance from it, so a landing with no legal first step is not in the set.
pub fn worst_case(level: &Level, melted: &[DoorId], thawed_blocks: &[BlockId]) -> Vec<bool> {
    let passable = Passable {
        door_open: ids_to_cells(&level.ids.doors, &level.doors, melted, |a, b| a == b),
        water_walkable: Vec::new(),
        blocks_open: ids_to_cells(
            &level.ids.blocks,
            &level.ice_blocks,
            thawed_blocks,
            |a, b| a == b,
        ),
    };
    let forward = reachable(level, &passable, level.start);
    let back = can_reach(level, &passable, level.exit);
    forward.iter().zip(&back).map(|(a, b)| *a && *b).collect()
}

fn ids_to_cells<I: Copy>(
    ids: &[I],
    cells: &[Pos],
    wanted: &[I],
    same: impl Fn(&I, &I) -> bool,
) -> Vec<Pos> {
    ids.iter()
        .zip(cells)
        .filter(|(id, _)| wanted.iter().any(|w| same(id, w)))
        .map(|(_, p)| *p)
        .collect()
}

/// Where a party that froze on `fell` is placed: `fell` itself when it is in `set`; else the
/// nearest member of `set` by Chebyshev distance on the same floor, ties by reading order
/// `(y, x)`; failing a cell on that floor, the nearest on the floor above (the one nearer the
/// entrance, `z - 2`), then below (`z + 2`). A slab layer `2f + 1` counts as floor `f`. `None` when
/// `set` is empty on all of those.
pub fn place_frozen(level: &Level, set: &[bool], fell: Pos) -> Option<Pos> {
    let dims = level.dims;
    if dims.index(fell).and_then(|i| set.get(i)).copied() == Some(true) {
        return Some(fell);
    }
    let base = fell.z & !1;
    let mut layers = vec![base];
    if let Some(above) = base.checked_sub(2) {
        layers.push(above);
    }
    if let Some(below) = base.checked_add(2) {
        layers.push(below);
    }
    for z in layers {
        let mut best: Option<(u16, u16, u16, Pos)> = None;
        for y in 0..dims.h {
            for x in 0..dims.w {
                let p = Pos { x, y, z };
                if !dims
                    .index(p)
                    .and_then(|i| set.get(i))
                    .copied()
                    .unwrap_or(false)
                {
                    continue;
                }
                let d = x.abs_diff(fell.x).max(y.abs_diff(fell.y));
                let key = (d, y, x);
                if best.is_none_or(|(bd, by, bx, _)| key < (bd, by, bx)) {
                    best = Some((d, y, x, p));
                }
            }
        }
        if let Some((_, _, _, p)) = best {
            return Some(p);
        }
    }
    None
}
