//! The campaign, the ruin state, restock and the descent options.

use std::collections::VecDeque;

use rimedelve_proto::{Command, Compass, Event, Outcome, Role, ThawTarget};
use rimedelve_sim::Pos;
use rimedelve_world::fixtures::{DOORROOM, one_floor, ruin_of};
use rimedelve_world::{BlockId, CacheId, DoorId, Level, RelicId, SpotId};

use crate::campaign::{
    Campaign, Content, Descending, DescentError, DescentOptions, FinishError, Mode, Pool, SendError,
};
use crate::game::Game;
use crate::haul::{Haul, ItemId};
use crate::ruin_state::{FrozenParty, RuinState, SpotState, restock};
use crate::rules::{PartyKind, Rules};
use crate::testkit::{lane, rules_text_with, set_torch, set_warmth};

/// Floor 1: the entrance at (3, 1), the start at (1, 1), a cache at (5, 1), a husk at
/// (8, 1) and the stair down at (6, 3).
const F1: &str = "###########\n#@.E.F..h.#\n#.........#\n#.....>...#\n###########\n";
/// Floor 2: caches at (1, 1) and (8, 3), a relic at (3, 1), a husk at (5, 1) and the
/// stair up at (5, 2).
const F2: &str = "###########\n#F.R.h....#\n#....<....#\n#.......F.#\n###########\n";

fn ruin() -> Level {
    ruin_of(&[F1, F2]).expect("the fixture parses")
}

fn rules_excl(exclusion: u8) -> Rules {
    Rules::parse(&rules_text_with(
        "exclusion = 6",
        &format!("exclusion = {exclusion}"),
    ))
    .expect("rules")
}

pub(crate) fn no_enemies() -> DescentOptions {
    DescentOptions {
        enemy_spots: Some(Vec::new()),
        ..DescentOptions::default()
    }
}

pub(crate) fn p(x: u16, y: u16, z: u16) -> Pos {
    Pos { x, y, z }
}

/// The compass steps of a shortest walk from the party to `goal`, over cells the party
/// may enter, enemies ignored.
fn path_to(game: &Game, goal: Pos) -> Vec<Compass> {
    let (start, _) = game.party();
    let dims = game.sim().dims();
    let mut prev: Vec<Option<(Pos, Compass)>> = vec![None; dims.len() as usize];
    let mut seen = vec![false; dims.len() as usize];
    let mut queue = VecDeque::new();
    seen[dims.index(start).expect("start in bounds")] = true;
    queue.push_back(start);
    while let Some(at) = queue.pop_front() {
        if at == goal {
            break;
        }
        for dir in Compass::ALL {
            let Some(next) = game.step_landing(at, dir) else {
                continue;
            };
            let i = dims.index(next).expect("landing in bounds");
            if !seen[i] {
                seen[i] = true;
                prev[i] = Some((at, dir));
                queue.push_back(next);
            }
        }
    }
    let mut steps = Vec::new();
    let mut at = goal;
    while at != start {
        let i = dims.index(at).expect("goal in bounds");
        let (from, dir) = prev[i].expect("the goal is reachable");
        steps.push(dir);
        at = from;
    }
    steps.reverse();
    steps
}

pub(crate) fn go(game: &mut Game, goal: Pos) {
    for dir in path_to(game, goal) {
        game.apply(Command::Move(dir));
    }
    assert_eq!(game.party().0, goal);
}

/// Home by the shortest walk, then up.
pub(crate) fn climb_out(game: &mut Game) {
    let exit = game.level().exit;
    go(game, exit);
    let events = game.apply(Command::Climb);
    assert!(
        events.iter().any(|e| matches!(
            e,
            Event::DescentEnded {
                outcome: Outcome::Extracted,
                ..
            }
        )),
        "{events:?}"
    );
}

/// The party freezes where it stands: no torch and one warmth each.
pub(crate) fn freeze(game: &mut Game) {
    freeze_events(game);
}

/// [`freeze`], and every event of the three waits that did it.
pub(crate) fn freeze_events(game: &mut Game) -> Vec<Event> {
    set_torch(game, 0);
    for role in Role::ALL {
        set_warmth(game, role, 1);
    }
    let mut events = Vec::new();
    for _ in 0..3 {
        events.extend(game.apply(Command::Wait));
    }
    assert_eq!(game.outcome(), Outcome::Frozen);
    events
}

/// Walks at the first enemy of the list and attacks it, until none is left.
pub(crate) fn kill_all(game: &mut Game) {
    for _ in 0..80 {
        let Some(enemy) = game.enemies().first().copied() else {
            return;
        };
        let (party, _) = game.party();
        assert_eq!(party.z, enemy.pos.z, "the fixture keeps them on one floor");
        let dx = i32::from(enemy.pos.x) - i32::from(party.x);
        let dy = i32::from(enemy.pos.y) - i32::from(party.y);
        let dir = Compass::ALL
            .into_iter()
            .find(|d| d.delta() == (dx.signum(), dy.signum()))
            .expect("a direction");
        game.apply(Command::Move(dir));
    }
    panic!("the enemies were not all killed");
}

pub(crate) struct Setup {
    pub(crate) rules: Rules,
    pub(crate) level: Level,
}

impl Setup {
    pub(crate) fn new() -> Setup {
        Setup {
            rules: Rules::standard().expect("rules"),
            level: ruin(),
        }
    }

    pub(crate) fn with_rules(rules: Rules) -> Setup {
        Setup {
            rules,
            level: ruin(),
        }
    }

    pub(crate) fn content(&self) -> Content<'_> {
        Content {
            rules: &self.rules,
            ruin: &self.level,
        }
    }
}

pub(crate) struct SplitMix64(pub(crate) u64);

impl SplitMix64 {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

// ---- the campaign at the start -------------------------------------------------

#[test]
fn a_new_campaign_has_every_spot_present() {
    let s = Setup::new();
    let c = Campaign::new(&s.content());
    assert_eq!(c.pool, Pool::new(7));
    assert_eq!(c.workers(), 7);
    assert_eq!(c.ruin.descents, 0);
    assert_eq!(c.ruin.caches.len(), 3);
    assert_eq!(c.ruin.relics.len(), 1);
    assert_eq!(c.ruin.enemies.len(), 2);
    let states = c
        .ruin
        .caches
        .iter()
        .map(|(_, s)| s)
        .chain(c.ruin.relics.iter().map(|(_, s)| s))
        .chain(c.ruin.enemies.iter().map(|(_, s)| s));
    for spot in states {
        assert_eq!(*spot, SpotState::PRESENT);
    }
    assert!(c.ruin.frozen.is_empty() && c.ruin.melted.is_empty());
    assert_eq!(c.descending, None);
}

// ---- the remembered layer persists -------------------------------------

#[test]
fn seen_persists_across_descents() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let far = p(8, 1, 0);
    let fresh = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert!(!fresh.seen(far), "out of the torch's reach at the start");
    let mut g = fresh;
    go(&mut g, p(3, 1, 0));
    assert!(
        g.seen(far),
        "five tiles from the entrance the torch reaches it"
    );
    let exit = g.level().exit;
    assert_eq!(g.party().0, exit);
    g.apply(Command::Climb);
    c.finish_descent(&content, g).expect("finishes");
    assert!(c.ruin.seen.iter().any(|seen| *seen));
    let second = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert!(second.seen(far), "what was seen starts seen");
    assert_ne!(
        second.party().0,
        far,
        "and the party is back at the start, from where it could not see it"
    );
}

#[test]
fn seen_is_merged_back_on_a_frozen_outcome() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    go(&mut g, p(3, 1, 0));
    freeze(&mut g);
    let seen_by_the_game: Vec<bool> = g.seen.clone();
    c.finish_descent(&content, g).expect("finishes");
    assert_eq!(c.ruin.seen, seen_by_the_game);
}

// ---- plain data ---------------------------------------------------------

fn is_plain<T: Clone + std::fmt::Debug + PartialEq + Eq + Send + Sync + 'static>() {}

#[test]
fn campaign_is_plain_data() {
    is_plain::<Campaign>();
    is_plain::<RuinState>();
    is_plain::<Pool>();
    is_plain::<FrozenParty>();
    is_plain::<SpotState>();
    is_plain::<DescentOptions>();
    let s = Setup::new();
    let c = Campaign::new(&s.content());
    let copy = c.clone();
    assert_eq!(copy, c);
    assert_eq!(copy.hash(), c.hash());
    assert_eq!(copy.ruin.hash(), c.ruin.hash());
    // One can be built from public fields alone.
    let built = Campaign {
        pool: Pool {
            start: 7,
            home: 7,
            out: 0,
            frozen: 0,
        },
        ruin: RuinState {
            descents: c.ruin.descents,
            melted: Vec::new(),
            thawed_blocks: Vec::new(),
            caches: c.ruin.caches.clone(),
            relics: c.ruin.relics.clone(),
            enemies: c.ruin.enemies.clone(),
            frozen: Vec::new(),
            next_frozen: 0,
            seen: c.ruin.seen.clone(),
        },
        descending: None,
        mode: Mode::Standard,
        settlement: None,
    };
    assert_eq!(built, c);
}

#[test]
fn a_ruin_state_keeps_its_lists_in_id_order() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let sorted = |r: &RuinState| {
        r.melted.windows(2).all(|w| w[0] < w[1])
            && r.thawed_blocks.windows(2).all(|w| w[0] < w[1])
            && r.caches.windows(2).all(|w| w[0].0 < w[1].0)
            && r.relics.windows(2).all(|w| w[0].0 < w[1].0)
            && r.enemies.windows(2).all(|w| w[0].0 < w[1].0)
            && r.frozen.windows(2).all(|w| w[0].id < w[1].id)
    };
    assert!(sorted(&c.ruin));
    // A descent that takes a cache.
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert!(sorted(&c.ruin));
    go(&mut g, p(5, 1, 0));
    climb_out(&mut g);
    c.finish_descent(&content, g).expect("finishes");
    assert!(sorted(&c.ruin));
    // A state with the lists scrambled and a repeated id is put right.
    let mut r = c.ruin.clone();
    r.caches.reverse();
    r.enemies.reverse();
    r.melted = vec![DoorId(3), DoorId(1), DoorId(3)];
    r.thawed_blocks = vec![BlockId(2), BlockId(0)];
    r.sort();
    assert!(sorted(&r));
    assert_eq!(r.melted, vec![DoorId(1), DoorId(3)]);
}

#[test]
fn melted_doors_are_ids_not_positions() {
    // Two versions of a ruin, the door on another tile in the second. Its id is its place in
    // reading order here, so it is 0 in both, and a melted door is melted wherever it stands.
    let before = one_floor(DOORROOM).expect("level");
    let after = one_floor("###########\n#@.E...D..#\n#.......F.#\n#.........#\n###########\n")
        .expect("level");
    assert_eq!(before.doors, vec![p(6, 2, 0)]);
    assert_eq!(after.doors, vec![p(7, 1, 0)]);
    let rules = Rules::standard().expect("rules");
    for level in [&before, &after] {
        let content = Content {
            rules: &rules,
            ruin: level,
        };
        let mut c = Campaign::new(&content);
        c.ruin.melted = vec![DoorId(0)];
        let g = c
            .begin_descent(&content, PartyKind::Volunteers, no_enemies())
            .expect("descends");
        let door = level.doors[0];
        assert_eq!(
            g.terrain(door),
            crate::terrain::Terrain::Door(crate::terrain::DoorState::Melted),
            "{door:?}"
        );
        assert!(!g.sim().is_solid(door));
    }
    // And a door that was not melted is sealed in the same ruin.
    let content = Content {
        rules: &rules,
        ruin: &after,
    };
    let mut c = Campaign::new(&content);
    let g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert_eq!(
        g.terrain(after.doors[0]),
        crate::terrain::Terrain::Door(crate::terrain::DoorState::Sealed)
    );
}

// ---- restock ---------------------------------------------------

fn empty_caches(r: &mut RuinState, when: &[(u16, u32)]) {
    for &(id, at) in when {
        RuinState::empty(&mut r.caches, CacheId(id), at);
    }
}

fn present_caches(r: &RuinState) -> Vec<u16> {
    r.caches
        .iter()
        .filter(|(_, s)| s.present)
        .map(|(id, _)| id.0)
        .collect()
}

#[test]
fn restock_refills_the_oldest_emptied_caches_first() {
    let text = rules_text_with("fuel_caches = 4", "fuel_caches = 2");
    let rules = Rules::parse(&text.replacen("exclusion = 6", "exclusion = 1", 1)).expect("rules");
    let s = Setup::with_rules(rules);
    let content = s.content();
    let mut r = RuinState::new(&content);
    empty_caches(&mut r, &[(0, 5), (1, 3), (2, 4)]);
    restock(&mut r, &content);
    assert_eq!(present_caches(&r), vec![1, 2], "emptied at 3 and 4 refill");
    let again = {
        let mut x = r.clone();
        restock(&mut x, &content);
        x
    };
    assert_eq!(
        present_caches(&again),
        vec![0, 1, 2],
        "the next restock refills the one left"
    );
}

#[test]
fn restock_refills_ties_by_spot_id() {
    let text = rules_text_with("fuel_caches = 4", "fuel_caches = 2");
    let rules = Rules::parse(&text.replacen("exclusion = 6", "exclusion = 1", 1)).expect("rules");
    let s = Setup::with_rules(rules);
    let content = s.content();
    let mut r = RuinState::new(&content);
    empty_caches(&mut r, &[(2, 7), (0, 7), (1, 7)]);
    restock(&mut r, &content);
    assert_eq!(present_caches(&r), vec![0, 1], "the lowest ids of the tie");
}

/// A level of five husk spots in a row, for the share of enemy spots.
fn row_of_husks() -> Level {
    one_floor(&lane("@E.h.h.h.h.h........")).expect("level")
}

#[test]
fn restock_refills_a_share_of_enemy_spots_rounded_up() {
    let level = row_of_husks();
    let ids: Vec<SpotId> = level.ids.spots.clone();
    assert_eq!(ids.len(), 5);
    for percent in [40_u8, 50, 100, 1] {
        let text = rules_text_with(
            "enemy_spots_percent = 40",
            &format!("enemy_spots_percent = {percent}"),
        );
        let rules = Rules::parse(&text).expect("rules");
        let content = Content {
            rules: &rules,
            ruin: &level,
        };
        for emptied in 0..=5_usize {
            let mut r = RuinState::new(&content);
            for (i, id) in ids.iter().take(emptied).enumerate() {
                RuinState::empty(&mut r.enemies, *id, u32::try_from(i).expect("small") + 1);
            }
            restock(&mut r, &content);
            // ceil(emptied * percent / 100) by the plain integer formula.
            let product = emptied * usize::from(percent);
            let expected = product / 100 + usize::from(product % 100 != 0);
            let now_emptied = r.enemies.iter().filter(|(_, s)| !s.present).count();
            assert_eq!(
                emptied - now_emptied,
                expected,
                "{emptied} emptied at {percent} percent"
            );
            // The oldest refilled: the ones left empty are the newest.
            let left: Vec<u32> = r
                .enemies
                .iter()
                .filter(|(_, s)| !s.present)
                .map(|(_, s)| s.emptied_at)
                .collect();
            let mut want: Vec<u32> = (1..=emptied)
                .map(|i| u32::try_from(i).expect("small"))
                .collect();
            want.drain(..expected);
            assert_eq!(left, want);
        }
    }
}

#[test]
fn relics_never_refill() {
    let s = Setup::with_rules(rules_excl(1));
    let content = s.content();
    let mut r = RuinState::new(&content);
    RuinState::empty(&mut r.relics, RelicId(0), 1);
    for _ in 0..20 {
        restock(&mut r, &content);
    }
    assert!(!r.relics[0].1.present);
    assert_eq!(r.relics[0].1.emptied_at, 1);
}

#[test]
fn nothing_refills_near_a_stair_or_a_frozen_party() {
    // On the two-floor fixture every spot is within 6 tiles of a stair: nothing refills.
    let s = Setup::new();
    let content = s.content();
    let mut r = RuinState::new(&content);
    empty_caches(&mut r, &[(0, 1), (1, 1), (2, 1)]);
    RuinState::empty(&mut r.enemies, SpotId(0), 1);
    RuinState::empty(&mut r.enemies, SpotId(1), 1);
    restock(&mut r, &content);
    assert!(present_caches(&r).is_empty());
    assert!(r.enemies.iter().all(|(_, s)| !s.present));

    // A long corridor, a cache at each end, a frozen party near one: only the far one refills.
    let level = one_floor(&lane("@E.F.........................F...")).expect("level");
    let rules = Rules::standard().expect("rules");
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut r = RuinState::new(&content);
    empty_caches(&mut r, &[(0, 1), (1, 1)]);
    r.frozen.push(FrozenParty {
        id: 0,
        kind: PartyKind::Villagers,
        pos: p(6, 1, 0),
        haul: Default::default(),
        since: 1,
        pending: None,
    });
    restock(&mut r, &content);
    assert_eq!(
        present_caches(&r),
        vec![1],
        "the cache at x = 4 is within 6 of the party"
    );
    // The other floor's party does not block this floor.
    r.frozen[0].pos = p(6, 1, 2);
    empty_caches(&mut r, &[(0, 2)]);
    restock(&mut r, &content);
    assert_eq!(present_caches(&r), vec![0, 1]);
}

// ---- spots by id ------------------------------------------------------------------

#[test]
fn an_enemy_has_the_id_of_its_spot_whatever_else_spawns() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let g = c
        .begin_descent(
            &content,
            PartyKind::Volunteers,
            DescentOptions {
                enemy_spots: Some(vec![SpotId(1)]),
                ..DescentOptions::default()
            },
        )
        .expect("descends");
    let ids: Vec<u16> = g.enemies().iter().map(|e| e.id).collect();
    assert_eq!(
        ids,
        vec![1],
        "the floor 2 husk is spot 1 whatever else spawns"
    );
    assert_eq!(g.enemies()[0].pos, p(5, 1, 2));
    // With both present both spawn, by their spot ids.
    let mut again = Campaign::new(&content);
    let g = again
        .begin_descent(&content, PartyKind::Volunteers, DescentOptions::default())
        .expect("descends");
    let ids: Vec<u16> = g.enemies().iter().map(|e| e.id).collect();
    assert_eq!(ids, vec![0, 1]);
}

#[test]
fn a_descent_spawns_only_the_enemies_that_are_present() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    RuinState::empty(&mut c.ruin.enemies, SpotId(0), 1);
    let g = c
        .begin_descent(&content, PartyKind::Volunteers, DescentOptions::default())
        .expect("descends");
    let ids: Vec<u16> = g.enemies().iter().map(|e| e.id).collect();
    assert_eq!(ids, vec![1], "the emptied spot has no enemy");
}

#[test]
fn finish_descent_records_kills_pickups_and_melted_doors() {
    let rules = Rules::standard().expect("rules");
    let level = one_floor(DOORROOM).expect("level");
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, DescentOptions::default())
        .expect("descends");
    assert_eq!(g.descent(), 1);
    // Walk to the cell before the door, thaw it, and go through to the cache.
    go(&mut g, p(5, 2, 0));
    let events = g.apply(Command::Thaw);
    assert!(
        events.iter().any(|e| matches!(e, Event::DoorMelted { .. })),
        "{events:?}"
    );
    go(&mut g, p(8, 2, 0));
    assert_eq!(g.haul().fuel_caches, 1);
    climb_out(&mut g);
    let report = c.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.outcome, Outcome::Extracted);
    assert_eq!(report.melted, vec![DoorId(0)]);
    assert_eq!(report.taken, vec![ItemId::Cache(CacheId(0))]);
    assert!(report.killed.is_empty());
    assert_eq!(report.haul.fuel_caches, 1);
    assert_eq!(c.ruin.melted, vec![DoorId(0)]);
    assert_eq!(
        c.ruin.caches[0].1,
        SpotState {
            present: false,
            emptied_at: 1
        }
    );
    assert_eq!(c.ruin.descents, 1);
    assert_eq!(c.descending, None);
    // A second descent starts with the door still open: a melted door stays melted.
    let g2 = c
        .begin_descent(&content, PartyKind::Villagers, DescentOptions::default())
        .expect("descends");
    assert_eq!(g2.descent(), 2);
    assert_eq!(
        g2.terrain(p(6, 2, 0)),
        crate::terrain::Terrain::Door(crate::terrain::DoorState::Melted)
    );
}

#[test]
fn killing_a_husk_empties_its_spot() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(
            &content,
            PartyKind::Villagers,
            DescentOptions {
                enemy_spots: Some(vec![SpotId(0)]),
                ..DescentOptions::default()
            },
        )
        .expect("descends");
    kill_all(&mut g);
    climb_out(&mut g);
    let report = c.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.killed, vec![SpotId(0)]);
    assert_eq!(
        c.ruin.enemies[0].1,
        SpotState {
            present: false,
            emptied_at: 1
        }
    );
    assert!(
        c.ruin.enemies[1].1.present,
        "the husk that never spawned is untouched"
    );
}

// ---- the pool and the keep-home floor -----------------------------------

#[test]
fn begin_descent_needs_the_keep_home_floor() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    // Seven at home, a floor of two: one villager party may go.
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    assert_eq!(
        c.pool,
        Pool {
            start: 7,
            home: 4,
            out: 3,
            frozen: 0
        }
    );
    assert_eq!(g.workers_home(), 4, "the game shows the pool it left");
    assert_eq!(
        c.begin_descent(&content, PartyKind::Volunteers, no_enemies())
            .err(),
        Some(DescentError::Send(SendError::DescentOn)),
        "one descent at a time"
    );
    freeze(&mut g);
    assert_eq!(g.workers_home(), 4);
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
    // Four at home: a second villager party would leave one. Refused, nothing changed.
    let before = c.clone();
    assert_eq!(
        c.begin_descent(&content, PartyKind::Villagers, no_enemies())
            .err(),
        Some(DescentError::Send(SendError::KeepHome {
            home: 4,
            floor: 2
        }))
    );
    assert_eq!(c, before);
    // Volunteers always may go and change no count.
    let mut v = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("volunteers go");
    assert_eq!(c.pool, before.pool);
    assert_eq!(v.workers_home(), 4);
    climb_out(&mut v);
    c.finish_descent(&content, v).expect("finishes");
    assert_eq!(c.pool, before.pool);
}

// ---- the options ---------------------------------------------------------

#[test]
fn torch_percent_200_doubles_the_torch_and_rounds_down() {
    let s = Setup::new();
    let content = s.content();
    let torch = |percent: u16| {
        let mut c = Campaign::new(&content);
        c.begin_descent(
            &content,
            PartyKind::Volunteers,
            DescentOptions {
                torch_percent: percent,
                ..DescentOptions::default()
            },
        )
        .expect("descends")
        .torch()
    };
    assert_eq!(torch(100), 120);
    assert_eq!(torch(200), 240, "double");
    assert_eq!(torch(50), 60);
    assert_eq!(torch(33), 39, "39.6 rounds down");
    assert_eq!(torch(1), 1, "1.2 rounds down to 1");
    // Thaw prices stay a percent of the base torch, not of the descent's.
    let mut c = Campaign::new(&content);
    let g = c
        .begin_descent(
            &content,
            PartyKind::Volunteers,
            DescentOptions {
                torch_percent: 200,
                ..DescentOptions::default()
            },
        )
        .expect("descends");
    let door = ThawTarget::Door { x: 4, y: 1, z: 0 };
    assert_eq!(g.thaw_price(door), 6, "a door is 5 percent of the base 120");
    let party = ThawTarget::Party { x: 4, y: 1, z: 0 };
    assert_eq!(
        g.thaw_price(party),
        30,
        "a party is 25 percent of the base, whatever the descent's torch"
    );
}

#[test]
fn enemy_spots_some_spawns_only_those_and_a_bad_id_is_an_error() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let g = c
        .begin_descent(
            &content,
            PartyKind::Volunteers,
            DescentOptions {
                enemy_spots: Some(vec![SpotId(0)]),
                ..DescentOptions::default()
            },
        )
        .expect("descends");
    assert_eq!(
        g.enemies().iter().map(|e| e.id).collect::<Vec<_>>(),
        vec![0]
    );
    // Some(empty) spawns none.
    let mut c = Campaign::new(&content);
    let g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert!(g.enemies().is_empty());
    // An id that is not a spot builds no game and changes nothing.
    let mut c = Campaign::new(&content);
    let before = c.clone();
    let bad = c.begin_descent(
        &content,
        PartyKind::Villagers,
        DescentOptions {
            enemy_spots: Some(vec![SpotId(0), SpotId(9)]),
            ..DescentOptions::default()
        },
    );
    assert_eq!(bad.err(), Some(DescentError::BadSpot(SpotId(9))));
    assert_eq!(c, before, "no party went out");
    // A spot with no enemy in it now is not one either.
    RuinState::empty(&mut c.ruin.enemies, SpotId(1), 1);
    let before = c.clone();
    let bad = c.begin_descent(
        &content,
        PartyKind::Volunteers,
        DescentOptions {
            enemy_spots: Some(vec![SpotId(1)]),
            ..DescentOptions::default()
        },
    );
    assert_eq!(bad.err(), Some(DescentError::BadSpot(SpotId(1))));
    assert_eq!(c, before);
    // The same id twice spawns one enemy.
    let mut c = Campaign::new(&content);
    let g = c
        .begin_descent(
            &content,
            PartyKind::Volunteers,
            DescentOptions {
                enemy_spots: Some(vec![SpotId(1), SpotId(1)]),
                ..DescentOptions::default()
            },
        )
        .expect("descends");
    assert_eq!(g.enemies().len(), 1);
}

#[test]
fn floor_limit_one_seals_the_stairs_down_and_climb_still_works() {
    let s = Setup::new();
    let content = s.content();
    let stair = p(6, 3, 0);
    // Without a limit the stair is a stair.
    let mut c = Campaign::new(&content);
    let mut open = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    go(&mut open, p(6, 2, 0));
    let events = open.apply(Command::Move(Compass::S));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::StairsTaken { .. })),
        "{events:?}"
    );
    // With `floor_limit` 1 the cell is a wall, and a step onto it is blocked.
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(
            &content,
            PartyKind::Volunteers,
            DescentOptions {
                floor_limit: Some(1),
                ..no_enemies()
            },
        )
        .expect("descends");
    assert!(g.sim().is_solid(stair));
    go(&mut g, p(6, 2, 0));
    assert_eq!(g.apply(Command::Move(Compass::S)), vec![Event::Blocked]);
    assert_eq!(g.party().0, p(6, 2, 0));
    assert_eq!(g.floor(), 0);
    // And the way home is the entrance on this floor: Climb still works.
    climb_out(&mut g);
    // A limit that reaches the last floor changes nothing.
    let plain = Game::descend(
        &content,
        &Campaign::new(&content),
        PartyKind::Volunteers,
        no_enemies(),
    )
    .expect("descends");
    let past = Game::descend(
        &content,
        &Campaign::new(&content),
        PartyKind::Volunteers,
        DescentOptions {
            floor_limit: Some(2),
            ..no_enemies()
        },
    )
    .expect("descends");
    assert_eq!(plain.state_hash(), past.state_hash());
    // There is no floor 0.
    let zero = Game::descend(
        &content,
        &Campaign::new(&content),
        PartyKind::Volunteers,
        DescentOptions {
            floor_limit: Some(0),
            ..no_enemies()
        },
    );
    assert_eq!(zero.err(), Some(DescentError::BadFloorLimit(0)));
}

#[test]
fn descent_options_leave_no_trace_in_the_campaign() {
    // Options of the kind a first descent has: its own torch percent, one husk, floor 1 only.
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(
            &content,
            PartyKind::Villagers,
            DescentOptions {
                torch_percent: 50,
                enemy_spots: Some(vec![SpotId(0)]),
                floor_limit: Some(1),
            },
        )
        .expect("descends");
    assert_eq!(g.torch(), 60);
    kill_all(&mut g);
    climb_out(&mut g);
    let report = c.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.killed, vec![SpotId(0)]);
    let mut expected = Campaign::new(&content);
    expected.ruin.enemies[0].1 = SpotState {
        present: false,
        emptied_at: 1,
    };
    expected.ruin.descents = 1;
    expected.ruin.seen = c.ruin.seen.clone();
    assert_eq!(
        c, expected,
        "only the killed spot, the count and what was seen moved"
    );
}

// ---- hashes ---------------------------------------------------------------------------

#[test]
fn ruin_hash_covers_every_field() {
    let s = Setup::new();
    let content = s.content();
    let base = RuinState::new(&content);
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(base.hash());
    let mut check = |name: &str, edit: &dyn Fn(&mut RuinState)| {
        let mut r = base.clone();
        edit(&mut r);
        assert!(seen.insert(r.hash()), "{name} does not change the hash");
    };
    check("descents", &|r| r.descents = 1);
    check("melted", &|r| r.melted.push(DoorId(0)));
    check("thawed", &|r| r.thawed_blocks.push(BlockId(0)));
    check("cache", &|r| {
        r.caches[1].1 = SpotState {
            present: false,
            emptied_at: 1,
        }
    });
    check("cache time", &|r| {
        r.caches[1].1 = SpotState {
            present: false,
            emptied_at: 2,
        }
    });
    check("relic", &|r| {
        r.relics[0].1 = SpotState {
            present: false,
            emptied_at: 1,
        }
    });
    check("enemy", &|r| {
        r.enemies[1].1 = SpotState {
            present: false,
            emptied_at: 1,
        }
    });
    check("next id", &|r| r.next_frozen = 1);
    check("seen", &|r| r.seen[7] = true);
    check("seen elsewhere", &|r| r.seen[8] = true);
    let party = FrozenParty {
        id: 0,
        kind: PartyKind::Villagers,
        pos: p(2, 1, 0),
        haul: Default::default(),
        since: 1,
        pending: None,
    };
    check("frozen", &|r| r.frozen.push(party));
    check("frozen kind", &|r| {
        r.frozen.push(FrozenParty {
            kind: PartyKind::Volunteers,
            ..party
        });
    });
    check("frozen cell", &|r| {
        r.frozen.push(FrozenParty {
            pos: p(3, 1, 0),
            ..party
        })
    });
    check("frozen haul", &|r| {
        r.frozen.push(FrozenParty {
            haul: crate::haul::Haul {
                fuel_caches: 1,
                relics: 0,
            },
            ..party
        });
    });
    check("frozen since", &|r| {
        r.frozen.push(FrozenParty { since: 2, ..party })
    });
    check("frozen pending", &|r| {
        r.frozen.push(FrozenParty {
            pending: Some(3),
            ..party
        })
    });
}

#[test]
fn campaign_hash_changes_with_the_pool() {
    let s = Setup::new();
    let content = s.content();
    let base = Campaign::new(&content);
    let mut hashes = std::collections::BTreeSet::new();
    hashes.insert(base.hash());
    for edit in [
        |c: &mut Campaign| c.pool.home -= 3,
        |c: &mut Campaign| c.pool.out += 3,
        |c: &mut Campaign| c.pool.frozen += 3,
        |c: &mut Campaign| c.pool.start += 1,
        |c: &mut Campaign| c.descending = Some(down(PartyKind::Villagers, 1, 5)),
        |c: &mut Campaign| c.descending = Some(down(PartyKind::Volunteers, 1, 5)),
        |c: &mut Campaign| c.descending = Some(down(PartyKind::Volunteers, 2, 5)),
        |c: &mut Campaign| c.descending = Some(down(PartyKind::Volunteers, 2, 6)),
        |c: &mut Campaign| c.ruin.descents = 1,
    ] {
        let mut c = base.clone();
        edit(&mut c);
        assert!(hashes.insert(c.hash()));
    }
}

/// A `Descending` for the hash test.
fn down(kind: PartyKind, number: u32, origin: u64) -> Descending {
    Descending {
        kind,
        number,
        origin,
    }
}

// ---- a game is bound to its descent ---------------------------------------------------

#[test]
fn a_game_nobody_sent_is_refused_and_changes_nothing() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let mut g = Game::descend(&content, &c, PartyKind::Volunteers, no_enemies()).expect("builds");
    climb_out(&mut g);
    let before = c.clone();
    assert_eq!(
        c.finish_descent(&content, g).err(),
        Some(FinishError::NotDescending),
        "no party is down"
    );
    assert_eq!(c, before);
}

#[test]
fn a_foreign_game_of_the_same_kind_finished_during_a_descent_changes_nothing() {
    let s = Setup::new();
    let content = s.content();
    // Campaign A has a volunteer descent going.
    let mut a = Campaign::new(&content);
    let mut mine = a
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    let before = a.clone();
    // Campaign B, another state of the same ruin (a cache already taken), sends its own
    // volunteers, who climb out. The same kind, the same descent number.
    let mut b = Campaign::new(&content);
    RuinState::empty(&mut b.ruin.caches, CacheId(0), 1);
    b.ruin.descents = 0;
    let mut foreign = b
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    climb_out(&mut foreign);
    assert_eq!(
        a.finish_descent(&content, foreign).err(),
        Some(FinishError::NotThisDescent)
    );
    assert_eq!(a, before, "the active descent is untouched");
    // Another descent number is refused too: a game of campaign C, three descents on.
    let mut c = Campaign::new(&content);
    for _ in 0..3 {
        let mut g = c
            .begin_descent(&content, PartyKind::Volunteers, no_enemies())
            .expect("descends");
        climb_out(&mut g);
        c.finish_descent(&content, g).expect("finishes");
    }
    let mut later = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    climb_out(&mut later);
    assert_eq!(
        a.finish_descent(&content, later).err(),
        Some(FinishError::NotThisDescent)
    );
    assert_eq!(a, before);
    // The right game still finishes it.
    climb_out(&mut mine);
    assert_eq!(
        a.finish_descent(&content, mine).expect("finishes").outcome,
        Outcome::Extracted
    );
    // A party of another kind is refused as well.
    let mut v = a
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    climb_out(&mut v);
    let mut other = a.clone();
    other.descending = None;
    let mut villagers = other
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    climb_out(&mut villagers);
    let before = a.clone();
    assert_eq!(
        a.finish_descent(&content, villagers).err(),
        Some(FinishError::NotThisDescent)
    );
    assert_eq!(a, before);
}

// ---- the haul in the report is what came home -------------------------------------------

/// The lane for haul reports: the entrance at (2, 1), a cache at (5, 1), a relic at (7, 1).
fn haul_lane() -> Level {
    one_floor(&lane("@E..F.R....")).expect("level")
}

#[test]
fn the_report_haul_is_what_came_home() {
    let rules = Rules::standard().expect("rules");
    let level = haul_lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let both = Haul {
        fuel_caches: 1,
        relics: 1,
    };
    // Extracted: delivered.
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    go(&mut g, p(7, 1, 0));
    assert_eq!(g.haul(), both);
    climb_out(&mut g);
    let report = c.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.haul, both);
    assert_eq!(report.stranded, Haul::default());
    // A volunteer party that falls delivers nothing and loses what it carried.
    let mut c = Campaign::new(&content);
    let mut v = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    go(&mut v, p(7, 1, 0));
    freeze(&mut v);
    let report = c.finish_descent(&content, v).expect("finishes");
    assert_eq!(report.haul, Haul::default(), "nothing delivered");
    assert_eq!(report.stranded, both);
    assert_eq!(c.ruin.frozen[0].kind, PartyKind::Volunteers);
    assert!(
        !c.ruin.caches[0].1.present && !c.ruin.relics[0].1.present,
        "the items left the ruin all the same"
    );
    // A villager party that falls delivers nothing; its haul waits on the marker.
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    go(&mut g, p(7, 1, 0));
    freeze(&mut g);
    let report = c.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.haul, Haul::default());
    assert_eq!(report.stranded, both);
    assert_eq!(c.ruin.frozen[0].haul, both, "kept on the marker");
    // The rescue delivers it, once: the rescuers carry nothing of their own.
    let mut r = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    go(&mut r, p(7, 1, 0));
    assert!(r.apply(Command::Thaw).len() > 1, "the thaw works");
    climb_out(&mut r);
    let report = c.finish_descent(&content, r).expect("finishes");
    assert_eq!(report.recovered, 3);
    assert_eq!(report.haul, both, "once, not twice");
    assert_eq!(report.stranded, Haul::default());
    assert!(c.ruin.frozen.is_empty());
}

// ---- a void descent is a pure undo ---------------------------------------------------------

#[test]
fn a_descent_still_ongoing_is_void_with_an_empty_report() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    let mut g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    go(&mut g, p(5, 1, 0));
    assert_eq!(g.haul().fuel_caches, 1);
    let report = c.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.outcome, Outcome::Ongoing);
    assert_eq!(report.haul, Haul::default());
    assert_eq!(report.stranded, Haul::default());
    assert!(report.taken.is_empty() && report.killed.is_empty() && report.seen.is_empty());
    assert_eq!(c.pool, Pool::new(7), "the party is home");
    assert_eq!(
        c.ruin,
        RuinState::new(&content),
        "and nothing it did is kept"
    );
    assert_eq!(c.descending, None);
}

/// A row of six caches, all emptied, and a restock that fills two a descent.
fn restock_row() -> (Rules, Level) {
    let text = rules_text_with("fuel_caches = 4", "fuel_caches = 2");
    let rules = Rules::parse(&text.replacen("exclusion = 6", "exclusion = 1", 1)).expect("rules");
    let level = one_floor(&lane("@E.F.F.F.F.F.F.")).expect("level");
    (rules, level)
}

fn present_count(c: &Campaign) -> usize {
    c.ruin.caches.iter().filter(|(_, s)| s.present).count()
}

#[test]
fn begin_and_void_cycles_refill_nothing() {
    let (rules, level) = restock_row();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut c = Campaign::new(&content);
    for id in 0..6 {
        RuinState::empty(&mut c.ruin.caches, CacheId(id), 1);
    }
    c.ruin.descents = 1;
    let before = c.clone();
    assert_eq!(present_count(&c), 0);
    for cycle in 0..5 {
        let g = c
            .begin_descent(&content, PartyKind::Volunteers, no_enemies())
            .expect("descends");
        // The game itself has the refill the next descent would find...
        assert_eq!(g.fuel_spots().iter().filter(|(_, there)| *there).count(), 2);
        // ...but the campaign has stored none of it.
        assert_eq!(c.ruin, before.ruin, "cycle {cycle}, staged");
        if cycle % 2 == 0 {
            c.finish_descent(&content, g).expect("finishes");
        } else {
            drop(g);
            assert!(c.abandon());
        }
        assert_eq!(c, before, "cycle {cycle}: a pure undo");
        assert_eq!(present_count(&c), 0);
    }
    // A descent that ends with a result stores exactly one restock.
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    climb_out(&mut g);
    c.finish_descent(&content, g).expect("finishes");
    assert_eq!(present_count(&c), 2);
    assert_eq!(c.ruin.descents, 2);
}

#[test]
fn abandon_returns_the_party_and_does_nothing_else() {
    let s = Setup::new();
    let content = s.content();
    let mut c = Campaign::new(&content);
    assert!(!c.abandon(), "no party is down");
    let before = c.clone();
    let g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    assert_eq!(c.pool.out, 3);
    drop(g);
    assert!(c.abandon());
    assert_eq!(c, before);
    assert!(!c.abandon(), "and once only");
    // The dropped game cannot be finished afterwards.
    let g = c
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    assert!(c.abandon());
    assert_eq!(
        c.finish_descent(&content, g).err(),
        Some(FinishError::NotDescending)
    );
    assert_eq!(c, before);
}

// ---- the state hash covers what the campaign records ----------------------------------------

#[test]
fn two_games_that_differ_in_one_campaign_input_hash_differently() {
    let s = Setup::new();
    let content = s.content();
    let c = Campaign::new(&content);
    let base = Game::descend(
        &content,
        &c,
        PartyKind::Volunteers,
        DescentOptions::default(),
    )
    .expect("builds");
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(base.state_hash());
    let mut check = |name: &str, edit: &dyn Fn(&mut Game)| {
        let mut g = Game::descend(
            &content,
            &c,
            PartyKind::Volunteers,
            DescentOptions::default(),
        )
        .expect("builds");
        edit(&mut g);
        assert!(seen.insert(g.state_hash()), "{name} is not in the hash");
    };
    check("the descent number", &|g| g.run.descent += 1);
    check("the spawned spots", &|g| {
        g.run.spawned.pop();
    });
    check("the workers at home", &|g| {
        g.run.workers = Some(g.run.workers.unwrap_or(0) + 1);
    });
    check("no workers count", &|g| g.run.workers = None);
    check("the next frozen id", &|g| g.run.next_frozen += 1);
    // A game built without a campaign has no descent number and hashes none of these.
    let old = Game::new(ruin()).expect("game");
    let mut other = Game::new(ruin()).expect("game");
    other.run.workers = Some(3);
    other.run.next_frozen = 9;
    assert_eq!(old.state_hash(), other.state_hash());
}

// ---- frozen ids are never reused ---------------------------------------------------------------

#[test]
fn frozen_ids_are_a_u32_counter_that_stops_before_it_wraps() {
    let rules = Rules::standard().expect("rules");
    let level = one_floor(&lane("@E....")).expect("level");
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut c = Campaign::new(&content);
    // One id is left (`u32::MAX` itself is never given): the next party takes it.
    c.ruin.next_frozen = u32::MAX - 1;
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    freeze(&mut g);
    assert_eq!(g.markers()[0].id, u32::MAX - 1);
    c.finish_descent(&content, g).expect("finishes");
    assert_eq!(c.ruin.next_frozen, u32::MAX);
    // The counter is spent: no descent begins, since a party that froze could not be
    // given an id of its own, and nothing changes.
    let before = c.clone();
    assert_eq!(
        c.begin_descent(&content, PartyKind::Volunteers, no_enemies())
            .err(),
        Some(DescentError::FrozenIdsExhausted)
    );
    assert_eq!(c, before);
    // Ids at or past 65536 are real ids, not wrapped ones.
    let mut c = Campaign::new(&content);
    c.ruin.next_frozen = u32::from(u16::MAX) + 1;
    let mut g = c
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    freeze(&mut g);
    assert_eq!(g.markers()[0].id, 65_536);
}
