//! Small ruins for tests. Each is plain level text; the ones with several floors are a list of
//! floor texts, floor 1 first, for [`crate::ruin::level_from_floors`]. A test that needs a variant
//! edits the text.

use crate::level::{Level, LevelError, parse_level};
use crate::ruin::level_from_floors;

/// Two 7 x 5 floors, one `>` and one `<`, the entrance and the start on floor 1.
pub const TWOFLOOR: [&str; 2] = [
    "#######\n#@.E..#\n#..>..#\n#.....#\n#######\n",
    "#######\n#.....#\n#..<..#\n#.....#\n#######\n",
];

/// An entrance room, and a side room behind one `D` holding an `F`.
pub const DOORROOM: &str = "###########\n#@.E..#...#\n#.....D.F.#\n#.....#...#\n###########\n";

/// A corridor one cell wide with three cells of water across it, an `R` on the far side.
pub const BRIDGE: &str = "##############\n#@.E.~~~.R...#\n##############\n";

/// The flood hall: water along a row, a boiler `&` at its west end, the trigger `^` before it on
/// the way in, and vents `V` in the wall below all but the first water cell. When a descent starts
/// (after the `settle_ticks` of `rules.txt`) only the water cell next to the boiler (x = 9) is
/// liquid; after the boiler is cut every water cell is ice within 76 ticks (19 steps). The ruin
/// validator allows 20 steps.
pub const HALL: &str =
    "####################\n#@.E.^..&~~~~~~~~~.#\n##########VVVVVVVV##\n####################\n";

/// A stair whose pair has no passable neighbour: the upper stair's neighbour
/// reaches the landing, but the landing has no legal first step.
pub const ISLANDLANDING: [&str; 2] = [
    "#######\n#@.E..#\n#..>..#\n#######\n",
    "#######\n#######\n###<###\n#######\n",
];

/// The same, but the landing has one open neighbour, so it can step off and
/// back on and get home.
pub const OPENLANDING: [&str; 2] = [
    "#######\n#@.E..#\n#..>..#\n#######\n",
    "#######\n#######\n###<.##\n#######\n",
];

/// A one-floor level with an ice block across a corridor, an `F` behind it.
pub const BLOCKROOM: &str = "##########\n#@.E.I.F.#\n##########\n";

/// A fixture's floors as a level, reading-order ids.
pub fn ruin_of(floors: &[&str]) -> Result<Level, LevelError> {
    let named: Vec<(String, String)> = floors
        .iter()
        .enumerate()
        .map(|(i, text)| (format!("floor-{}", i + 1), (*text).to_string()))
        .collect();
    level_from_floors(&named, None)
}

/// A one-floor fixture as a level.
pub fn one_floor(text: &str) -> Result<Level, LevelError> {
    parse_level(text)
}
