//! The cold, measured on the real sim.
//!
//! The distances and tick counts asserted here were read from the sim, not worked out by hand. The
//! tests that measure one print it (`--nocapture`).
#![allow(clippy::expect_used, clippy::panic, clippy::print_stdout)]

use rimedelve_game::{AMBIENT, Dims, Game, Pos, Rules, Sim};
use rimedelve_world::fixtures::{ISLANDLANDING, TWOFLOOR, ruin_of};
use rimedelve_world::parse_level;

fn at(x: u16, y: u16, z: u16) -> Pos {
    Pos { x, y, z }
}

fn rules() -> Rules {
    Rules::standard().expect("standard rules")
}

/// The largest Chebyshev distance `d` from `from` along +x with ice 0 at every
/// cell up to `d`.
fn clear_radius(sim: &Sim, from: Pos, limit: u16) -> u16 {
    let mut r = 0;
    for d in 0..=limit {
        if sim.ice(Pos {
            x: from.x + d,
            ..from
        }) == 0
        {
            r = d;
        } else {
            break;
        }
    }
    r
}

#[test]
fn an_unheated_cell_reaches_ice_40_in_40_ticks_and_saturates_in_255() {
    let mut sim = Sim::new(Dims { w: 24, h: 12, d: 1 }, AMBIENT).expect("sim");
    let probe = at(12, 6, 0);
    let (mut at40, mut at255) = (None, None);
    for tick in 1..=300_u32 {
        sim.step();
        if at40.is_none() && sim.ice(probe) >= 40 {
            at40 = Some(tick);
        }
        if at255.is_none() && sim.ice(probe) == 255 {
            at255 = Some(tick);
        }
    }
    println!("MEASURE open room: ice 40 at tick {at40:?}, saturated at tick {at255:?}");
    assert_eq!(at40, Some(40), "40 ticks are 10 steps");
    assert_eq!(at255, Some(255));
}

#[test]
fn a_lamp_in_an_open_floor_clears_two_tiles_at_the_start_and_six_later() {
    // One lamp at the standard `lamp_temp` in an open floor: how far its warmth keeps ice at 0
    // after `settle_ticks`, when a descent begins, and long after.
    let r = rules();
    // 81 x 81, so that the edge is far from the patch: heat cannot leave the grid, and in a small
    // one it would come back and widen the patch.
    let mut sim = Sim::new(Dims { w: 81, h: 81, d: 1 }, AMBIENT).expect("sim");
    let lamp = at(40, 40, 0);
    sim.set_source(lamp, Some(r.ice.lamp_temp)).expect("lamp");
    let mut at_settle = 0;
    for tick in 1..=2256_u32 {
        sim.step();
        if tick == u32::from(r.ice.settle_ticks) {
            at_settle = clear_radius(&sim, lamp, 40);
        }
    }
    let later = clear_radius(&sim, lamp, 40);
    println!(
        "MEASURE lamp {}: clear radius {at_settle} after {} ticks, {later} after 2256 (stair_zone {})",
        r.ice.lamp_temp, r.ice.settle_ticks, r.ice.stair_zone
    );
    assert_eq!(at_settle, 2, "in an open floor");
    assert_eq!(later, 6);
    // The patch only grows: the lamp keeps adding heat and none leaves the grid.
    assert!(later >= at_settle);
}

#[test]
fn no_heat_crosses_a_slab() {
    let level = ruin_of(&TWOFLOOR).expect("parses");
    let mut sim = level.to_sim(AMBIENT).expect("sim");
    // A lamp on floor 1 only.
    sim.set_source(at(3, 2, 0), Some(640)).expect("lamp");
    for _ in 0..2000 {
        sim.step();
    }
    assert!(sim.temp(at(1, 1, 0)) > 0, "floor 1 is warm");
    for y in 0..level.dims.h {
        for x in 0..level.dims.w {
            let p = at(x, y, 2);
            if sim.is_solid(p) {
                continue;
            }
            assert_eq!(sim.temp(p), AMBIENT, "floor 2 at ({x}, {y})");
            assert_eq!(sim.light(p), 0);
        }
    }
    // And no light either: floor 1's lamp never lights floor 2.
    sim.relight(&[(at(3, 2, 0), 4)]);
    assert_eq!(sim.light(at(3, 2, 0)), 4);
    for y in 0..level.dims.h {
        for x in 0..level.dims.w {
            assert_eq!(sim.light(at(x, y, 2)), 0, "floor 2 at ({x}, {y})");
        }
    }
}

#[test]
fn cells_held_at_or_above_zero_have_no_ice_and_a_far_one_is_iced() {
    let r = rules();
    let level =
        parse_level("######################\n#@..................E#\n######################\n")
            .expect("parses");
    let mut sim = level.to_sim(AMBIENT).expect("sim");
    // One cell held at exactly 0 degrees C and one above 0. A cell far from both stays below 0.
    let zero = at(3, 1, 0);
    let warm = at(17, 1, 0);
    sim.set_source(zero, Some(0)).expect("zero");
    sim.set_source(warm, Some(160)).expect("warm");
    for _ in 0..r.ice.settle_ticks {
        sim.step();
    }
    let seals = r.ice.door_seals_at.max(r.ice.water_freezes_at);
    assert_eq!(
        sim.ice(zero),
        0,
        "ice on a cell held at exactly 0 neither grows nor melts"
    );
    assert_eq!(sim.ice(warm), 0, "a cell held above 0 stays clear");
    let cold = at(10, 1, 0);
    assert!(
        sim.temp(cold) < 0 && sim.ice(cold) >= seals,
        "the cold side is iced"
    );
}

#[test]
fn heated_cells_stay_clear() {
    let r = rules();
    let level =
        parse_level("######################\n#@..*...............E#\n######################\n")
            .expect("parses");
    let sim = Game::build_sim(&level, &r, true).expect("sim");
    // The `*` at x = 4 is a heat source: the cells within 2 of it have no ice, the far end has.
    for x in 2..=6 {
        assert_eq!(sim.ice(at(x, 1, 0)), 0, "x = {x}");
    }
    assert!(sim.ice(at(20, 1, 0)) >= 40);
}

#[test]
fn single_floor_levels_start_without_ice() {
    let r = rules();
    for name in ["scaffold", "scroll-test", "proving", "grey-box"] {
        let text = rimedelve_game::embedded_level(name).expect("embedded");
        let game = Game::new(parse_level(text).expect("parses")).expect("game");
        assert_eq!(game.sim().tick(), 0, "{name}");
        // No ice anywhere at the start: the settle ticks run only for a ruin descent.
        let d = game.sim().dims();
        for z in 0..d.d {
            for y in 0..d.h {
                for x in 0..d.w {
                    assert_eq!(game.sim().ice(at(x, y, z)), 0, "{name} ({x}, {y})");
                }
            }
        }
    }
    // build_sim without `settle` is the level's own sim for a level with no stairs.
    let level = parse_level(rimedelve_game::SCAFFOLD_LEVEL).expect("parses");
    let built = Game::build_sim(&level, &r, false).expect("sim");
    assert_eq!(built, level.to_sim(AMBIENT).expect("sim"));
}

#[test]
fn the_stair_zones_of_a_small_ruin_stay_free_of_ice() {
    let r = rules();
    let level = ruin_of(&TWOFLOOR).expect("parses");
    let mut sim = Game::build_sim(&level, &r, true).expect("sim");
    let zone = u16::from(r.ice.stair_zone);
    let check = |sim: &Sim, when: &str| {
        for stair in &level.stairs {
            for dy in 0..=2 * zone {
                for dx in 0..=2 * zone {
                    let (Some(x), Some(y)) = (
                        (stair.from.x + dx).checked_sub(zone),
                        (stair.from.y + dy).checked_sub(zone),
                    ) else {
                        continue;
                    };
                    let p = Pos {
                        x,
                        y,
                        z: stair.from.z,
                    };
                    if !level.dims.contains(p) || sim.is_solid(p) {
                        continue;
                    }
                    assert_eq!(
                        sim.ice(p),
                        0,
                        "{when}: {p:?} near the stair {:?}",
                        stair.from
                    );
                }
            }
        }
    };
    check(&sim, "after the settle");
    for _ in 0..2000 {
        sim.step();
    }
    check(&sim, "after 2000 more ticks");
}

#[test]
fn a_walled_in_landing_is_held_at_the_lamp_temperature() {
    // The landing on floor 2 is a single cell in the rock, held at its lamp's temperature. Floor 1
    // has a lamp of its own.
    let r = rules();
    let level = ruin_of(&ISLANDLANDING).expect("parses");
    let sim = Game::build_sim(&level, &r, true).expect("sim");
    assert_eq!(sim.temp(at(3, 2, 2)), r.ice.lamp_temp);
    assert!(
        sim.ice(at(1, 1, 0)) == 0,
        "floor 1's own lamp warms its small room"
    );
}
