//! Tests of the settlement's sections of the rules file.

use rimedelve_proto::Job;

use super::*;
use crate::testkit::rules_text_with;

fn standard() -> Rules {
    Rules::standard().expect("standard rules")
}

/// The 1-based line of the `nth` (from 1) line of `text` that starts with `prefix`.
fn line_no(text: &str, prefix: &str, nth: usize) -> usize {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.trim_start().starts_with(prefix))
        .nth(nth - 1)
        .map(|(i, _)| i + 1)
        .unwrap_or_else(|| panic!("no line starting `{prefix}`"))
}

/// The text without the first line that starts with `prefix`.
fn without_line(text: &str, prefix: &str) -> String {
    let skip = line_no(text, prefix, 1) - 1;
    text.lines()
        .enumerate()
        .filter(|(i, _)| *i != skip)
        .map(|(_, l)| format!("{l}\n"))
        .collect()
}

/// The text without a section: its header up to the next blank line.
fn without_section(text: &str, header: &str) -> String {
    let mut skipping = false;
    let mut out = String::new();
    for l in text.lines() {
        if l.trim_start().starts_with(header) {
            skipping = true;
        }
        if skipping && l.trim().is_empty() {
            skipping = false;
        }
        if !skipping {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

fn bad(key: &str, value: &str) -> RulesErrorKind {
    RulesErrorKind::BadValue {
        key: key.to_string(),
        value: value.to_string(),
    }
}

fn expect(text: &str, line: usize, kind: RulesErrorKind) {
    match Rules::parse(text) {
        Ok(_) => panic!("expected {kind:?}, but the text parsed"),
        Err(e) => assert_eq!(e, RulesError { line, kind }, "{e}"),
    }
}

#[test]
fn standard_settlement_values_are_pinned() {
    let s = standard().settlement;
    // Ten ticks a surface hour, so a tick is six minutes; 0.8 real seconds a tick, so an hour takes
    // 8; and a descent counts as 27 hours away.
    assert_eq!(s.surface.ticks_per_hour, 10);
    assert_eq!(s.surface.real_ms_per_tick, 800);
    assert_eq!(s.surface.away_hours, 27);
    // The fuel at the start, the burn, the cap and the unit.
    assert_eq!(s.fuel.start, 200);
    assert_eq!(s.fuel.burn_per_hour, 2500);
    assert_eq!(s.fuel.cap, 600);
    assert_eq!(s.fuel.unit, 1000);
    // Four jobs on seven sites, and their default order.
    assert_eq!(
        [
            s.jobs.woodcutter.sites,
            s.jobs.stoker.sites,
            s.jobs.torchmaker.sites,
            s.jobs.tender.sites
        ],
        [3, 2, 1, 1]
    );
    assert_eq!(
        s.order.slots,
        [
            Job::Stoker,
            Job::Woodcutter,
            Job::Woodcutter,
            Job::Woodcutter,
            Job::Torchmaker,
            Job::Tender,
            Job::Stoker
        ]
    );
    // The lantern's price and gain, and the tender's warmth.
    assert_eq!(s.lantern.relics, 5);
    assert_eq!(s.lantern.torch_percent, 25);
    assert_eq!(s.jobs.tender.warmth_bonus, 1);
    // The first descent has a doubled torch on floor 1.
    assert_eq!(s.first.torch_percent, 200);
    assert_eq!(s.first.floor_limit, 1);
    assert_eq!(s.first.enemy_spots, 1);
}

#[test]
fn job_sites_sum_to_seven_and_the_order_matches() {
    let r = standard();
    let total: usize = Job::ALL
        .into_iter()
        .map(|j| usize::from(r.settlement.jobs.sites(j)))
        .sum();
    assert_eq!(total, SITE_COUNT);
    for job in Job::ALL {
        let named = r
            .settlement
            .order
            .slots
            .iter()
            .filter(|&&j| j == job)
            .count();
        assert_eq!(named, usize::from(r.settlement.jobs.sites(job)), "{job:?}");
    }
    // A consistent variant loads: two woodcutters and two tenders, with the
    // fourth slot handed to a tender.
    let mut text = rules_text_with("sites = 3", "sites = 2");
    text = text.replacen("[job tender]\nsites = 1", "[job tender]\nsites = 2", 1);
    text = text.replacen("slot4 = woodcutter", "slot4 = tender", 1);
    let variant = Rules::parse(&text).expect("a consistent variant loads");
    assert_eq!(variant.settlement.jobs.sites(Job::Tender), 2);
    // The same job counts with the order untouched: the third woodcutter slot
    // (slot 4) now names a job more often than it has sites.
    let mut text = rules_text_with("sites = 3", "sites = 2");
    text = text.replacen("[job tender]\nsites = 1", "[job tender]\nsites = 2", 1);
    expect(
        &text,
        line_no(&text, "slot4", 1),
        bad("slot4", "woodcutter"),
    );
}

#[test]
fn each_settlement_mistake_has_its_error_and_line() {
    let text0 = crate::rules::STANDARD_RULES.to_string();
    let at = |text: &str, prefix: &str| line_no(text, prefix, 1);

    // A missing section is a whole-file error; a missing key is at its section.
    expect(
        &without_section(&text0, "[surface]"),
        0,
        RulesErrorKind::MissingSection("surface".to_string()),
    );
    expect(
        &without_section(&text0, "[job stoker]"),
        0,
        RulesErrorKind::MissingSection("job stoker".to_string()),
    );
    let no_key = without_line(&text0, "max_fast_forward");
    expect(
        &no_key,
        at(&no_key, "[surface]"),
        RulesErrorKind::MissingKey("max_fast_forward".to_string()),
    );
    // The furnace's light keys are [light]'s: a missing one is reported there.
    let no_light = without_line(&text0, "ember = 2");
    expect(
        &no_light,
        at(&no_light, "[light]"),
        RulesErrorKind::MissingKey("ember".to_string()),
    );
    // A duplicate key and a duplicate section.
    let twice = rules_text_with(
        "yield_per_tick = 43",
        "yield_per_tick = 43\nyield_per_tick = 44",
    );
    expect(
        &twice,
        at(&twice, "yield_per_tick = 43") + 1,
        RulesErrorKind::DuplicateKey("yield_per_tick".to_string()),
    );
    let dup = rules_text_with("[fuel]", "[surface]");
    expect(
        &dup,
        // The header of [fuel] is the second `[surface]` line.
        line_no(&dup, "[surface]", 2),
        RulesErrorKind::DuplicateSection("surface".to_string()),
    );
    // An unknown job and a key in the wrong job.
    let miner = rules_text_with("[job tender]", "[job miner]");
    expect(
        &miner,
        at(&miner, "[job miner]"),
        RulesErrorKind::UnknownSection("job miner".to_string()),
    );
    let wrong = rules_text_with("burn_cut_percent = 8", "warmth_bonus = 8");
    expect(
        &wrong,
        at(&wrong, "warmth_bonus = 8"),
        RulesErrorKind::UnknownKey("warmth_bonus".to_string()),
    );

    // `sites` total 8: reported at the last job's `sites` line.
    let eight = rules_text_with("sites = 1", "sites = 2");
    expect(&eight, line_no(&eight, "sites = 1", 1), bad("sites", "8"));
    // An order with a stray word, and one that names a job too often.
    let stray = rules_text_with("slot3 = woodcutter", "slot3 = lumberjack");
    expect(&stray, at(&stray, "slot3"), bad("slot3", "lumberjack"));
    let often = rules_text_with("slot7 = stoker", "slot7 = tender");
    expect(&often, at(&often, "slot7"), bad("slot7", "tender"));
    // Every stoker at work together must leave a burn.
    let cut = rules_text_with("burn_cut_percent = 8", "burn_cut_percent = 50");
    expect(
        &cut,
        at(&cut, "burn_cut_percent"),
        bad("burn_cut_percent", "50"),
    );
    let cut = rules_text_with("burn_cut_percent = 8", "burn_cut_percent = 49");
    assert!(Rules::parse(&cut).is_ok(), "49 twice is 98: still a burn");

    // The furnace and the ring.
    let ember = rules_text_with("furnace_ember = 0", "furnace_ember = 640");
    expect(
        &ember,
        at(&ember, "furnace_ember"),
        bad("furnace_ember", "640"),
    );
    let band = rules_text_with("ring_off = -176", "ring_off = -100");
    expect(&band, at(&band, "ring_off"), bad("ring_off", "-100"));
    let cold = rules_text_with("ring_on = -160", "ring_on = 700");
    expect(&cold, at(&cold, "furnace_full"), bad("furnace_full", "640"));

    // The fuel.
    let cap = rules_text_with("cap = 600", "cap = 100");
    expect(&cap, at(&cap, "cap"), bad("cap", "100"));
    let low = rules_text_with("low = 40", "low = 601");
    expect(&low, at(&low, "low = 601"), bad("low", "601"));
    // The unit is the constant 1000 (thousandths); a cap that would overflow in thousandths.
    let unit = rules_text_with("unit = 1000", "unit = 1001");
    expect(&unit, at(&unit, "unit"), bad("unit", "1001"));
    let wide = rules_text_with("cap = 600", "cap = 5000000");
    expect(&wide, at(&wide, "cap"), bad("cap", "5000000"));
    let slow = rules_text_with("burn_per_hour = 2500", "burn_per_hour = 9");
    expect(&slow, at(&slow, "burn_per_hour"), bad("burn_per_hour", "9"));
    // A base burn of 1 a tick rounds to 0 with both stokers at work (1 * 84 / 100): refused.
    let rounds = rules_text_with("burn_per_hour = 2500", "burn_per_hour = 10");
    expect(
        &rounds,
        at(&rounds, "burn_per_hour"),
        bad("burn_per_hour", "10"),
    );
    let enough = rules_text_with("burn_per_hour = 2500", "burn_per_hour = 20");
    assert!(
        Rules::parse(&enough).is_ok(),
        "2 a tick, 1 with both stokers"
    );
    // A burn, or a yield, larger than the whole cap in one tick: refused.
    let huge = rules_text_with("burn_per_hour = 2500", "burn_per_hour = 7000000");
    expect(
        &huge,
        at(&huge, "burn_per_hour"),
        bad("burn_per_hour", "7000000"),
    );
    let max = rules_text_with("burn_per_hour = 2500", "burn_per_hour = 4294967295");
    expect(
        &max,
        at(&max, "burn_per_hour"),
        bad("burn_per_hour", "4294967295"),
    );
    // Three woodcutters at 200 000 each make 600 000, exactly the cap: fine. One more is too many.
    let yield_ok = rules_text_with("yield_per_tick = 43", "yield_per_tick = 200000");
    assert!(Rules::parse(&yield_ok).is_ok());
    let yield_bad = rules_text_with("yield_per_tick = 43", "yield_per_tick = 200001");
    expect(
        &yield_bad,
        at(&yield_bad, "yield_per_tick"),
        bad("yield_per_tick", "200001"),
    );
    let yield_max = rules_text_with("yield_per_tick = 43", "yield_per_tick = 4294967295");
    expect(
        &yield_max,
        at(&yield_max, "yield_per_tick"),
        bad("yield_per_tick", "4294967295"),
    );

    // The clock.
    let zero = rules_text_with("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 0");
    expect(
        &zero,
        at(&zero, "sim_ticks_per_tick"),
        RulesErrorKind::ZeroValue("sim_ticks_per_tick".to_string()),
    );
    let many = rules_text_with("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 65");
    expect(
        &many,
        at(&many, "sim_ticks_per_tick"),
        bad("sim_ticks_per_tick", "65"),
    );
    let top = rules_text_with("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 64");
    assert!(Rules::parse(&top).is_ok());
    let hour = rules_text_with("ticks_per_hour = 10", "ticks_per_hour = 0");
    expect(
        &hour,
        at(&hour, "ticks_per_hour"),
        RulesErrorKind::ZeroValue("ticks_per_hour".to_string()),
    );
    // 27 hours at 10 ticks an hour is 270 ticks.
    let ff = rules_text_with("max_fast_forward = 4000", "max_fast_forward = 269");
    expect(
        &ff,
        at(&ff, "max_fast_forward"),
        bad("max_fast_forward", "269"),
    );
    let ff = rules_text_with("max_fast_forward = 4000", "max_fast_forward = 270");
    assert!(Rules::parse(&ff).is_ok());

    // The furnace's light keys in [light]: 0 to 15, the ember no brighter than the furnace.
    let lit = rules_text_with("furnace = 6", "furnace = 16");
    expect(&lit, at(&lit, "furnace = 16"), bad("furnace", "16"));
    let lit = rules_text_with("ember = 2", "ember = 7");
    expect(&lit, at(&lit, "ember = 7"), bad("ember", "7"));
    let lit = rules_text_with("ember = 2", "ember = 0");
    assert!(
        Rules::parse(&lit).is_ok(),
        "an ember that gives no light loads"
    );

    // The upgrade and the first descent.
    let lantern = rules_text_with("torch_percent = 25", "torch_percent = 101");
    expect(
        &lantern,
        at(&lantern, "torch_percent = 101"),
        bad("torch_percent", "101"),
    );
    let first = rules_text_with("torch_percent = 200", "torch_percent = 0");
    expect(
        &first,
        at(&first, "torch_percent = 0"),
        RulesErrorKind::ZeroValue("torch_percent".to_string()),
    );
    let first = rules_text_with("torch_percent = 200", "torch_percent = 1001");
    expect(
        &first,
        at(&first, "torch_percent = 1001"),
        bad("torch_percent", "1001"),
    );
}

#[test]
fn a_frozen_party_of_three_never_leaves_zero_workers_at_load() {
    // Too few villagers at the start, and no villager who must stay at home.
    let few = rules_text_with("start = 7", "start = 3");
    expect(
        &few,
        line_no(&few, "start = 3", 1),
        RulesErrorKind::TooFewVillagers {
            start: 3,
            needed: 4,
        },
    );
    let none = rules_text_with("keep_home = 2", "keep_home = 0");
    expect(
        &none,
        line_no(&none, "keep_home", 1),
        RulesErrorKind::ZeroValue("keep_home".to_string()),
    );
    let edge =
        rules_text_with("start = 7", "start = 4").replacen("keep_home = 2", "keep_home = 1", 1);
    assert!(
        Rules::parse(&edge).is_ok(),
        "start 4 with keep_home 1 loads"
    );
}

#[test]
fn burn_and_yield_never_overflow_at_the_extremes() {
    // The loader refuses values this large, so build them by hand: the arithmetic
    // is in u64 and must hold whatever the fields say.
    let mut s = standard().settlement;
    s.fuel.burn_per_hour = u32::MAX;
    s.surface.ticks_per_hour = 1;
    s.jobs.stoker.burn_cut_percent = 99;
    s.jobs.woodcutter.yield_per_tick = u32::MAX;
    for stokers in 0..=u8::MAX {
        let burn = s.burn_per_tick(stokers);
        assert!(u64::from(burn) <= u64::from(u32::MAX));
    }
    assert_eq!(s.burn_per_tick(0), u32::MAX, "no stoker: the whole base");
    assert_eq!(s.burn_per_tick(1), u32::MAX / 100, "99 percent cut");
    assert_eq!(
        s.burn_per_tick(2),
        0,
        "a cut of 198 percent burns nothing, not wraps"
    );
    assert_eq!(
        s.yield_per_tick(u8::MAX),
        u64::from(u32::MAX) * u64::from(u8::MAX)
    );
    // The standard rules keep the burn at least 1 with both stokers at work.
    let std = standard().settlement;
    assert!(std.burn_per_tick(std.jobs.stoker.sites) >= 1);
}

#[test]
fn fuel_arithmetic_is_in_thousandths() {
    let s = standard().settlement;
    assert_eq!(s.start_milli(), 200_000);
    assert_eq!(s.cap_milli(), 600_000);
    assert_eq!(s.low_milli(), 40_000);
    // 2.5 units an hour at ten ticks an hour is 250 a tick; each working
    // stoker cuts 8 percent: 92 percent, then 84 percent of it.
    let base = 2500 / 10;
    assert_eq!(s.burn_per_tick(0), base);
    assert_eq!(s.burn_per_tick(0), 250);
    assert_eq!(s.burn_per_tick(1), base * 92 / 100);
    assert_eq!(s.burn_per_tick(1), 230);
    assert_eq!(s.burn_per_tick(2), base * 84 / 100);
    assert_eq!(s.burn_per_tick(2), 210);
    // The order of the integer steps is the rounding: with 3 ticks an hour the
    // hourly burn is divided first (833, not 833.33), then cut. Dividing last
    // would give 700 for two stokers; this gives 699.
    let three = Rules::parse(&rules_text_with(
        "ticks_per_hour = 10",
        "ticks_per_hour = 3",
    ))
    .expect("three ticks an hour")
    .settlement;
    let base = 2500 / 3;
    assert_eq!(base, 833);
    assert_eq!(three.burn_per_tick(0), 833);
    assert_eq!(three.burn_per_tick(1), base * 92 / 100);
    assert_eq!(three.burn_per_tick(2), base * 84 / 100);
    assert_eq!(three.burn_per_tick(2), 699);
    // The cap is held where thousandths cannot overflow.
    assert!(u64::from(s.fuel.cap) * u64::from(s.fuel.unit) <= u64::from(u32::MAX));
}

#[test]
fn hash_changes_with_the_settlement_values() {
    let base = standard().hash();
    // One edit, or one group of edits that fit together, for a value of the settlement's sections
    // and for the furnace's two light keys.
    let edits: &[&[(&str, &str)]] = &[
        &[("ticks_per_hour = 10", "ticks_per_hour = 12")],
        &[("real_ms_per_tick = 800", "real_ms_per_tick = 801")],
        &[("away_hours = 27", "away_hours = 28")],
        &[("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 17")],
        &[("furnace_full = 640", "furnace_full = 641")],
        &[("furnace_ember = 0", "furnace_ember = 1")],
        &[("ring_on = -160", "ring_on = -161")],
        &[("ring_off = -176", "ring_off = -177")],
        &[("vent_gap = 18", "vent_gap = 19")],
        &[("max_fast_forward = 4000", "max_fast_forward = 4001")],
        &[("furnace = 6", "furnace = 7")],
        &[("ember = 2", "ember = 3")],
        &[("start = 200", "start = 201")],
        &[("burn_per_hour = 2500", "burn_per_hour = 2501")],
        &[("cap = 600", "cap = 601")],
        &[("low = 40", "low = 41")],
        &[("yield_per_tick = 43", "yield_per_tick = 44")],
        &[("burn_cut_percent = 8", "burn_cut_percent = 9")],
        &[("torch_percent = 10", "torch_percent = 11")],
        &[("warmth_bonus = 1", "warmth_bonus = 2")],
        // `sites` moves with the order, so the group is consistent.
        &[
            ("sites = 3", "sites = 2"),
            ("[job tender]\nsites = 1", "[job tender]\nsites = 2"),
            ("slot4 = woodcutter", "slot4 = tender"),
        ],
        // The order alone: two slots swap.
        &[
            ("slot1 = stoker", "slot1 = woodcutter"),
            ("slot2 = woodcutter", "slot2 = stoker"),
        ],
        &[("relics = 5", "relics = 6")],
        &[("torch_percent = 25", "torch_percent = 26")],
        &[("unlock_stoker = 188", "unlock_stoker = 189")],
        &[("unlock_torchmaker = 300", "unlock_torchmaker = 301")],
        &[("party_panel = 412", "party_panel = 413")],
        &[("first_descent = 450", "first_descent = 451")],
        &[("torch_percent = 200", "torch_percent = 201")],
        &[("floor_limit = 1", "floor_limit = 2")],
        &[("enemy_spots = 1", "enemy_spots = 2")],
    ];
    let mut seen = vec![base];
    for group in edits {
        let mut text = crate::rules::STANDARD_RULES.to_string();
        for (from, to) in *group {
            assert!(text.contains(from), "no `{from}` in the standard text");
            text = text.replacen(from, to, 1);
        }
        let hash = Rules::parse(&text)
            .unwrap_or_else(|e| panic!("{group:?} does not load: {e}"))
            .hash();
        assert!(
            !seen.contains(&hash),
            "{group:?} left the hash where it was"
        );
        seen.push(hash);
    }
}
