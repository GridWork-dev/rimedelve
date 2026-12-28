//! Tests for the enemies and contacts in a trace, for the level hash that a replay pins, and for
//! the range of actions a failure names when there is no trace.

use super::*;
use rimedelve_game::{PROVING_LEVEL, PartyKind, Rules, SCAFFOLD_LEVEL, SCROLL_TEST_LEVEL};

fn scaffold() -> Level {
    parse_level(SCAFFOLD_LEVEL).expect("scaffold parses")
}

fn proving() -> Level {
    parse_level(PROVING_LEVEL).expect("proving parses")
}

fn rules() -> Rules {
    Rules::standard().expect("standard rules parse")
}

fn run_on(level: Level, keys: &str) -> Run {
    let actions = parse_keys(keys).expect("keys parse");
    play(level, rules(), PartyKind::Villagers, &actions).expect("run")
}

fn recorded_on(level_name: &str, level: Level, keys: &str) -> (Replay, Run) {
    let run = run_on(level, keys);
    let replay = Replay::new(
        level_name,
        STANDARD_RULES_PATH,
        PartyKind::Villagers,
        parse_keys(keys).expect("keys parse"),
    );
    (replay.recorded(&run), run)
}

#[test]
fn enemies_and_contacts_are_parts() {
    let run = run_on(proving(), "t.");
    let names: Vec<&str> = run.steps[2].parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "sim",
            "party",
            "torch",
            "thermal",
            "members",
            "seen",
            "outcome",
            "contacts",
            "enemy.0.k0",
            "enemy.1.k1",
            "enemy.2.k2"
        ]
    );
    // The scaffold has none.
    let none = run_on(scaffold(), "w");
    assert!(
        !none.steps[1]
            .parts
            .iter()
            .any(|p| p.name.starts_with("enemy."))
    );
    assert!(
        run.steps[2]
            .summary
            .contains("contacts=1 enemies=[0@9,2:4 1@14,4:3 2@6,9:4]")
    );
}

#[test]
fn a_divergence_names_the_enemy_by_id_kind_and_name() {
    // On the proving level the fifth action strikes the Husk. A play that waits
    // instead leaves the Husk alone, so its part differs at action 5.
    let (replay, fight) = recorded_on("proving", proving(), "d...c");
    let trace = Trace::parse(&trace_text(&fight)).expect("trace parses");
    let other = run_on(proving(), "d....");
    let Verdict::Failed {
        action, headline, ..
    } = check(&replay, &other, Some(&trace))
    else {
        panic!("expected a failure");
    };
    assert_eq!(action, Some(5));
    assert!(
        headline.contains("enemy id 0 kind 0 (Husk)"),
        "the Husk is named: {headline}"
    );
}

#[test]
fn a_dead_enemy_is_reported_gone() {
    let alive = run_on(proving(), "d...");
    let mut trace = Trace::parse(&trace_text(&alive)).expect("trace parses");
    // Pretend the recorded run had a fourth enemy that this run does not have.
    trace.lines[4].parts.push(Part {
        name: "enemy.3.k0".to_string(),
        digest: 1,
    });
    let (_, _, headline) = first_trace_divergence(&alive, &trace).expect("diverges");
    assert!(
        headline.contains("enemy id 3 kind 0 (Husk) (gone)"),
        "{headline}"
    );
}

#[test]
fn part_labels_read_the_kind_from_the_rules() {
    let rules = rules();
    assert_eq!(
        part_label("enemy.2.k1", &rules),
        "enemy id 2 kind 1 (Spitter)"
    );
    assert_eq!(
        part_label("enemy.7.k2", &rules),
        "enemy id 7 kind 2 (Shade)"
    );
    assert_eq!(part_label("enemy.7.k9", &rules), "enemy id 7 kind 9");
    assert_eq!(part_label("party", &rules), "party");
    assert_eq!(part_label("enemy.x", &rules), "enemy.x");
}

#[test]
fn the_level_hash_changes_with_the_walls_and_the_enemies() {
    let a = level_hash(&scaffold());
    assert_eq!(a, level_hash(&scaffold()), "stable");
    assert_ne!(a, level_hash(&proving()));
    assert_ne!(
        level_hash(&parse_level(SCROLL_TEST_LEVEL).expect("scroll-test")),
        a
    );
    // One wall moved is a different level.
    let edited = SCAFFOLD_LEVEL.replacen("#.......########.......#", "#......#########.......#", 1);
    assert_ne!(edited, SCAFFOLD_LEVEL);
    assert_ne!(level_hash(&parse_level(&edited).expect("edited level")), a);
    // A level with one enemy less is a different level too.
    assert_ne!(level_hash(&proving()), {
        let moved = PROVING_LEVEL.replacen('h', ".", 1);
        level_hash(&parse_level(&moved).expect("one enemy less"))
    });
}

#[test]
fn a_changed_level_is_reported_apart_and_before_anything_else() {
    let (replay, _) = recorded_on("scaffold", scaffold(), "wsda");
    // The same keys on another level: LEVEL-CHANGED, not a state mismatch.
    let other = run_on(proving(), "wsda");
    assert_eq!(
        check(&replay, &other, None),
        Verdict::LevelChanged {
            recorded: level_hash(&scaffold()),
            now: level_hash(&proving()),
        }
    );
    // `hash off` replays pin the level too.
    let mut off = replay.clone();
    off.hashed = false;
    let off = off.recorded(&run_on(scaffold(), "wsda"));
    assert!(off.level_hash.is_some());
    assert!(matches!(
        check(&off, &other, None),
        Verdict::LevelChanged { .. }
    ));
}

/// A hashed replay of `keys` with a check after each action count in `at`. Every check holds the
/// run's real state, so a test can break exactly one of them.
fn with_checks(keys: &str, at: &[usize]) -> (Replay, Run) {
    let (mut replay, run) = recorded_on("scaffold", scaffold(), keys);
    replay.checks = at
        .iter()
        .map(|&n| Check {
            at: n,
            state: run.steps[n].state,
        })
        .collect();
    (replay, run)
}

fn headline_of(verdict: Verdict) -> String {
    match verdict {
        Verdict::Failed { headline, .. } => headline,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
fn action_zero_is_the_initial_state_never_a_range() {
    let (mut replay, run) = with_checks("wsda", &[0]);
    replay.checks[0].state ^= 1;
    let headline = headline_of(check(&replay, &run, None));
    assert!(
        headline.contains("(divergence in the initial state, before any action)"),
        "{headline}"
    );
    assert!(!headline.contains("1..0"), "{headline}");
}

#[test]
fn a_single_action_window_is_not_written_as_a_range() {
    let (mut replay, run) = with_checks("wsda", &[1, 2]);
    replay.checks[1].state ^= 1;
    let headline = headline_of(check(&replay, &run, None));
    assert!(headline.contains("(divergence in action 2)"), "{headline}");
    assert!(!headline.contains("2..2"), "{headline}");
}

#[test]
fn an_end_that_conflicts_with_its_own_last_check_is_said_directly() {
    // The last check stands after the last action and it matched, so only the end line is wrong.
    // No action follows it: a range would read "13..12".
    let keys = "wsdawsdawsda"; // 12 actions
    let (mut replay, run) = with_checks(keys, &[10, 12]);
    let mut end = replay.end.expect("an end line");
    end.state = end.state.map(|s| s ^ 1);
    replay.end = Some(end);
    let headline = headline_of(check(&replay, &run, None));
    assert!(
        headline.contains("the end line disagrees with its own check"),
        "{headline}"
    );
    assert!(headline.contains("`check 12`"), "{headline}");
    assert!(!headline.contains("13..12"), "{headline}");

    // A wrong end after earlier checks still names the window it lies in.
    let (mut replay, run) = with_checks(keys, &[10]);
    let mut end = replay.end.expect("an end line");
    end.tick = end.tick.map(|t| t + 1);
    replay.end = Some(end);
    let headline = headline_of(check(&replay, &run, None));
    assert!(
        headline.contains("(divergence in actions 11..12)"),
        "{headline}"
    );
}

#[test]
fn an_end_line_with_no_checks_names_the_whole_run() {
    let (mut replay, run) = with_checks("wsda", &[]);
    let mut end = replay.end.expect("an end line");
    end.state = end.state.map(|s| s ^ 1);
    replay.end = Some(end);
    let headline = headline_of(check(&replay, &run, None));
    assert!(
        headline.contains("(divergence in actions 1..4)"),
        "{headline}"
    );
}
