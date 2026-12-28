//! The summary on return. The fixture comes from `campaign_surface_tests` and the helpers from
//! `campaign_return_tests`.

use rimedelve_proto::{Job, SurfaceEvent};

use crate::campaign_return_tests::{burn, dead_hearth, empty_run, fuel, haul_run, made, ret};
use crate::campaign_surface_tests::{Fx, rules_for_test_map, set};
use crate::campaign_tests::{go, p};
use crate::rules::{PartyKind, Rules};
use crate::settlement::summary::{Away, credit_haul};
use crate::settlement::{BurnTick, Summary};

fn keys(s: &Summary) -> Vec<&'static str> {
    s.lines.iter().map(|l| l.key).collect()
}

/// The standard rules but with the woodcutters making more than the furnace burns, so the stock
/// reaches the cap during the ticks. At the standard rates even two stokers and three woodcutters
/// net a loss, so the ticks never reach the cap (the next test checks both).
fn cap_rules() -> Rules {
    rules_for_test_map(&[("yield_per_tick = 43", "yield_per_tick = 150")])
}

#[test]
fn an_ordinary_return_lists_its_ten_lines_in_order() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);
    // A return with a haul, nothing wasted, nothing frozen, every site warm: the lines it has.
    assert_eq!(
        keys(&r.summary),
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
        ]
    );
    let line = |k: &str| {
        r.summary
            .lines
            .iter()
            .find(|l| l.key == k)
            .map(|l| l.args.clone())
            .unwrap_or_default()
    };
    assert_eq!(line("summary.away"), vec![27, 27]);
    assert_eq!(line("summary.fuel_hauled"), vec![10_000, 0]);
    assert_eq!(line("summary.relics"), vec![1, 1]);
    assert_eq!(line("summary.upgrade"), vec![0, 1, 5]);
    assert_eq!(line("summary.workers_away"), vec![3]);
    assert_eq!(
        line("summary.stock"),
        vec![
            i64::from(r.summary.stock_start_milli),
            i64::from(fuel(&c) as u32)
        ]
    );
}

#[test]
fn the_summary_agrees_with_the_events() {
    // The cap variant, so the burn ticks have waste to find in the events.
    let fx = Fx::on(cap_rules(), "@E..F.R....");
    let mut c = fx.settled();
    fx.set_fuel(&mut c, 590_000);
    let start = fuel(&c);
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);

    // Read the events and nothing else: there is a `Ticked` for each tick, and a
    // `FastForwardStopped` is a stop. A `FuelWasted` right after a `Ticked` is that tick's waste;
    // any other is the haul's, which comes after the last tick's events.
    let mut tick_waste = 0u64;
    let mut haul_waste = 0u64;
    for (i, e) in r.events.iter().enumerate() {
        if let SurfaceEvent::FuelWasted { milli } = e {
            let after_tick = i > 0 && matches!(r.events[i - 1], SurfaceEvent::Ticked { .. });
            if after_tick {
                tick_waste += u64::from(*milli);
            } else {
                haul_waste += u64::from(*milli);
            }
        }
    }
    let ticks = r
        .events
        .iter()
        .filter(|e| matches!(e, SurfaceEvent::Ticked { .. }))
        .count() as u64;
    let stopped = r
        .events
        .iter()
        .any(|e| matches!(e, SurfaceEvent::FastForwardStopped { .. }));
    assert_eq!(ticks, u64::from(r.summary.ticks_run));
    assert_eq!(tick_waste, r.summary.tick_waste_milli);
    assert_eq!(haul_waste, r.summary.haul_waste_milli);
    assert_eq!(stopped, r.summary.stopped_at_zero);
    assert!(tick_waste > 0, "the cap was reached in the burn");
    // What the events do not carry comes from the rules: four at home, one stoker and three
    // woodcutters at work. The stock must then add up.
    let burned = ticks * burn(&fx.rules, 1);
    let produced = ticks * made(&fx.rules, 3);
    assert_eq!(r.summary.burned_milli, burned);
    assert_eq!(r.summary.produced_milli, produced);
    let credited = r.summary.hauled_milli - haul_waste;
    assert_eq!(
        fuel(&c),
        start + produced + credited - burned - tick_waste,
        "the stock the events imply is the stock the campaign holds"
    );
    // The log the summary was built from has one entry per tick and the same waste.
    assert_eq!(r.burn.len() as u64, ticks);
    assert_eq!(
        r.burn.iter().map(|t| u64::from(t.wasted)).sum::<u64>(),
        tick_waste
    );
}

/// Checks the fuel accounts of one return, in thousandths: the stock changed by what was produced
/// and credited, less what was burned and wasted.
fn identity(s: &Summary) {
    let end = i128::from(s.stock_end_milli);
    let start = i128::from(s.stock_start_milli);
    assert_eq!(
        end - start,
        i128::from(s.produced_milli) + i128::from(s.credited_milli)
            - i128::from(s.burned_milli)
            - i128::from(s.tick_waste_milli),
        "end - start = produced + credited - burned - tick_waste"
    );
    assert_eq!(s.haul_waste_milli, s.hauled_milli - s.credited_milli);
}

#[test]
fn the_stock_identity_holds_with_woodcutters_working_during_the_burn() {
    // Without the cap reached.
    let fx = Fx::new();
    let mut c = fx.settled();
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);
    assert!(
        r.summary.produced_milli > 0,
        "the three woodcutters at home still work"
    );
    assert_eq!(r.summary.tick_waste_milli, 0);
    identity(&r.summary);
    // With the cap reached during the burn, and a haul on top.
    let fx = Fx::on(cap_rules(), "@E..F.R....");
    let mut c = fx.settled();
    fx.set_fuel(&mut c, 590_000);
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);
    assert!(r.summary.tick_waste_milli > 0);
    assert_eq!(fuel(&c), 600_000, "full at the cap");
    identity(&r.summary);
    assert_eq!(
        r.summary.haul_waste_milli, 10_000,
        "the stock was full before the haul"
    );
}

#[test]
fn a_haul_that_overflows_the_cap_is_reported_as_wasted() {
    // A stock of 590, a cap of 600 and a haul of 20: 10 credited, 10 wasted.
    assert_eq!(credit_haul(590_000, 600_000, 20_000), (10_000, 10_000));
    assert_eq!(credit_haul(600_000, 600_000, 20_000), (0, 20_000));
    assert_eq!(credit_haul(0, 600_000, 20_000), (20_000, 0));
    // As a summary: no burn, a stock of 590 and two caches.
    let fx = Fx::new();
    let mut c = fx.settled();
    fx.set_fuel(&mut c, 590_000);
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let mut r = ret(&fx, &mut c, g);
    r.report.haul.fuel_caches = 2;
    let away = Away {
        hours: 27,
        ticks_asked: 0,
        log: &[],
        stock_start: 590_000,
        workers_away: 0,
    };
    let s = Summary::build(&fx.rules, &c, &away, &r.report, &[]);
    assert_eq!(
        (s.hauled_milli, s.credited_milli, s.haul_waste_milli),
        (20_000, 10_000, 10_000)
    );
    let wasted = s
        .lines
        .iter()
        .find(|l| l.key == "summary.fuel_wasted")
        .expect("a line");
    assert_eq!(wasted.args, vec![10_000]);
    identity(&s);
    // And the real flow with big caches: the stock is capped and the excess is not credited.
    let fx = Fx::on(
        rules_for_test_map(&[("fuel_per_cache = 10", "fuel_per_cache = 100")]),
        "@E..F.R....",
    );
    let mut c = fx.settled();
    // Near the cap: the default rates lose about 27 units over the burn, so a 100-unit cache
    // lands past the cap.
    fx.set_fuel(&mut c, 599_000);
    let g = haul_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);
    assert_eq!(fuel(&c), 600_000);
    assert!(r.summary.haul_waste_milli > 0);
    assert_eq!(r.summary.hauled_milli, 100_000);
    assert!(
        r.summary
            .lines
            .iter()
            .any(|l| l.key == "summary.fuel_wasted")
    );
    identity(&r.summary);
}

#[test]
fn it_says_when_it_stopped_at_zero_and_which_sites_are_dormant() {
    let fx = Fx::new();
    let mut c = dead_hearth(&fx);
    let g = empty_run(&fx, &mut c, PartyKind::Villagers);
    let r = ret(&fx, &mut c, g);
    assert!(r.summary.stopped_at_zero);
    assert!(!r.summary.revived_by_haul, "nothing came home to light it");
    let woodcutters: Vec<_> = set(&c)
        .sites
        .iter()
        .filter(|s| s.job == Job::Woodcutter)
        .map(|s| s.id)
        .collect();
    assert_eq!(r.summary.dormant, woodcutters);
    let stop = r
        .summary
        .lines
        .iter()
        .find(|l| l.key == "summary.stopped_at_zero")
        .expect("a line");
    assert_eq!(stop.args, vec![0, 0]);
    let dormant = r
        .summary
        .lines
        .iter()
        .find(|l| l.key == "summary.dormant")
        .expect("a line");
    assert_eq!(
        dormant.args,
        woodcutters
            .iter()
            .map(|id| i64::from(id.0))
            .collect::<Vec<_>>()
    );
    assert_eq!(r.summary.fuel_now_milli, 0);
    assert_eq!(r.summary.days_left, 0);
}

#[test]
fn it_shows_the_running_cost_of_a_frozen_party() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let mut g = fx.begin(&mut c, PartyKind::Villagers);
    go(&mut g, p(7, 1, 0));
    crate::campaign_tests::freeze(&mut g);
    let first = ret(&fx, &mut c, g);
    let frozen = |s: &Summary| {
        s.lines
            .iter()
            .find(|l| l.key == "summary.frozen")
            .map(|l| l.args.clone())
    };
    assert_eq!(frozen(&first.summary), Some(vec![3, 0]));
    // A volunteer descent later: one descent has passed since they froze.
    let g = empty_run(&fx, &mut c, PartyKind::Volunteers);
    let second = ret(&fx, &mut c, g);
    assert_eq!(frozen(&second.summary), Some(vec![3, 1]));
    assert_eq!(
        (
            second.summary.workers_frozen,
            second.summary.frozen_descents
        ),
        (3, 1)
    );
}

#[test]
fn a_burn_tick_burns_what_there_was_when_the_stock_hits_zero() {
    let t = BurnTick {
        fuel_before: 100,
        made: 50,
        wasted: 0,
        fuel_after: 0,
    };
    assert_eq!(
        t.burned(),
        150,
        "at zero the furnace has burned what there was and no more"
    );
    let capped = BurnTick {
        fuel_before: 590,
        made: 40,
        wasted: 20,
        fuel_after: 600,
    };
    assert_eq!(capped.burned(), 10);
}
