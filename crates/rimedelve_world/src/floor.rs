//! One floor of text, and the stacking of floors into a [`Level`].
//!
//! A floor is the format of [`crate::level`]: one character per tile. [`parse_floor`] reads one
//! floor file into [`FloorParts`] with every position already on its layer (`z = 2 * floor`);
//! [`assemble`] stacks floors with a solid slab between each two (layer `2f + 1`), pairs the
//! stairs and gives every feature a reading-order id. A one-floor level has no slab: its depth is
//! one layer.

use rimedelve_sim::{Dims, Facing, Pos, Temp};

use crate::ids::LevelIds;
use crate::level::{Level, LevelError, SOURCE_TEMP, Stair};

/// The most cells a level may have in all layers: the sim's own limit
/// (`rimedelve_sim`'s private `MAX_CELLS`, 1 << 22; a test checks the two agree).
/// Checked before the cells are allocated, so a short wide floor and a tall narrow
/// one cannot request gigabytes between them.
pub const MAX_CELLS: u64 = 1 << 22;

/// What one floor file holds, on layer `2 * floor`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FloorParts {
    pub w: u16,
    pub h: u16,
    /// Wall flags in index order `x + w * y`.
    pub solid: Vec<bool>,
    pub starts: Vec<Pos>,
    pub exits: Vec<Pos>,
    pub doors: Vec<Pos>,
    pub sources: Vec<(Pos, Temp)>,
    pub sky: Vec<Pos>,
    pub spawns: Vec<(Pos, char)>,
    pub water: Vec<Pos>,
    pub fuel: Vec<Pos>,
    pub relics: Vec<Pos>,
    pub vents: Vec<Pos>,
    pub boilers: Vec<Pos>,
    pub triggers: Vec<Pos>,
    pub ice_blocks: Vec<Pos>,
    /// `<`: stairs up, in reading order.
    pub ups: Vec<Pos>,
    /// `>`: stairs down, in reading order.
    pub downs: Vec<Pos>,
}

/// Parses one floor file. `floor` is the 0-based floor, so its cells are on
/// layer `2 * floor`. Never panics; every malformed input is a [`LevelError`]
/// with a line and column where one exists.
pub fn parse_floor(text: &str, floor: u8) -> Result<FloorParts, LevelError> {
    let rows: Vec<&str> = text.lines().collect();
    if rows.iter().all(|r| r.is_empty()) {
        return Err(LevelError::Empty);
    }
    let width = rows.first().map_or(0, |r| r.chars().count());
    let w = u16::try_from(width).map_err(|_| LevelError::TooLarge)?;
    let h = u16::try_from(rows.len()).map_err(|_| LevelError::TooLarge)?;
    let z = u16::from(floor)
        .checked_mul(2)
        .ok_or(LevelError::TooLarge)?;
    // The area, before anything is reserved for it.
    if u64::from(w) * u64::from(h) > MAX_CELLS {
        return Err(LevelError::TooLarge);
    }

    let mut parts = FloorParts {
        w,
        h,
        solid: Vec::with_capacity(width.saturating_mul(rows.len())),
        ..FloorParts::default()
    };
    for (row_index, row) in rows.iter().enumerate() {
        let line = row_index + 1;
        if row.chars().count() != width {
            return Err(LevelError::Ragged { line });
        }
        let y = u16::try_from(row_index).map_err(|_| LevelError::TooLarge)?;
        for (col_index, ch) in row.chars().enumerate() {
            let x = u16::try_from(col_index).map_err(|_| LevelError::TooLarge)?;
            let pos = Pos { x, y, z };
            match ch {
                '#' => {
                    parts.solid.push(true);
                    continue;
                }
                '.' => {}
                '@' => parts.starts.push(pos),
                'E' => parts.exits.push(pos),
                'D' => parts.doors.push(pos),
                '*' => parts.sources.push((pos, SOURCE_TEMP)),
                ',' => parts.sky.push(pos),
                '~' => parts.water.push(pos),
                'I' => parts.ice_blocks.push(pos),
                'F' => parts.fuel.push(pos),
                'R' => parts.relics.push(pos),
                'V' => parts.vents.push(pos),
                '&' => parts.boilers.push(pos),
                '^' => parts.triggers.push(pos),
                '<' => parts.ups.push(pos),
                '>' => parts.downs.push(pos),
                c if c.is_ascii_lowercase() => parts.spawns.push((pos, c)),
                _ => {
                    return Err(LevelError::UnknownChar {
                        ch,
                        line,
                        col: col_index + 1,
                    });
                }
            }
            parts.solid.push(false);
        }
    }
    Ok(parts)
}

/// Stacks `floors` (floor 1 first) into one level: floor `f` on layer `2f`, a
/// solid slab on layer `2f + 1` between floors, all floors the size of the
/// largest (a smaller floor is padded on the right and below with walls).
pub fn assemble(floors: Vec<FloorParts>) -> Result<Level, LevelError> {
    let count = floors.len();
    if count == 0 {
        return Err(LevelError::Empty);
    }
    let floor_count = u8::try_from(count).map_err(|_| LevelError::TooLarge)?;
    let w = floors.iter().map(|f| f.w).max().unwrap_or(0);
    let h = floors.iter().map(|f| f.h).max().unwrap_or(0);
    let d = u16::from(floor_count)
        .checked_mul(2)
        .and_then(|d| d.checked_sub(1))
        .ok_or(LevelError::TooLarge)?;
    let dims = Dims { w, h, d };
    // The padded volume, before the wall vector is allocated: a short wide floor
    // and a tall narrow one pad each other to a grid neither came near.
    if dims.len() > MAX_CELLS {
        return Err(LevelError::TooLarge);
    }

    // The walls: a floor on every even layer, a slab on every odd one.
    let layer = usize::from(w) * usize::from(h);
    let mut solid = vec![true; layer.saturating_mul(usize::from(d))];
    for (f, parts) in floors.iter().enumerate() {
        let base = layer.saturating_mul(f * 2);
        for y in 0..usize::from(parts.h) {
            for x in 0..usize::from(parts.w) {
                let from = x + usize::from(parts.w) * y;
                let open = parts.solid.get(from).is_some_and(|s| !*s);
                if let Some(cell) = solid.get_mut(base + x + usize::from(w) * y) {
                    *cell = !open;
                }
            }
        }
    }

    // One start and one entrance, and both on floor 1.
    let starts: Vec<Pos> = floors.iter().flat_map(|f| f.starts.clone()).collect();
    let exits: Vec<Pos> = floors.iter().flat_map(|f| f.exits.clone()).collect();
    let start = match starts.as_slice() {
        [] => return Err(LevelError::MissingStart),
        [only] if only.z == 0 => *only,
        [_] => return Err(LevelError::StartNotOnFloorOne),
        _ => return Err(LevelError::MultipleStarts),
    };
    let exit = match exits.as_slice() {
        [] => return Err(LevelError::MissingExit),
        [only] if only.z == 0 => *only,
        [_] => return Err(LevelError::EntranceNotOnFloorOne),
        _ => return Err(LevelError::MultipleExits),
    };

    let gather = |pick: fn(&FloorParts) -> &Vec<Pos>| -> Vec<Pos> {
        floors.iter().flat_map(|f| pick(f).clone()).collect()
    };
    let boilers = gather(|f| &f.boilers);
    let triggers = gather(|f| &f.triggers);
    let boiler = match boilers.as_slice() {
        [] => None,
        [only] => Some(*only),
        _ => return Err(LevelError::MultipleBoilers),
    };
    let trigger = match triggers.as_slice() {
        [] => None,
        [only] => Some(*only),
        _ => return Err(LevelError::MultipleTriggers),
    };
    match (boiler, trigger) {
        (Some(_), None) => return Err(LevelError::BoilerWithoutTrigger),
        (None, Some(_)) => return Err(LevelError::TriggerWithoutBoiler),
        _ => {}
    }

    let stairs = pair_stairs(&floors)?;
    let doors = gather(|f| &f.doors);
    let fuel = gather(|f| &f.fuel);
    let relics = gather(|f| &f.relics);
    let ice_blocks = gather(|f| &f.ice_blocks);
    let spawns: Vec<(Pos, char)> = floors.iter().flat_map(|f| f.spawns.clone()).collect();
    let ids = LevelIds::reading_order(
        doors.len(),
        fuel.len(),
        relics.len(),
        spawns.len(),
        ice_blocks.len(),
    )?;
    Ok(Level {
        dims,
        solid,
        start,
        facing: Facing::N,
        exit,
        doors,
        sources: floors.iter().flat_map(|f| f.sources.clone()).collect(),
        sky: gather(|f| &f.sky),
        spawns,
        floors: floor_count,
        stairs,
        water: gather(|f| &f.water),
        fuel,
        relics,
        vents: gather(|f| &f.vents),
        boiler,
        trigger,
        ice_blocks,
        ids,
    })
}

/// Pairs the k-th `>` on floor f with the k-th `<` on floor f + 1; both
/// directions are listed, sorted by `(from.z, from.y, from.x)`.
fn pair_stairs(floors: &[FloorParts]) -> Result<Vec<Stair>, LevelError> {
    let last = floors.len().saturating_sub(1);
    for (f, parts) in floors.iter().enumerate() {
        let floor = u8::try_from(f).unwrap_or(u8::MAX);
        if f == 0
            && let Some(p) = parts.ups.first()
        {
            return Err(LevelError::StairInWrongFloor {
                x: p.x,
                y: p.y,
                floor,
            });
        }
        if f == last
            && let Some(p) = parts.downs.first()
        {
            return Err(LevelError::StairInWrongFloor {
                x: p.x,
                y: p.y,
                floor,
            });
        }
    }
    let mut stairs = Vec::new();
    for (f, pair) in floors.windows(2).enumerate() {
        let [upper, lower] = pair else { continue };
        let floor = u8::try_from(f).unwrap_or(u8::MAX);
        if upper.downs.len() != lower.ups.len() {
            let unpaired = if upper.downs.len() > lower.ups.len() {
                upper.downs.get(lower.ups.len()).map(|p| (p, floor))
            } else {
                lower.ups.get(upper.downs.len()).map(|p| (p, floor + 1))
            };
            let (x, y, floor) = unpaired.map_or((0, 0, floor), |(p, z)| (p.x, p.y, z));
            return Err(LevelError::StairUnpaired { x, y, floor });
        }
        for (&down, &up) in upper.downs.iter().zip(&lower.ups) {
            stairs.push(Stair {
                from: down,
                to: up,
                down: true,
            });
            stairs.push(Stair {
                from: up,
                to: down,
                down: false,
            });
        }
    }
    stairs.sort_by_key(|s| (s.from.z, s.from.y, s.from.x));
    Ok(stairs)
}
