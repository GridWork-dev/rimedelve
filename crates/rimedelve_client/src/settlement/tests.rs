//! The settlement mode's tests.
//!
//! A surface tick runs 16 sim ticks on a 65 x 40 map, which is slow in a debug build, so each test
//! keeps its ticks few: the tests of a descent use [`SettlementSession::open`] (everything open at
//! tick 0), and the furnace burns out from two units of fuel, not from the 200 a campaign starts
//! with.

use super::*;
use crate::cli::{Args, run_headless};
use rimedelve_render::settlement_frame::{SETTLEMENT_PANEL_ROWS, SUMMARY_KEYS, summary_text};

fn run(script: &str) -> SettlementSession {
    let mut session = SettlementSession::new().expect("the session builds");
    play(&mut session, script);
    session
}

fn play(session: &mut SettlementSession, script: &str) {
    let tokens = parse_settlement_script(script).expect("the script parses");
    session.run(&tokens).expect("the script runs");
}

/// The frame of a window that holds the whole 65 x 40 map and the six panel rows.
fn full_frame(session: &SettlementSession) -> String {
    session.frame(80, 40 + SETTLEMENT_PANEL_ROWS).to_text()
}

/// The map's 40 rows, without the panel, so a count of a letter counts tiles and not words.
fn whole(session: &SettlementSession) -> String {
    full_frame(session)
        .lines()
        .take(40)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The six panel rows, without trailing spaces.
fn panel(session: &SettlementSession) -> Vec<String> {
    full_frame(session)
        .lines()
        .skip(40)
        .map(|l| l.trim_end().to_string())
        .collect()
}

fn count(text: &str, ch: char) -> usize {
    text.chars().filter(|c| *c == ch).count()
}

fn assert_settlement_snapshot(name: &str, dump: String) {
    let mut settings = insta::Settings::clone_current();
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| insta::assert_snapshot!(name, dump));
}

/// The dump of a session with no trailing spaces on any line, so a snapshot reads the same in
/// every editor.
fn dump_of(session: &SettlementSession, view: (u16, u16)) -> String {
    dump_text(session, view, false)
        .expect("dumps")
        .lines()
        .map(|l| format!("{}\n", l.trim_end_matches(' ')))
        .collect()
}

fn dump(script: &str, view: (u16, u16)) -> String {
    let out = run_headless(&Args {
        settlement: true,
        headless: true,
        dump: true,
        script: Some(script.into()),
        view: Some(view),
        ..Args::default()
    })
    .expect("runs");
    out.lines()
        .map(|l| format!("{}\n", l.trim_end_matches(' ')))
        .collect()
}

const ORDER: &str = "order:stoker,woodcutter,woodcutter,woodcutter,torchmaker,tender,stoker";

#[test]
fn settlement_script_parses() {
    let tokens = parse_settlement_script(&format!(
        "tick tick:5  ff:270\n{ORDER} buy:lantern descend:villagers descend:volunteers play:du. return"
    ))
    .expect("parses");
    assert_eq!(
        tokens,
        vec![
            Token::Tick(1),
            Token::Tick(5),
            Token::FastForward(270),
            Token::Order([
                Job::Stoker,
                Job::Woodcutter,
                Job::Woodcutter,
                Job::Woodcutter,
                Job::Torchmaker,
                Job::Tender,
                Job::Stoker,
            ]),
            Token::BuyLantern,
            Token::Descend(PartyKind::Villagers),
            Token::Descend(PartyKind::Volunteers),
            Token::Play(vec![
                Command::Move(rimedelve_game::Compass::E),
                Command::Climb,
                Command::Wait
            ]),
            Token::Return,
        ]
    );
    assert_eq!(parse_settlement_script("").expect("empty"), vec![]);
    assert_eq!(parse_settlement_script("  \n ").expect("blank"), vec![]);
}

#[test]
fn a_token_outside_the_grammar_is_an_error_that_names_it() {
    for bad in [
        "tick:0",
        "tick:10001",
        "tick:-1",
        "tick:+1",
        "tick:",
        "tick:1:2",
        // A number the parser cannot hold is an error, not a wrapped or a clamped number.
        "tick:99999999999999999999",
        "ff:99999999999",
        "ff:99999999999999999999",
        "Tick",
        "ff",
        "ff:0",
        "ff:",
        "ff:x",
        "order:stoker",
        "order:stoker,woodcutter,woodcutter,woodcutter,torchmaker,tender",
        "order:a,b,c,d,e,f,g",
        "buy:sword",
        "buy",
        "descend:goblins",
        "descend",
        "play:",
        "play:x",
        "play:du!",
        "return:1",
        "wwdw",
    ] {
        let err = parse_settlement_script(&format!("tick {bad}")).expect_err(bad);
        assert_eq!(err.token, bad, "the error names the token");
        assert!(err.to_string().contains(bad), "{err}");
    }
    let long = format!("play:{}", "d".repeat(MAX_PLAY_KEYS + 1));
    assert!(parse_settlement_script(&long).is_err());
}

#[test]
fn the_settlement_flag_parses_and_refuses_the_flags_it_would_ignore() {
    let parse = |list: &[&str]| crate::cli::parse_args(list.iter().map(|s| (*s).to_string()));
    let a = parse(&[
        "--settlement",
        "--headless",
        "--dump",
        "--script",
        "tick:3",
        "--view",
        "80x46",
    ])
    .expect("parses");
    assert!(a.settlement && a.headless && a.dump);
    assert_eq!(a.script.as_deref(), Some("tick:3"));
    assert!(!parse(&[]).expect("parses").settlement);
    for (flag, value) in [
        ("--level", Some("proving")),
        ("--scene", None),
        ("--camera", Some("1,2")),
        ("--tier", Some("full")),
    ] {
        let mut list = vec!["--settlement", flag];
        list.extend(value);
        assert!(parse(&list).is_err(), "{flag} beside --settlement");
    }
    let window = parse(&[
        "--settlement",
        "--headless",
        "--dump",
        "--window",
        "960x576",
    ]);
    assert!(window.is_err(), "--window beside --settlement");
    let locale = parse(&["--settlement", "--headless", "--dump", "--locale", "xx"]);
    assert!(locale.is_err(), "--locale beside --settlement");
}

#[test]
fn headless_settlement_dump_prints_the_frame_then_state_and_hash() {
    let out = dump("tick:10", (80, 30));
    let lines: Vec<&str> = out.lines().collect();
    // 30 frame rows (the last six are the panel), then `state` and `hash`.
    assert_eq!(lines.len(), 30 + 2, "{out}");
    let hex16 = |line: &str, label: &str| {
        let hex = line.strip_prefix(label).expect(label);
        assert_eq!(hex.len(), 16, "{line}");
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
    };
    hex16(lines[30], "state ");
    hex16(lines[31], "hash ");
    for (row, start) in [
        (24, "fuel "),
        (25, "days left "),
        (26, "workers "),
        (27, "ring "),
        (28, "order "),
        (29, "no party below"),
    ] {
        assert!(lines[row].starts_with(start), "{}", lines[row]);
    }
    // Without --dump only the hash line is printed, as the descent's headless path does.
    let bare = run_headless(&Args {
        settlement: true,
        headless: true,
        script: Some("tick:10".into()),
        ..Args::default()
    })
    .expect("runs");
    assert_eq!(bare, format!("{}\n", lines[31]));
}

#[test]
fn a_dump_with_colour_adds_the_luma_plane_and_the_cells_line_before_state() {
    let out = run_headless(&Args {
        settlement: true,
        headless: true,
        dump: true,
        dump_colour: true,
        script: Some("tick:10".into()),
        view: Some((40, 20)),
        ..Args::default()
    })
    .expect("runs");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 20 + 1 + 20 + 1 + 2, "{out}");
    assert_eq!(lines[20], "luma");
    assert!(lines[41].starts_with("cells "), "{}", lines[41]);
    assert!(lines[42].starts_with("state "));
    assert!(lines[43].starts_with("hash "));
}

#[test]
fn the_same_script_gives_the_same_frame_and_hashes() {
    let (a, b) = (dump("tick:30", (80, 30)), dump("tick:30", (80, 30)));
    assert_eq!(a, b);
    assert_ne!(
        dump("tick:31", (80, 30)),
        a,
        "another script is another state"
    );
    assert_ne!(dump("", (80, 30)), a);
}

#[test]
fn a_script_that_cannot_run_is_an_error_not_a_frame() {
    let args = |script: &str| Args {
        settlement: true,
        headless: true,
        dump: true,
        script: Some(script.into()),
        ..Args::default()
    };
    // The first descent is shut until its tick.
    let err = run_headless(&args("descend:villagers")).expect_err("locked");
    assert!(err.contains("cannot descend"), "{err}");
    let err = run_headless(&args("return")).expect_err("nobody is down");
    assert!(err.contains("no party"), "{err}");
    let err = run_headless(&args("play:d")).expect_err("nobody is down");
    assert!(err.contains("no party"), "{err}");
    let err = run_headless(&args("nonsense")).expect_err("grammar");
    assert!(err.contains("nonsense"), "{err}");
}

#[test]
fn the_surface_waits_while_a_party_is_down() {
    let mut session = SettlementSession::open().expect("builds");
    play(&mut session, "descend:villagers");
    // A scripted tick is refused: the return itself runs the 27 hours a descent counts as.
    let err = session
        .run(&parse_settlement_script("tick").expect("parses"))
        .expect_err("the surface waits");
    assert!(err.contains("surface waits"), "{err}");
    // The feeder's tick is not an error: nothing runs.
    let tick = session.campaign().settlement.as_ref().expect("s").tick;
    assert_eq!(session.feed_tick(), Ok(false));
    assert_eq!(
        session.campaign().settlement.as_ref().expect("s").tick,
        tick
    );
    assert!(session.party_below());
    assert_eq!(session.campaign().pool.home, 4, "three villagers are down");
    let rows = panel(&session);
    assert_eq!(rows[5], "party below: villagers");
}

#[test]
fn the_frame_draws_the_ring_and_the_edge() {
    let start = run("");
    let grown = run("tick:100");
    let (start_text, grown_text) = (whole(&start), whole(&grown));
    // The furnace is the one `O`, the stairs and the sky are drawn, and so are walls and vents.
    for text in [&start_text, &grown_text] {
        assert_eq!(count(text, 'O'), 1, "one furnace");
        assert_eq!(count(text, '>'), 1, "one stair down");
        assert!(count(text, '#') > 100 && count(text, 'v') > 100);
        assert_eq!(count(text, '\''), 3 * 2, "the open sky: six tiles");
    }
    // At the start the ring is the furnace's own tile (`ring 0`); after 100 ticks it is a ring with
    // an edge row and a melted core, and the ring has reached the woodcutters' sites.
    let ring = |t: &str| count(t, ',') + count(t, ':') + count(t, '.');
    assert!(
        ring(&grown_text) > ring(&start_text) + 100,
        "the ring grows"
    );
    assert!(count(&grown_text, ':') > 20, "an edge row");
    assert!(count(&grown_text, '.') > 0, "a melted core");
    assert_eq!(
        count(&grown_text, 'W'),
        3,
        "every woodcutter works at full fuel"
    );
    assert_eq!(
        count(&start_text, 'W'),
        0,
        "none does before the ring arrives"
    );
    // The panel rows: fuel, days left, workers, ring N, order and the party.
    let rows = panel(&grown);
    assert_eq!(rows.len(), 6);
    assert!(
        rows[0].starts_with("fuel ") && rows[0].ends_with("furnace lit"),
        "{}",
        rows[0]
    );
    assert!(rows[1].starts_with("days left "), "{}", rows[1]);
    let radius = grown
        .campaign()
        .settlement
        .as_ref()
        .expect("settlement")
        .ring_radius();
    assert!(radius > 8, "the ring is wide: {radius}");
    assert!(
        rows[3].starts_with(&format!("ring {radius}  ")),
        "{}",
        rows[3]
    );
    // The snapshots hold the whole frame with the state and hash lines. They come last, so a broken
    // frame fails one of the checks above first, which say what is wrong.
    assert_settlement_snapshot("settlement_start", dump_of(&start, (80, 46)));
    assert_settlement_snapshot("settlement_grown_ring", dump_of(&grown, (80, 46)));
}

#[test]
fn the_frame_shows_dormant_sites_differently() {
    // A hearth that has burned out sits at the ember: the ring shrinks, the outer sites go dormant
    // and are drawn lower case, and nothing else on the map moves. The test grows the ring (100
    // ticks), sets the fuel to two units (the one shortcut), ticks until it is gone, and then runs
    // 125 more ticks, by which the ring is down to radius 8 and the woodcutters' sites are outside
    // it. The frame after the first 100 ticks is the contrast.
    let mut session = run("tick:100");
    let full = whole(&session);
    let set = session.campaign.settlement.as_mut().expect("settlement");
    set.set_fuel_milli(&session.rules, 2_000);
    let mut to_zero = 0;
    while session
        .campaign()
        .settlement
        .as_ref()
        .expect("settlement")
        .fuel_milli
        > 0
    {
        play(&mut session, "tick");
        to_zero += 1;
        assert!(to_zero < 100, "two units burn out within 100 ticks");
    }
    play(&mut session, "tick:125");
    let ember = whole(&session);
    let ring = |t: &str| count(t, ',') + count(t, ':') + count(t, '.');
    let set = session.campaign().settlement.as_ref().expect("settlement");
    assert_eq!(set.fuel_milli, 0);
    assert!(
        !set.dormant().is_empty(),
        "a site is dormant at the ember: ring {}",
        set.ring_radius()
    );
    assert!(
        set.ring_radius() < 9,
        "the ring is inside the woodcutters' sites"
    );
    assert_eq!(count(&ember, 'O'), 1, "the furnace is still there");
    assert_eq!(count(&full, 'W'), 3, "at full fuel every woodcutter works");
    assert_eq!(count(&full, 'w'), 0);
    assert_eq!(count(&ember, 'W'), 0, "no woodcutter works at the ember");
    assert_eq!(
        count(&ember, 'w'),
        3,
        "the woodcutters' sites are dormant: lower case"
    );
    assert!(ring(&ember) < ring(&full), "a smaller ring");
    let rows = panel(&session);
    assert!(rows[0].ends_with("furnace ember"), "{}", rows[0]);
    assert!(rows[2].contains("idle 3"), "{}", rows[2]);
    assert_settlement_snapshot("settlement_ember", dump_of(&session, (80, 46)));
}

#[test]
fn a_site_its_job_has_not_opened_is_the_ground_under_it() {
    // In a new campaign only the woodcutters' sites are open at the start, and dormant until the
    // ring reaches them, so they are drawn lower case. The campaign with everything open is the
    // contrast; it needs only 20 ticks here.
    let start = whole(&run(""));
    assert_eq!(count(&start, 'w'), 3);
    for letter in ['S', 'T', 'N', 's', 't', 'n', 'W'] {
        assert_eq!(count(&start, letter), 0, "{letter} is not shown at tick 0");
    }
    let mut session = SettlementSession::open().expect("builds");
    play(&mut session, "tick:20");
    let open = whole(&session);
    assert_eq!(count(&open, 'S'), 2, "{open}");
    assert_eq!(count(&open, 'T'), 1);
    assert_eq!(count(&open, 'N'), 1);
    // The days left follow the fuel and the stokers at work (each cuts the burn by 8 percent).
    let set = session.campaign().settlement.as_ref().expect("settlement");
    let stokers = u64::from(set.working(Job::Stoker));
    assert_eq!(stokers, 2);
    let burn_a_day = 250 * (100 - 8 * stokers) / 100 * 10 * 24;
    assert_eq!(
        u64::from(session.days_left()),
        u64::from(set.fuel_milli) / burn_a_day
    );
    // With no stoker at work, 200 units at 2.5 a surface hour are 3 whole days.
    assert_eq!(run("").days_left(), 200_000 / (250 * 10 * 24));
}

#[test]
fn a_fast_forward_is_the_same_state_as_the_same_single_ticks() {
    let mut single = SettlementSession::open().expect("builds");
    let mut fast = SettlementSession::open().expect("builds");
    play(&mut single, "tick:40");
    play(&mut fast, "ff:40");
    assert_eq!(single.state_hex(), fast.state_hex());
    assert_eq!(single.hash_hex(), fast.hash_hex());
    assert_eq!(whole(&single), whole(&fast));
}

#[test]
fn a_descent_and_its_return_show_the_summary() {
    let mut session = SettlementSession::open().expect("builds");
    let before = session.state_hex();
    // The fixture ruin's start is one step from the entrance: east, then climb out.
    play(&mut session, "descend:villagers play:du return");
    assert_eq!(session.campaign().pool.home, 7, "the party is home");
    assert_ne!(session.state_hex(), before);
    let text = whole(&session);
    assert!(text.contains("return summary"), "{text}");
    assert!(text.contains("away 27 hours, 27 run"), "{text}");
    assert!(text.contains("stock "), "{text}");
    // Every line the game built for this return renders as English, never as its key.
    let summary = session.summary.clone().expect("a summary");
    for line in &summary.lines {
        let english = summary_text(line);
        assert!(
            !english.starts_with("summary."),
            "{} shows raw: {english}",
            line.key
        );
        assert!(
            SUMMARY_KEYS.contains(&line.key),
            "{} is not in the table",
            line.key
        );
    }
    assert!(summary.lines.len() >= 9);
    // The summary stays until the next command.
    play(&mut session, "tick");
    assert!(!whole(&session).contains("return summary"));
}

#[test]
fn a_frozen_party_shows_its_running_cost() {
    // The party row counts the workers who are still frozen and the descents since.
    let mut session = run("");
    assert_eq!(panel(&session)[5], "no party below");
    session.campaign.pool.home -= 3;
    session.campaign.pool.frozen = 3;
    let rows = panel(&session);
    assert_eq!(rows[5], "no party below  frozen 3 workers for 0 descents");
    assert!(rows[2].starts_with("workers 4/7 home"), "{}", rows[2]);
}

#[test]
fn a_party_that_froze_on_a_descent_leaves_its_cost_on_the_surface() {
    // A villager party waits in the cold until it freezes, and the descent ends. Its three
    // villagers stay frozen: they are off the jobs, and the party row says so until a rescue brings
    // them home.
    let mut session = SettlementSession::open().expect("builds");
    let waits = format!("play:{}", ".".repeat(1_500));
    play(&mut session, &format!("descend:villagers {waits} return"));
    let pool = session.campaign().pool;
    assert_eq!(
        (pool.home, pool.out, pool.frozen),
        (4, 0, 3),
        "the party froze"
    );
    let rows = panel(&session);
    assert_eq!(rows[5], "no party below  frozen 3 workers for 0 descents");
    assert!(rows[2].starts_with("workers 4/7 home"), "{}", rows[2]);
}

#[test]
fn the_feeder_sends_one_tick_per_interval_and_none_when_paused() {
    let mut feeder = Feeder::new(800);
    // The first reading only starts the count.
    assert_eq!(feeder.poll(1_000, false), 0);
    assert_eq!(feeder.poll(1_799, false), 0, "not a full interval yet");
    assert_eq!(feeder.poll(1_800, false), 1, "one tick on the interval");
    assert_eq!(feeder.poll(1_800, false), 0, "and not twice");
    assert_eq!(feeder.poll(2_599, false), 0);
    assert_eq!(feeder.poll(2_600, false), 1);
    // Two intervals between readings owe two ticks, and the 100 ms over is kept.
    assert_eq!(feeder.poll(4_300, false), 2);
    assert_eq!(feeder.poll(4_999, false), 0);
    assert_eq!(
        feeder.poll(5_000, false),
        1,
        "the 100 ms kept make the interval"
    );
    // Paused: nothing is owed, and the time that passed paused is not owed afterwards.
    assert_eq!(feeder.poll(6_000, true), 0);
    assert_eq!(feeder.poll(9_000, true), 0);
    assert_eq!(feeder.poll(9_799, false), 0, "the pause's time is gone");
    assert_eq!(feeder.poll(9_800, false), 1);
}

#[test]
fn a_pause_forgets_the_count_so_the_hidden_time_is_not_owed() {
    // A tab is hidden, the browser stops its animation frames, and it shows again an hour later:
    // the page calls `pause` on hide and on show, so that reading owes nothing.
    let mut feeder = Feeder::new(800);
    assert_eq!(feeder.poll(1_000, false), 0);
    assert_eq!(feeder.poll(1_800, false), 1);
    feeder.pause();
    assert_eq!(
        feeder.poll(3_601_800, false),
        0,
        "the first reading after a pause owes nothing"
    );
    assert_eq!(feeder.poll(3_602_599, false), 0);
    assert_eq!(
        feeder.poll(3_602_600, false),
        1,
        "and the count runs from it"
    );
    // Without the pause the same gap owes the most that a stall can, four ticks.
    let mut unpaused = Feeder::new(800);
    assert_eq!(unpaused.poll(1_000, false), 0);
    assert_eq!(unpaused.poll(3_601_800, false), Feeder::MAX_CATCH_UP);
    // A pause before any reading changes nothing, and `wait_ms` waits one interval after it.
    let mut fresh = Feeder::new(800);
    fresh.pause();
    assert_eq!(fresh.wait_ms(10), 800);
    assert_eq!(fresh.poll(10, false), 0);
}

#[test]
fn the_wait_never_overflows_at_the_end_of_the_clock() {
    let mut feeder = Feeder::new(800);
    assert_eq!(feeder.poll(u64::MAX - 10, false), 0);
    assert_eq!(
        feeder.wait_ms(u64::MAX),
        0,
        "saturates instead of wrapping or panicking"
    );
    assert_eq!(
        feeder.wait_ms(0),
        u64::MAX,
        "a far deadline is a far wait, not a wrapped one"
    );
}

#[test]
fn the_return_summary_stops_the_feeder_until_a_key_dismisses_it() {
    // No tick runs while the summary is on the screen.
    let mut session = SettlementSession::open().expect("builds");
    play(&mut session, "descend:villagers play:du return");
    assert!(session.summary_showing());
    let tick = |s: &SettlementSession| s.campaign().settlement.as_ref().expect("s").tick;
    let at = tick(&session);
    for _ in 0..5 {
        assert_eq!(
            session.feed_tick(),
            Ok(false),
            "no tick while the summary shows"
        );
    }
    assert_eq!(tick(&session), at);
    assert!(
        whole(&session).contains("return summary"),
        "and it stays up"
    );
    assert!(session.dismiss_summary(), "a key dismisses it");
    assert!(
        !session.dismiss_summary(),
        "and there is nothing to dismiss twice"
    );
    assert!(!session.summary_showing());
    assert_eq!(session.feed_tick(), Ok(true));
    assert_eq!(tick(&session), at + 1);
    assert!(!whole(&session).contains("return summary"));
}

#[test]
fn a_second_descent_while_a_party_is_down_is_an_error_and_keeps_the_first() {
    let mut session = SettlementSession::open().expect("builds");
    play(&mut session, "descend:villagers");
    let state = session.state_hex();
    let again = parse_settlement_script("descend:volunteers").expect("parses");
    let err = session.run(&again).expect_err("a party is already down");
    assert!(err.contains("cannot descend"), "{err}");
    assert_eq!(session.state_hex(), state, "nothing changed");
    assert!(session.party_below(), "the first party is still down");
    play(&mut session, "play:du return");
    assert_eq!(session.campaign().pool.home, 7);
}

#[test]
fn no_settlement_is_a_hash_error_and_never_a_hash_of_nothing() {
    let mut session = SettlementSession::open().expect("builds");
    assert!(session.hash_hex().is_ok());
    session.campaign.settlement = None;
    let err = session.hash_hex().expect_err("no settlement");
    assert!(err.contains("no settlement"), "{err}");
}

#[test]
fn a_long_stall_owes_at_most_a_few_ticks_and_never_runs_backwards() {
    let mut feeder = Feeder::new(800);
    assert_eq!(feeder.poll(0, false), 0);
    // An hour of stall (a throttled tab) is not an hour of fuel.
    assert_eq!(feeder.poll(3_600_000, false), Feeder::MAX_CATCH_UP);
    assert_eq!(
        feeder.poll(3_600_100, false),
        0,
        "the stall is dropped, not owed"
    );
    assert_eq!(feeder.poll(3_600_800, false), 1);
    // A clock that goes back starts the count again and owes nothing.
    assert_eq!(feeder.poll(100, false), 0);
    assert_eq!(feeder.poll(899, false), 0);
    assert_eq!(feeder.poll(900, false), 1);
    // A zero interval is read as one millisecond, so it can neither divide by zero nor loop.
    let mut fast = Feeder::new(0);
    assert_eq!(fast.poll(0, false), 0);
    assert_eq!(fast.poll(2, false), 2);
    assert_eq!(feeder.wait_ms(900), 800);
    assert_eq!(
        Feeder::new(800).wait_ms(5),
        800,
        "an unstarted count waits one interval"
    );
}

#[test]
fn the_feeder_runs_the_session_a_tick_at_a_time() {
    let mut session = SettlementSession::open().expect("builds");
    let tick = |s: &SettlementSession| s.campaign().settlement.as_ref().expect("s").tick;
    assert_eq!(session.feed_tick(), Ok(true));
    assert_eq!(tick(&session), 1);
    // The rules' interval is the one the window and the page feed at.
    assert_eq!(session.real_ms_per_tick(), 800);
}

#[test]
fn the_frame_is_whole_at_every_size_and_never_panics() {
    let session = run("tick:5");
    for (cols, rows) in [
        (0, 0),
        (1, 1),
        (80, 5),
        (80, 6),
        (80, 7),
        (1, 50),
        (200, 100),
        (65, 46),
    ] {
        let frame = session.frame(cols, rows);
        assert_eq!((frame.cols, frame.rows), (cols, rows));
        assert_eq!(frame.cells.len(), usize::from(cols) * usize::from(rows));
    }
    // The furnace stays in view where the map is bigger than the window.
    assert_eq!(count(&session.frame(30, 12).to_text(), 'O'), 1);
}
