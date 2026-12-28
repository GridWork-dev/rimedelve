//! Text level format: parsing, validation and conversion to a [`Sim`].
//!
//! One floor per file, one character per tile:
//!
//! | char | meaning                                   |
//! |------|-------------------------------------------|
//! | `#`  | wall                                      |
//! | `.`  | floor                                     |
//! | `@`  | party start (floor, facing north)         |
//! | `E`  | exit (floor)                              |
//! | `D`  | door (floor, recorded in [`Level::doors`])|
//! | `*`  | heat source at 640 (floor; also a brazier that lights its tile) |
//! | `,`  | open sky (floor, in [`Level::sky`]; lit by the sky) |
//! | `<` `>` | stairs up and down (floor, in [`Level::stairs`]; only in a ruin of several floors) |
//! | `~`  | water (floor, in [`Level::water`]; the cold freezes it) |
//! | `I`  | ice block (a blocking tile that thaws open, in [`Level::ice_blocks`]) |
//! | `F` `R` | fuel cache and relic spots (floor, in [`Level::fuel`], [`Level::relics`]) |
//! | `V`  | cold vent (floor held at ambient, in [`Level::vents`]) |
//! | `&` `^` | the boiler and the trigger that cuts it (floor; one of each, or neither) |
//! | `a`-`z` | enemy spawn (floor, in [`Level::spawns`]) |
//!
//! A lowercase letter is only a place: which enemy it names is decided in `rimedelve_game`, not
//! here. `D`, `~`, `I`, `F`, `R`, `V`, `&`, `^`, `<` and `>` are floor in the wall flags. Whether a
//! door, water or an ice block is in the way is also decided there (`rimedelve_game::terrain`), and
//! only in a ruin descent: elsewhere the party walks over them.
//!
//! A level has exactly one `@` and one `E`, which in a ruin both stand on floor 1. A ruin's stairs
//! pair in reading order (row by row, left to right): the first `>` of a floor leads to the first
//! `<` of the next floor, the second to the second, and none may be left over.
//!
//! All lines must have the same length; a blank line is an error, and there are no comments. The
//! size limits are those of [`LevelError::TooLarge`]. Line and column numbers in errors start at 1,
//! and columns count characters. A ruin is several such floors stacked by
//! [`crate::ruin::parse_ruin`].

use rimedelve_sim::{Dims, Facing, Pos, Sim, SimError, Temp};
use std::collections::VecDeque;
use std::fmt;

use crate::floor::{assemble, parse_floor};
use crate::ids::LevelIds;

/// The 24 x 12 level `scaffold`: two rooms on one corridor, and a small room with a heat source
/// behind a door. Embedded, like the levels below, so every target can load it.
pub const SCAFFOLD_LEVEL: &str = include_str!("../../../assets/levels/scaffold.txt");

/// A 120 x 60 level that does not fit the default 80 x 30 view: two rooms
/// joined by one corridor and a door, for the camera and zoom tests.
pub const SCROLL_TEST_LEVEL: &str = include_str!("../../../assets/levels/scroll-test.txt");

/// A 40 x 12 proving ground for the game rules: three rooms and one enemy of
/// each kind, the Spitter's room with two cover walls. For tests and
/// snapshots.
pub const PROVING_LEVEL: &str = include_str!("../../../assets/levels/proving.txt");

/// The 68 x 22 grey-box descent: two routes from the start room to the exit
/// room, the short one past Husks and a Spitter, the long one through a dark
/// way with Shades.
pub const GREY_BOX_LEVEL: &str = include_str!("../../../assets/levels/grey-box.txt");

/// The embedded level called `name` (`scaffold`, `scroll-test`, `proving` or
/// `grey-box`), or `None`.
pub fn embedded_level(name: &str) -> Option<&'static str> {
    match name {
        "scaffold" => Some(SCAFFOLD_LEVEL),
        "scroll-test" => Some(SCROLL_TEST_LEVEL),
        "proving" => Some(PROVING_LEVEL),
        "grey-box" => Some(GREY_BOX_LEVEL),
        _ => None,
    }
}

/// Temperature of a `*` heat source, in sixteenths of a degree.
pub const SOURCE_TEMP: Temp = 640;

/// A stair: stepping onto `from` puts the party on `to`, the paired stair cell. Both directions of
/// a pair are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stair {
    pub from: Pos,
    pub to: Pos,
    /// `true` for a `>` (towards the deeper floor).
    pub down: bool,
}

/// Temperature of the boiler. A cold vent holds the ambient temperature instead.
pub const BOILER_TEMP: Temp = SOURCE_TEMP;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    /// Floor `f` (0-based) is layer `z = 2f`, a solid slab is layer `2f + 1`;
    /// a one-floor level has `d == 1`.
    pub dims: Dims,
    /// Wall flags in index order `x + w * (y + h * z)`; slab layers are solid.
    pub solid: Vec<bool>,
    pub start: Pos,
    pub facing: Facing,
    pub exit: Pos,
    pub doors: Vec<Pos>,
    pub sources: Vec<(Pos, Temp)>,
    /// Open-sky tiles (`,`), floor cells in reading order. The game lights each at `light.sky`.
    pub sky: Vec<Pos>,
    /// Enemy spawns: a floor tile and its lowercase letter, in reading order
    /// (row by row, left to right, floor by floor).
    pub spawns: Vec<(Pos, char)>,
    /// How many floors the level has.
    pub floors: u8,
    /// The stairs, both directions of each pair, sorted by `(z, y, x)` of `from`.
    pub stairs: Vec<Stair>,
    /// Water cells (`~`), reading order.
    pub water: Vec<Pos>,
    /// Fuel cache spots (`F`).
    pub fuel: Vec<Pos>,
    /// Relic spots (`R`).
    pub relics: Vec<Pos>,
    /// Cold vents (`V`).
    pub vents: Vec<Pos>,
    /// The boiler (`&`), a heat source until the trigger cuts it.
    pub boiler: Option<Pos>,
    /// The trigger (`^`) whose first step cuts the boiler.
    pub trigger: Option<Pos>,
    /// Ice blocks (`I`).
    pub ice_blocks: Vec<Pos>,
    /// Stable ids, parallel to `doors`, `fuel`, `relics`, `spawns` and `ice_blocks`.
    pub ids: LevelIds,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LevelError {
    /// No tiles at all.
    Empty,
    /// A line whose length differs from the first line's.
    Ragged {
        line: usize,
    },
    /// A character outside the format.
    UnknownChar {
        ch: char,
        line: usize,
        col: usize,
    },
    MissingStart,
    MultipleStarts,
    MissingExit,
    /// More than one `E`. A level has exactly one exit.
    MultipleExits,
    /// The start cannot reach the exit over open cells.
    Unreachable,
    /// More than 65535 columns or rows (coordinates are `u16`), more than 255 floors, or more
    /// than [`crate::floor::MAX_CELLS`] cells.
    TooLarge,
    /// The start is on a floor other than floor 1.
    StartNotOnFloorOne,
    /// The entrance is on a floor other than floor 1.
    EntranceNotOnFloorOne,
    /// A `>` with no `<` on the floor below, or a `<` with no `>` on the floor above. `floor` is
    /// the floor of the unpaired stair, 0-based.
    StairUnpaired {
        x: u16,
        y: u16,
        floor: u8,
    },
    /// A `<` on floor 1 or a `>` on the last floor.
    StairInWrongFloor {
        x: u16,
        y: u16,
        floor: u8,
    },
    BoilerWithoutTrigger,
    TriggerWithoutBoiler,
    /// More than one `&`. A ruin has at most one boiler.
    MultipleBoilers,
    /// More than one `^`. A ruin has at most one trigger.
    MultipleTriggers,
    /// A manifest line that is not `floor N NAME FILE`, `ids FILE`, `id_drift N` or a comment, or a
    /// second `ids` or `id_drift` line.
    UnknownManifestLine {
        line: usize,
    },
    /// A floor the manifest names that is missing, out of order or unreadable.
    FloorMissing {
        floor: usize,
    },
    /// The manifest names an ids file that cannot be read.
    IdsFileUnreadable,
    /// A line of the ids file that is not `KIND ID FLOOR X Y` or `KIND ID retired`.
    IdsFileBadLine {
        line: usize,
    },
    /// A feature with no id in the ids file.
    IdMissing {
        kind: &'static str,
        floor: String,
        x: u16,
        y: u16,
    },
    /// An id listed twice, or two ids at one place.
    IdDuplicate {
        kind: &'static str,
        id: u16,
    },
    /// An id that moved to another floor.
    IdFloorChanged {
        kind: &'static str,
        id: u16,
    },
    /// Two floors with one name: features at the same place on both would share an id.
    DuplicateFloorName {
        name: String,
    },
    /// No unused `u16` id is left for a feature of this kind.
    IdsExhausted {
        kind: &'static str,
    },
    /// An error inside the floor called `name`.
    InFloor {
        name: String,
        error: Box<LevelError>,
    },
}

impl fmt::Display for LevelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LevelError::Empty => write!(f, "level is empty"),
            LevelError::Ragged { line } => {
                write!(f, "line {line} is not the same length as line 1")
            }
            LevelError::UnknownChar { ch, line, col } => {
                write!(f, "unknown character {ch:?} at line {line}, column {col}")
            }
            LevelError::MissingStart => write!(f, "level has no start (@)"),
            LevelError::MultipleStarts => write!(f, "level has more than one start (@)"),
            LevelError::MissingExit => write!(f, "level has no exit (E)"),
            LevelError::MultipleExits => write!(f, "level has more than one exit (E)"),
            LevelError::Unreachable => write!(f, "the exit cannot be reached from the start"),
            LevelError::TooLarge => write!(
                f,
                "level is wider or taller than 65535 tiles, or has more than 4194304 cells"
            ),
            LevelError::DuplicateFloorName { name } => {
                write!(f, "two floors are called {name:?}")
            }
            LevelError::IdsExhausted { kind } => {
                write!(f, "more {kind}s than there are ids (65536)")
            }
            LevelError::StartNotOnFloorOne => write!(f, "the start (@) is not on floor 1"),
            LevelError::EntranceNotOnFloorOne => write!(f, "the entrance (E) is not on floor 1"),
            LevelError::StairUnpaired { x, y, floor } => write!(
                f,
                "the stair at ({x}, {y}) on floor {} has no partner",
                u16::from(*floor) + 1
            ),
            LevelError::StairInWrongFloor { x, y, floor } => write!(
                f,
                "the stair at ({x}, {y}) on floor {} leads nowhere",
                u16::from(*floor) + 1
            ),
            LevelError::BoilerWithoutTrigger => write!(f, "a boiler (&) needs a trigger (^)"),
            LevelError::TriggerWithoutBoiler => write!(f, "a trigger (^) needs a boiler (&)"),
            LevelError::MultipleBoilers => write!(f, "more than one boiler (&)"),
            LevelError::MultipleTriggers => write!(f, "more than one trigger (^)"),
            LevelError::UnknownManifestLine { line } => {
                write!(
                    f,
                    "manifest line {line} is not `floor N NAME FILE`, `ids FILE` or `id_drift N`"
                )
            }
            LevelError::FloorMissing { floor } => {
                write!(f, "floor {floor} is missing, out of order or unreadable")
            }
            LevelError::IdsFileUnreadable => write!(f, "the ids file cannot be read"),
            LevelError::IdsFileBadLine { line } => {
                write!(
                    f,
                    "ids line {line} is not `KIND ID FLOOR X Y` or `KIND ID retired`"
                )
            }
            LevelError::IdMissing { kind, floor, x, y } => {
                write!(
                    f,
                    "the {kind} at ({x}, {y}) on {floor} has no id in the ids file"
                )
            }
            LevelError::IdDuplicate { kind, id } => write!(f, "{kind} id {id} is listed twice"),
            LevelError::IdFloorChanged { kind, id } => {
                write!(f, "{kind} id {id} changed floor")
            }
            LevelError::InFloor { name, error } => write!(f, "in {name}: {error}"),
        }
    }
}

impl std::error::Error for LevelError {}

/// Parses the text format. Never panics; every malformed input maps to a
/// [`LevelError`].
pub fn parse_level(text: &str) -> Result<Level, LevelError> {
    assemble(vec![parse_floor(text, 0)?])
}

/// Checks that the start reaches the exit over open (non-wall) cells, moving
/// north, south, east or west.
pub fn check_connectivity(level: &Level) -> Result<(), LevelError> {
    let open = |p: Pos| level.dims.index(p).is_some_and(|i| !level.solid[i]);
    if !open(level.start) || !open(level.exit) {
        return Err(LevelError::Unreachable);
    }
    let mut seen = vec![false; level.solid.len()];
    let mut queue = VecDeque::new();
    if let Some(i) = level.dims.index(level.start) {
        seen[i] = true;
        queue.push_back(level.start);
    }
    while let Some(p) = queue.pop_front() {
        if p == level.exit {
            return Ok(());
        }
        for facing in [Facing::N, Facing::E, Facing::S, Facing::W] {
            let Some(next) = p.neighbour(facing, level.dims) else {
                continue;
            };
            if let Some(i) = level.dims.index(next)
                && !level.solid[i]
                && !seen[i]
            {
                seen[i] = true;
                queue.push_back(next);
            }
        }
    }
    Err(LevelError::Unreachable)
}

impl Level {
    /// Builds a simulation with this level's walls (every layer, the slabs between floors
    /// included) and heat sources: `*`, the boiler and the cold vents, which hold `ambient` so
    /// heat drains into them. Stair lamps depend on the rules and are the game's to add; no door,
    /// water or ice block is a wall here (the game's terrain rule decides, and only in a ruin
    /// descent).
    pub fn to_sim(&self, ambient: Temp) -> Result<Sim, SimError> {
        let mut sim = Sim::new(self.dims, ambient)?;
        for z in 0..self.dims.d {
            for y in 0..self.dims.h {
                for x in 0..self.dims.w {
                    let p = Pos { x, y, z };
                    if self.dims.index(p).is_some_and(|i| self.solid[i]) {
                        sim.set_solid(p, true)?;
                    }
                }
            }
        }
        for &(p, temp) in &self.sources {
            sim.set_source(p, Some(temp))?;
        }
        if let Some(p) = self.boiler {
            sim.set_source(p, Some(BOILER_TEMP))?;
        }
        for &p in &self.vents {
            sim.set_source(p, Some(ambient))?;
        }
        Ok(sim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TINY: &str = "#####\n#@.E#\n#.*D#\n#####\n";

    #[test]
    fn parses_scaffold_level() {
        let level = parse_level(SCAFFOLD_LEVEL).expect("scaffold parses");
        assert_eq!(level.dims, Dims { w: 24, h: 12, d: 1 });
        assert_eq!(level.solid.len(), 24 * 12);
        assert_eq!(level.start, Pos { x: 3, y: 3, z: 0 });
        assert_eq!(level.facing, Facing::N);
        assert_eq!(level.exit, Pos { x: 19, y: 3, z: 0 });
        assert_eq!(level.doors, vec![Pos { x: 11, y: 7, z: 0 }]);
        assert_eq!(level.sources, vec![(Pos { x: 12, y: 9, z: 0 }, 640)]);
        assert_eq!(check_connectivity(&level), Ok(()));
    }

    #[test]
    fn open_sky_is_a_floor_tile_listed_in_reading_order() {
        let level = parse_level("#####\n#@,,#\n#,#E#\n#####\n").expect("sky parses");
        let at = |x, y| Pos { x, y, z: 0 };
        assert_eq!(level.sky, vec![at(2, 1), at(3, 1), at(1, 2)]);
        for p in &level.sky {
            let i = level.dims.index(*p).expect("on the grid");
            assert!(!level.solid[i], "{p:?} is a floor tile");
        }
        assert_eq!(check_connectivity(&level), Ok(()), "sky tiles are walkable");
        // The sim sees them as open floor with no heat of their own.
        let sim = level.to_sim(-320).expect("sim");
        assert!(!sim.is_solid(at(2, 1)));
        // The embedded one-floor levels have no `,`, so they have no sky.
        for text in [
            SCAFFOLD_LEVEL,
            SCROLL_TEST_LEVEL,
            PROVING_LEVEL,
            GREY_BOX_LEVEL,
        ] {
            assert!(parse_level(text).expect("parses").sky.is_empty());
        }
    }

    #[test]
    fn embedded_level_by_name() {
        assert_eq!(embedded_level("scaffold"), Some(SCAFFOLD_LEVEL));
        assert_eq!(embedded_level("scroll-test"), Some(SCROLL_TEST_LEVEL));
        assert_eq!(embedded_level("nope"), None);
        assert_eq!(embedded_level(""), None);
    }

    #[test]
    fn embedded_levels_include_the_grey_box() {
        assert_eq!(embedded_level("proving"), Some(PROVING_LEVEL));
        assert_eq!(embedded_level("grey-box"), Some(GREY_BOX_LEVEL));

        let proving = parse_level(PROVING_LEVEL).expect("proving parses");
        assert_eq!(proving.dims, Dims { w: 40, h: 12, d: 1 });
        assert_eq!(proving.start, Pos { x: 3, y: 5, z: 0 });
        assert_eq!(proving.exit, Pos { x: 38, y: 5, z: 0 });
        assert_eq!(
            proving.spawns,
            vec![
                (Pos { x: 9, y: 2, z: 0 }, 'h'),
                (Pos { x: 14, y: 4, z: 0 }, 'p'),
                (Pos { x: 6, y: 9, z: 0 }, 's'),
            ]
        );
        assert_eq!(proving.sources, vec![(Pos { x: 30, y: 10, z: 0 }, 640)]);
        assert_eq!(check_connectivity(&proving), Ok(()));

        let grey = parse_level(GREY_BOX_LEVEL).expect("grey-box parses");
        assert_eq!(grey.dims, Dims { w: 68, h: 22, d: 1 });
        assert_eq!(grey.start, Pos { x: 4, y: 7, z: 0 });
        assert_eq!(grey.exit, Pos { x: 63, y: 7, z: 0 });
        assert_eq!(
            grey.spawns,
            vec![
                (Pos { x: 22, y: 2, z: 0 }, 'h'),
                (Pos { x: 39, y: 4, z: 0 }, 'p'),
                (Pos { x: 26, y: 10, z: 0 }, 'h'),
                (Pos { x: 44, y: 15, z: 0 }, 's'),
                (Pos { x: 25, y: 16, z: 0 }, 's'),
                (Pos { x: 27, y: 19, z: 0 }, 'h'),
                (Pos { x: 47, y: 19, z: 0 }, 's'),
            ],
            "seven spawns; ids 0 to 6 in reading order"
        );
        assert_eq!(
            grey.sources,
            vec![
                (Pos { x: 7, y: 4, z: 0 }, 640),
                (Pos { x: 60, y: 9, z: 0 }, 640)
            ]
        );
        assert_eq!(check_connectivity(&grey), Ok(()));
    }

    #[test]
    fn rejects_empty() {
        assert_eq!(parse_level(""), Err(LevelError::Empty));
        assert_eq!(parse_level("\n"), Err(LevelError::Empty));
        assert_eq!(parse_level("\n\n"), Err(LevelError::Empty));
    }

    #[test]
    fn rejects_ragged_with_line_number() {
        assert_eq!(
            parse_level("####\n#@E#\n###\n"),
            Err(LevelError::Ragged { line: 3 })
        );
        assert_eq!(
            parse_level("###\n#@E#\n####\n"),
            Err(LevelError::Ragged { line: 2 })
        );
        // A blank line in the middle is a ragged line, not a skipped one.
        assert_eq!(
            parse_level("####\n\n#@E#\n"),
            Err(LevelError::Ragged { line: 2 })
        );
        // So is a stray blank line at the end.
        assert_eq!(
            parse_level("####\n#@E#\n\n"),
            Err(LevelError::Ragged { line: 3 })
        );
    }

    #[test]
    fn rejects_unknown_char_with_position() {
        assert_eq!(
            parse_level("####\n#@X#\n#E.#\n####"),
            Err(LevelError::UnknownChar {
                ch: 'X',
                line: 2,
                col: 3
            })
        );
        // Columns count characters, not bytes.
        assert_eq!(
            parse_level("####\n#@é#\n#E.#\n####"),
            Err(LevelError::UnknownChar {
                ch: 'é',
                line: 2,
                col: 3
            })
        );
        assert_eq!(
            parse_level("#### \n#@E#\n"),
            Err(LevelError::UnknownChar {
                ch: ' ',
                line: 1,
                col: 5
            })
        );
    }

    #[test]
    fn lowercase_letters_are_spawns_in_reading_order() {
        let level = parse_level("#####\n#@h.#\n#p.E#\n#####\n").expect("parses");
        assert_eq!(
            level.spawns,
            vec![
                (Pos { x: 2, y: 1, z: 0 }, 'h'),
                (Pos { x: 1, y: 2, z: 0 }, 'p')
            ]
        );
    }

    #[test]
    fn spawn_tiles_are_floor() {
        let level = parse_level("#####\n#@h.#\n#p.E#\n#####\n").expect("parses");
        let sim = level.to_sim(0).expect("sim builds");
        for &(p, _) in &level.spawns {
            assert!(!sim.is_solid(p), "{p:?}");
            let i = level.dims.index(p).expect("on the grid");
            assert!(!level.solid[i], "{p:?}");
        }
    }

    #[test]
    fn connectivity_ignores_spawns() {
        let level = parse_level("######\n#@.hE#\n######\n").expect("parses");
        assert_eq!(check_connectivity(&level), Ok(()));
    }

    #[test]
    fn other_characters_are_still_errors() {
        assert_eq!(
            parse_level("####\n#@X#\n#E.#\n####"),
            Err(LevelError::UnknownChar {
                ch: 'X',
                line: 2,
                col: 3
            })
        );
        assert_eq!(
            parse_level("####\n#@1#\n#E.#\n####"),
            Err(LevelError::UnknownChar {
                ch: '1',
                line: 2,
                col: 3
            })
        );
        assert_eq!(parse_level("#@@E#\n"), Err(LevelError::MultipleStarts));
    }

    #[test]
    fn a_level_with_no_spawns_has_an_empty_list() {
        let level = parse_level(SCAFFOLD_LEVEL).expect("scaffold parses");
        assert!(level.spawns.is_empty());
    }

    #[test]
    fn rejects_missing_and_multiple_starts() {
        assert_eq!(parse_level("#E#\n"), Err(LevelError::MissingStart));
        assert_eq!(parse_level("#@@E#\n"), Err(LevelError::MultipleStarts));
        assert_eq!(
            parse_level("#@#\n#@#\n#E#\n"),
            Err(LevelError::MultipleStarts)
        );
    }

    #[test]
    fn rejects_missing_exit() {
        assert_eq!(parse_level("#@.#\n"), Err(LevelError::MissingExit));
        assert_eq!(parse_level("#@EE#\n"), Err(LevelError::MultipleExits));
    }

    #[test]
    fn detects_unreachable_exit() {
        let level = parse_level("#@#E#\n").expect("parses");
        assert_eq!(check_connectivity(&level), Err(LevelError::Unreachable));
        let level = parse_level("#@.E#\n").expect("parses");
        assert_eq!(check_connectivity(&level), Ok(()));
        // A wall of solid cells in a larger room also cuts the path.
        let level = parse_level("@.#.\n..#.\n..#E\n").expect("parses");
        assert_eq!(check_connectivity(&level), Err(LevelError::Unreachable));
    }

    #[test]
    fn to_sim_marks_walls_and_sources() {
        let level = parse_level(TINY).expect("parses");
        let sim = level.to_sim(-320).expect("sim builds");
        assert_eq!(sim.dims(), Dims { w: 5, h: 4, d: 1 });
        assert!(sim.is_solid(Pos { x: 0, y: 0, z: 0 }));
        assert!(sim.is_solid(Pos { x: 4, y: 3, z: 0 }));
        assert!(!sim.is_solid(Pos { x: 1, y: 1, z: 0 }), "start is floor");
        assert!(!sim.is_solid(Pos { x: 3, y: 1, z: 0 }), "exit is floor");
        assert!(!sim.is_solid(Pos { x: 3, y: 2, z: 0 }), "door is floor");
        assert!(!sim.is_solid(Pos { x: 2, y: 2, z: 0 }), "source is floor");
        assert_eq!(sim.temp(Pos { x: 2, y: 2, z: 0 }), 640);
        assert_eq!(sim.temp(Pos { x: 1, y: 1, z: 0 }), -320);
    }

    #[test]
    fn accepts_crlf_and_missing_trailing_newline() {
        let a = parse_level("####\r\n#@E#\r\n####\r\n").expect("crlf parses");
        let b = parse_level("####\n#@E#\n####").expect("no trailing newline");
        assert_eq!(a, b);
    }

    #[test]
    fn random_text_never_panics() {
        let alphabet: Vec<char> = "#.@ED*x é\n\r".chars().collect();
        let mut state: u64 = 12345;
        for _ in 0..3000 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let len = usize::try_from((state >> 33) % 80).expect("small");
            let mut text = String::new();
            for _ in 0..len {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let pick = usize::try_from((state >> 33) % alphabet.len() as u64).expect("small");
                text.push(alphabet[pick]);
            }
            if let Ok(level) = parse_level(&text) {
                let _ = check_connectivity(&level);
                let _ = level.to_sim(0);
            }
        }
    }

    #[test]
    fn oversized_levels_are_an_error_not_a_panic() {
        let wide = format!("{}\n", "#".repeat(usize::from(u16::MAX) + 1));
        assert_eq!(parse_level(&wide), Err(LevelError::TooLarge));
        // 2049 x 2049 fits `u16` but is more than 1 << 22 cells.
        let first = format!("#@E{}\n", "#".repeat(2046));
        let rest = format!("{}\n", "#".repeat(2049)).repeat(2048);
        // The parser refuses it before it allocates the cells.
        assert_eq!(
            parse_level(&format!("{first}{rest}")),
            Err(LevelError::TooLarge),
            "more than 1 << 22 cells is refused at the parse"
        );
    }
}
