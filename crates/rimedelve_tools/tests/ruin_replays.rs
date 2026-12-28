//! The format 2 replays of `tests/replays/ruin/`: every committed file passes against its trace,
//! the six on the small ruin `rescuex` show what they are named for, a broken one names its descent
//! and action, and the tool records, re-records and prints them.
//!
//! They live in a folder of their own, because the tests that read `tests/replays/` itself take
//! every replay in it for a format 1 descent of one level.

use rimedelve_game::Outcome;
use rimedelve_tools::replay::campaign::{
    CampaignReplay, CampaignRun, check, parse_trace, play_replay, trace_text,
};
use rimedelve_tools::replay::{Verdict, trace_path};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

type TestResult = Result<(), Box<dyn Error>>;

fn root() -> PathBuf {
    rimedelve_tools::default_root()
}

fn committed() -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root().join("tests/replays/ruin"))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "replay"))
        .collect();
    files.sort();
    Ok(files)
}

fn tool(args: &[&str], bless: bool) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rimedelve_tools"));
    cmd.args(args).env_remove("RIMEDELVE_BLESS");
    if bless {
        cmd.env("RIMEDELVE_BLESS", "1");
    }
    let out = cmd.output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

fn path_str(p: &Path) -> Result<&str, Box<dyn Error>> {
    p.to_str().ok_or_else(|| "path is not utf-8".into())
}

fn scratch(test: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!(
        "rimedelve_tools_ruin_replays_{}_{test}",
        std::process::id()
    ));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn played(name: &str) -> Result<(CampaignReplay, CampaignRun), Box<dyn Error>> {
    let file = root().join(format!("tests/replays/ruin/{name}.replay"));
    let replay = CampaignReplay::parse(&std::fs::read_to_string(file)?)?;
    let run = play_replay(&replay, &root())?;
    Ok((replay, run))
}

fn outcomes(run: &CampaignRun) -> Vec<Outcome> {
    run.descents.iter().map(|d| d.outcome).collect()
}

#[test]
fn every_committed_ruin_replay_passes_against_its_trace() -> TestResult {
    let files = committed()?;
    assert!(files.len() >= 6, "at least six ruin replays are committed");
    for file in files {
        let replay = CampaignReplay::parse(&std::fs::read_to_string(&file)?)?;
        let run = play_replay(&replay, &root())?;
        let trace_file = std::fs::read_to_string(trace_path(&file))?;
        let traces = parse_trace(&trace_file)?;
        let verdict = check(&replay, &run, Some(&traces));
        // The committed files are exactly what the tool writes now: every check line, every end
        // line, every descent header and every campaign hash of the trace.
        assert_eq!(
            replay.recorded(&run).to_text(),
            std::fs::read_to_string(&file)?,
            "{}: the replay is not what `record` writes now",
            file.display()
        );
        assert_eq!(
            trace_text(&run),
            trace_file,
            "{}: the trace is not what `replay --trace` prints now",
            file.display()
        );
        assert!(
            matches!(verdict, Verdict::Pass { .. }),
            "{}: {verdict:?}",
            file.display()
        );
        // The tool says the same.
        let (code, out) = tool(&["replay", path_str(&file)?], false)?;
        assert_eq!(
            (code, out.starts_with("PASS replay ")),
            (Some(0), true),
            "{out}"
        );
    }
    Ok(())
}

#[test]
fn the_party_that_freezes_leaves_a_marker_and_takes_three_off_the_pool() -> TestResult {
    let (_, run) = played("001-rescuex-villagers-frozen")?;
    assert_eq!(outcomes(&run), vec![Outcome::Frozen]);
    let pool = run.campaign.pool;
    assert_eq!((pool.home, pool.out, pool.frozen), (4, 0, 3));
    let markers = &run.campaign.ruin.frozen;
    assert_eq!(markers.len(), 1);
    assert_eq!(
        (markers[0].pos.x, markers[0].pos.y, markers[0].pos.z),
        (10, 2, 0),
        "where it fell"
    );
    Ok(())
}

#[test]
fn volunteers_thaw_the_party_and_it_comes_home_on_the_climb() -> TestResult {
    let (_, run) = played("002-rescuex-volunteers-rescue")?;
    assert_eq!(outcomes(&run), vec![Outcome::Frozen, Outcome::Extracted]);
    assert_eq!(run.descents[1].report.recovered, 3);
    let pool = run.campaign.pool;
    assert_eq!((pool.home, pool.out, pool.frozen), (7, 0, 0));
    assert!(run.campaign.ruin.frozen.is_empty());
    // Thawing costs one quarter of the torch budget (30 of 120).
    let torch = |n: usize| run.descents[1].steps[n].summary.clone();
    assert!(torch(8).contains("torch=112"), "{}", torch(8));
    assert!(torch(9).contains("torch=82"), "{}", torch(9));
    Ok(())
}

#[test]
fn rescuers_who_freeze_cancel_the_thaw_and_a_third_party_finishes_it() -> TestResult {
    let (_, run) = played("003-rescuex-second-failure")?;
    assert_eq!(
        outcomes(&run),
        vec![Outcome::Frozen, Outcome::Frozen, Outcome::Extracted]
    );
    // After the second failure the original party is frozen again where it was, and the
    // rescuers (volunteers) left a marker that the next descent cleared.
    assert_eq!(run.descents[1].report.recovered, 0);
    assert!(run.descents[1].report.fell_at.is_some());
    assert_eq!(
        run.descents[2].report.recovered, 3,
        "the third descent brought them home"
    );
    let pool = run.campaign.pool;
    assert_eq!((pool.home, pool.out, pool.frozen), (7, 0, 0));
    assert!(
        run.campaign.ruin.frozen.is_empty(),
        "the volunteer marker is gone too"
    );
    Ok(())
}

#[test]
fn a_skip_costs_nothing_across_five_descents() -> TestResult {
    let (_, run) = played("004-rescuex-skip-five-descents")?;
    assert_eq!(
        outcomes(&run),
        vec![
            Outcome::Frozen,
            Outcome::Extracted,
            Outcome::Extracted,
            Outcome::Extracted,
            Outcome::Extracted
        ]
    );
    let pool = run.campaign.pool;
    assert_eq!(
        (pool.home, pool.out, pool.frozen),
        (4, 0, 3),
        "no pool change"
    );
    assert_eq!(run.campaign.ruin.frozen.len(), 1, "the marker waits");
    // The panel's running cost: three workers frozen, for the four descents since.
    let cost = run.campaign.running_cost();
    assert_eq!((cost.workers_frozen, cost.descents), (3, 4));
    Ok(())
}

#[test]
fn a_melted_door_stays_melted_in_the_next_descent() -> TestResult {
    let (_, run) = played("005-rescuex-door-melted-for-good")?;
    assert_eq!(outcomes(&run), vec![Outcome::Extracted, Outcome::Extracted]);
    assert_eq!(run.descents[0].report.melted.len(), 1);
    assert!(
        run.descents[1].report.melted.is_empty(),
        "nothing new to melt"
    );
    assert_eq!(run.campaign.ruin.melted.len(), 1);
    // The second party stood in the doorway at (20, 4): the door was open for it from step 0.
    assert!(
        run.descents[1]
            .steps
            .iter()
            .any(|s| s.summary.contains("pos=20,4,0")),
        "the doorway was entered"
    );
    Ok(())
}

#[test]
fn a_climb_after_a_stair_trip_ends_the_descent_on_floor_1() -> TestResult {
    let (_, run) = played("006-rescuex-climb-after-a-stair-trip")?;
    assert_eq!(outcomes(&run), vec![Outcome::Extracted]);
    let steps = &run.descents[0].steps;
    assert!(
        steps.iter().any(|s| s.summary.contains("pos=7,4,2")),
        "it was on floor 2"
    );
    let last = steps.last().ok_or("a last step")?;
    assert!(last.summary.contains("pos=3,2,0"), "{}", last.summary);
    Ok(())
}

#[test]
fn a_broken_ruin_replay_names_its_descent_and_its_action() -> TestResult {
    let dir = scratch("broken")?;
    let text = std::fs::read_to_string(
        root().join("tests/replays/ruin/002-rescuex-volunteers-rescue.replay"),
    )?;
    // The thaw becomes a step west in the second descent: `f` to `a` in its first keys line.
    let broken = text.replacen("keys ddddddddfa\n", "keys ddddddddaa\n", 1);
    assert_ne!(broken, text);
    let file = dir.join("002.replay");
    std::fs::write(&file, broken)?;
    std::fs::copy(
        root().join("tests/replays/ruin/002-rescuex-volunteers-rescue.trace"),
        dir.join("002.trace"),
    )?;
    let (code, out) = tool(&["replay", path_str(&file)?], false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.starts_with("ERROR replay 002: descent 2: first divergence at action 9"),
        "{out}"
    );
    Ok(())
}

#[test]
fn a_trace_with_another_campaign_hash_or_header_fails_the_tool() -> TestResult {
    let dir = scratch("trace_meta")?;
    let replay = root().join("tests/replays/ruin/002-rescuex-volunteers-rescue.replay");
    let trace = std::fs::read_to_string(trace_path(&replay))?;
    std::fs::copy(&replay, dir.join("002.replay"))?;
    // Change the last digit of the hash on the first `campaign` line.
    let line = trace
        .lines()
        .find(|l| l.starts_with("campaign 0x"))
        .ok_or("a campaign line")?;
    let last = line.chars().last().ok_or("a digit")?;
    let other = if last == '0' { '1' } else { '0' };
    let changed = format!("{}{other}", &line[..line.len() - 1]);
    for (what, bad, needle) in [
        (
            "the campaign hash",
            trace.replacen(line, &changed, 1),
            "the trace says the campaign",
        ),
        (
            "the header's party",
            trace.replacen("descent 1 party=villagers", "descent 1 party=volunteers", 1),
            "the trace's header says",
        ),
    ] {
        assert_ne!(bad, trace, "{what}");
        std::fs::write(dir.join("002.trace"), bad)?;
        let (code, out) = tool(&["replay", path_str(&dir.join("002.replay"))?], false)?;
        assert_eq!(code, Some(1), "{what}: {out}");
        assert!(out.contains(needle), "{what}: {out}");
    }
    Ok(())
}

#[test]
fn a_changed_ruin_is_reported_apart_from_a_changed_behaviour() -> TestResult {
    let dir = scratch("level")?;
    let text = std::fs::read_to_string(
        root().join("tests/replays/ruin/001-rescuex-villagers-frozen.replay"),
    )?;
    let file = dir.join("001.replay");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    for line in &mut lines {
        if let Some(rest) = line.strip_prefix("ruin-hash 0x") {
            *line = format!("ruin-hash 0x{}0", &rest[..rest.len() - 1]);
        }
    }
    std::fs::write(&file, lines.join("\n") + "\n")?;
    let (code, out) = tool(&["replay", path_str(&file)?], false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.starts_with("LEVEL-CHANGED replay 001: the ruin rescuex changed"),
        "{out}"
    );
    Ok(())
}

#[test]
fn record_writes_a_replay_and_its_trace_and_rerecord_needs_the_bless_variable() -> TestResult {
    let dir = scratch("record")?;
    let file = dir.join("r.replay");
    let args = [
        "record",
        "--ruin",
        "rescuex",
        "--descent",
        "volunteers:ccddddaqqaau",
        "--descent",
        "volunteers:du:torch=150,spots=none",
        "--out",
        path_str(&file)?,
    ];
    let (code, out) = tool(&args, false)?;
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("2 descents (Extracted, Extracted)"), "{out}");
    let text = std::fs::read_to_string(&file)?;
    assert!(
        text.contains("descent party=volunteers options=torch=150,spots=none"),
        "{text}"
    );
    assert!(trace_path(&file).exists());
    assert_eq!(tool(&["replay", path_str(&file)?], false)?.0, Some(0));
    // Recording over the file needs `RIMEDELVE_BLESS=1`; without it nothing is written.
    let (code, out) = tool(&args, false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("overwriting needs RIMEDELVE_BLESS=1"), "{out}");
    // So does a re-record, which always exits non-zero. The file passes again after it.
    let (code, out) = tool(&["replay", "--rerecord", path_str(&file)?], false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("needs RIMEDELVE_BLESS=1"), "{out}");
    let (code, out) = tool(&["replay", "--rerecord", path_str(&file)?], true)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("re-recorded replay r: 2 descents"), "{out}");
    assert_eq!(tool(&["replay", path_str(&file)?], false)?.0, Some(0));
    // `--print` and `--trace` change nothing and print what the game does now.
    let (code, printed) = tool(&["replay", "--print", path_str(&file)?], false)?;
    assert_eq!((code, printed), (Some(0), text));
    let (code, trace) = tool(&["replay", "--trace", path_str(&file)?], false)?;
    assert_eq!(code, Some(0));
    assert_eq!(trace, std::fs::read_to_string(trace_path(&file))?);
    Ok(())
}

#[test]
fn record_refuses_what_it_cannot_play() -> TestResult {
    let dir = scratch("refuse")?;
    let out = path_str(&dir.join("x.replay"))?.to_string();
    for args in [
        // A descent that cannot begin: a second villager party while four are home.
        vec![
            "record",
            "--ruin",
            "rescuex",
            "--descent",
            "villagers:dddddddd.................................................................................................................................",
            "--descent",
            "villagers:du",
            "--out",
            &out,
        ],
        // A bad party, bad options, bad keys.
        vec![
            "record",
            "--ruin",
            "rescuex",
            "--descent",
            "ghosts:du",
            "--out",
            &out,
        ],
        vec![
            "record",
            "--ruin",
            "rescuex",
            "--descent",
            "volunteers:du:speed=3",
            "--out",
            &out,
        ],
        vec![
            "record",
            "--ruin",
            "rescuex",
            "--descent",
            "volunteers:xx",
            "--out",
            &out,
        ],
    ] {
        let (code, text) = tool(&args, false)?;
        assert_eq!(code, Some(1), "{args:?}: {text}");
        assert!(text.starts_with("ERROR record: "), "{text}");
    }
    assert!(!dir.join("x.replay").exists(), "nothing was written");
    // Bad usage: no descent, a level and a ruin together, a level and a descent together.
    assert_eq!(
        tool(&["record", "--ruin", "rescuex", "--out", &out], false)?.0,
        Some(2)
    );
    assert_eq!(
        tool(
            &[
                "record",
                "--ruin",
                "rescuex",
                "--level",
                "scaffold",
                "--descent",
                "villagers:du",
                "--out",
                &out
            ],
            false
        )?
        .0,
        Some(2)
    );
    assert_eq!(
        tool(
            &[
                "record",
                "--level",
                "scaffold",
                "--keys",
                "ww",
                "--descent",
                "villagers:du",
                "--out",
                &out
            ],
            false
        )?
        .0,
        Some(2)
    );
    Ok(())
}
