//! The first ten minutes: a campaign that starts with nothing unlocked, its unlocks and its first
//! descent. The fixture comes from `campaign_surface_tests` (the test map under the standard
//! rules); the ruin is a two-floor one with a husk, a shade and a cache on floor 1, so the first
//! descent's options have something to choose. The descents are scripted on this small ruin.

use rimedelve_proto::{Job, SurfaceCommand, SurfaceEvent, Unlock};
use rimedelve_world::SpotId;
use rimedelve_world::fixtures::ruin_of;

use crate::campaign::{ApplyError, Campaign, DescentError, DescentOptions};
use crate::campaign_return_tests::{empty_run, ret};
use crate::campaign_surface_tests::{
    Fx, SETTLE, order_with, rules_for_test_map, set, staffed_jobs,
};
use crate::campaign_tests::{climb_out, freeze, go, kill_all, no_enemies, p};
use crate::rules::PartyKind;
use crate::settlement::Settlement;

/// Floor 1: the entrance at (3, 1), the start at (1, 1), a cache at (5, 1), a husk at (7, 1), a
/// shade at (9, 1) and the stair down at (6, 3). Floor 2 is the one of `campaign_tests`.
const F1: &str = "###########\n#@.E.F.h.s#\n#.........#\n#.....>...#\n###########\n";
const F2: &str = "###########\n#F.R.h....#\n#....<....#\n#.......F.#\n###########\n";

fn first_fx() -> Fx {
    let mut fx = Fx::new();
    fx.ruin = ruin_of(&[F1, F2]).expect("the fixture parses");
    fx
}

/// A campaign for the first ten minutes with everything but the tender opened and the ring settled.
fn opened(fx: &Fx) -> Campaign {
    let mut c = Campaign::new_first(&fx.content()).expect("a new campaign");
    let s = c.settlement.as_mut().expect("a settlement");
    for u in [
        Unlock::Stoker,
        Unlock::Torchmaker,
        Unlock::PartyPanel,
        Unlock::FirstDescent,
    ] {
        s.grant(u);
    }
    c.restaff();
    fx.ticks(&mut c, SETTLE);
    c
}

/// Plays the first descent with the options from `[first]`: the husk killed, the cache taken, the
/// party home. Returns the fixture, the campaign after the return, what the return gave and the
/// torch left when the party turned back.
fn first_return() -> (Fx, Campaign, crate::campaign::Returned, u16) {
    let fx = first_fx();
    let mut c = opened(&fx);
    let opts = c.first_descent_options(&fx.content().content);
    let mut g = c
        .begin_descent(&fx.content().content, PartyKind::Villagers, opts)
        .expect("the first descent begins");
    kill_all(&mut g);
    go(&mut g, p(5, 1, 0));
    let left = g.torch();
    climb_out(&mut g);
    let r = ret(&fx, &mut c, g);
    (fx, c, r, left)
}

#[test]
fn at_the_start_only_ticks_and_orders_are_offered_and_only_woodcutters_work() {
    let fx = Fx::new();
    let mut c = Campaign::new_first(&fx.content()).expect("a new campaign");
    assert_eq!(
        staffed_jobs(&c),
        vec![Job::Woodcutter, Job::Woodcutter, Job::Woodcutter],
        "seven villagers, three sites open"
    );
    assert_eq!(c.pool.home, 7);
    // The player may set the order. One with the stoker first is accepted, but no stoker site is
    // open yet, so the three woodcutters stay at work.
    let stoker_first = order_with(&[Job::Stoker]);
    assert_eq!(
        fx.apply(
            &mut c,
            SurfaceCommand::SetOrder {
                order: stoker_first
            }
        ),
        vec![SurfaceEvent::OrderSet]
    );
    assert_eq!(set(&c).order, stoker_first);
    assert_eq!(
        staffed_jobs(&c),
        vec![Job::Woodcutter, Job::Woodcutter, Job::Woodcutter]
    );
    // Relics are in stock, so only the unlock gate can deny the lantern.
    c.settlement.as_mut().expect("a settlement").relics = 5;
    let before = c.clone();
    for cmd in [
        SurfaceCommand::BuyUpgrade {
            upgrade: rimedelve_proto::Upgrade::Lantern,
        },
        SurfaceCommand::FastForward { ticks: 5 },
    ] {
        assert_eq!(
            c.apply(&fx.content(), cmd),
            Ok(Vec::new()),
            "{cmd:?} is free and denied"
        );
        assert_eq!(c, before);
    }
    // The first descent is shut.
    let refused = c.begin_descent(
        &fx.content().content,
        PartyKind::Villagers,
        DescentOptions::default(),
    );
    assert_eq!(refused.err(), Some(DescentError::Locked));
    assert_eq!(c, before);
    // With the party panel open the same command is taken: the gate was what denied it.
    c.settlement
        .as_mut()
        .expect("a settlement")
        .grant(Unlock::PartyPanel);
    c.restaff();
    let bought = fx.apply(
        &mut c,
        SurfaceCommand::BuyUpgrade {
            upgrade: rimedelve_proto::Upgrade::Lantern,
        },
    );
    assert_eq!(
        bought,
        vec![SurfaceEvent::UpgradeBought {
            upgrade: rimedelve_proto::Upgrade::Lantern
        }]
    );
    assert_eq!(set(&c).relics, 0);
    // `Tick` is offered. A campaign without a settlement has no surface to tick, and its descent
    // is open from the start.
    let events = fx.apply(&mut c, SurfaceCommand::Tick);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, SurfaceEvent::Ticked { tick: 1 }))
    );
    let mut plain = Campaign::new(&fx.content().content);
    assert_eq!(
        plain.apply(&fx.content(), SurfaceCommand::Tick),
        Err(ApplyError::NoSettlement)
    );
    assert!(
        plain
            .begin_descent(
                &fx.content().content,
                PartyKind::Villagers,
                DescentOptions::default()
            )
            .is_ok(),
        "a ruin campaign without a settlement has no opening countdown"
    );
}

#[test]
fn the_unlocks_arrive_at_their_ticks() {
    let fx = Fx::new();
    let first = &fx.rules.settlement.first;
    // Each unlock with its surface tick from the rules and the seconds of play it stands for, at
    // 0.8 s a tick.
    let schedule = [
        (Unlock::Stoker, u64::from(first.unlock_stoker), 150),
        (Unlock::Torchmaker, u64::from(first.unlock_torchmaker), 240),
        (Unlock::PartyPanel, u64::from(first.party_panel), 330),
        (Unlock::FirstDescent, u64::from(first.first_descent), 360),
    ];
    assert_eq!(schedule.map(|(_, t, _)| t), [188, 300, 412, 450]);
    for (_, tick, seconds) in schedule {
        assert!(
            tick * 8 >= seconds * 10 - 8 && tick * 8 <= seconds * 10 + 8,
            "{tick} vs {seconds} s"
        );
    }
    let mut c = Campaign::new_first(&fx.content()).expect("a new campaign");
    for _ in 0..450 {
        let events = fx.apply(&mut c, SurfaceCommand::Tick);
        let tick = set(&c).tick;
        for (unlock, at, _) in schedule {
            assert_eq!(
                set(&c).unlocked(unlock),
                tick >= at,
                "{unlock:?} at tick {tick}"
            );
            let announced = events.contains(&SurfaceEvent::Unlocked { unlock });
            assert_eq!(announced, tick == at, "{unlock:?} announced at tick {tick}");
        }
        // The villagers take the jobs as they open: three woodcutters, then the two stokers, then
        // the torchmaker. The tender waits for the first return.
        let staffed = set(&c).staffed_count();
        let expected = match tick {
            0..=187 => 3,
            188..=299 => 5,
            _ => 6,
        };
        assert_eq!(staffed, expected, "tick {tick}");
        assert!(!set(&c).unlocked(Unlock::Tender));
    }
}

#[test]
fn a_scripted_player_reaches_the_first_descent_by_tick_450() {
    let fx = Fx::new();
    let mut c = Campaign::new_first(&fx.content()).expect("a new campaign");
    fx.ticks(&mut c, 412);
    // The party panel is open now, so a fast-forward is offered; the descent is not yet.
    assert!(set(&c).unlocked(Unlock::PartyPanel));
    assert_eq!(
        c.begin_descent(
            &fx.content().content,
            PartyKind::Villagers,
            DescentOptions::default()
        )
        .err(),
        Some(DescentError::Locked)
    );
    // The same 38 ticks as a fast-forward and as single ticks end in the same state.
    let mut single = c.clone();
    let events = fx.ff(&mut c, 38);
    let mut single_events = Vec::new();
    for _ in 0..38 {
        single_events.extend(fx.apply(&mut single, SurfaceCommand::Tick));
    }
    assert_eq!(events, single_events);
    assert_eq!(c.hash(), single.hash());
    assert_eq!(set(&c).tick, 450);
    assert!(events.contains(&SurfaceEvent::Unlocked {
        unlock: Unlock::FirstDescent
    }));
    // The first descent opens within ten minutes of play, which are 750 ticks at 0.8 s.
    assert!(fx.rules.settlement.first.first_descent <= 750);
    let opts = c.first_descent_options(&fx.content().content);
    assert!(
        c.begin_descent(&fx.content().content, PartyKind::Villagers, opts)
            .is_ok()
    );
    // The furnace still burns at that moment.
    assert!(set(&c).fuel_milli > 0);
}

#[test]
fn the_first_descent_has_a_doubled_torch_one_floor_and_one_enemy() {
    let fx = first_fx();
    let mut c = opened(&fx);
    let opts = c.first_descent_options(&fx.content().content);
    // From `[first]`: 200 percent, floor 1 only, the first enemy spot of floor 1 (the husk).
    assert_eq!(opts.torch_percent, 200);
    assert_eq!(opts.floor_limit, Some(1));
    assert_eq!(opts.enemy_spots, Some(vec![SpotId(0)]));
    let g = c
        .begin_descent(&fx.content().content, PartyKind::Villagers, opts)
        .expect("begins");
    // The torch the jobs build (120 * 110 / 100 with the torchmaker working), then doubled.
    assert_eq!(g.torch(), 120 * 110 / 100 * 200 / 100);
    // One enemy, the husk, and not the shade beside it nor the husk of floor 2.
    let ids: Vec<u16> = g.enemies().iter().map(|e| e.id).collect();
    assert_eq!(ids, vec![0]);
}

#[test]
fn a_careful_first_descent_comes_home_with_most_of_its_torch() {
    // One scripted run on the small ruin: the husk is killed, the cache taken, and the party
    // climbs out with most of the doubled torch left.
    let (_, c, r, torch_left) = first_return();
    assert_eq!(r.report.outcome, rimedelve_proto::Outcome::Extracted);
    assert!(
        torch_left > 200,
        "most of the doubled torch is left: {torch_left}"
    );
    assert_eq!(r.report.killed, vec![SpotId(0)]);
    assert_eq!(c.pool.frozen, 0);
}

#[test]
fn the_tender_opens_after_the_first_return() {
    let fx = first_fx();
    let mut c = opened(&fx);
    // Before the return: six of seven villagers have a site.
    assert_eq!(set(&c).staffed(Job::Tender), 0);
    assert_eq!(set(&c).staffed_count(), 6);
    let opts = c.first_descent_options(&fx.content().content);
    let mut g = c
        .begin_descent(&fx.content().content, PartyKind::Villagers, opts)
        .expect("begins");
    kill_all(&mut g);
    climb_out(&mut g);
    let r = ret(&fx, &mut c, g);
    assert!(r.events.contains(&SurfaceEvent::Unlocked {
        unlock: Unlock::Tender
    }));
    assert_eq!(r.summary.unlocked, vec![Unlock::Tender]);
    assert!(set(&c).unlocked(Unlock::Tender));
    assert_eq!(set(&c).staffed(Job::Tender), 1);
    assert_eq!(set(&c).staffed_count(), 7);
    // A frozen first descent does not open it: nobody came home.
    let fx = first_fx();
    let mut c = opened(&fx);
    let opts = c.first_descent_options(&fx.content().content);
    let mut g = c
        .begin_descent(&fx.content().content, PartyKind::Villagers, opts)
        .expect("begins");
    go(&mut g, p(7, 1, 0));
    crate::campaign_tests::freeze(&mut g);
    ret(&fx, &mut c, g);
    assert!(!set(&c).unlocked(Unlock::Tender));
}

#[test]
fn every_line_of_the_first_return_has_its_numbers() {
    let (_, _, r, _) = first_return();
    let keys: Vec<&str> = r.summary.lines.iter().map(|l| l.key).collect();
    assert_eq!(
        keys,
        [
            "summary.away",
            "summary.stock",
            "summary.fuel_burned",
            "summary.fuel_made",
            "summary.fuel_hauled",
            "summary.fuel_credited",
            "summary.fuel_now",
            "summary.workers_away",
            "summary.relics",
            "summary.upgrade",
            "summary.unlocked",
        ]
    );
    for line in &r.summary.lines {
        assert!(!line.args.is_empty(), "{} is empty", line.key);
    }
    assert_eq!(r.summary.hauled_milli, 10_000);
    assert!(r.summary.days_left > 0);
    // Floor 1 has no relic: the line says none found and none in stock.
    let relics = r
        .summary
        .lines
        .iter()
        .find(|l| l.key == "summary.relics")
        .expect("a line");
    assert_eq!(relics.args, vec![0, 0]);
}

#[test]
fn a_second_descent_is_open_at_once() {
    let (fx, mut c, _, _) = first_return();
    let mut g = fx.begin(&mut c, PartyKind::Villagers);
    assert_eq!(c.pool.out, 3);
    climb_out(&mut g);
    let r = ret(&fx, &mut c, g);
    assert_eq!(r.report.outcome, rimedelve_proto::Outcome::Extracted);
    // A third one, by volunteers, goes down and comes home as well.
    let g = empty_run(&fx, &mut c, PartyKind::Volunteers);
    ret(&fx, &mut c, g);
}

#[test]
fn the_unlock_set_is_in_the_state_hash() {
    let fx = Fx::new();
    let mut c = Campaign::new_first(&fx.content()).expect("a new campaign");
    let h = c.hash();
    let s = c.settlement.as_mut().expect("a settlement");
    assert!(s.grant(Unlock::Stoker));
    assert_ne!(c.hash(), h, "one unlock moves the hash");
    let s = c.settlement.as_mut().expect("a settlement");
    assert!(!s.grant(Unlock::Stoker), "an unlock is given once");
    // A campaign with everything open is not one with nothing open.
    assert_ne!(
        fx.campaign().hash(),
        Campaign::new_first(&fx.content()).expect("first").hash()
    );
}

// ---- The first descent uses the campaign's options, not the caller's ---------------------

#[test]
fn the_default_options_on_a_first_campaign_still_make_the_first_descent() {
    let fx = first_fx();
    let mut c = opened(&fx);
    assert!(c.is_first_descent());
    let g = c
        .begin_descent(
            &fx.content().content,
            PartyKind::Villagers,
            DescentOptions::default(),
        )
        .expect("begins");
    // The doubled torch (120 * 110 / 100 with the torchmaker working, then 200 percent), one
    // enemy and floor 1 only, whatever the caller asked for.
    assert_eq!(g.torch(), 120 * 110 / 100 * 200 / 100);
    assert_eq!(
        g.enemies().iter().map(|e| e.id).collect::<Vec<_>>(),
        vec![0]
    );
    // Options that ask for more are ignored just the same.
    let mut c2 = opened(&fx);
    let greedy = DescentOptions {
        torch_percent: 1,
        enemy_spots: Some(Vec::new()),
        floor_limit: None,
    };
    let g2 = c2
        .begin_descent(&fx.content().content, PartyKind::Villagers, greedy)
        .expect("begins");
    assert_eq!(g2.state_hash(), g.state_hash());
    // After the first return the caller's options count again, and a campaign that starts with
    // everything open never has a first descent.
    let (fx, mut c, _, _) = first_return();
    assert!(!c.is_first_descent());
    let ordinary = c
        .begin_descent(
            &fx.content().content,
            PartyKind::Villagers,
            DescentOptions {
                enemy_spots: Some(Vec::new()),
                ..DescentOptions::default()
            },
        )
        .expect("begins");
    assert!(ordinary.enemies().is_empty());
    assert!(!fx.campaign().is_first_descent());
}

// ---- Nobody idles at home while a site stands empty --------------------------------------

fn open_sites(s: &Settlement) -> usize {
    s.sites.iter().filter(|x| s.job_open(x.job)).count()
}

fn staffed_by(s: &Settlement, workers: u16) -> usize {
    s.staffing_for(workers).iter().filter(|&&f| f).count()
}

/// A settlement that starts with nothing unlocked, then the jobs `mask` opens: 1 the stokers, 2 the
/// torchmaker, 8 the tender.
fn with_open(fx: &Fx, mask: u8) -> Settlement {
    let mut s = Settlement::new_first(&fx.rules, &fx.surface).expect("a settlement");
    for (bit, unlock) in [
        (1, Unlock::Stoker),
        (2, Unlock::Torchmaker),
        (8, Unlock::Tender),
    ] {
        if mask & bit != 0 {
            s.grant(unlock);
        }
    }
    s
}

#[test]
fn a_closed_slot_is_passed_over_without_using_a_villager() {
    let fx = Fx::new();
    // 1. The tender first in the order, four at home: the tender's site is closed, so all four go
    // to the next four open slots (three woodcutters and a stoker).
    let mut s = with_open(&fx, 1 | 2);
    s.order = order_with(&[
        Job::Tender,
        Job::Woodcutter,
        Job::Woodcutter,
        Job::Woodcutter,
        Job::Stoker,
        Job::Stoker,
        Job::Torchmaker,
    ]);
    assert_eq!(staffed_by(&s, 4), 4);
    s.staff(4);
    assert_eq!(s.staffed(Job::Woodcutter), 3);
    assert_eq!(s.staffed(Job::Stoker), 1);
    assert_eq!(s.staffed(Job::Tender), 0);
    // 2. The default order, six at home: the second stoker (slot 7) is staffed, because the
    // closed tender's slot (6) used nobody.
    let s = with_open(&fx, 1 | 2);
    assert_eq!(staffed_by(&s, 6), 6);
    assert_eq!(s.staffing_for(6).iter().filter(|&&f| !f).count(), 1);
    let mut s = s;
    s.staff(6);
    assert_eq!(s.staffed(Job::Stoker), 2);
    // 3. Four villagers, the tender first in the order, a party of three out: the one villager at
    // home still has a site.
    let rules = rules_for_test_map(&[
        ("start = 7", "start = 4"),
        ("keep_home = 2", "keep_home = 1"),
    ]);
    let fz = Fx::on(rules, "@E..F.R....");
    let mut c = Campaign::new_first(&fz.content()).expect("a new campaign");
    let tender_first = order_with(&[Job::Tender]);
    assert_eq!(
        fz.apply(
            &mut c,
            SurfaceCommand::SetOrder {
                order: tender_first
            }
        ),
        vec![SurfaceEvent::OrderSet]
    );
    c.settlement
        .as_mut()
        .expect("a settlement")
        .grant(Unlock::FirstDescent);
    c.restaff();
    let _game = c
        .begin_descent(
            &fz.content().content,
            PartyKind::Villagers,
            DescentOptions::default(),
        )
        .expect("one villager stays home");
    assert_eq!(c.pool.home, 1);
    assert_eq!(set(&c).staffed_count(), 1);
    assert_eq!(set(&c).staffed(Job::Woodcutter), 1);
}

// ---- The first ten minutes need no chores ------------------------------------------------

/// A scripted session counted in ticks and in commands.
struct Session {
    since_command: u32,
    longest: u32,
    ticks: u32,
}

impl Session {
    /// Every villager at home is on a site while an open site stands empty, and the furnace burns.
    fn check(c: &Campaign) {
        let s = set(c);
        assert_eq!(
            s.staffed_count(),
            usize::from(c.workers()).min(open_sites(s)),
            "tick {}",
            s.tick
        );
        assert!(s.fuel_milli > 0, "the furnace went out at tick {}", s.tick);
    }

    fn ticks(&mut self, fx: &Fx, c: &mut Campaign, n: u32) {
        for _ in 0..n {
            let events = c
                .apply(&fx.content(), SurfaceCommand::Tick)
                .expect("a tick needs no command first");
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e, SurfaceEvent::Ticked { .. }))
            );
            self.since_command += 1;
            self.ticks += 1;
            self.longest = self.longest.max(self.since_command);
            Session::check(c);
        }
    }

    /// The player does something: the stretch without a command starts again.
    fn command(&mut self, c: &Campaign) {
        self.since_command = 0;
        Session::check(c);
    }
}

#[test]
fn a_first_session_needs_no_command_but_an_order_and_the_descents() {
    // A campaign from tick 0 through the unlocks: a new order, the first descent and its return,
    // a villager party that freezes, and a volunteer descent. The order and the descents are the
    // player's only commands; the counter restarts at each. No tick is refused, and on every tick
    // and after every command every villager at home is on a site while any open site stands
    // empty. The furnace never goes out.
    let fx = first_fx();
    let content = fx.content();
    let mut c = Campaign::new_first(&content).expect("a new campaign");
    let mut s = Session {
        since_command: 0,
        longest: 0,
        ticks: 0,
    };
    // No command is needed until the party panel opens at tick 412.
    s.ticks(&fx, &mut c, 420);
    assert!(set(&c).unlocked(Unlock::PartyPanel));
    let order = order_with(&[Job::Torchmaker, Job::Woodcutter]);
    assert_eq!(
        c.apply(&content, SurfaceCommand::SetOrder { order }),
        Ok(vec![SurfaceEvent::OrderSet])
    );
    s.command(&c);
    s.ticks(&fx, &mut c, 30);
    assert!(set(&c).unlocked(Unlock::FirstDescent));
    // The first descent (the campaign builds it), home with the cache.
    let mut g = c
        .begin_descent(
            &content.content,
            PartyKind::Villagers,
            DescentOptions::default(),
        )
        .expect("the first descent begins");
    s.command(&c);
    kill_all(&mut g);
    go(&mut g, p(5, 1, 0));
    climb_out(&mut g);
    let r = ret(&fx, &mut c, g);
    assert_eq!(r.report.outcome, rimedelve_proto::Outcome::Extracted);
    s.command(&c);
    assert!(set(&c).unlocked(Unlock::Tender));
    s.ticks(&fx, &mut c, 60);
    // A villager party that freezes, and the three workers off the jobs.
    let mut g = c
        .begin_descent(&content.content, PartyKind::Villagers, no_enemies())
        .expect("begins");
    s.command(&c);
    go(&mut g, p(5, 1, 0));
    freeze(&mut g);
    let r = ret(&fx, &mut c, g);
    assert_eq!(r.report.outcome, rimedelve_proto::Outcome::Frozen);
    s.command(&c);
    assert_eq!(c.workers(), 4);
    s.ticks(&fx, &mut c, 60);
    // A volunteer descent, home empty-handed.
    let g = empty_run(&fx, &mut c, PartyKind::Volunteers);
    s.command(&c);
    ret(&fx, &mut c, g);
    s.command(&c);
    s.ticks(&fx, &mut c, 60);
    assert_eq!(s.ticks, 420 + 30 + 60 + 60 + 60, "every tick ran");
    assert!(
        s.longest >= fx.rules.settlement.first.party_panel,
        "the session ran {} ticks with no command before the panel opened",
        s.longest
    );
}
