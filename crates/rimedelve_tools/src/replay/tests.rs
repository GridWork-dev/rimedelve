use super::*;
use rimedelve_game::{PartyKind, Rules, SCAFFOLD_LEVEL, STANDARD_RULES};

fn level() -> Level {
    parse_level(SCAFFOLD_LEVEL).expect("scaffold parses")
}

fn rules() -> Rules {
    Rules::standard().expect("standard rules parse")
}

fn keys(s: &str) -> Vec<Command> {
    parse_keys(s).expect("keys parse")
}

fn run_of(s: &str) -> Run {
    play(level(), rules(), PartyKind::Villagers, &keys(s)).expect("run")
}

/// A recorded replay of `s` on the scaffold level and the standard rules.
fn recorded(s: &str) -> (Replay, Run) {
    let run = run_of(s);
    let replay = Replay::new(
        "scaffold",
        STANDARD_RULES_PATH,
        PartyKind::Villagers,
        keys(s),
    );
    (replay.recorded(&run), run)
}

/// The scaffold descent: south to the corridor, east along it, north to `E`, climb.
fn descent() -> String {
    format!("sss{}wwwu", "d".repeat(16))
}

#[test]
fn recorded_replay_round_trips_through_text_and_passes() {
    let (replay, run) = recorded(&descent());
    let text = replay.to_text();
    assert_eq!(Replay::parse(&text).expect("parses"), replay);
    assert_eq!(
        check(&replay, &run, None),
        Verdict::Pass {
            actions: 23,
            checks: 2
        }
    );
    assert_eq!(run.game.outcome(), Outcome::Extracted);
    let end = replay.end.expect("an end line");
    assert_eq!(end.outcome, Outcome::Extracted);
    assert_eq!(end.tick, Some(23 * 4));
    // keys are split at each check, ten letters to a line at most
    assert!(
        text.contains("keys sssddddddd\ncheck 10 state=0x"),
        "{text}"
    );
}

#[test]
fn a_replay_without_checks_is_written_as_eight_known_lines() {
    let (replay, _) = recorded("wsda");
    let text = replay.to_text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "rimedelve-replay 1");
    assert_eq!(lines[1], "level scaffold");
    assert_eq!(lines[2], "rules assets/data/rules.txt");
    assert_eq!(lines[3], "party villagers");
    assert!(lines[4].starts_with("level-hash 0x"));
    assert!(lines[5].starts_with("rules-hash 0x"));
    assert_eq!(lines[6], "keys wsda");
    assert!(lines[7].starts_with("end outcome=Ongoing tick=16 state=0x"));
    assert_eq!(lines.len(), 8);
}

#[test]
fn parse_rejects_what_it_cannot_replay_faithfully() {
    let head = "rimedelve-replay 1\nlevel scaffold\nrules assets/data/rules.txt\nparty villagers\n";
    let bad = |body: &str| Replay::parse(&format!("{head}{body}")).expect_err(body);
    assert_eq!(bad("keys ww x\n").line, 5);
    assert!(
        bad("keys ww x\n")
            .message
            .contains("`x` is not a script letter")
    );
    assert!(
        bad("keys ww\ncheck 1 state=0x1\n")
            .message
            .contains("follows 2 actions")
    );
    assert!(
        bad("keys ww\ncheck 2 state=0x1\ncheck 2 state=0x1\n")
            .message
            .contains("must increase")
    );
    assert!(
        bad("keys w\nend outcome=Ongoing\nkeys w\n")
            .message
            .contains("nothing may follow")
    );
    assert!(
        bad("keys w\nlevel other\n")
            .message
            .contains("belongs in the header")
    );
    assert!(bad("end outcome=Won\n").message.contains("unknown outcome"));
    assert!(
        bad("end outcome=Ongoing bogus=1\n")
            .message
            .contains("unknown `end` field")
    );
    assert!(bad("jump 3\n").message.contains("unknown line"));
    assert!(
        bad("hash off\nkeys w\ncheck 1 state=0x1\n")
            .message
            .contains("no `check` lines")
    );
    assert!(
        bad("hash off\nend outcome=Ongoing tick=4\n")
            .message
            .contains("outcome=")
    );
    assert!(bad("rules-hash 12\n").message.contains("not a hash"));
    assert!(Replay::parse("").is_err());
    assert!(Replay::parse("rimedelve-replay 2\n").is_err());
    assert!(
        Replay::parse("rimedelve-replay 1\nlevel a\nrules b\n")
            .expect_err("no party")
            .message
            .contains("no `party`")
    );
}

#[test]
fn cmd_lines_use_the_proto_names() {
    let head =
        "rimedelve-replay 1\nlevel scaffold\nrules assets/data/rules.txt\nparty volunteers\n";
    let replay = Replay::parse(&format!(
        "{head}cmd Move NE\ncmd Wait\ncmd ToggleThermal\ncmd Climb\nkeys d\n"
    ))
    .expect("parses");
    assert_eq!(
        replay.actions,
        vec![
            Command::Move(Compass::NE),
            Command::Wait,
            Command::ToggleThermal,
            Command::Climb,
            Command::Move(Compass::E)
        ]
    );
    assert_eq!(replay.party, PartyKind::Volunteers);
    for cmd in replay.actions {
        let line = command_name(cmd);
        assert_eq!(parse_command(1, &line).expect("name parses"), cmd, "{line}");
    }
    assert!(parse_command(1, "Move").is_err());
    assert!(parse_command(1, "Move Up").is_err());
    assert!(parse_command(1, "Attack").is_err());
    assert!(parse_command(1, "Wait now").is_err());
}

#[test]
fn a_changed_check_fails_and_names_the_window() {
    let (mut replay, run) = recorded(&descent());
    replay.checks[1].state ^= 1;
    let Verdict::Failed {
        headline, action, ..
    } = check(&replay, &run, None)
    else {
        panic!("expected a failure");
    };
    assert_eq!(action, None, "no trace, so no action is named");
    assert!(headline.contains("checkpoint 20"), "{headline}");
    assert!(headline.contains("actions 11..20"), "{headline}");
    assert!(
        headline.contains("no trace to name the action"),
        "{headline}"
    );
}

#[test]
fn a_wrong_outcome_fails_even_when_hash_is_off() {
    let (mut replay, run) = recorded("wwdw");
    replay.hashed = false;
    let mut replay = replay.recorded(&run);
    assert_eq!(replay.end.expect("end").tick, None);
    assert_eq!(
        check(&replay, &run, None),
        Verdict::Pass {
            actions: 4,
            checks: 0
        }
    );
    replay.end = Some(End {
        outcome: Outcome::Extracted,
        tick: None,
        state: None,
    });
    let Verdict::Failed { headline, .. } = check(&replay, &run, None) else {
        panic!("expected a failure");
    };
    assert!(headline.contains("outcome is Ongoing"), "{headline}");
}

#[test]
fn a_rules_change_is_reported_apart_from_a_behaviour_change() {
    let (replay, _) = recorded(&descent());
    let tuned = Rules::parse(&STANDARD_RULES.replacen("start = 120", "start = 119", 1))
        .expect("tuned rules");
    let run = play(
        level(),
        tuned.clone(),
        PartyKind::Villagers,
        &replay.actions,
    )
    .expect("run");
    assert_eq!(
        check(&replay, &run, None),
        Verdict::RulesChanged {
            recorded: rules().hash(),
            now: tuned.hash(),
            outcome: None
        }
    );
    // The outcome carries no rules hash, so a tuning that flips it is said too.
    let starved = Rules::parse(&STANDARD_RULES.replacen("start = 120", "start = 1", 1))
        .expect("starved rules");
    let starved_run = play(level(), starved, PartyKind::Villagers, &replay.actions).expect("run");
    assert!(matches!(
        check(&replay, &starved_run, None),
        Verdict::RulesChanged {
            outcome: Some((Outcome::Extracted, Outcome::Frozen)),
            ..
        }
    ));
    // A replay that carries `hash off` asserts the outcome only and survives the tuning.
    let mut survivor = replay.clone();
    survivor.hashed = false;
    let survivor = survivor.recorded(&run);
    assert_eq!(survivor.rules_hash, None);
    assert_eq!(
        check(&survivor, &run, None),
        Verdict::Pass {
            actions: 23,
            checks: 0
        }
    );
}

#[test]
fn the_trace_names_the_first_action_tick_and_part() {
    let (replay, _) = recorded("wsda");
    let good = run_of("wsda");
    let trace = Trace::parse(&trace_text(&good)).expect("trace parses");
    assert_eq!(trace.lines.len(), 5);
    assert_eq!(
        check(&replay, &good, Some(&trace)),
        Verdict::Pass {
            actions: 4,
            checks: 0
        }
    );

    // The same play with the last move turned east instead of west: the
    // party's cell and facing differ at action 4, tick 16. The torch spent is
    // the same.
    let other = run_of("wsdd");
    let Verdict::Failed {
        action,
        tick,
        headline,
    } = check(&replay, &other, Some(&trace))
    else {
        panic!("expected a failure");
    };
    assert_eq!((action, tick), (Some(4), Some(16)));
    assert!(
        headline.starts_with("first divergence at action 4 (tick 16): "),
        "{headline}"
    );
    assert!(headline.contains("party"), "{headline}");
    assert!(
        headline.ends_with("torch, thermal, members, outcome, contacts equal"),
        "{headline}"
    );
}

#[test]
fn a_difference_with_no_part_to_blame_is_called_unattributed() {
    let (replay, run) = recorded("wwdw");
    let mut trace = Trace::parse(&trace_text(&run)).expect("trace parses");
    trace.lines[2].state ^= 1;
    let Verdict::Failed {
        action, headline, ..
    } = check(&replay, &run, Some(&trace))
    else {
        panic!("expected a failure");
    };
    assert_eq!(action, Some(2));
    assert!(
        headline.contains("state differs but no part does (unattributed)"),
        "{headline}"
    );
}

#[test]
fn a_stale_trace_fails_even_when_the_hashes_agree() {
    let (replay, run) = recorded("wwdw");
    let mut trace = Trace::parse(&trace_text(&run)).expect("trace parses");
    trace.lines.pop();
    let Verdict::Failed { headline, .. } = check(&replay, &run, Some(&trace)) else {
        panic!("expected a failure");
    };
    assert!(headline.contains("different number of lines"), "{headline}");
}

#[test]
fn a_divergence_at_the_start_has_its_own_words() {
    let run = run_of("w");
    let mut trace = Trace::parse(&trace_text(&run)).expect("trace parses");
    trace.lines[0].parts[2].digest ^= 1; // torch
    let (action, _, headline) = first_trace_divergence(&run, &trace).expect("diverges");
    assert_eq!(action, 0);
    assert!(
        headline.contains("at the start, before any action: torch differs"),
        "{headline}"
    );
}

#[test]
fn trace_text_is_stable_and_round_trips() {
    let run = run_of("wwdwt.");
    let text = trace_text(&run);
    assert_eq!(text, trace_text(&run_of("wwdwt.")), "same play, same bytes");
    let trace = Trace::parse(&text).expect("trace parses");
    assert_eq!(trace.lines.len(), 7);
    for (line, step) in trace.lines.iter().zip(&run.steps) {
        assert_eq!(
            (line.action, line.tick, line.state),
            (step.action, step.tick, step.state)
        );
        assert_eq!(line.parts, step.parts);
    }
    let names: Vec<&str> = run.steps[0].parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "sim", "party", "torch", "thermal", "members", "seen", "outcome", "contacts"
        ]
    );
    assert!(
        text.lines()
            .nth(1)
            .expect("the start step")
            .contains("# pos=3,3,0 N torch=120 warmth=6,4,4 thermal=off Ongoing")
    );
    assert!(
        Trace::parse("rimedelve-trace 1\n1 tick=4 state=0x1\n").is_err(),
        "must start at action 0"
    );
    assert!(Trace::parse("hello\n").is_err());
}

#[test]
fn free_actions_keep_the_tick_and_still_get_a_step() {
    // A blocked move and a thermal toggle report no `Ticked`; the step still
    // exists and reads the sim.
    let run = run_of("wwwwt");
    assert_eq!(run.steps.len(), 6);
    // Start (3,3): two moves north reach row 1, then two more hit the wall.
    assert_eq!(run.steps[2].tick, 8);
    assert_eq!(run.steps[3].tick, 8, "a blocked move costs no tick");
    assert!(run.steps[3].events.contains(&Event::Blocked));
    assert_eq!(run.steps[4].tick, 8);
    assert_eq!(run.steps[5].tick, 8, "toggling thermal is free");
    assert!(
        !run.steps[5]
            .events
            .iter()
            .any(|e| matches!(e, Event::Ticked { .. }))
    );
    assert_ne!(run.steps[4].state, run.steps[5].state);
}

#[test]
fn the_level_hash_covers_every_ruin_feature_behind_its_own_tag() {
    // Every one of these differs from a plain floor only in the character at
    // (3, 1); each must hash differently from the others, so a `~` swapped for an
    // `F` on the same cell cannot pass as the same level.
    let base = |c: char| format!("#######\n#@.{c}.E#\n#######\n");
    let chars = ['.', '~', 'F', 'R', 'V', 'I', 'D', ',', 'h'];
    let hashes: Vec<u64> = chars
        .iter()
        .map(|&c| level_hash(&parse_level(&base(c)).expect("parses")))
        .collect();
    for (i, a) in hashes.iter().enumerate() {
        for (j, b) in hashes.iter().enumerate().skip(i + 1) {
            assert_ne!(a, b, "{:?} and {:?} hash alike", chars[i], chars[j]);
        }
    }
    // The boiler and the trigger, one each.
    let machine = parse_level("#######\n#@&^.E#\n#######\n").expect("parses");
    let swapped = parse_level("#######\n#@^&.E#\n#######\n").expect("parses");
    assert_ne!(level_hash(&machine), level_hash(&swapped));
    // Floors and stairs: a stair with no floor below it is no level, and two ruins of two floors
    // that are drawn differently have different hashes.
    let one = rimedelve_world::fixtures::one_floor("######\n#@E>.#\n######\n");
    assert!(one.is_err(), "a lone `>` is an error, not a level");
    let two =
        rimedelve_world::fixtures::ruin_of(&rimedelve_world::fixtures::TWOFLOOR).expect("parses");
    let other = rimedelve_world::fixtures::ruin_of(&rimedelve_world::fixtures::OPENLANDING)
        .expect("parses");
    assert_ne!(level_hash(&two), level_hash(&other));
    // Ids: a renumbered ruin is not the same level.
    let floors = vec![("f".to_string(), "#######\n#@E.D.#\n#######\n".to_string())];
    let plain = rimedelve_world::ruin::level_from_floors(&floors, None).expect("parses");
    let renumbered =
        rimedelve_world::ruin::level_from_floors(&floors, Some("door 9 f 4 1\n")).expect("parses");
    assert_ne!(level_hash(&plain), level_hash(&renumbered));
    let same =
        rimedelve_world::ruin::level_from_floors(&floors, Some("door 0 f 4 1\n")).expect("parses");
    assert_eq!(
        level_hash(&plain),
        level_hash(&same),
        "reading-order ids add nothing"
    );
    // The scaffold level hashes to the value that its committed replays pin.
    assert_eq!(level_hash(&level()), 0x1fe4_2d85_3129_92e4);
}

#[test]
fn the_level_hash_covers_open_sky_only_when_a_level_has_any() {
    // The scaffold level has no `,` and hashes to the value that its committed replays pin.
    assert_eq!(level_hash(&level()), 0x1fe4_2d85_3129_92e4);
    let plain = parse_level("######\n#@..E#\n######\n").expect("parses");
    let sky = parse_level("######\n#@,.E#\n######\n").expect("parses");
    assert!(plain.sky.is_empty() && sky.sky.len() == 1);
    assert_ne!(
        level_hash(&plain),
        level_hash(&sky),
        "the sky is part of the level"
    );
    // And it is the sky's cells that count, not just that there is one.
    let other = parse_level("######\n#@.,E#\n######\n").expect("parses");
    assert_ne!(level_hash(&sky), level_hash(&other));
}

#[test]
fn levels_that_differ_only_in_a_sky_tile_or_the_entrance_have_different_level_hashes() {
    // The game's state hash leaves out the entrance, and it knows a sky tile only by its light, so
    // the level hash is what tells such levels apart. Every pair has the same walls.
    let base = parse_level("#######\n#@...E#\n#######\n").expect("parses");
    let sky_near = parse_level("#######\n#@,..E#\n#######\n").expect("parses");
    let sky_far = parse_level("#######\n#@..,E#\n#######\n").expect("parses");
    let entrance_moved = parse_level("#######\n#@..E.#\n#######\n").expect("parses");
    let hashes = [
        level_hash(&base),
        level_hash(&sky_near),
        level_hash(&sky_far),
        level_hash(&entrance_moved),
    ];
    for (i, a) in hashes.iter().enumerate() {
        for b in &hashes[i + 1..] {
            assert_ne!(a, b, "{hashes:x?}");
        }
    }
    assert_eq!(base.solid, entrance_moved.solid, "only the entrance moved");
    assert_eq!(base.solid, sky_near.solid, "only a floor tile became sky");
}

#[test]
fn frame_text_shows_only_cells_that_were_lit() {
    let run = run_of("");
    let frame = frame_text(&run.game);
    assert!(frame.contains("#..@"), "{frame}");
    assert_eq!(frame.lines().count(), 12, "one row per level row");
    assert!(
        !frame.contains('E'),
        "the exit is far from the torch: {frame}"
    );
    // The heat source is a brazier, which lights its own tile, so it is in the first frame
    // although it is far from the torch. Below, every cell is checked: drawn only when lit.
    assert!(
        frame.contains('*'),
        "the brazier lights the heat source: {frame}"
    );
    let game = &run.game;
    let (party, _) = game.party();
    let dims = game.level().dims;
    let mut seen = 0;
    for y in 0..dims.h {
        for x in 0..dims.w {
            if game.seen(rimedelve_game::Pos { x, y, z: party.z }) {
                seen += 1;
            }
        }
    }
    let drawn = frame.chars().filter(|c| !c.is_whitespace()).count();
    assert_eq!(
        drawn, seen,
        "a cell is drawn exactly when it was lit: {frame}"
    );
}

#[test]
fn levels_resolve_by_name_or_path() {
    let root = crate::default_root();
    assert!(load_level("scaffold", &root).is_ok());
    assert!(load_level("assets/levels/scroll-test.txt", &root).is_ok());
    assert!(
        load_level("no/such/level.txt", &root)
            .expect_err("missing")
            .contains("cannot read level")
    );
    assert!(load_rules(STANDARD_RULES_PATH, &root).is_ok());
    assert!(load_rules("no/such/rules.txt", &root).is_err());
}

#[test]
fn an_outcome_flip_still_names_the_first_divergence() {
    // The recorded descent starts south; this play starts north and never
    // reaches the exit: the outcome flips, but the first divergence is action 1.
    let (replay, good) = recorded(&descent());
    let trace = Trace::parse(&trace_text(&good)).expect("trace parses");
    let other = run_of(&format!("wss{}www.", "d".repeat(16)));
    assert_eq!(other.game.outcome(), Outcome::Ongoing);
    let Verdict::Failed {
        action,
        tick,
        headline,
    } = check(&replay, &other, Some(&trace))
    else {
        panic!("expected a failure");
    };
    assert_eq!((action, tick), (Some(1), Some(4)));
    assert!(
        headline.starts_with("first divergence at action 1 (tick 4): "),
        "{headline}"
    );
    assert!(
        headline.ends_with("outcome is Ongoing, the replay expects Extracted"),
        "{headline}"
    );
    // Without a trace the failure names the outcome and says it cannot name the action.
    let Verdict::Failed {
        action, headline, ..
    } = check(&replay, &other, None)
    else {
        panic!("expected a failure");
    };
    assert_eq!(action, None);
    assert!(headline.contains("outcome is Ongoing"), "{headline}");
    assert!(
        headline.contains("no trace to name the action"),
        "{headline}"
    );
}

#[test]
fn a_hashed_replay_must_pin_the_run() {
    let head = "rimedelve-replay 1\nlevel scaffold\nrules assets/data/rules.txt\nparty villagers\n";
    let bad = |text: &str| Replay::parse(&format!("{head}{text}")).expect_err(text);
    assert!(
        bad("keys wwdw\nend outcome=Ongoing\n")
            .message
            .contains("needs `level-hash`")
    );
    assert!(
        bad("level-hash 0x1\nkeys wwdw\nend outcome=Ongoing\n")
            .message
            .contains("needs `rules-hash`")
    );
    assert!(
        bad("level-hash 0x1\nrules-hash 0x1\nkeys wwdw\nend outcome=Ongoing\n")
            .message
            .contains("needs `tick=` and `state=`")
    );
    // `hash off` is the way to ask for the outcome only, but the level stays
    // pinned: a changed level is not a tuning change.
    assert!(
        bad("hash off\nkeys wwdw\nend outcome=Ongoing\n")
            .message
            .contains("needs `level-hash`")
    );
    assert!(
        Replay::parse(&format!(
            "{head}hash off\nlevel-hash 0x1\nkeys wwdw\nend outcome=Ongoing\n"
        ))
        .is_ok()
    );
    // `parse_unpinned` does not ask for any of them.
    assert!(Replay::parse_unpinned(&format!("{head}keys wwdw\nend outcome=Ongoing\n")).is_ok());
    assert!(Replay::parse(&format!("{head}keys wwdw\n")).is_ok());
}

#[test]
fn check_and_end_lines_reject_unknown_and_repeated_fields() {
    let head = "rimedelve-replay 1\nlevel scaffold\nrules assets/data/rules.txt\nparty villagers\n";
    let bad = |text: &str| Replay::parse(&format!("{head}{text}")).expect_err(text);
    assert!(
        bad("keys w\ncheck 1 state=0x1 stat=0x2\n")
            .message
            .contains("unknown `check` field `stat`")
    );
    assert!(
        bad("keys w\ncheck 1 state=0x1 state=0x2\n")
            .message
            .contains("`state=` given twice")
    );
    assert!(
        bad("rules-hash 0x1\nkeys w\nend outcome=Ongoing outcome=Frozen tick=4 state=0x1\n")
            .message
            .contains("`outcome=` given twice")
    );
}

#[test]
fn a_trace_shorter_than_the_run_is_not_called_stale() {
    let (mut replay, run) = recorded(&descent());
    replay.checks[1].state ^= 1;
    let mut trace = Trace::parse(&trace_text(&run)).expect("trace parses");
    trace.lines.truncate(5);
    let Verdict::Failed { headline, .. } = check(&replay, &run, Some(&trace)) else {
        panic!("expected a failure");
    };
    assert!(
        headline.contains("shorter or longer than the run"),
        "{headline}"
    );
    assert!(!headline.contains("stale"), "{headline}");
}
