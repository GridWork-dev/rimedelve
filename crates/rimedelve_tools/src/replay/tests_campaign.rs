//! Replay format 2: the file, the driver, the verdicts and the browser inputs, on the small test
//! ruin `rescuex`.

use super::campaign::{
    Block, CampaignReplay, MAGIC, Plan, RuinFiles, TRACE_MAGIC, check, is_campaign, options_text,
    parse_options, parse_trace, play, play_replay, ruin_alias, trace_text,
};
use super::{Verdict, hex, parse_keys};
use crate::default_root;
use rimedelve_game::{DescentOptions, Outcome, PartyKind};

fn block(party: PartyKind, keys: &str) -> Block {
    Block::new(
        party,
        DescentOptions::default(),
        parse_keys(keys).expect("keys"),
    )
}

/// Eight steps east and then waits until the party is frozen (134 actions in all).
fn freeze_keys() -> String {
    format!("dddddddd{}", ".".repeat(126))
}

/// Villagers freeze where they stand on floor 1; volunteers rescue them.
fn rescue() -> CampaignReplay {
    CampaignReplay::new(
        "rescuex",
        "assets/data/rules.txt",
        vec![
            block(PartyKind::Villagers, &freeze_keys()),
            block(PartyKind::Volunteers, "ddddddddfaaaaaaau"),
        ],
    )
}

fn recorded(replay: &CampaignReplay) -> (CampaignReplay, super::campaign::CampaignRun) {
    let run = play_replay(replay, &default_root()).expect("plays");
    (replay.recorded(&run), run)
}

#[test]
fn a_campaign_replay_round_trips_through_its_text() {
    let (rec, _) = recorded(&rescue());
    let text = rec.to_text();
    assert!(text.starts_with("rimedelve-replay 2\n"));
    assert!(is_campaign(&text));
    let again = CampaignReplay::parse(&text).expect("parses");
    assert_eq!(again, rec);
    assert_eq!(again.to_text(), text, "the text is canonical");
    // Every descent has its end and the file closes with the campaign's hash.
    assert!(rec.blocks.iter().all(|b| b.end.is_some()));
    assert!(
        text.trim_end()
            .lines()
            .last()
            .unwrap()
            .starts_with("campaign state=0x")
    );
}

#[test]
fn a_format_1_file_is_not_a_campaign_and_the_reverse() {
    assert!(!is_campaign("rimedelve-replay 1\nlevel scaffold\n"));
    assert!(is_campaign("# a note\n\nrimedelve-replay 2\nruin x\n"));
    assert!(super::Replay::parse(&rescue().to_text()).is_err());
}

#[test]
fn the_parser_is_strict() {
    let (rec, _) = recorded(&rescue());
    let text = rec.to_text();
    for (what, bad) in [
        ("a line it does not know", format!("{text}bogus 1\n")),
        ("a line after the campaign line", format!("{text}keys d\n")),
        ("no magic", text.replacen(MAGIC, "rimedelve-replay 3", 1)),
        (
            "a header after a descent",
            text.replace("campaign state", "rules x\ncampaign state"),
        ),
        (
            "keys before a descent",
            text.replacen("descent", "keys d\ndescent", 1),
        ),
        (
            "an option it does not know",
            text.replacen("options=default", "options=speed=9", 1),
        ),
        (
            "a bad party",
            text.replacen("party=villagers", "party=ghosts", 1),
        ),
        (
            "a check at the wrong count",
            text.replacen("check 10", "check 11", 1),
        ),
    ] {
        assert!(
            CampaignReplay::parse(&bad).is_err(),
            "{what} must be an error"
        );
    }
    // A replay with ends but no pins, and one with some descents ended, are refused.
    let no_pins = text.replacen(
        &format!("ruin-hash {}\n", hex(rec.ruin_hash.unwrap())),
        "",
        1,
    );
    assert!(CampaignReplay::parse(&no_pins).is_err());
    let lines: Vec<&str> = text.lines().collect();
    let first_end = lines.iter().position(|l| l.starts_with("end ")).unwrap();
    let half: String = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != first_end)
        .map(|(_, l)| format!("{l}\n"))
        .collect();
    assert!(CampaignReplay::parse(&half).is_err());
    // An unrecorded replay (no ends, no pins) parses: that is what `record` starts from.
    assert!(CampaignReplay::parse(&rescue().to_text()).is_ok());
}

#[test]
fn the_driver_plays_the_rescue_loop_and_the_pool_sums_at_the_end() {
    let (rec, run) = recorded(&rescue());
    assert_eq!(run.descents[0].outcome, Outcome::Frozen);
    assert_eq!(run.descents[1].outcome, Outcome::Extracted);
    assert_eq!(run.descents[1].report.recovered, 3, "the three came home");
    let pool = run.campaign.pool;
    assert_eq!((pool.home, pool.out, pool.frozen), (7, 0, 0));
    assert!(run.campaign.ruin.frozen.is_empty());
    assert_eq!(rec.last, Some(run.last));
    assert_eq!(run.last, run.campaign.hash());
}

#[test]
fn a_replay_that_passes_passes_with_its_trace_and_one_that_diverges_names_the_descent() {
    let (rec, run) = recorded(&rescue());
    let traces = parse_trace(&trace_text(&run)).expect("trace parses");
    assert_eq!(traces.len(), 2);
    assert!(matches!(
        check(&rec, &run, Some(&traces)),
        Verdict::Pass { .. }
    ));
    assert!(matches!(check(&rec, &run, None), Verdict::Pass { .. }));

    // In descent 2 the thaw (the ninth action) becomes a step west: the trace names the descent
    // and the action.
    let mut shorter = rec.clone();
    shorter.blocks[1].actions[8] = parse_keys("a").unwrap()[0];
    let other = play(
        &RuinFiles::load("rescuex", &default_root(), false)
            .unwrap()
            .level,
        &run.rules,
        &Plan::of(&shorter),
    )
    .unwrap();
    match check(&rec, &other, Some(&traces)) {
        Verdict::Failed {
            action, headline, ..
        } => {
            assert!(headline.starts_with("descent 2:"), "{headline}");
            assert_eq!(action, Some(9), "{headline}");
        }
        other => panic!("{other:?}"),
    }
    // Without a trace the replay's own checks and end still catch it, naming the descent.
    match check(&rec, &other, None) {
        Verdict::Failed { headline, .. } => {
            assert!(headline.starts_with("descent 2:"), "{headline}");
            assert!(
                headline.contains("no trace to name the action"),
                "{headline}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_trace_that_stops_short_is_not_this_runs() {
    let (rec, run) = recorded(&rescue());
    let mut traces = parse_trace(&trace_text(&run)).expect("trace parses");
    // The second descent's trace loses its last line: everything it holds still agrees.
    traces[1].trace.lines.pop();
    match check(&rec, &run, Some(&traces)) {
        Verdict::Failed { headline, .. } => {
            assert!(headline.starts_with("descent 2:"), "{headline}");
            assert!(headline.contains("different number of lines"), "{headline}");
        }
        other => panic!("{other:?}"),
    }
    // A whole descent missing from the trace file is as bad.
    traces.pop();
    match check(&rec, &run, Some(&traces)) {
        Verdict::Failed { headline, .. } => {
            assert!(
                headline.contains("different number of descents"),
                "{headline}"
            )
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_changed_ruin_or_rules_hash_is_reported_before_any_state() {
    let (rec, run) = recorded(&rescue());
    let mut level_moved = rec.clone();
    level_moved.ruin_hash = rec.ruin_hash.map(|h| h ^ 1);
    assert!(matches!(
        check(&level_moved, &run, None),
        Verdict::LevelChanged { .. }
    ));
    let mut rules_moved = rec.clone();
    rules_moved.rules_hash = rec.rules_hash.map(|h| h ^ 1);
    assert!(matches!(
        check(&rules_moved, &run, None),
        Verdict::RulesChanged { .. }
    ));
    let mut start_moved = rec.clone();
    start_moved.start = rec.start.map(|h| h ^ 1);
    assert!(matches!(
        check(&start_moved, &run, None),
        Verdict::Failed { .. }
    ));
    let mut end_moved = rec.clone();
    end_moved.last = rec.last.map(|h| h ^ 1);
    assert!(matches!(
        check(&end_moved, &run, None),
        Verdict::Failed { .. }
    ));
}

#[test]
fn a_descent_that_cannot_begin_is_an_error_of_the_replay() {
    // After villagers froze, four are home: a second villager party may not leave.
    let replay = CampaignReplay::new(
        "rescuex",
        "assets/data/rules.txt",
        vec![
            block(PartyKind::Villagers, &freeze_keys()),
            block(PartyKind::Villagers, "du"),
        ],
    );
    let err = play_replay(&replay, &default_root()).expect_err("refused");
    assert!(err.contains("descent 2 cannot begin"), "{err}");
}

#[test]
fn the_options_round_trip_and_reach_the_game() {
    for text in [
        "default",
        "torch=200",
        "floor=1",
        "spots=none",
        "spots=0",
        "torch=150,floor=2,spots=0+3",
    ] {
        let options = parse_options(text).expect(text);
        assert_eq!(options_text(&options), text);
    }
    assert!(parse_options("speed=3").is_err());
    assert!(parse_options("torch=lots").is_err());
    assert!(parse_options("spots=x").is_err());
    let mut replay = CampaignReplay::new(
        "rescuex",
        "assets/data/rules.txt",
        vec![block(PartyKind::Volunteers, "du")],
    );
    replay.blocks[0].options = parse_options("torch=200,spots=none").unwrap();
    let run = play_replay(&replay, &default_root()).expect("plays");
    assert!(
        run.descents[0].steps[0].summary.contains("torch=240"),
        "{}",
        run.descents[0].steps[0].summary
    );
    assert!(run.descents[0].steps[0].summary.contains("enemies=[]"));
    // A spot that is not one is an error, and builds no game.
    replay.blocks[0].options = parse_options("spots=9").unwrap();
    assert!(play_replay(&replay, &default_root()).is_err());
}

#[test]
fn ruin_aliases_and_confined_paths_resolve() {
    let root = default_root();
    assert_eq!(
        ruin_alias("rescuex"),
        Some("assets/levels/fixtures/rescuex/ruin.txt")
    );
    assert_eq!(ruin_alias("ruin"), Some("assets/levels/ruin/ruin.txt"));
    let files = RuinFiles::load("rescuex", &root, true).expect("loads, confined");
    assert_eq!(files.level.floors, 2);
    assert_eq!(files.floors.len(), 2);
    assert!(files.ids.is_some());
    // Confined: an absolute path or a `..` is refused, and so is a missing file.
    assert!(RuinFiles::load("/etc/hosts", &root, true).is_err());
    assert!(
        RuinFiles::load(
            "assets/../assets/levels/fixtures/rescuex/ruin.txt",
            &root,
            true
        )
        .is_err()
    );
    assert!(RuinFiles::load("assets/levels/fixtures/none/ruin.txt", &root, false).is_err());
}

#[test]
fn the_trace_is_one_block_per_descent() {
    let (_, run) = recorded(&rescue());
    let text = trace_text(&run);
    // The cold runs for 256 ticks before the party arrives, so the first line is not at tick 0.
    assert!(text.starts_with(&format!(
        "{TRACE_MAGIC}\ndescent 1 party=villagers\n0 tick=256 state=0x"
    )));
    assert_eq!(text.matches("\ndescent ").count(), 2);
    assert_eq!(text.matches("\ncampaign 0x").count(), 2);
    let traces = parse_trace(&text).unwrap();
    assert_eq!(
        traces[0].trace.lines.len(),
        135,
        "the start and 134 actions"
    );
    assert_eq!(traces[1].trace.lines.len(), 18, "the start and 17 actions");
    assert_eq!(
        (traces[1].number, traces[1].party),
        (2, PartyKind::Volunteers)
    );
    assert!(parse_trace("rimedelve-trace 1\n").is_err());
    assert!(parse_trace("").is_err());
    // The header and the campaign line are parsed, not skipped.
    for (what, bad) in [
        (
            "a descent with no campaign line",
            text.replacen("\ncampaign 0x", "\ncampaigned 0x", 1),
        ),
        (
            "a header with no party",
            text.replacen(" party=villagers", "", 1),
        ),
        (
            "a header out of order",
            text.replacen("descent 2 ", "descent 3 ", 1),
        ),
        (
            "a campaign hash that is no hash",
            text.replacen("campaign 0x", "campaign 0xzz", 1),
        ),
    ] {
        assert!(parse_trace(&bad).is_err(), "{what}");
    }
}

#[test]
fn a_trace_whose_descent_header_or_campaign_hash_changed_fails() {
    let (rec, run) = recorded(&rescue());
    let text = trace_text(&run);
    let verdict = |text: &str| check(&rec, &run, Some(&parse_trace(text).expect("parses")));
    assert!(matches!(verdict(&text), Verdict::Pass { .. }));
    // The party of the second descent's header.
    let party = text.replacen("descent 2 party=volunteers", "descent 2 party=villagers", 1);
    assert_ne!(party, text);
    match verdict(&party) {
        Verdict::Failed { headline, .. } => {
            assert!(
                headline.starts_with("descent 2:") && headline.contains("header"),
                "{headline}"
            )
        }
        other => panic!("{other:?}"),
    }
    // The campaign hash after the first descent: one digit.
    let first = text
        .lines()
        .find(|l| l.starts_with("campaign 0x"))
        .expect("a campaign line")
        .to_string();
    let last_digit = first.chars().last().unwrap();
    let other_digit = if last_digit == '0' { '1' } else { '0' };
    let changed = format!("{}{other_digit}", &first[..first.len() - 1]);
    let hash = text.replacen(&first, &changed, 1);
    assert_ne!(hash, text);
    match verdict(&hash) {
        Verdict::Failed { headline, .. } => assert!(
            headline.starts_with("descent 1:") && headline.contains("the trace says the campaign"),
            "{headline}"
        ),
        other => panic!("{other:?}"),
    }
}
