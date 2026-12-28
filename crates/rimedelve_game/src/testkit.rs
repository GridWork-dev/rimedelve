//! Test helpers shared by the unit tests of this crate: small levels, variants of the rules, and
//! functions that set the torch or a member's warmth.

use rimedelve_proto::{Command, Event, Role};
use rimedelve_sim::Pos;
use rimedelve_world::{Level, parse_level};

use crate::game::Game;
use crate::party::Members;
use crate::rules::{Rules, STANDARD_RULES};

/// A one-row corridor level: `mid` between walls, walls above and below.
pub(crate) fn lane(mid: &str) -> String {
    let wall = "#".repeat(mid.chars().count() + 2);
    format!("{wall}\n#{mid}#\n{wall}\n")
}

pub(crate) fn level(text: &str) -> Level {
    parse_level(text).expect("level parses")
}

pub(crate) fn at(x: u16, y: u16) -> Pos {
    Pos { x, y, z: 0 }
}

/// The standard rules text with the first `from` replaced by `to`.
pub(crate) fn rules_text_with(from: &str, to: &str) -> String {
    assert!(STANDARD_RULES.contains(from), "no `{from}` in the rules");
    STANDARD_RULES.replacen(from, to, 1)
}

pub(crate) fn rules_with(from: &str, to: &str) -> Rules {
    Rules::parse(&rules_text_with(from, to)).expect("edited rules parse")
}

/// The standard rules with a Husk that acts only every second turn. The Husk is the
/// first enemy in the rules, so the first `period = 1` is its own.
pub(crate) fn slow_husk_rules() -> Rules {
    rules_with("period = 1", "period = 2")
}

pub(crate) fn game_on(text: &str) -> Game {
    Game::new(level(text)).expect("game builds")
}

pub(crate) fn set_torch(game: &mut Game, left: u16) {
    let party = game.party;
    let torch = game
        .world
        .query_one_mut::<&mut crate::game::Torch>(party)
        .expect("party has a torch");
    torch.0 = left;
}

pub(crate) fn set_warmth(game: &mut Game, role: Role, warmth: u8) {
    let party = game.party;
    let members = game
        .world
        .query_one_mut::<&mut Members>(party)
        .expect("party has members");
    members.0[role.index()].warmth = warmth;
}

pub(crate) fn warmth(game: &Game) -> [u8; 3] {
    game.members().map(|m| m.warmth)
}

/// Applies each command letter of `script` and returns the events of each
/// action (letters that parse to nothing are skipped).
pub(crate) fn play(game: &mut Game, script: &str) -> Vec<Vec<Event>> {
    crate::game::parse_script(script)
        .into_iter()
        .map(|cmd: Command| game.apply(cmd))
        .collect()
}

// Small levels with at most two enemies: `h` is a Husk, `p` a Spitter and
// `s` a Shade; the party starts at `@`.

pub(crate) fn husk() -> String {
    lane("@..h...E")
}
pub(crate) fn slow() -> String {
    lane("@.h....E")
}
pub(crate) fn spit() -> String {
    lane("@.....p..E")
}
pub(crate) fn spit_near() -> String {
    lane("@p...E")
}
pub(crate) fn range5() -> String {
    lane("...@....p..E")
}
pub(crate) fn range6() -> String {
    lane("...@.....p.E")
}
pub(crate) fn shade() -> String {
    lane("@.s....E")
}
pub(crate) fn queue() -> String {
    lane("@.hh....E")
}
pub(crate) fn over() -> String {
    lane("@..hp..E")
}
pub(crate) fn two_spit() -> String {
    lane("@..p.p.E")
}
pub(crate) fn thin() -> String {
    lane("@#..p....E")
}
pub(crate) const CORNER: &str = "######\n#@#.E#\n#..h.#\n######\n";
pub(crate) const ORDER: &str = "#######\n#h....#\n#..@.E#\n#h....#\n#######\n";
pub(crate) const LBEND: &str = "#######\n#p..@.#\n#####.#\n#####E#\n#######\n";
