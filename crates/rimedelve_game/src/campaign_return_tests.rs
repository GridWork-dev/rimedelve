//! Going down and coming home: the party's torch and warmth from the jobs and the lantern, the
//! away burn with the party still out, then the haul, then the party. Also that the rules hash
//! covers the values a departure reads. The fixture comes from `campaign_surface_tests`: the test
//! map under the standard rules, the lane ruin `@E..F.R....` (a cache at x 5, a relic at x 7).

use rimedelve_proto::{SurfaceCommand, SurfaceEvent, Upgrade};

use crate::campaign::{
    ApplyError, Campaign, DescentError, FinishError, Pool, ReturnError, ReturnFailure, ReturnStep,
    Returned, SurfaceContent,
};
use crate::campaign_surface_tests::{Fx, SHRINK, freeze_a_party, rules_for_test_map, set, temp_at};
use crate::campaign_tests::{climb_out, go, no_enemies, p};
use crate::game::Game;
use crate::rules::{PartyKind, Rules};
use crate::settlement::SettlementError;
use rimedelve_proto::{Command, Job};

/// What one tick burns with `stokers` at work. The formula is written out here and not taken from
/// the code under test: `burn_per_hour / ticks_per_hour`, times `100 - cut * stokers`, over 100,
/// each an integer division in that order.
pub(crate) fn burn(rules: &Rules, stokers: u64) -> u64 {
    let s = &rules.settlement;
    let base = u64::from(s.fuel.burn_per_hour) / u64::from(s.surface.ticks_per_hour);
    base * (100 - u64::from(s.jobs.stoker.burn_cut_percent) * stokers) / 100
}

/// What `woodcutters` at work make in a tick.
pub(crate) fn made(rules: &Rules, woodcutters: u64) -> u64 {
    u64::from(rules.settlement.jobs.woodcutter.yield_per_tick) * woodcutters
}

/// The away burn's ticks: `away_hours * ticks_per_hour`.
pub(crate) fn away_ticks(rules: &Rules) -> u64 {
    u64::from(rules.settlement.surface.away_hours)
        * u64::from(rules.settlement.surface.ticks_per_hour)
}

/// A descent that takes the cache and the relic and climbs out.
pub(crate) fn haul_run(fx: &Fx, c: &mut Campaign, kind: PartyKind) -> Game {
    let mut g = fx.begin(c, kind);
    go(&mut g, p(5, 1, 0));
    go(&mut g, p(7, 1, 0));
    climb_out(&mut g);
    g
}

/// A descent that climbs straight out with nothing.
pub(crate) fn empty_run(fx: &Fx, c: &mut Campaign, kind: PartyKind) -> Game {
    let mut g = fx.begin(c, kind);
    climb_out(&mut g);
    g
}

pub(crate) fn ret(fx: &Fx, c: &mut Campaign, g: Game) -> Returned {
    c.return_home(&fx.content(), g).expect("returns")
}

pub(crate) fn fuel(c: &Campaign) -> u64 {
    u64::from(set(c).fuel_milli)
}

/// The settled campaign with the fuel set to 0 and the ring shrunk to the ember.
pub(crate) fn dead_hearth(fx: &Fx) -> Campaign {
    let mut c = fx.settled();
    fx.set_fuel(&mut c, 0);
    fx.ticks(&mut c, SHRINK);
    assert_eq!(set(&c).fuel_milli, 0);
    c
}

// ---- the party is built from the jobs and the lantern ---------------------------------------

#[test]
fn the_torch_is_built_from_the_jobs_and_the_lantern() {
    let fx = Fx::new();
    let base = u32::from(fx.rules.torch.start);
    let maker = u32::from(fx.rules.settlement.jobs.torchmaker.torch_percent);
    let lantern = u32::from(fx.rules.settlement.lantern.torch_percent);
    assert_eq!((base, maker, lantern), (120, 10, 25), "the standard rules");
    let torch = |c: &mut Campaign, kind: PartyKind| {
        let g = fx.begin(c, kind);
        (u32::from(g.torch()), g.members().map(|m| m.warmth))
    };
    // The ring has not reached a site: the torchmaker is dormant and gives nothing.
    let mut cold = fx.campaign();
    assert_eq!(torch(&mut cold, PartyKind::Villagers), (120, [6, 4, 4]));
    // Settled: he works. 120 * 110 / 100; the tender adds one warmth to each member.
    let mut settled = fx.settled();
    assert_eq!(
        torch(&mut settled, PartyKind::Villagers),
        (base * (100 + maker) / 100, [7, 5, 5])
    );
    assert_eq!(base * (100 + maker) / 100, 132);
    // With the lantern the percents add before they multiply: 120 * 135 / 100, not 132 * 125 / 100.
    let mut lit = fx.settled();
    set_relics(&mut lit, 5);
    fx.apply(
        &mut lit,
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    );
    assert_eq!(
        torch(&mut lit, PartyKind::Villagers).0,
        base * (100 + maker + lantern) / 100
    );
    assert_eq!(base * (100 + maker + lantern) / 100, 162);
    // The lantern alone, with the torchmaker dormant: 120 * 125 / 100.
    let mut lantern_only = fx.campaign();
    set_relics(&mut lantern_only, 5);
    fx.apply(
        &mut lantern_only,
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    );
    assert_eq!(torch(&mut lantern_only, PartyKind::Villagers).0, 150);
    // Volunteers get nothing, lantern or not.
    let mut volunteers = fx.settled();
    set_relics(&mut volunteers, 5);
    fx.apply(
        &mut volunteers,
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    );
    assert_eq!(
        torch(&mut volunteers, PartyKind::Volunteers),
        (120, [3, 3, 3])
    );
}

fn set_relics(c: &mut Campaign, n: u32) {
    c.settlement.as_mut().expect("a settlement").relics = n;
}

#[test]
fn a_party_keeps_the_torch_it_left_with_when_the_jobs_stand_empty() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let g = fx.begin(&mut c, PartyKind::Villagers);
    // The three workers are off the jobs now: the torchmaker's slot (5 of 7) is empty, so the
    // next party would not get him; this one was built with the full pool at home.
    assert_eq!(set(&c).working(Job::Torchmaker), 0);
    assert_eq!(
        c.departure_bonuses(&fx.rules, PartyKind::Villagers)
            .torch_percent,
        0
    );
    assert_eq!(g.torch(), 132);
    assert_eq!(g.members().map(|m| m.warmth), [7, 5, 5]);
}

// ---- the rules hash covers the departure values ---------------------------------------------

#[test]
fn a_changed_departure_value_moves_the_rules_hash_and_is_refused_at_departure() {
    let fx = Fx::new();
    let c = fx.settled();
    let edits = [
        ("torch_percent = 10", "torch_percent = 11"),
        ("warmth_bonus = 1", "warmth_bonus = 2"),
        ("relics = 5", "relics = 6"),
        ("torch_percent = 25", "torch_percent = 26"),
    ];
    for (from, to) in edits {
        let other = rules_for_test_map(&[(from, to)]);
        assert_ne!(
            other.hash(),
            fx.rules.hash(),
            "`{to}` must move the rules hash"
        );
        let fy = Fx::on(other, "@E..F.R....");
        let mut under_other = c.clone();
        assert_eq!(
            under_other.try_departure_bonuses(&fy.rules, PartyKind::Villagers),
            Err(SettlementError::WrongContent),
            "`{to}`"
        );
        let refused =
            under_other.begin_descent(&fy.content().content, PartyKind::Villagers, no_enemies());
        assert_eq!(
            refused.err(),
            Some(DescentError::Settlement(SettlementError::WrongContent)),
            "`{to}`: a party is never built from values the settlement was not built under"
        );
        assert_eq!(under_other, c, "a refused descent changes nothing");
    }
    // And the same rules are accepted.
    assert!(
        c.try_departure_bonuses(&fx.rules, PartyKind::Villagers)
            .is_ok()
    );
}

// ---- the return, in its fixed order ---------------------------------------------------------

#[test]
fn the_away_burn_runs_with_the_party_out() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let start = fuel(&c);
    let g = empty_run(&fx, &mut c, PartyKind::Villagers);
    // Four workers at home: the stoker and the three woodcutters, all warm.
    assert_eq!((c.pool.home, c.pool.out), (4, 3));
    let r = ret(&fx, &mut c, g);
    let ticks = away_ticks(&fx.rules);
    assert_eq!(ticks, 270);
    assert_eq!(u64::from(r.summary.ticks_run), ticks);
    assert_eq!(r.summary.burned_milli, ticks * burn(&fx.rules, 1));
    assert_eq!(r.summary.produced_milli, ticks * made(&fx.rules, 3));
    assert_eq!(r.summary.workers_away, 3);
    assert_eq!(
        fuel(&c),
        start + r.summary.produced_milli - r.summary.burned_milli
    );
    // The party is home and all seven sites are staffed, so in the next tick two stokers cut the
    // burn.
    assert_eq!(c.pool, Pool::new(7));
    assert_eq!(set(&c).staffed_count(), 7);
    let before = fuel(&c);
    fx.apply(&mut c, SurfaceCommand::Tick);
    assert_eq!(fuel(&c), before + made(&fx.rules, 3) - burn(&fx.rules, 2));
}

#[test]
fn a_frozen_return_moves_the_stock_only_by_the_away_burn() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let (start, relics) = (fuel(&c), set(&c).relics);
    let mut g = fx.begin(&mut c, PartyKind::Villagers);
    go(&mut g, p(7, 1, 0));
    let carried = g.haul();
    assert!(carried.fuel_caches > 0 && carried.relics > 0);
    crate::campaign_tests::freeze(&mut g);
    let r = ret(&fx, &mut c, g);
    // The cache and the relic it picked up on the way are on its marker, not at home.
    assert_eq!(r.summary.hauled_milli, 0);
    assert_eq!(r.summary.credited_milli, 0);
    assert_eq!(set(&c).relics, relics);
    assert_eq!(r.summary.relics_found, 0);
    assert_eq!(
        fuel(&c),
        start + r.summary.produced_milli - r.summary.burned_milli
    );
    assert_eq!(
        r.summary.burned_milli,
        away_ticks(&fx.rules) * burn(&fx.rules, 1)
    );
    assert_eq!(r.report.outcome, rimedelve_proto::Outcome::Frozen);
    assert_eq!(c.ruin.frozen.len(), 1);
    assert_eq!(c.ruin.frozen[0].haul, carried);
}

#[test]
fn the_haul_after_the_burn_can_save_a_dead_hearth() {
    let fx = Fx::new();
    let mut c = dead_hearth(&fx);
    let furnace = set(&c).furnace;
    assert_eq!(
        temp_at(&c, furnace),
        fx.rules.settlement.surface.furnace_ember
    );
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);
    // The burn stopped at once: nothing to burn and nothing made.
    assert_eq!(
        (
            r.summary.ticks_run,
            r.summary.burned_milli,
            r.summary.produced_milli
        ),
        (0, 0, 0)
    );
    assert!(r.summary.stopped_at_zero);
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, SurfaceEvent::FastForwardStopped { .. }))
    );
    // The haul lifts the fuel above zero, and the furnace is lit at once.
    assert_eq!(fuel(&c), 10_000);
    assert!(r.summary.revived_by_haul);
    assert_eq!(
        temp_at(&c, furnace),
        fx.rules.settlement.surface.furnace_full
    );
}

#[test]
fn volunteers_return_with_their_own_haul() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let start = fuel(&c);
    let g = haul_run(&fx, &mut c, PartyKind::Volunteers);
    assert_eq!(
        (c.pool.home, c.pool.out),
        (7, 0),
        "a volunteer party takes no worker"
    );
    let r = ret(&fx, &mut c, g);
    // Seven at home during the burn: both stokers, all three woodcutters.
    assert_eq!(
        r.summary.burned_milli,
        away_ticks(&fx.rules) * burn(&fx.rules, 2)
    );
    assert_eq!(r.summary.workers_away, 0);
    assert_eq!(r.summary.brought_by, PartyKind::Volunteers);
    assert_eq!(r.summary.hauled_milli, 10_000);
    assert_eq!(set(&c).relics, 1);
    assert_eq!(
        fuel(&c),
        start + r.summary.produced_milli + 10_000 - r.summary.burned_milli
    );
    assert_eq!(c.pool, Pool::new(7));
}

fn refused(c: &mut Campaign, content: &SurfaceContent, g: Game) -> ReturnFailure {
    c.return_home(content, g)
        .expect_err("the return is refused")
}

#[test]
fn a_refused_game_burns_nothing() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let mut other = fx.settled();
    // This campaign has no party down, so another campaign's game is refused.
    let g = fx.begin(&mut other, PartyKind::Villagers);
    let before = c.clone();
    let failure = refused(&mut c, &fx.content(), g);
    assert_eq!(
        failure.error,
        ReturnError::Finish(FinishError::NotDescending)
    );
    assert!(failure.game.is_some(), "the game is handed back");
    assert_eq!(c, before, "the surface did not tick");
    // And a campaign with no settlement has nothing to return to.
    let mut plain = Campaign::new(&fx.content().content);
    let g = fx.begin(&mut plain, PartyKind::Villagers);
    assert_eq!(
        refused(&mut plain, &fx.content(), g).error,
        ReturnError::NoSettlement
    );
}

#[test]
fn an_abandoned_game_cannot_be_returned_against_a_replacement() {
    // Both games begin from the same inputs, so they start from the same state; only the attempt
    // tells them apart.
    let fx = Fx::new();
    let mut c = fx.settled();
    let before = c.clone();
    let old = haul_run(&fx, &mut c, PartyKind::Villagers);
    assert!(c.abandon(), "the party is called back and the game is kept");
    let mut undone = before.clone();
    undone.settlement.as_mut().expect("a settlement").attempt += 1;
    assert_eq!(c, undone, "an abandon changes the attempt and nothing else");
    let replacement = fx.begin(&mut c, PartyKind::Villagers);
    let held = c.clone();
    let failure = refused(&mut c, &fx.content(), old);
    assert_eq!(
        failure.error,
        ReturnError::Finish(FinishError::NotThisDescent)
    );
    assert_eq!(c, held, "nothing burned, nothing hauled, no relic");
    assert_eq!(set(&c).relics, 0);
    // The replacement is the descent that is down, and it returns as usual.
    let mut replacement = replacement;
    climb_out(&mut replacement);
    let r = ret(&fx, &mut c, replacement);
    assert_eq!(r.summary.hauled_milli, 0, "the replacement took nothing");
}

#[test]
fn a_refusal_hands_the_game_back_and_it_still_returns() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let g = empty_run(&fx, &mut c, PartyKind::Villagers);
    // Stale staffing: a flag the pool does not give.
    let good = c.clone();
    c.settlement.as_mut().expect("a settlement").sites[0].staffed ^= true;
    let tampered = c.clone();
    let failure = refused(&mut c, &fx.content(), g);
    assert_eq!(
        failure.error,
        ReturnError::Boundary(ApplyError::StaleStaffing)
    );
    assert_eq!(c, tampered, "nothing burned");
    // Other rules than the settlement was built under.
    let fy = Fx::on(
        rules_for_test_map(&[("torch_percent = 10", "torch_percent = 11")]),
        "@E..F.R....",
    );
    c = good;
    let g = *failure.game.expect("handed back");
    let held = c.clone();
    let failure = refused(&mut c, &fy.content(), g);
    assert_eq!(
        failure.error,
        ReturnError::Boundary(ApplyError::Settlement(SettlementError::WrongContent))
    );
    assert_eq!(c, held);
    // The game it handed back is still the descent: with the right content it returns.
    let g = *failure.game.expect("handed back");
    let r = ret(&fx, &mut c, g);
    assert_eq!(u64::from(r.summary.ticks_run), away_ticks(&fx.rules));
}

#[test]
fn a_burn_that_cannot_run_changes_nothing_and_hands_the_game_back() {
    let fx = Fx::new();
    let mut c = fx.settled();
    // A tick counter too near its end for the away burn.
    c.settlement.as_mut().expect("a settlement").tick = u64::MAX - 5;
    let g = empty_run(&fx, &mut c, PartyKind::Villagers);
    let held = c.clone();
    let failure = refused(&mut c, &fx.content(), g);
    assert_eq!(
        failure.error,
        ReturnError::Settlement(SettlementError::TickOverflow)
    );
    assert_eq!(c, held, "the settlement is as it was, the party still down");
    assert!(c.descending.is_some());
    // The caller has the game, and may give it up.
    assert!(failure.game.is_some());
    assert!(c.abandon());
    assert_eq!(c.pool, Pool::new(7));
}

#[test]
fn an_ongoing_game_is_a_void_return() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let settlement = set(&c).clone();
    let g = fx.begin(&mut c, PartyKind::Villagers);
    assert_eq!(c.pool.out, 3);
    let r = ret(&fx, &mut c, g);
    // A void descent took no time, found nothing and opened nothing.
    assert_eq!((r.summary.ticks_run, r.summary.hauled_milli), (0, 0));
    assert!(!r.summary.stopped_at_zero);
    assert!(r.events.is_empty());
    assert_eq!(r.steps, vec![ReturnStep::PartyHome { pool: Pool::new(7) }]);
    assert_eq!(*set(&c), settlement, "the surface did not tick");
    assert_eq!(c.pool, Pool::new(7));
    assert_eq!(r.report.outcome, rimedelve_proto::Outcome::Ongoing);
}

#[test]
fn the_steps_run_burn_then_haul_then_party() {
    // The haul is credited before the party comes home. The pool at each step tells the order:
    // the party is out for the burn and the haul, home after.
    let fx = Fx::new();
    let mut c = fx.settled();
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);
    let out = Pool {
        start: 7,
        home: 4,
        out: 3,
        frozen: 0,
    };
    assert_eq!(
        r.steps,
        vec![
            ReturnStep::AwayBurn {
                ticks: 270,
                pool: out
            },
            ReturnStep::Haul {
                credited: 10_000,
                wasted: 0,
                pool: out
            },
            ReturnStep::PartyHome { pool: Pool::new(7) },
        ]
    );
    // A rescue: the frozen three are still frozen while the burn runs and the haul is added, and
    // come home after it.
    let mut c = fx.settled();
    freeze_a_party(&fx, &mut c);
    let mut g = fx.begin(&mut c, PartyKind::Volunteers);
    go(&mut g, p(7, 1, 0));
    assert!(g.apply(Command::Thaw).len() > 1);
    climb_out(&mut g);
    let r = ret(&fx, &mut c, g);
    let frozen = Pool {
        start: 7,
        home: 4,
        out: 0,
        frozen: 3,
    };
    assert_eq!(r.steps.len(), 3);
    assert!(matches!(r.steps[1], ReturnStep::Haul { pool, .. } if pool == frozen));
    assert_eq!(r.steps[2], ReturnStep::PartyHome { pool: Pool::new(7) });
}

#[test]
fn a_burn_that_ends_at_zero_on_the_last_tick_reports_the_stop() {
    // With four at home the furnace loses 230 - 129 = 101 thousandths a tick. A stock of 27 270 is
    // used up exactly by the last of the 270 ticks; 27 170 runs out in that same tick, 100 short.
    let fx = Fx::new();
    for stock in [27_270u32, 27_170] {
        let mut c = fx.settled();
        fx.set_fuel(&mut c, stock);
        let g = haul_run(&fx, &mut c, PartyKind::Villagers);
        let r = ret(&fx, &mut c, g);
        assert_eq!(
            u64::from(r.summary.ticks_run),
            away_ticks(&fx.rules),
            "{stock}"
        );
        assert_eq!(r.burn.last().map(|t| t.fuel_after), Some(0), "{stock}");
        assert!(r.summary.stopped_at_zero, "{stock}");
        assert!(
            r.events
                .iter()
                .any(|e| matches!(e, SurfaceEvent::FastForwardStopped { .. })),
            "{stock}"
        );
        // The haul relights it: the summary says so.
        assert!(r.summary.revived_by_haul, "{stock}");
        assert_eq!(fuel(&c), 10_000);
        let stop = r
            .summary
            .lines
            .iter()
            .find(|l| l.key == "summary.stopped_at_zero");
        assert_eq!(stop.map(|l| l.args.clone()), Some(vec![27, 1]), "{stock}");
    }
}
