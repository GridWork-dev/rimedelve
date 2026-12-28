//! Frozen parties, their markers, and the keep-home floor: the smallest number of villagers that
//! must stay home when a party leaves (`villagers.keep_home`).

use std::collections::BTreeSet;

use rimedelve_proto::{Command, Event, Outcome, ThawDenial, ThawTarget};
use rimedelve_sim::Pos;
use rimedelve_world::fixtures::{BRIDGE, one_floor, ruin_of};
use rimedelve_world::{Level, RelicId};

use crate::campaign::{Campaign, Content, DescentError, DescentOptions, Pool};
use crate::campaign_tests::{climb_out, freeze, freeze_events, go, no_enemies, p};
use crate::game::Game;
use crate::haul::Haul;
use crate::ruin_state::FrozenParty;
use crate::rules::{PartyKind, Rules};
use crate::testkit::set_torch;
use crate::testkit::{lane, rules_text_with};

fn level(text: &str) -> Level {
    one_floor(&lane(text)).expect("level parses")
}

fn with_start(start: u16) -> Rules {
    Rules::parse(&rules_text_with("start = 7", &format!("start = {start}"))).expect("rules")
}

fn content<'a>(rules: &'a Rules, level: &'a Level) -> Content<'a> {
    Content { rules, ruin: level }
}

#[test]
fn a_frozen_party_is_recorded_where_it_fell() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E....F....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    assert!(g.markers().is_empty());
    go(&mut g, p(6, 1, 0));
    let events = freeze_events(&mut g);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::FrozenPlaced { .. })),
        "a good tile is kept: {events:?}"
    );
    // The marker is there from the moment it froze, before the descent is finished.
    assert_eq!(
        g.markers(),
        [FrozenParty {
            id: 0,
            kind: PartyKind::Villagers,
            pos: p(6, 1, 0),
            haul: Haul::default(),
            since: 1,
            pending: None,
        }]
    );
    let report = c.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.outcome, Outcome::Frozen);
    assert_eq!(report.fell_at, Some(p(6, 1, 0)));
    assert_eq!(report.placed_at, Some(p(6, 1, 0)));
    assert_eq!(c.ruin.frozen.len(), 1);
    assert_eq!(c.ruin.next_frozen, 1);
    assert_eq!(
        c.pool,
        Pool {
            start: 7,
            home: 4,
            out: 0,
            frozen: 3
        }
    );
}

#[test]
fn a_frozen_party_is_placed_on_the_nearest_reachable_tile_when_the_fall_tile_is_bad() {
    // BRIDGE: ice over the channel at x = 5 to 7 carries the party. A marker counts the
    // water as liquid, so neither the ice nor the far side is a place for one.
    let rules = Rules::standard().expect("rules");
    let level = one_floor(BRIDGE).expect("level");
    let content = content(&rules, &level);
    for (fell, placed) in [(p(6, 1, 0), p(4, 1, 0)), (p(9, 1, 0), p(4, 1, 0))] {
        let mut c = Campaign::new(&content);
        let mut g = c
            .begin_descent(&content, PartyKind::Villagers, no_enemies())
            .expect("descends");
        go(&mut g, fell);
        let events = freeze_events(&mut g);
        let placed_event = Event::FrozenPlaced {
            fell_x: fell.x,
            fell_y: fell.y,
            fell_z: fell.z,
            x: placed.x,
            y: placed.y,
            z: placed.z,
        };
        let at = events
            .iter()
            .position(|e| *e == placed_event)
            .unwrap_or_else(|| panic!("no {placed_event:?} in {events:?}"));
        assert!(
            matches!(events[at - 1], Event::DescentEnded { .. }),
            "it follows the end of the descent"
        );
        assert_eq!(g.markers()[0].pos, placed);
        let report = c.finish_descent(&content, g).expect("finishes");
        assert_eq!(report.fell_at, Some(fell));
        assert_eq!(report.placed_at, Some(placed));
        assert_eq!(c.ruin.frozen[0].pos, placed);
    }
}

#[test]
fn a_second_frozen_party_is_added_not_replacing() {
    let rules = with_start(12);
    let level = level("@E....F....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    for (n, x) in [(0_u16, 5_u16), (1, 7)] {
        let mut g = c
            .begin_descent(&content, PartyKind::Villagers, no_enemies())
            .expect("descends");
        assert_eq!(
            g.markers().len(),
            usize::from(n),
            "the first is still there"
        );
        go(&mut g, p(x, 1, 0));
        freeze(&mut g);
        c.finish_descent(&content, g).expect("finishes");
    }
    let ids: Vec<u32> = c.ruin.frozen.iter().map(|f| f.id).collect();
    assert_eq!(ids, vec![0, 1]);
    assert_eq!(c.ruin.frozen[0].pos, p(5, 1, 0));
    assert_eq!(c.ruin.frozen[1].pos, p(7, 1, 0));
    assert_eq!(c.ruin.frozen[1].since, 2);
    assert_eq!(
        c.pool,
        Pool {
            start: 12,
            home: 6,
            out: 0,
            frozen: 6
        }
    );
}

#[test]
fn a_frozen_party_never_blocks_a_corridor() {
    // A one-wide corridor where the party fell is the only way to the cache beyond.
    let rules = Rules::standard().expect("rules");
    let level = level("@E..........F..");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    go(&mut g, p(6, 1, 0));
    freeze(&mut g);
    c.finish_descent(&content, g).expect("finishes");
    let mut later = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert_eq!(later.markers()[0].pos, p(6, 1, 0));
    // Through the marker's tile, on to the cache, and home again over it.
    go(&mut later, p(13, 1, 0));
    assert_eq!(later.haul().fuel_caches, 1);
    climb_out(&mut later);
    assert!(later.can_enter(p(6, 1, 0)));
}

/// Puts frozen villagers on `pos`, with the pool and the ruin as a campaign has them after
/// losing that party.
fn with_a_marker_at(c: &mut Campaign, pos: Pos) {
    c.pool.home = c.pool.start - 3;
    c.pool.frozen = 3;
    c.ruin.frozen.push(FrozenParty {
        id: c.ruin.next_frozen,
        kind: PartyKind::Villagers,
        pos,
        haul: Haul::default(),
        since: 1,
        pending: None,
    });
    c.ruin.next_frozen += 1;
    c.ruin.descents = 1;
}

#[test]
fn an_enemy_walks_over_a_marker_and_the_marker_stays() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E..h");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    with_a_marker_at(&mut c, p(4, 1, 0));
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, DescentOptions::default())
        .expect("descends");
    assert_eq!(g.enemies()[0].pos, p(5, 1, 0));
    let mut crossed = false;
    for _ in 0..4 {
        g.apply(Command::Wait);
        if g.enemies().first().is_some_and(|e| e.pos == p(4, 1, 0)) {
            crossed = true;
            assert!(g.can_enter(p(4, 1, 0)));
        }
    }
    assert!(crossed, "the husk stood on the marker's tile on its way");
    assert_eq!(g.markers().len(), 1);
    assert_eq!(g.markers()[0].pos, p(4, 1, 0));
}

#[test]
fn an_unseen_marker_is_not_a_thaw_target_and_a_denied_thaw_never_says_why() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    with_a_marker_at(&mut c, p(2, 1, 0));
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    // The torch lights the neighbour at once, so it is a target.
    assert_eq!(
        g.thaw_target(),
        Some(ThawTarget::Party { x: 2, y: 1, z: 0 })
    );
    // Make the cell unseen, as it is for a party that never lit it.
    let i = g.level().dims.index(p(2, 1, 0)).expect("in bounds");
    g.seen[i] = false;
    assert_eq!(g.thaw_target(), None, "an unseen neighbour is no target");
    set_torch(&mut g, 5);
    assert_eq!(
        g.apply(Command::Thaw),
        [Event::ThawDenied {
            why: ThawDenial::NothingThere
        }],
        "and the denial is the same whatever is there, the torch price included"
    );
    // The party's own cell is no exception.
    go(&mut g, p(2, 1, 0));
    assert!(g.seen(p(2, 1, 0)));
    assert_eq!(
        g.thaw_target(),
        Some(ThawTarget::Party { x: 2, y: 1, z: 0 })
    );
    let i = g.level().dims.index(p(2, 1, 0)).expect("in bounds");
    g.seen[i] = false;
    assert_eq!(g.thaw_target(), None, "its own cell must be seen as well");
}

/// A corridor with a stair down in it, then ice over water. `frozen_at` puts the party
/// on a cell of it by hand and freezes it there.
const STAIR_AND_ICE: [&str; 2] = [
    "###########\n#@.E>~~...#\n###########\n",
    "###########\n#...<.....#\n###########\n",
];

fn frozen_at(opts: DescentOptions, at: Pos) -> Game {
    let rules = Rules::standard().expect("rules");
    let level = ruin_of(&STAIR_AND_ICE).expect("two floors");
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, opts)
        .expect("descends");
    let party = g.party;
    g.world
        .query_one_mut::<&mut crate::game::Position>(party)
        .expect("the party")
        .0 = at;
    freeze(&mut g);
    g
}

#[test]
fn a_marker_is_never_placed_on_a_stair_cell() {
    // Frozen on the ice beside the stair: the nearest tile that can be reached is the
    // stair cell (4, 1), but no marker goes on a stair, so it goes on the next tile,
    // the entrance.
    let g = frozen_at(no_enemies(), p(5, 1, 0));
    assert_eq!(g.markers()[0].pos, p(3, 1, 0));
}

#[test]
fn a_floor_limit_keeps_the_marker_on_the_floors_the_party_may_enter() {
    // Frozen on floor 2 of a ruin whose stair down is a wall: the way home is floor
    // 1 alone, so the marker is carried up to it. With no limit it stays where it fell.
    let free = frozen_at(no_enemies(), p(6, 1, 2));
    assert_eq!(free.markers()[0].pos, p(6, 1, 2));
    let limited = frozen_at(
        DescentOptions {
            floor_limit: Some(1),
            ..no_enemies()
        },
        p(6, 1, 2),
    );
    assert_eq!(limited.markers()[0].pos.z, 0);
    assert_eq!(limited.markers()[0].pos, p(3, 1, 0));
}

#[test]
fn thermal_does_not_show_a_frozen_party() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E....F....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    go(&mut g, p(5, 1, 0));
    freeze(&mut g);
    c.finish_descent(&content, g).expect("finishes");
    let mut later = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert_eq!(
        later.apply(Command::ToggleThermal),
        [Event::ThermalSet { on: true }]
    );
    go(&mut later, p(3, 1, 0));
    assert!(later.thermal());
    assert!(
        later.contacts().is_empty(),
        "a frozen party gives off nothing the sight can see: {:?}",
        later.contacts()
    );
}

#[test]
fn a_frozen_villager_party_takes_three_off_the_pool_and_a_volunteer_party_does_not() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E.....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut v = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    freeze(&mut v);
    c.finish_descent(&content, v).expect("finishes");
    assert_eq!(c.pool, Pool::new(7), "volunteers are outside the pool");
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    assert_eq!(c.pool.home, 4);
    freeze(&mut g);
    c.finish_descent(&content, g).expect("finishes");
    assert_eq!(
        c.pool,
        Pool {
            start: 7,
            home: 4,
            out: 0,
            frozen: 3
        }
    );
    assert_eq!(c.workers(), 4);
}

#[test]
fn a_fallen_volunteer_party_leaves_a_marker_with_its_haul() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E.R.F....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut v = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    go(&mut v, p(6, 1, 0));
    assert_eq!(
        v.haul(),
        Haul {
            fuel_caches: 1,
            relics: 1
        }
    );
    freeze(&mut v);
    let marker = v.markers()[0];
    assert_eq!(marker.kind, PartyKind::Volunteers);
    assert_eq!(
        marker.haul,
        Haul {
            fuel_caches: 1,
            relics: 1
        }
    );
    let report = c.finish_descent(&content, v).expect("finishes");
    assert_eq!(report.outcome, Outcome::Frozen);
    assert_eq!(
        c.ruin.frozen,
        vec![marker],
        "the ruin keeps the marker until the next descent"
    );
    assert_eq!(c.pool, Pool::new(7));
    // What they took is gone from the ruin whatever happened to them.
    assert!(!c.ruin.relics[0].1.present);
    assert!(!c.ruin.caches[0].1.present);
}

#[test]
fn the_marker_clears_at_the_next_descent_and_the_haul_is_lost() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E.R.F....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut v = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    go(&mut v, p(6, 1, 0));
    freeze(&mut v);
    c.finish_descent(&content, v).expect("finishes");
    assert_eq!(c.ruin.frozen.len(), 1);
    let mut next = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert!(
        next.markers().is_empty(),
        "the volunteers' marker is cleared when the descent starts"
    );
    // The campaign stores that when the descent ends with a result (a void descent
    // would undo it), and then the marker is gone.
    assert_eq!(c.ruin.frozen.len(), 1);
    climb_out(&mut next);
    c.finish_descent(&content, next).expect("finishes");
    assert!(c.ruin.frozen.is_empty());
    // The relic they carried is lost for good: it never refills, and nothing gives it back. The
    // cache spot can refill at a restock.
    assert!(!c.ruin.relics[0].1.present);
    assert_eq!(c.ruin.relics[0].0, RelicId(0));
    // The ids of frozen parties are never reused.
    assert_eq!(c.ruin.next_frozen, 1);
}

#[test]
fn a_frozen_party_stays_through_many_descents() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E......F....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    go(&mut g, p(9, 1, 0));
    freeze(&mut g);
    c.finish_descent(&content, g).expect("finishes");
    let marker = c.ruin.frozen[0];
    let pool = c.pool;
    for n in 0..50 {
        let mut v = c
            .begin_descent(&content, PartyKind::Volunteers, no_enemies())
            .expect("descends");
        assert_eq!(v.markers(), [marker], "descent {n}");
        climb_out(&mut v);
        c.finish_descent(&content, v).expect("finishes");
        assert_eq!(c.ruin.frozen, vec![marker]);
        assert_eq!(c.pool, pool);
    }
    assert_eq!(c.ruin.descents, 51);
}

#[test]
fn the_state_hash_covers_the_markers() {
    let rules = Rules::standard().expect("rules");
    let level = level("@E.....");
    let content = content(&rules, &level);
    let mut c = Campaign::new(&content);
    let mut v = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    freeze(&mut v);
    c.finish_descent(&content, v).expect("finishes");
    let a = Game::descend(&content, &c, PartyKind::Villagers, no_enemies()).expect("builds");
    let mut other = c.clone();
    other.ruin.frozen.clear();
    // The volunteers' marker is cleared when the descent begins, so these two are the
    // same descent: a villager marker is what moves the hash.
    let b = Game::descend(&content, &other, PartyKind::Villagers, no_enemies()).expect("builds");
    assert_eq!(a.state_hash(), b.state_hash());
    let mut with_marker = c.clone();
    with_marker.ruin.frozen = vec![FrozenParty {
        id: 5,
        kind: PartyKind::Villagers,
        pos: p(4, 1, 0),
        haul: Haul::default(),
        since: 1,
        pending: None,
    }];
    let d =
        Game::descend(&content, &with_marker, PartyKind::Villagers, no_enemies()).expect("builds");
    assert_ne!(a.state_hash(), d.state_hash());
}

// ---- the keep-home floor through real descents --------------------------------------------------

/// What one party does in a real descent of a corridor in which every party freezes on (8, 1).
#[derive(Clone, Copy, Debug)]
enum Act {
    /// Climbs out at once.
    Extract,
    /// Walks to the marker, thaws what is there and climbs out.
    Rescue,
    /// Walks to (8, 1) and freezes.
    Freeze,
    /// Walks to the marker, thaws what is there and freezes.
    RescueThenFreeze,
    /// Is sent, and its game is handed back while the descent is still going.
    Void,
    /// Is sent, and its game is dropped (`Campaign::abandon`).
    Abandon,
}

#[derive(Default, Debug)]
struct Tally {
    descents: u32,
    recovered: u32,
    cancelled: u32,
    refused: u32,
    voided: u32,
}

fn play(c: &mut Campaign, content: &Content, kind: PartyKind, act: Act, tally: &mut Tally) -> bool {
    let before = c.clone();
    let mut g = match c.begin_descent(content, kind, no_enemies()) {
        Ok(g) => g,
        Err(DescentError::Send(_)) => {
            assert_eq!(*c, before, "a refused send changes nothing");
            tally.refused += 1;
            return false;
        }
        Err(other) => panic!("{other:?}"),
    };
    let run = |g: &mut Game, script: &str| {
        for cmd in crate::game::parse_script(script) {
            g.apply(cmd);
        }
    };
    let frozen_before = before.pool.frozen;
    match act {
        Act::Extract => {
            run(&mut g, "du");
        }
        Act::Rescue => {
            run(&mut g, "ddddddd f aaaaaa u");
        }
        Act::Freeze => {
            run(&mut g, "ddddddd");
            freeze(&mut g);
        }
        Act::RescueThenFreeze => {
            run(&mut g, "ddddddd f");
            let claimed = g.thawed_parties().len();
            freeze(&mut g);
            assert!(g.thawed_parties().is_empty(), "a fall cancels every claim");
            if claimed > 0 {
                tally.cancelled += 1;
            }
        }
        Act::Void => {
            run(&mut g, "ddddddd f");
            let report = c
                .finish_descent(content, g)
                .expect("a void descent finishes");
            assert_eq!(report.outcome, Outcome::Ongoing);
            assert_eq!(*c, before, "a void descent is a pure undo");
            tally.voided += 1;
            tally.descents += 1;
            return true;
        }
        Act::Abandon => {
            run(&mut g, "ddddddd f");
            drop(g);
            assert!(c.abandon());
            assert_eq!(*c, before, "an abandoned descent is a pure undo");
            tally.voided += 1;
            tally.descents += 1;
            return true;
        }
    }
    let report = c.finish_descent(content, g).expect("finishes");
    tally.descents += 1;
    tally.recovered += u32::from(report.recovered / 3);
    assert!(
        report.recovered <= frozen_before,
        "only the frozen come home"
    );
    true
}

/// The invariants of every campaign state.
fn assert_sound(c: &Campaign, keep: u16) {
    let pool = c.pool;
    assert_eq!(pool.home + pool.out + pool.frozen, pool.start, "{pool:?}");
    assert_eq!(pool.out, 0, "no party is down between descents");
    assert_eq!(c.descending, None);
    assert!(c.workers() >= keep, "{pool:?} under the floor of {keep}");
    let villagers = c
        .ruin
        .frozen
        .iter()
        .filter(|f| f.kind == PartyKind::Villagers)
        .count();
    assert_eq!(usize::from(pool.frozen), 3 * villagers, "{pool:?}");
    assert!(c.ruin.frozen.windows(2).all(|w| w[0].id < w[1].id));
    assert!(c.ruin.frozen.iter().all(|f| f.id < c.ruin.next_frozen));
    assert!(c.ruin.frozen.iter().all(|f| f.pending.is_none()));
    let volunteers = c.ruin.frozen.len() - villagers;
    assert!(
        volunteers <= 1,
        "a volunteer marker is cleared at the next descent"
    );
}

#[test]
fn the_real_campaign_keeps_the_floor_through_every_sequence_of_descents() {
    let acts = [
        Act::Extract,
        Act::Rescue,
        Act::Freeze,
        Act::RescueThenFreeze,
        Act::Void,
        Act::Abandon,
    ];
    let mut total = Tally::default();
    println!("start keep_home lowest workers states");
    for start in [4_u16, 5, 7, 9, 12] {
        for keep in 1_u16..=3 {
            let text = rules_text_with("start = 7", &format!("start = {start}"));
            let text = text.replacen("keep_home = 2", &format!("keep_home = {keep}"), 1);
            let rules = Rules::parse(&text).expect("rules");
            let level = level("@E.....F....");
            let content = Content {
                rules: &rules,
                ruin: &level,
            };
            let first = Campaign::new(&content);
            let key = |c: &Campaign| {
                let villagers = c
                    .ruin
                    .frozen
                    .iter()
                    .filter(|f| f.kind == PartyKind::Villagers)
                    .count();
                (
                    c.pool.home,
                    c.pool.frozen,
                    villagers,
                    c.ruin.frozen.len() - villagers,
                )
            };
            let mut seen = BTreeSet::from([key(&first)]);
            let mut frontier = vec![first];
            let mut lowest = start;
            for _ in 0..7 {
                let mut next = Vec::new();
                for state in &frontier {
                    for kind in [PartyKind::Villagers, PartyKind::Volunteers] {
                        for act in acts {
                            let mut c = state.clone();
                            if !play(&mut c, &content, kind, act, &mut total) {
                                continue;
                            }
                            assert_sound(&c, keep);
                            lowest = lowest.min(c.workers());
                            if seen.insert(key(&c)) {
                                next.push(c);
                            }
                        }
                    }
                }
                frontier = next;
            }
            println!("{start:5} {keep:9} {lowest:14} {:6}", seen.len());
            assert!(lowest >= keep);
        }
    }
    println!("{total:?}");
    assert!(total.recovered > 0, "the rescue path ran: {total:?}");
    assert!(total.cancelled > 0, "the cancel path ran: {total:?}");
    assert!(
        total.refused > 0,
        "the keep-home floor refused a send: {total:?}"
    );
    assert!(total.voided > 0, "{total:?}");
}
