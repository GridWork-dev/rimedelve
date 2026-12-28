//! Stairs and floors in `Game`.
#![allow(clippy::expect_used, clippy::panic)]

use rimedelve_game::{
    Command, Compass, Event, Game, Opened, Outcome, PartyKind, Pos, Rules, TICKS_PER_STEP,
    parse_script,
};
use rimedelve_world::fixtures::{TWOFLOOR, ruin_of};

fn at(x: u16, y: u16, z: u16) -> Pos {
    Pos { x, y, z }
}

fn two_floors() -> Game {
    Game::new(ruin_of(&TWOFLOOR).expect("parses")).expect("game")
}

fn play(g: &mut Game, script: &str) -> Vec<Vec<Event>> {
    parse_script(script)
        .into_iter()
        .map(|c| g.apply(c))
        .collect()
}

#[test]
fn moving_onto_a_stair_takes_the_pair() {
    let mut g = two_floors();
    assert_eq!(g.party().0, at(1, 1, 0));
    assert_eq!(g.floor(), 0);
    // South, east, then east again onto the `>` at (3, 2).
    let steps = play(&mut g, "sdd");
    let last = steps.last().expect("a step");
    assert_eq!(
        last[..3],
        [
            Event::StairsTaken { from_z: 0, to_z: 2 },
            Event::Moved {
                x: 3,
                y: 2,
                z: 2,
                facing: Compass::E
            },
            Event::TorchBurned {
                spent: 1,
                left: 117
            },
        ],
        "{last:?}"
    );
    assert!(matches!(last[3], Event::Ticked { .. }));
    assert_eq!(last.len(), 4);
    assert_eq!(
        g.party(),
        (at(3, 2, 2), Compass::E),
        "the party keeps its facing"
    );
    assert_eq!(g.floor(), 1);
}

#[test]
fn arriving_does_not_trigger_the_stair() {
    let mut g = two_floors();
    play(&mut g, "sdd");
    assert_eq!(g.party().0, at(3, 2, 2));
    // Standing on the landing changes nothing; a wait stays put.
    g.apply(Command::Wait);
    assert_eq!(g.party().0, at(3, 2, 2));
    // To go back: step off onto a neighbour, then on again.
    let off = g.apply(Command::Move(Compass::W));
    assert!(!off.iter().any(|e| matches!(e, Event::StairsTaken { .. })));
    assert_eq!(g.party().0, at(2, 2, 2));
    let back = g.apply(Command::Move(Compass::E));
    assert_eq!(back[0], Event::StairsTaken { from_z: 2, to_z: 0 });
    assert_eq!(g.party().0, at(3, 2, 0), "the `>` cell on floor 1");
    assert_eq!(g.floor(), 0);
}

#[test]
fn a_diagonal_onto_a_stair_obeys_the_corner_rule() {
    // The `>` at (2, 2) sits behind a wall corner from the start: the diagonal is
    // blocked (and free); going round it works.
    let floors = [
        "#####\n#@..#\n##>E#\n#####\n",
        "#####\n#<..#\n#####\n#####\n",
    ];
    let mut g = Game::new(ruin_of(&floors).expect("parses")).expect("game");
    assert_eq!(g.party().0, at(1, 1, 0));
    let before = g.state_hash();
    assert_eq!(g.apply(Command::Move(Compass::SE)), vec![Event::Blocked]);
    assert_eq!(g.state_hash(), before, "a blocked move is free");
    // Round it: east, then south onto the stair.
    g.apply(Command::Move(Compass::E));
    let taken = g.apply(Command::Move(Compass::S));
    assert_eq!(taken[0], Event::StairsTaken { from_z: 0, to_z: 2 });
    // The party lands on the `<` of floor 2.
    assert_eq!(g.party().0, at(1, 1, 2));
}

#[test]
fn an_enemy_never_notices_a_party_on_another_floor() {
    let floors = [
        "##############\n#@..>.......h#\n#..........E##\n##############\n",
        "##############\n#<...........#\n#............#\n##############\n",
    ];
    let mut g = Game::new(ruin_of(&floors).expect("parses")).expect("game");
    let husk = g.enemies();
    assert_eq!(husk.len(), 1);
    assert_eq!(husk[0].pos, at(12, 1, 0));
    // Down the stairs, then a dozen steps and waits on floor 2.
    let mut all = Vec::new();
    all.extend(play(&mut g, "ddd"));
    assert_eq!(g.floor(), 1);
    all.extend(play(&mut g, "dddddd.d.d.d"));
    assert_eq!(
        g.enemies(),
        husk,
        "its state is unchanged by the party's steps there"
    );
    assert!(
        !all.iter().flatten().any(|e| matches!(
            e,
            Event::EnemyNoticed { .. } | Event::EnemyMoved { .. } | Event::PartyHit { .. }
        )),
        "it never noticed the party"
    );
}

#[test]
fn another_floor_is_out_of_range_for_shots_and_thermal() {
    // A spitter and a husk on floor 1, close to the stair the party goes down.
    let floors = [
        "##########\n#@.>.p.h.#\n#.......E#\n##########\n",
        "##########\n#..<.....#\n#........#\n##########\n",
    ];
    let mut g = Game::new(ruin_of(&floors).expect("parses")).expect("game");
    play(&mut g, "dd");
    assert_eq!(g.floor(), 1);
    // The landing is at (3, 1, 2) and the spitter stands at (5, 1, 0), two tiles away but on
    // another floor. Thermal sight sees nothing there.
    assert_eq!(
        g.apply(Command::ToggleThermal),
        vec![Event::ThermalSet { on: true }]
    );
    let steps = play(&mut g, ".....");
    assert!(g.contacts().is_empty(), "{:?}", g.contacts());
    assert!(
        !steps.iter().flatten().any(|e| matches!(
            e,
            Event::EnemyAimed { .. } | Event::EnemyNoticed { .. } | Event::PartyHit { .. }
        )),
        "nothing on floor 1 notices, aims or shoots at floor 2"
    );
    assert_eq!(g.outcome(), Outcome::Ongoing);
}

#[test]
fn seen_is_per_layer() {
    // Long floors, so the far end of floor 2 is out of every light's reach.
    let wall = "#".repeat(24);
    let one = format!(
        "{wall}\n#@.E>{}#\n#{}#\n{wall}\n",
        ".".repeat(18),
        ".".repeat(22)
    );
    let two = format!(
        "{wall}\n#<{}#\n#{}#\n{wall}\n",
        ".".repeat(21),
        ".".repeat(22)
    );
    let mut g = Game::new(ruin_of(&[one.as_str(), two.as_str()]).expect("parses")).expect("game");
    // At step 0 floor 1 around the party is seen, and floor 2 only around its
    // own stair lamp: the far end is not.
    assert!(g.seen(at(1, 1, 0)) && g.seen(at(4, 1, 0)));
    assert!(
        g.seen(at(1, 1, 2)),
        "the stair lamp on floor 2 lights its cell"
    );
    assert!(
        !g.seen(at(20, 1, 2)),
        "the far end of floor 2 is not seen yet"
    );
    let floor_one: Vec<(u16, u16)> = (0..24)
        .flat_map(|x| (0..4).map(move |y| (x, y)))
        .filter(|&(x, y)| g.seen(at(x, y, 0)))
        .collect();
    play(&mut g, "ddd");
    assert_eq!(g.party().0, at(1, 1, 2));
    // Floor 1 stays remembered after the stairs; floor 2 around the landing is seen.
    for &(x, y) in &floor_one {
        assert!(g.seen(at(x, y, 0)), "({x}, {y}) on floor 1 stays seen");
    }
    assert!(g.seen(at(2, 2, 2)), "floor 2 around the landing");
    assert!(!g.seen(at(20, 1, 2)), "the far end is still unseen");
    assert!(!g.seen(at(20, 1, 0)), "and so is the far end of floor 1");
}

#[test]
fn steps_home_across_floors() {
    let mut g = two_floors();
    assert_eq!(
        g.steps_home(),
        Some(2),
        "floor 1: the entrance is two cells east"
    );
    play(&mut g, "sdd");
    assert_eq!(g.party().0, at(3, 2, 2));
    // Off the landing, back on it, then north to the entrance: three steps, and
    // the stair step counts.
    assert_eq!(g.steps_home(), Some(3));
    g.apply(Command::Move(Compass::W));
    assert_eq!(
        g.steps_home(),
        Some(2),
        "one step onto the `<` carries the party up"
    );
    g.apply(Command::Move(Compass::E));
    assert_eq!(g.party().0, at(3, 2, 0));
    assert_eq!(g.steps_home(), Some(1));
    g.apply(Command::Move(Compass::N));
    assert_eq!(g.steps_home(), Some(0));
    assert_eq!(
        g.apply(Command::Climb)[1].clone(),
        Event::DescentEnded {
            outcome: Outcome::Extracted,
            x: 3,
            y: 1,
            z: 0
        }
    );
}

#[test]
fn the_state_hash_follows_the_party_between_floors() {
    // (The floor count's own place in the hash is isolated in the unit test
    // `the_floor_count_is_hashed_and_it_alone_moves_with_it`.)
    let a = two_floors();
    let mut b = two_floors();
    assert_eq!(a.state_hash(), b.state_hash());
    play(&mut b, "sdd");
    assert_ne!(a.state_hash(), b.state_hash());
    assert_eq!(a.sim().dims().d, 3, "two floors and the slab between them");
}

/// A walled `w x h` room with `marks` (x, y, glyph) placed inside it.
fn room(w: usize, h: usize, marks: &[(usize, usize, char)]) -> String {
    let mut rows: Vec<Vec<char>> = (0..h)
        .map(|y| {
            (0..w)
                .map(|x| {
                    if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                        '#'
                    } else {
                        '.'
                    }
                })
                .collect()
        })
        .collect();
    for &(x, y, glyph) in marks {
        rows[y][x] = glyph;
    }
    rows.into_iter()
        .map(|row| row.into_iter().chain(['\n']).collect::<String>())
        .collect()
}

/// A step goes over every cell of every layer (the sim's ticks and relight, the `seen` pass), and
/// its cost must stay linear in the volume. The ruin here is a big one, three floors of 128 x 96
/// (five layers, 61 440 cells), dense with lights, doors, water and enemies. The test builds it
/// through `ruin_descent` (the terrain overlay and its freeze rule run), checks that the steps
/// advanced the sim by exactly their ticks, and bounds a step by a multiple of its own bare sim
/// ticks, so that a busy machine does not change the result.
#[test]
fn a_step_costs_a_bounded_multiple_of_its_sim_ticks() {
    let (w, h) = (128_usize, 96_usize);
    let mut floors: Vec<String> = Vec::new();
    for floor in 0..3 {
        let mut marks: Vec<(usize, usize, char)> = Vec::new();
        // A brazier every 8 cells: a dense set of static lights and heat sources.
        for y in (4..h - 2).step_by(8) {
            for x in (4..w - 2).step_by(8) {
                marks.push((x, y, '*'));
            }
        }
        // 60 doors along one row, 100 water cells along another, 24 husks.
        for x in (5..125).step_by(2) {
            marks.push((x, 20, 'D'));
        }
        for x in 10..110 {
            marks.push((x, 30, '~'));
        }
        for x in (5..125).step_by(5) {
            marks.push((x, 60, 'h'));
        }
        match floor {
            0 => marks.extend([(1, 1, '@'), (3, 1, 'E'), (10, 10, '>')]),
            1 => marks.extend([(10, 10, '<'), (20, 10, '>')]),
            _ => marks.push((20, 10, '<')),
        }
        floors.push(room(w, h, &marks));
    }
    let texts: Vec<&str> = floors.iter().map(String::as_str).collect();
    let level = ruin_of(&texts).expect("parses");
    assert_eq!(level.dims.d, 5);
    assert_eq!(level.dims.len(), 128 * 96 * 5);
    let started = std::time::Instant::now();
    let mut game = Game::ruin_descent(
        level,
        // A torch that outlasts the 200 steps (the standard 120 would not).
        Rules::parse(&rimedelve_game::STANDARD_RULES.replacen("start = 120", "start = 4000", 1))
            .expect("rules"),
        PartyKind::Villagers,
        &Opened::default(),
    )
    .expect("ruin descends");
    println!(
        "step cost: building the game and settling its ice took {:?}",
        started.elapsed()
    );
    let before = game.sim().tick();
    // The cost of a step is bounded against the sim's own cost, not against the clock: the four
    // ticks of a step are the work the game cannot avoid and are linear in the volume, so a step
    // must cost no more than a fixed multiple of the same ticks run bare on a copy of the sim. Both
    // are measured back to back in rounds of 20 steps and the fastest round of each counts, so a
    // busy machine slows the two together and a spike in one round is dropped. Quadratic work in a
    // step (a search of the doors for every enemy, say) would grow the ratio with the volume; a
    // limit in milliseconds would only fail on slow machines.
    let rounds = 10_u32;
    let per_round = 20_u32;
    let mut raw = game.sim().clone();
    let mut fastest_game = std::time::Duration::MAX;
    let mut fastest_raw = std::time::Duration::MAX;
    for round in 0..rounds {
        let started = std::time::Instant::now();
        for _ in 0..per_round * TICKS_PER_STEP {
            raw.step();
        }
        fastest_raw = fastest_raw.min(started.elapsed());
        let started = std::time::Instant::now();
        for step in 0..per_round {
            let dir = if (round * per_round + step).is_multiple_of(2) {
                Compass::S
            } else {
                Compass::N
            };
            game.apply(Command::Move(dir));
        }
        fastest_game = fastest_game.min(started.elapsed());
    }
    assert_eq!(
        game.sim().tick() - before,
        u64::from(rounds * per_round * TICKS_PER_STEP),
        "every step ran its ticks"
    );
    let ratio = fastest_game.as_secs_f64() / fastest_raw.as_secs_f64();
    println!(
        "step cost: {:?} a step against {:?} for its bare ticks, {ratio:.2} times, \
         on 3 floors of 128 x 96 (debug)",
        fastest_game / per_round,
        fastest_raw / per_round
    );
    assert!(
        ratio < RATIO_LIMIT,
        "a step costs {ratio:.2} times its bare ticks"
    );
}

/// A step may cost this many times its own four sim ticks (see the test above). A debug build
/// measured about 1.2; the limit leaves five times that for noise.
const RATIO_LIMIT: f64 = 6.0;
