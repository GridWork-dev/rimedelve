//! The rescue loop end to end: a party falls, its marker waits, rescuers thaw it and climb out, or
//! fall themselves, or skip it. Each scenario is a multi-descent script on a small ruin through
//! the public API only.
#![allow(clippy::expect_used, clippy::panic)]

use rimedelve_game::fixtures::{TWOFLOOR, one_floor, ruin_of};
use rimedelve_game::{
    Campaign, Command, Content, DescentError, DescentOptions, Event, Game, Haul, Level, Outcome,
    PARTY_SIZE, PartyKind, Pool, Pos, Rules, STANDARD_RULES, SendError, ThawDenial, ThawTarget,
    parse_script,
};

/// A one-wide ruin: the entrance at (2, 1), a cache at (8, 1), the start at (1, 1).
const LANE: &str = "##############\n#@E.....F....#\n##############\n";

fn rules_with_start(start: u16) -> Rules {
    Rules::parse(&STANDARD_RULES.replacen("start = 7", &format!("start = {start}"), 1))
        .expect("rules parse")
}

fn lane() -> Level {
    one_floor(LANE).expect("lane parses")
}

fn no_enemies() -> DescentOptions {
    DescentOptions {
        enemy_spots: Some(Vec::new()),
        ..DescentOptions::default()
    }
}

fn p(x: u16, y: u16, z: u16) -> Pos {
    Pos { x, y, z }
}

/// Plays a script and returns every event.
fn run(game: &mut Game, script: &str) -> Vec<Event> {
    parse_script(script)
        .into_iter()
        .flat_map(|cmd| game.apply(cmd))
        .collect()
}

/// Waits until the party is frozen (the torch burns out, then the cold takes all three members).
fn wait_until_frozen(game: &mut Game) -> Vec<Event> {
    let mut events = Vec::new();
    for _ in 0..400 {
        if game.outcome() != Outcome::Ongoing {
            return events;
        }
        events.extend(game.apply(Command::Wait));
    }
    panic!("the party did not freeze");
}

fn ended(events: &[Event], outcome: Outcome) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::DescentEnded { outcome: o, .. } if *o == outcome))
}

/// Sends villagers to the cache at (8, 1) and lets them freeze there.
fn villagers_freeze_on_the_cache(campaign: &mut Campaign, content: &Content) {
    let mut g = campaign
        .begin_descent(content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    run(&mut g, "ddddddd");
    assert_eq!(g.haul().fuel_caches, 1);
    let events = wait_until_frozen(&mut g);
    assert!(ended(&events, Outcome::Frozen));
    campaign.finish_descent(content, g).expect("finishes");
}

#[test]
fn volunteers_rescue_a_frozen_villager_party() {
    let rules = Rules::standard().expect("rules");
    let level = lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);

    // Descent 1: the villagers take the cache and freeze where it lay.
    let mut g = campaign
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    run(&mut g, "ddddddd");
    let events = wait_until_frozen(&mut g);
    assert!(ended(&events, Outcome::Frozen));
    // The marker is there from the moment the party freezes, before anyone finishes it.
    assert_eq!(g.markers().len(), 1);
    assert_eq!(g.markers()[0].pos, p(8, 1, 0));
    assert_eq!(g.markers()[0].haul.fuel_caches, 1);
    let report = campaign.finish_descent(&content, g).expect("finishes");
    assert_eq!(report.outcome, Outcome::Frozen);
    assert_eq!(
        report.haul,
        Haul::default(),
        "a fallen party delivers nothing"
    );
    assert_eq!(
        report.stranded.fuel_caches, 1,
        "its cache waits on the marker"
    );
    assert_eq!(
        campaign.pool,
        Pool {
            start: 7,
            home: 4,
            out: 0,
            frozen: 3
        }
    );
    assert_eq!(campaign.running_cost().workers_frozen, 3);

    // Descent 2: volunteers walk to the marker, pay the party price and climb out.
    let mut v = campaign
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert_eq!(v.markers().len(), 1);
    run(&mut v, "ddddddd");
    assert_eq!(v.party().0, p(8, 1, 0));
    assert_eq!(
        v.thaw_target(),
        Some(ThawTarget::Party { x: 8, y: 1, z: 0 }),
        "the party names its target before the key is pressed"
    );
    let price = v.thaw_price(ThawTarget::Party { x: 8, y: 1, z: 0 });
    assert_eq!(price, 30, "a quarter of the base torch of 120");
    let torch = v.torch();
    let thaw = run(&mut v, "f");
    assert!(
        thaw.contains(&Event::Thawed {
            target: ThawTarget::Party { x: 8, y: 1, z: 0 }
        }),
        "{thaw:?}"
    );
    assert_eq!(v.torch(), torch - price);
    // A thawed party is not home until the climb: still frozen in the pool.
    assert_eq!(campaign.pool.frozen, 3);
    assert_eq!(campaign.pool.home, 4);
    assert_eq!(v.thawed_parties().len(), 1);
    run(&mut v, "aaaaaa");
    assert_eq!(v.party().0, p(2, 1, 0));
    let climb = run(&mut v, "u");
    assert!(ended(&climb, Outcome::Extracted));
    assert!(
        climb.contains(&Event::Recovered {
            members: PARTY_SIZE
        }),
        "{climb:?}"
    );
    let report = campaign.finish_descent(&content, v).expect("finishes");
    assert_eq!(report.outcome, Outcome::Extracted);
    assert_eq!(report.recovered, 3);
    assert_eq!(
        report.haul.fuel_caches, 1,
        "the cache the villagers carried comes home with the rescuers"
    );
    assert!(
        campaign.ruin.frozen.is_empty(),
        "the ruin has no frozen party"
    );
    assert_eq!(campaign.pool, Pool::new(7), "all seven are home");
    assert_eq!(campaign.running_cost().workers_frozen, 0);
}

#[test]
fn a_thaw_that_cannot_be_paid_is_denied_and_free() {
    let rules = Rules::standard().expect("rules");
    let level = lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    villagers_freeze_on_the_cache(&mut campaign, &content);
    let mut v = campaign
        .begin_descent(
            &content,
            PartyKind::Volunteers,
            DescentOptions {
                // 24 of 120: a thaw of a party costs 30.
                torch_percent: 20,
                ..no_enemies()
            },
        )
        .expect("descends");
    run(&mut v, "ddddddd");
    let hash = v.state_hash();
    let torch = v.torch();
    assert!(torch < 30);
    let events = v.apply(Command::Thaw);
    assert_eq!(
        events,
        [Event::ThawDenied {
            why: ThawDenial::Torch
        }]
    );
    assert_eq!(v.state_hash(), hash, "a denied thaw is free");
    assert_eq!(v.torch(), torch);
    assert!(v.thawed_parties().is_empty());
}

#[test]
fn thaw_pending_is_cancelled_when_the_rescuers_freeze() {
    // Twelve villagers, so a villager party may go out while another is frozen.
    let rules = rules_with_start(12);
    let level = lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    villagers_freeze_on_the_cache(&mut campaign, &content);
    let original = campaign.ruin.frozen[0];
    let mut rescuers = campaign
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    run(&mut rescuers, "ddddddd");
    let torch = rescuers.torch();
    let thaw = run(&mut rescuers, "f");
    assert!(thaw.iter().any(|e| matches!(e, Event::Thawed { .. })));
    assert_eq!(rescuers.torch(), torch - 30, "the price is spent");
    assert_eq!(rescuers.markers()[0].pending, Some(2));
    // The rescuers freeze on the same tile before they can climb out.
    let events = wait_until_frozen(&mut rescuers);
    assert!(ended(&events, Outcome::Frozen));
    assert_eq!(
        rescuers.thawed_parties().len(),
        0,
        "the pending thaw is cancelled"
    );
    let report = campaign
        .finish_descent(&content, rescuers)
        .expect("finishes");
    assert_eq!(report.recovered, 0);
    // The original party is frozen again where it was, and the rescuers are a second one.
    assert_eq!(campaign.ruin.frozen.len(), 2);
    assert_eq!(
        campaign.ruin.frozen[0], original,
        "the original is untouched"
    );
    assert_eq!(campaign.ruin.frozen[1].kind, PartyKind::Villagers);
    assert_eq!(campaign.ruin.frozen[1].pos, p(8, 1, 0));
    assert_eq!(
        campaign.pool,
        Pool {
            start: 12,
            home: 6,
            out: 0,
            frozen: 6
        }
    );
    assert_eq!(campaign.running_cost().workers_frozen, 6);
}

#[test]
fn rescuers_who_fall_leave_the_original_party_where_it_is() {
    // Volunteer rescuers: their fall is a marker and no second frozen party of villagers.
    let rules = Rules::standard().expect("rules");
    let level = lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    villagers_freeze_on_the_cache(&mut campaign, &content);
    let original = campaign.ruin.frozen[0];
    let mut v = campaign
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    run(&mut v, "ddddddd");
    run(&mut v, "f");
    wait_until_frozen(&mut v);
    campaign.finish_descent(&content, v).expect("finishes");
    assert_eq!(
        campaign.pool,
        Pool {
            start: 7,
            home: 4,
            out: 0,
            frozen: 3
        }
    );
    assert_eq!(campaign.ruin.frozen.len(), 2);
    assert_eq!(campaign.ruin.frozen[0], original);
    assert_eq!(campaign.ruin.frozen[1].kind, PartyKind::Volunteers);
    // The next descent clears the volunteers' marker, and the original is still frozen.
    let next = campaign
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    assert_eq!(next.markers(), [original]);
}

#[test]
fn a_skip_leaves_the_pool_alone_and_the_running_cost_counts_descents() {
    // Descents that do not go to the marker change no count, and `running_cost` counts them.
    let rules = Rules::standard().expect("rules");
    let level = lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    villagers_freeze_on_the_cache(&mut campaign, &content);
    let pool = campaign.pool;
    assert_eq!(campaign.running_cost().workers_frozen, 3);
    assert_eq!(campaign.running_cost().descents, 0);
    for n in 1..=3 {
        // A descent that does not go to the marker: a free skip.
        let mut v = campaign
            .begin_descent(&content, PartyKind::Volunteers, no_enemies())
            .expect("descends");
        run(&mut v, "du");
        campaign.finish_descent(&content, v).expect("finishes");
        let cost = campaign.running_cost();
        assert_eq!(cost.workers_frozen, 3);
        assert_eq!(cost.descents, n, "the descents since they froze");
        assert_eq!(campaign.pool, pool, "a skip changes no count");
        assert_eq!(campaign.ruin.frozen.len(), 1);
    }
}

#[test]
fn a_rescue_by_villagers_is_refused_while_another_party_is_frozen_at_seven() {
    let rules = Rules::standard().expect("rules");
    let level = lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    villagers_freeze_on_the_cache(&mut campaign, &content);
    assert_eq!(
        campaign
            .begin_descent(&content, PartyKind::Villagers, no_enemies())
            .err(),
        Some(DescentError::Send(SendError::KeepHome {
            home: 4,
            floor: 2
        }))
    );
    // With twelve villagers a second party can go, thaw the first and bring it home.
    let rules = rules_with_start(12);
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    villagers_freeze_on_the_cache(&mut campaign, &content);
    let mut r = campaign
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    run(&mut r, "ddddddd");
    run(&mut r, "f");
    run(&mut r, "aaaaaa");
    let climb = run(&mut r, "u");
    assert!(ended(&climb, Outcome::Extracted));
    campaign.finish_descent(&content, r).expect("finishes");
    assert_eq!(campaign.pool, Pool::new(12));
}

#[test]
fn a_thaw_on_a_tile_with_two_frozen_parties_takes_the_older_first() {
    let rules = rules_with_start(12);
    let level = lane();
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    for _ in 0..2 {
        let mut g = campaign
            .begin_descent(&content, PartyKind::Villagers, no_enemies())
            .expect("descends");
        run(&mut g, "ddddddd");
        wait_until_frozen(&mut g);
        campaign.finish_descent(&content, g).expect("finishes");
    }
    let ids: Vec<u32> = campaign.ruin.frozen.iter().map(|f| f.id).collect();
    assert_eq!(ids, vec![0, 1]);
    let mut v = campaign
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    run(&mut v, "ddddddd");
    run(&mut v, "f");
    let pending: Vec<Option<u32>> = v.markers().iter().map(|m| m.pending).collect();
    assert_eq!(pending, vec![Some(3), None], "the older first");
    run(&mut v, "f");
    let pending: Vec<Option<u32>> = v.markers().iter().map(|m| m.pending).collect();
    assert_eq!(
        pending,
        vec![Some(3), Some(3)],
        "the second needs its own thaw"
    );
    assert_eq!(
        v.apply(Command::Thaw),
        [Event::ThawDenied {
            why: ThawDenial::NothingThere
        }]
    );
    run(&mut v, "aaaaaa");
    let climb = run(&mut v, "u");
    assert_eq!(
        climb
            .iter()
            .filter(|e| matches!(e, Event::Recovered { .. }))
            .count(),
        2
    );
    let report = campaign.finish_descent(&content, v).expect("finishes");
    assert_eq!(report.recovered, 6);
    assert_eq!(campaign.pool, Pool::new(12));
    assert!(campaign.ruin.frozen.is_empty());
}

#[test]
fn a_party_frozen_on_floor_two_is_rescued() {
    let rules = Rules::standard().expect("rules");
    let level = ruin_of(&TWOFLOOR).expect("two floors");
    let content = Content {
        rules: &rules,
        ruin: &level,
    };
    let mut campaign = Campaign::new(&content);
    let mut g = campaign
        .begin_descent(&content, PartyKind::Villagers, no_enemies())
        .expect("descends");
    run(&mut g, "cdd");
    assert_eq!(g.party().0, p(4, 2, 2), "on floor two beside the stair");
    wait_until_frozen(&mut g);
    assert_eq!(g.markers()[0].pos, p(4, 2, 2));
    campaign.finish_descent(&content, g).expect("finishes");
    // The rescuers go down the stair, thaw, and climb back up and out.
    let mut v = campaign
        .begin_descent(&content, PartyKind::Volunteers, no_enemies())
        .expect("descends");
    run(&mut v, "cdd");
    assert_eq!(v.party().0, p(4, 2, 2));
    assert_eq!(
        v.thaw_target(),
        Some(ThawTarget::Party { x: 4, y: 2, z: 2 })
    );
    run(&mut v, "f");
    run(&mut v, "aw");
    assert_eq!(v.party().0, level.exit);
    let climb = run(&mut v, "u");
    assert!(ended(&climb, Outcome::Extracted));
    campaign.finish_descent(&content, v).expect("finishes");
    assert_eq!(campaign.pool, Pool::new(7));
    assert!(campaign.ruin.frozen.is_empty());
}
