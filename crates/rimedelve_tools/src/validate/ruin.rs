//! `rimedelve_tools validate-ruin`: looks for places where the ice of a ruin could lock a party in.
//!
//! The cold changes the map while a party is inside. A door that was never melted freezes shut when
//! its cell gets cold enough and nobody stands in it. Water can be crossed only while it is ice,
//! and heat melts it. A party can melt a frozen door or an ice block, but that burns torch, and a
//! party without a torch soon freezes. So a carelessly drawn ruin could close the way a party came
//! in by.
//!
//! A ruin is good when a party can walk back to the entrance from every cell it can walk to, and
//! does not have to melt anything on the way. The argument for this has three steps:
//!
//! 1. The entrance and all the stairs are joined by cells that no ice can close (V1).
//! 2. A party leaves those cells only through something that stays open behind it: a door or an
//!    ice block that it melts, which is then open for good (V0), or frozen water that does not melt
//!    again while the descent lasts (V5).
//! 3. A party that freezes is placed on the way home, so rescuers can always reach it (V4).
//!
//! Steps 1 and 3 are worked out for the worst state the ice can be in, so they hold in every state.
//! Step 2 rests on a few simulated runs and is not proved for all others (see the end).
//!
//! The checks run in this order. The first violation is returned with the name of its check.
//!
//! - **V0, the files and the start.** The floors parse, the ids file is what `assign-ids` would
//!   write, and the floors hold as many fuel caches as the rules key `restock.caches_total` says.
//!   A party can step off every stair landing. The trigger that shuts a boiler off is on the spine
//!   (see V1). No door lies within `ice.stair_zone` tiles of a stair, because the lamp on a stair
//!   keeps the cells around it warm and such a door would never freeze shut. Then the real
//!   simulation runs up to the start of a descent (the pre-age: `ice.settle_ticks` ticks of cold),
//!   once with every ice block solid and once with every ice block thawed, as earlier descents may
//!   have left them. Both times every door must be sealed, which means frozen shut. So a party
//!   never walks through an open door that could freeze behind it: it has to melt the door first.
//!   Doors that earlier descents melted need no run of their own, because no door is solid during
//!   the pre-age.
//! - **V1, the spine.** The worst the ice can do is called the binding fill: every door sealed,
//!   every ice block solid, all water liquid. Even then a party must be able to walk from the
//!   start to the entrance, and from the start to every stair landing and on to the entrance, by
//!   the game's own rules for steps and stairs. The cells it can reach and get to the entrance from
//!   are the spine. The way home over them never needs a thaw.
//! - **V2, the literal fill.** The same with all water frozen. The report counts the cells this
//!   adds to the spine as "needs ice". The check fails only when a cell of the spine is missing
//!   here, which would be a mistake in the two fills and not in the ruin.
//! - **V3, the best case.** With every door open, every ice block thawed and all water frozen, a
//!   party can reach every fuel cache, relic and enemy spot and the trigger. So the walls
//!   themselves cut nothing off.
//! - **V4, where a frozen party is placed.** The game leaves a frozen party where it fell if that
//!   cell is on the way home, and else moves it to the nearest cell that is. The check asks this
//!   for every cell that is not a wall, with the spine as the way home, and fails if a cell has no
//!   such place. (The game also never picks a stair cell. The check does not look at that.)
//! - **V5, the heat.** The real simulation runs for the longest descent the rules allow (at most
//!   [`MAX_HORIZON_TICKS`]), with the doors and blocks as they start and with them all opened at
//!   once. No water that starts as ice may melt during either run. If there is a boiler, the same
//!   runs are also made with the boiler cut at tick zero, and its hall must stay frozen once it
//!   freezes. These checks also cover a later descent with everything already open.
//! - **V6, the hall.** The hall is the water that is liquid when a first descent starts, because
//!   the boiler keeps it so. When the boiler is shut off at that moment (the cut), the whole hall
//!   must be ice within `hall_window_steps` steps, so a party does not wait long for its way on.
//!
//! What the simulated runs leave out:
//!
//! - A start with some ice blocks thawed and others solid.
//! - A descent that changes which doors or ice blocks are closed partway through.
//! - A boiler that burns for a while before the party shuts it off.
//! - A descent with a floor limit, in which the last stair down is a wall and has no lamp.
//!
//! Everything is integer arithmetic with no clock and no randomness, so the same ruin always gives
//! the same report.

use std::fmt;

use rimedelve_game::{
    DoorState, Game, GameError, Level, LevelError, Opened, PartyKind, Pos, Rules, TICKS_PER_STEP,
    Terrain, WaterState,
};
use rimedelve_world::ids::{assign_ids, check_floor_stability, parse_ids, write_ids};
use rimedelve_world::reach::{self, Passable};
use rimedelve_world::ruin::{features_from_texts, level_from_floors, parse_manifest};

/// How many tiles a feature may move in one edit and keep its id, when the manifest does not say.
pub const DEFAULT_ID_DRIFT: u16 = 3;

/// The most steps the boiler's hall may take to freeze after the cut, unless
/// [`Options::hall_window_steps`] says otherwise.
pub const HALL_WINDOW_STEPS: u32 = 20;

/// What a run of the validator may be told beyond the ruin and the rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Overrides the manifest's `id_drift`.
    pub id_drift: Option<u16>,
    /// V6's window, in steps.
    pub hall_window_steps: u32,
    /// `Some(n)`: V1, V2, V4 and the report's counts see the ruin as a descent limited to floors 1
    /// to `n` does. Every stair down from floor `n` is a wall, and no cell of a deeper floor is
    /// checked or counted.
    pub floor_limit: Option<u8>,
    /// V5's horizon in ticks. `None` is [`longest_descent_ticks`] of the rules; a test sets
    /// it to show that a shorter horizon would have passed what the real one fails.
    pub horizon_ticks: Option<u32>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            id_drift: None,
            hall_window_steps: HALL_WINDOW_STEPS,
            floor_limit: None,
            horizon_ticks: None,
        }
    }
}

/// The most ticks V5 runs, whatever the rules ask for (a rules file with a torch of 65535 would
/// otherwise ask for several hundred thousand ticks).
pub const MAX_HORIZON_TICKS: u32 = 20_000;

/// The first thing wrong: the check that found it and what it saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub check: &'static str,
    pub message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.check, self.message)
    }
}

fn fail<T>(check: &'static str, message: impl Into<String>) -> Result<T, Violation> {
    Err(Violation {
        check,
        message: message.into(),
    })
}

/// What a ruin that passed is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub floors: u8,
    /// Open areas at least 3 x 3 (see [`rooms`]).
    pub rooms: usize,
    /// Stair pairs.
    pub stairs: usize,
    pub doors: usize,
    pub water: usize,
    pub ice_blocks: usize,
    pub caches: usize,
    pub relics: usize,
    pub enemy_spots: usize,
    /// Spots (caches, relics, enemy spots and the trigger) outside V1's set: behind a
    /// door, water or an ice block.
    pub gated_spots: usize,
    /// The cells in V1's set.
    pub spine_cells: usize,
    /// V2's extra cells: reached only over water frozen into ice.
    pub needs_ice: Vec<Pos>,
    /// The boiler's hall: its water cells and the ticks it took to freeze after the cut.
    pub hall: Option<Hall>,
}

/// The flood hall as V6 measured it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hall {
    pub cells: usize,
    /// Ticks after the cut until every hall cell was ice.
    pub freeze_ticks: u32,
}

impl Report {
    /// The report as lines, after `ok`.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![
            format!(
                "floors {}, rooms {}, stair pairs {}, doors {}, water cells {}, ice blocks {}",
                self.floors, self.rooms, self.stairs, self.doors, self.water, self.ice_blocks
            ),
            format!(
                "spots: caches {}, relics {}, enemy spots {}; gated (behind a door, water or an ice block): {}",
                self.caches, self.relics, self.enemy_spots, self.gated_spots
            ),
            format!(
                "spine: {} cells; needs ice: {} cells",
                self.spine_cells,
                self.needs_ice.len()
            ),
        ];
        if let Some(hall) = self.hall {
            out.push(format!(
                "hall: {} water cells, frozen {} ticks ({} steps) after the cut",
                hall.cells,
                hall.freeze_ticks,
                hall.freeze_ticks.div_ceil(TICKS_PER_STEP)
            ));
        }
        out
    }
}

/// Validates a ruin from its texts: the manifest, the ids file (when the manifest
/// names one) and the floor files `read` gives by the name the manifest uses.
pub fn validate_texts(
    manifest: &str,
    ids: Option<&str>,
    read: &dyn Fn(&str) -> Option<String>,
    rules: &Rules,
    opts: Options,
) -> Result<Report, Violation> {
    let parsed = parse_manifest(manifest).map_err(|e| v0(&e))?;
    let mut floors: Vec<(String, String)> = Vec::new();
    for (i, (name, file)) in parsed.floors.iter().enumerate() {
        let Some(text) = read(file) else {
            return fail(
                "V0",
                format!("floor {} ({name}): cannot read {file}", i + 1),
            );
        };
        floors.push((name.clone(), text));
    }
    let ids_text = match (&parsed.ids, ids) {
        (Some(file), None) => {
            return fail(
                "V0",
                format!("the manifest names {file} as its ids file, which cannot be read"),
            );
        }
        (Some(_), Some(text)) => Some(text),
        (None, _) => None,
    };
    let level = level_from_floors(&floors, ids_text).map_err(|e| v0(&e))?;
    if let Some(text) = ids_text {
        let drift = opts
            .id_drift
            .or(parsed.id_drift)
            .unwrap_or(DEFAULT_ID_DRIFT);
        let old = parse_ids(text).map_err(|e| v0(&e))?;
        let features = features_from_texts(&floors).map_err(|e| v0(&e))?;
        let new = assign_ids(&features, &old, drift).map_err(|e| v0(&e))?;
        check_floor_stability(&old, &new).map_err(|e| v0(&e))?;
        if write_ids(&new) != write_ids(&old) {
            return fail(
                "V0",
                "the ids file is not what `rimedelve_tools assign-ids` would write: run it and commit the result",
            );
        }
    }
    validate_level(&level, rules, opts)
}

fn v0(error: &LevelError) -> Violation {
    Violation {
        check: "V0",
        message: error.to_string(),
    }
}

/// The checks that need only the built level and the rules: the second half of V0, then V1 to V6.
pub fn validate_level(level: &Level, rules: &Rules, opts: Options) -> Result<Report, Violation> {
    check_format(level, rules)?;
    let limit = limited(level, opts.floor_limit);
    let spine = check_spine(level, opts.floor_limit)?;
    // The literal fill uses the limited level as well: a floor the party cannot enter has no cell
    // that "needs ice".
    let needs_ice = check_literal_fill(&limit, &spine)?;
    check_best_case(level)?;
    check_placement(level, &limit, &spine, opts.floor_limit)?;
    let hall = check_heat(level, rules, opts)?;
    // What the report counts is what the descent can enter: with a floor limit, the floors
    // below it are left out of every count.
    let top = floor_top(opts.floor_limit);
    let entered = |p: &Pos| p.z < top;
    let spots: Vec<Pos> = level
        .fuel
        .iter()
        .chain(&level.relics)
        .copied()
        .chain(level.spawns.iter().map(|(p, _)| *p))
        .chain(level.trigger)
        .filter(entered)
        .collect();
    let gated_spots = spots.iter().filter(|p| !in_set(level, &spine, **p)).count();
    let count = |cells: &[Pos]| cells.iter().filter(|p| entered(p)).count();
    Ok(Report {
        floors: opts
            .floor_limit
            .map_or(level.floors, |n| n.min(level.floors)),
        rooms: rooms_below(level, top),
        stairs: level
            .stairs
            .iter()
            .filter(|s| s.down && entered(&s.from) && entered(&s.to))
            .count(),
        doors: count(&level.doors),
        water: count(&level.water),
        ice_blocks: count(&level.ice_blocks),
        caches: count(&level.fuel),
        relics: count(&level.relics),
        enemy_spots: level.spawns.iter().filter(|(p, _)| entered(p)).count(),
        gated_spots,
        spine_cells: spine.iter().filter(|b| **b).count(),
        needs_ice,
        hall,
    })
}

/// The first layer a descent with `floor_limit` does not enter: layers `2 * n` and above.
fn floor_top(floor_limit: Option<u8>) -> u16 {
    floor_limit.map_or(u16::MAX, |n| 2 * u16::from(n))
}

fn in_set(level: &Level, set: &[bool], p: Pos) -> bool {
    level
        .dims
        .index(p)
        .and_then(|i| set.get(i))
        .copied()
        .unwrap_or(false)
}

/// `x, y on floor N` for a message; floors count from 1.
fn at(p: Pos) -> String {
    format!("({}, {}) on floor {}", p.x, p.y, p.z / 2 + 1)
}

// ---- V0 ---------------------------------------------------------------------

/// V0, the part that needs only the built level and the rules.
pub fn check_format(level: &Level, rules: &Rules) -> Result<(), Violation> {
    // No door within the stair zone of a stair: a stair cell is a lamp, so the cells
    // around it stay warm and a door there would never seal.
    let zone = u16::from(rules.ice.stair_zone);
    for stair in &level.stairs {
        for door in &level.doors {
            if door.z == stair.from.z
                && door
                    .x
                    .abs_diff(stair.from.x)
                    .max(door.y.abs_diff(stair.from.y))
                    <= zone
            {
                return fail(
                    "V0",
                    format!(
                        "the door at {} is within the stair zone ({zone}) of the stair at {}",
                        at(*door),
                        at(stair.from)
                    ),
                );
            }
        }
    }
    // How many caches a ruin must hold is a rule; the manifest does not repeat the number.
    let total = usize::from(rules.restock.caches_total);
    if level.fuel.len() != total {
        return fail(
            "V0",
            format!(
                "the ruin has {} fuel caches (F) but restock.caches_total is {total}",
                level.fuel.len()
            ),
        );
    }
    // Every stair landing has a legal first step: a party that arrives can step off.
    let open = reach::open_mask(level, &Passable::default());
    for stair in &level.stairs {
        let landing = stair.to;
        let steps = reach::STEPS
            .into_iter()
            .any(|step| reach::step_landing(level, &open, landing, step).is_some());
        if !steps {
            return fail(
                "V0",
                format!(
                    "the landing at {} (from the stair at {}) has no legal first step",
                    at(landing),
                    at(stair.from)
                ),
            );
        }
    }
    // A boiler's trigger is on the way home under the binding fill.
    let set = reach::worst_case(level, &[], &[]);
    if level.boiler.is_some() {
        match level.trigger {
            Some(trigger) if in_set(level, &set, trigger) => {}
            Some(trigger) => {
                return fail(
                    "V0",
                    format!(
                        "the trigger at {} cannot be reached under the binding fill",
                        at(trigger)
                    ),
                );
            }
            None => return fail("V0", "a boiler (&) needs a trigger (^)"),
        }
    }
    // Every door is sealed after the pre-age, on the real sim, so no door that was never
    // melted can close behind a party that walked through it. In a later descent the ice
    // blocks that were thawed earlier are open during the pre-age and let heat through, so
    // the check runs from that start too. Melted doors change nothing here: no door is solid
    // during the pre-age, so the heat passes all of them in any case.
    if !level.doors.is_empty() {
        for (opened, what) in [
            (Opened::default(), "after the pre-age"),
            (
                Opened {
                    doors: Vec::new(),
                    blocks: level.ids.blocks.clone(),
                },
                "after the pre-age of a descent that starts with every ice block thawed",
            ),
        ] {
            let game = built_with(level, rules, &opened)?;
            for door in &level.doors {
                if game.terrain(*door) != Terrain::Door(DoorState::Sealed) {
                    return fail(
                        "V0",
                        format!(
                            "the door at {} is not sealed {what} (heat holds it open, so it could close behind a party)",
                            at(*door)
                        ),
                    );
                }
            }
        }
    }
    Ok(())
}

/// The ruin as a descent starts: pre-aged, with what earlier descents opened already open.
fn built_with(level: &Level, rules: &Rules, opened: &Opened) -> Result<Game, Violation> {
    Game::ruin_descent(level.clone(), rules.clone(), PartyKind::Villagers, opened).map_err(
        |e: GameError| Violation {
            check: "V0",
            message: format!("the ruin cannot be built as a descent: {e}"),
        },
    )
}

// ---- V1 ---------------------------------------------------------------------

/// The level as a descent with `floor_limit` plays it: every stair down from floor
/// `n` is a wall.
fn limited(level: &Level, floor_limit: Option<u8>) -> Level {
    let mut out = level.clone();
    if let Some(n) = floor_limit {
        let layer = 2 * u16::from(n.saturating_sub(1));
        for stair in out.stairs.clone() {
            if stair.down
                && stair.from.z == layer
                && let Some(slot) = out
                    .dims
                    .index(stair.from)
                    .and_then(|i| out.solid.get_mut(i))
            {
                *slot = true;
            }
        }
    }
    out
}

/// The binding set: doors sealed, blocks solid, water liquid. A stair is checked at
/// its landing, because the party never stands on the stair cell it steps onto.
pub fn check_spine(level: &Level, floor_limit: Option<u8>) -> Result<Vec<bool>, Violation> {
    let limit = limited(level, floor_limit);
    let set = reach::worst_case(&limit, &[], &[]);
    // The party starts beside the entrance: if it cannot walk there with the doors sealed,
    // no stair is of any use and the descent is cut off before the first step.
    if !in_set(&limit, &set, level.start) {
        return fail(
            "V1",
            format!(
                "the entrance at {} cannot be reached from the start at {} under the binding fill (doors sealed, ice blocks solid, water liquid)",
                at(level.exit),
                at(level.start)
            ),
        );
    }
    let top_layer = floor_limit.map(|n| 2 * u16::from(n));
    for stair in &level.stairs {
        // Floors the limit never enters are not checked.
        if top_layer.is_some_and(|top| stair.from.z >= top || stair.to.z >= top) {
            continue;
        }
        if !in_set(&limit, &set, stair.to) {
            return fail(
                "V1",
                format!(
                    "the stair at {} cannot be used under the binding fill (doors sealed, ice blocks solid, water liquid): its landing at {} is not reachable from the entrance and back",
                    at(stair.from),
                    at(stair.to)
                ),
            );
        }
    }
    Ok(set)
}

// ---- V2 ---------------------------------------------------------------------

/// The literal fill: doors sealed and all water frozen into walkable ice. It contains V1's set;
/// the cells it adds are the ones that need ice.
pub fn check_literal_fill(level: &Level, spine: &[bool]) -> Result<Vec<Pos>, Violation> {
    let passable = Passable {
        door_open: Vec::new(),
        water_walkable: level.water.clone(),
        blocks_open: Vec::new(),
    };
    let forward = reach::reachable(level, &passable, level.start);
    let back = reach::can_reach(level, &passable, level.exit);
    let dims = level.dims;
    let mut extra = Vec::new();
    for z in 0..dims.d {
        for y in 0..dims.h {
            for x in 0..dims.w {
                let p = Pos { x, y, z };
                let Some(i) = dims.index(p) else { continue };
                let literal = forward.get(i).copied().unwrap_or(false)
                    && back.get(i).copied().unwrap_or(false);
                let binding = spine.get(i).copied().unwrap_or(false);
                if binding && !literal {
                    return fail(
                        "V2",
                        format!(
                            "{} is in the binding set but not in the literal fill: the fills disagree",
                            at(p)
                        ),
                    );
                }
                if literal && !binding {
                    extra.push(p);
                }
            }
        }
    }
    Ok(extra)
}

// ---- V3 ---------------------------------------------------------------------

pub fn check_best_case(level: &Level) -> Result<(), Violation> {
    let passable = Passable {
        door_open: level.doors.clone(),
        water_walkable: level.water.clone(),
        blocks_open: level.ice_blocks.clone(),
    };
    let reached = reach::reachable(level, &passable, level.start);
    let spots = level
        .fuel
        .iter()
        .map(|p| ("fuel cache", *p))
        .chain(level.relics.iter().map(|p| ("relic", *p)))
        .chain(level.spawns.iter().map(|(p, _)| ("enemy spot", *p)))
        .chain(level.trigger.iter().map(|p| ("trigger", *p)));
    for (what, p) in spots {
        if !in_set(level, &reached, p) {
            return fail(
                "V3",
                format!(
                    "the {what} at {} cannot be reached even with every door open and the water frozen",
                    at(p)
                ),
            );
        }
    }
    Ok(())
}

// ---- V4 ---------------------------------------------------------------------

/// V4. With a floor limit the cells of floors the descent does not enter are left out: no party can
/// freeze there, and from two floors below the limit `place_frozen` finds no place.
pub fn check_placement(
    level: &Level,
    limit: &Level,
    spine: &[bool],
    floor_limit: Option<u8>,
) -> Result<(), Violation> {
    let dims = level.dims;
    for z in 0..dims.d.min(floor_top(floor_limit)) {
        for y in 0..dims.h {
            for x in 0..dims.w {
                let p = Pos { x, y, z };
                let Some(i) = dims.index(p) else { continue };
                if level.solid.get(i).copied().unwrap_or(true) {
                    continue;
                }
                match reach::place_frozen(limit, spine, p) {
                    Some(q) if in_set(limit, spine, q) => {}
                    Some(q) => {
                        return fail(
                            "V4",
                            format!(
                                "a party frozen at {} would be placed at {}, outside the way home",
                                at(p),
                                at(q)
                            ),
                        );
                    }
                    None => {
                        return fail(
                            "V4",
                            format!("a party frozen at {} has nowhere to be placed", at(p)),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

// ---- V5 and V6 --------------------------------------------------------------

/// The ticks of the longest descent the rules allow. First the largest starting torch burns down:
/// a villager party's torch with the bonus of every torchmaker site and of the lantern, multiplied
/// by the first descent's own torch percentage. Then the cold takes every member's warmth (with
/// the tender's bonus for villagers), one member at a time, so each member's warmth is rounded up
/// to whole bites. Every action is taken to burn one torch unit, the least the standard rules ask.
/// One step is `TICKS_PER_STEP` ticks. Capped at [`MAX_HORIZON_TICKS`].
pub fn longest_descent_ticks(rules: &Rules) -> u32 {
    let settlement = &rules.settlement;
    let makers = u32::from(settlement.jobs.torchmaker.torch_percent)
        * u32::from(settlement.jobs.torchmaker.sites);
    let bonus_percent = makers + u32::from(settlement.lantern.torch_percent);
    let first = u32::from(settlement.first.torch_percent).max(100);
    let per_action = u32::from(rules.cold.per_action).max(1);
    let steps = [PartyKind::Villagers, PartyKind::Volunteers]
        .into_iter()
        .map(|kind| {
            let villagers = kind == PartyKind::Villagers;
            let base = u32::from(rules.torch.start);
            let torch = if villagers {
                (base * (100 + bonus_percent)).div_ceil(100)
            } else {
                base
            };
            let torch = (torch * first).div_ceil(100);
            let tender = if villagers {
                u32::from(settlement.jobs.tender.warmth_bonus)
            } else {
                0
            };
            let bites: u32 = rules
                .party(kind)
                .warmth
                .iter()
                .map(|w| (u32::from(*w) + tender).div_ceil(per_action))
                .sum();
            torch.saturating_add(bites)
        })
        .max()
        .unwrap_or(0);
    steps.saturating_mul(TICKS_PER_STEP).min(MAX_HORIZON_TICKS)
}

fn water_cells(game: &Game, level: &Level, state: WaterState) -> Vec<Pos> {
    level
        .water
        .iter()
        .copied()
        .filter(|p| game.terrain(*p) == Terrain::Water(state))
        .collect()
}

/// Checks the water from a prepared start, with the boiler both running and cut if it exists.
fn heat_run(
    game: &Game,
    rules: &Rules,
    open_all: bool,
    ticks: u32,
    start: &str,
) -> Result<(), Violation> {
    let level = game.level();
    let ice = water_cells(game, level, WaterState::Ice);
    let hall = water_cells(game, level, WaterState::Liquid);
    let obstacles = if open_all {
        "with every door and ice block opened"
    } else {
        "with doors and ice blocks as at the start"
    };
    let thaws = rules.ice.water_thaws_at;
    let freezes = rules.ice.water_freezes_at;
    for cut in [false, true] {
        if cut && level.boiler.is_none() {
            continue;
        }
        let mut sim = game.sim().clone();
        if open_all {
            for obstacle in level.doors.iter().chain(&level.ice_blocks) {
                sim.set_solid(*obstacle, false).map_err(|e| sim_error(&e))?;
            }
        }
        if cut && let Some(boiler) = level.boiler {
            sim.set_source(boiler, None).map_err(|e| sim_error(&e))?;
        }
        let mut frozen_hall = vec![false; hall.len()];
        for tick in 1..=ticks {
            sim.step();
            for p in &ice {
                if sim.ice(*p) <= thaws {
                    return fail(
                        "V5",
                        format!(
                            "the ice at {} melts at tick {tick} {obstacles}{}{start} (it starts frozen and must stay frozen)",
                            at(*p),
                            if cut { " and the boiler cut" } else { "" }
                        ),
                    );
                }
            }
            if cut {
                for (p, was) in hall.iter().zip(frozen_hall.iter_mut()) {
                    if sim.ice(*p) >= freezes {
                        *was = true;
                    } else if *was && sim.ice(*p) <= thaws {
                        return fail(
                            "V5",
                            format!(
                                "the hall water at {} thaws again at tick {tick} after the cut {obstacles}{start}",
                                at(*p)
                            ),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

/// V5 and V6, on the real sim.
pub fn check_heat(level: &Level, rules: &Rules, opts: Options) -> Result<Option<Hall>, Violation> {
    if level.water.is_empty() && level.boiler.is_none() {
        return Ok(None);
    }
    let game = built_with(level, rules, &Opened::default())?;
    let hall = water_cells(&game, level, WaterState::Liquid);
    let freezes = rules.ice.water_freezes_at;
    let ticks = opts
        .horizon_ticks
        .unwrap_or_else(|| longest_descent_ticks(rules));

    // V5, from the start of a first descent and from the start of a later one whose doors are all
    // melted and whose ice blocks are all thawed before the pre-age.
    let has_obstacles = !level.doors.is_empty() || !level.ice_blocks.is_empty();
    heat_run(&game, rules, true, ticks, "")?;
    if has_obstacles {
        heat_run(&game, rules, false, ticks, "")?;
    }
    let everything = Opened {
        doors: level.ids.doors.clone(),
        blocks: level.ids.blocks.clone(),
    };
    if has_obstacles {
        let opened_game = built_with(level, rules, &everything)?;
        heat_run(
            &opened_game,
            rules,
            true,
            ticks,
            " (a descent that starts with every door and ice block opened)",
        )?;
    }

    // V6: the hall is liquid at step 0 and freezes within the window after the cut.
    let Some(boiler) = level.boiler else {
        return Ok(None);
    };
    if hall.is_empty() {
        return fail(
            "V6",
            format!(
                "the boiler at {} has no hall: no water is liquid at step 0",
                at(boiler)
            ),
        );
    }
    let mut sim = game.sim().clone();
    sim.set_source(boiler, None).map_err(|e| sim_error(&e))?;
    let window = opts.hall_window_steps.saturating_mul(TICKS_PER_STEP);
    for tick in 1..=window {
        sim.step();
        if hall.iter().all(|p| sim.ice(*p) >= freezes) {
            return Ok(Some(Hall {
                cells: hall.len(),
                freeze_ticks: tick,
            }));
        }
    }
    let slowest = hall
        .iter()
        .copied()
        .find(|p| sim.ice(*p) < freezes)
        .unwrap_or(boiler);
    fail(
        "V6",
        format!(
            "the hall water at {} is not ice {} steps after the boiler is cut",
            at(slowest),
            opts.hall_window_steps
        ),
    )
}

fn sim_error(e: &rimedelve_game::SimError) -> Violation {
    Violation {
        check: "V5",
        message: format!("the sim refused a cell: {e}"),
    }
}

// ---- the report's room count -------------------------------------------------

/// Rooms: connected areas (eight-way) of cells that have all eight neighbours open, so a corridor
/// is not a room and an area is a room when it holds a 3 x 3 patch. Doors, water and ice blocks
/// count as closed; a stair cell counts as open.
pub fn rooms(level: &Level) -> usize {
    rooms_below(level, u16::MAX)
}

/// [`rooms`] on the layers below `top` only: the floors a descent with a floor limit enters.
pub fn rooms_below(level: &Level, top: u16) -> usize {
    let dims = level.dims;
    let open = reach::open_mask(level, &Passable::default());
    let is_open = |x: i32, y: i32, z: u16| -> bool {
        let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
            return false;
        };
        dims.index(Pos { x, y, z })
            .and_then(|i| open.get(i))
            .copied()
            .unwrap_or(false)
    };
    let core = |x: u16, y: u16, z: u16| -> bool {
        let (cx, cy) = (i32::from(x), i32::from(y));
        (-1..=1).all(|dy| (-1..=1).all(|dx| is_open(cx + dx, cy + dy, z)))
    };
    let cells = usize::try_from(dims.len()).unwrap_or(0);
    let mut seen = vec![false; cells];
    let mut count = 0;
    for z in (0..dims.d.min(top)).step_by(2) {
        for y in 0..dims.h {
            for x in 0..dims.w {
                let Some(i) = dims.index(Pos { x, y, z }) else {
                    continue;
                };
                if seen.get(i).copied().unwrap_or(true) || !core(x, y, z) {
                    continue;
                }
                count += 1;
                let mut stack = vec![(x, y)];
                if let Some(slot) = seen.get_mut(i) {
                    *slot = true;
                }
                while let Some((cx, cy)) = stack.pop() {
                    for (dx, dy) in reach::STEPS {
                        let (Ok(nx), Ok(ny)) = (
                            u16::try_from(i32::from(cx) + dx),
                            u16::try_from(i32::from(cy) + dy),
                        ) else {
                            continue;
                        };
                        let Some(j) = dims.index(Pos { x: nx, y: ny, z }) else {
                            continue;
                        };
                        if !seen.get(j).copied().unwrap_or(true) && core(nx, ny, z) {
                            if let Some(slot) = seen.get_mut(j) {
                                *slot = true;
                            }
                            stack.push((nx, ny));
                        }
                    }
                }
            }
        }
    }
    count
}
