//! The settlement replays of `tests/replays/settlement/`: every committed file passes against its
//! trace, each shows what it is named for (the tests look at the campaign while it is played, not
//! at the file), a broken one names its descent and surface step, and the tool records and prints
//! them.
//!
//! One test per file, so that they can run side by side: a return home runs 270 surface ticks on
//! the real simulation, which is slow in a debug build.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

use rimedelve_game::{Campaign, Job, Pool, Unlock};
use rimedelve_tools::replay::campaign::{
    CampaignReplay, Observed, check, parse_trace, play_replay, play_replay_observed, trace_text,
};
use rimedelve_tools::replay::{Verdict, trace_path};

type TestResult = Result<(), Box<dyn Error>>;

fn root() -> PathBuf {
    rimedelve_tools::default_root()
}

fn file(name: &str) -> PathBuf {
    root().join(format!("tests/replays/settlement/{name}.replay"))
}

fn tool(args: &[&str]) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let out = Command::new(env!("CARGO_BIN_EXE_rimedelve_tools"))
        .args(args)
        .env_remove("RIMEDELVE_BLESS")
        .output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

fn path_str(p: &Path) -> Result<&str, Box<dyn Error>> {
    p.to_str().ok_or_else(|| "path is not utf-8".into())
}

/// What the settlement was at one moment.
#[derive(Debug, Clone)]
struct View {
    label: String,
    tick: u64,
    fuel_milli: u32,
    dormant: usize,
    staffed: usize,
    unlocked: [bool; 5],
    lantern: bool,
    relics: u32,
    order: [Job; 7],
    pool: Pool,
    /// Set after a return: whether the fuel ran out while the party was away and its haul lit the
    /// furnace again, whether the fuel ran out at all, and the villagers a rescue brought home.
    home: Option<(bool, bool, u16)>,
}

fn view(label: String, c: &Campaign, home: Option<(bool, bool, u16)>) -> Option<View> {
    let s = c.settlement.as_ref()?;
    Some(View {
        label,
        tick: s.tick,
        fuel_milli: s.fuel_milli,
        dormant: s.dormant().len(),
        staffed: s.staffed_count(),
        unlocked: [
            s.unlocked(Unlock::Stoker),
            s.unlocked(Unlock::Torchmaker),
            s.unlocked(Unlock::PartyPanel),
            s.unlocked(Unlock::FirstDescent),
            s.unlocked(Unlock::Tender),
        ],
        lantern: s.lantern,
        relics: s.relics,
        order: s.order,
        pool: c.pool,
        home,
    })
}

/// Plays a committed replay, checks it passes against its trace, and returns every moment the
/// observer was told.
fn play(name: &str) -> Result<(CampaignReplay, Vec<View>), Box<dyn Error>> {
    let path = file(name);
    let replay = CampaignReplay::parse(&std::fs::read_to_string(&path)?)?;
    let mut views = Vec::new();
    let run = play_replay_observed(&replay, &root(), &mut |seen, campaign| {
        let moment = match seen {
            Observed::Step {
                descent,
                index,
                cmd,
            } => view(
                format!("before descent {descent}, step {} ({cmd:?})", index + 1),
                campaign,
                None,
            ),
            Observed::Home { descent, returned } => view(
                format!("descent {descent} home"),
                campaign,
                Some((
                    returned.summary.revived_by_haul,
                    returned.summary.stopped_at_zero,
                    returned.report.recovered,
                )),
            ),
        };
        views.extend(moment);
    })?;
    let traces = parse_trace(&std::fs::read_to_string(trace_path(&path))?)?;
    match check(&replay, &run, Some(traces.as_slice())) {
        Verdict::Pass { .. } => {}
        other => return Err(format!("{name}: {other:?}").into()),
    }
    Ok((replay, views))
}

fn at<'a>(views: &'a [View], label: &str) -> Result<&'a View, Box<dyn Error>> {
    views
        .iter()
        .find(|v| v.label.starts_with(label))
        .ok_or_else(|| format!("no moment `{label}` in {views:#?}").into())
}

#[test]
fn the_six_settlement_replays_are_committed_with_their_traces() -> TestResult {
    let mut names: Vec<String> = std::fs::read_dir(root().join("tests/replays/settlement"))?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".replay"))
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "001-first-ten-minutes.replay",
            "002-fast-forward-stops-at-zero.replay",
            "003-zero-fuel-cycle.replay",
            "004-lantern-bought.replay",
            "005-reorder.replay",
            "006-rescue-with-settlement.replay",
        ]
    );
    for n in &names {
        let text = std::fs::read_to_string(root().join("tests/replays/settlement").join(n))?;
        assert!(text.contains("surface-hash 0x"), "{n} pins the map");
        assert!(text.contains("campaign state=0x"), "{n} pins its end");
        assert!(trace_path(&root().join("tests/replays/settlement").join(n)).exists());
    }
    Ok(())
}

/// The first ten minutes, to the first descent and back: each unlock arrives at its tick of the
/// schedule, the first descent opens last, and the tender opens on the first return.
#[test]
fn replay_001_the_first_ten_minutes() -> TestResult {
    let (replay, views) = play("001-first-ten-minutes")?;
    assert_eq!(
        replay.surface.as_ref().map(|s| s.start.name()),
        Some("first")
    );
    // [stoker, torchmaker, party panel, first descent, tender] after each tick batch.
    let want = [
        (
            "before descent 1, step 1",
            188,
            [true, false, false, false, false],
        ),
        (
            "before descent 1, step 2",
            300,
            [true, true, false, false, false],
        ),
        (
            "before descent 1, step 3",
            412,
            [true, true, true, false, false],
        ),
        (
            "before descent 1, step 4",
            450,
            [true, true, true, true, false],
        ),
    ];
    for (label, tick, unlocked) in want {
        let v = at(&views, label)?;
        assert_eq!((v.tick, v.unlocked), (tick, unlocked), "{label}");
    }
    let home = at(&views, "descent 1 home")?;
    assert!(home.unlocked[4], "the first return opens the tender");
    assert_eq!(home.pool, Pool::new(7));
    assert_eq!(home.tick, 450 + 270, "the away burn is 27 surface hours");
    Ok(())
}

/// A fast-forward stops when the fuel is gone: the first ends before its 4 000 ticks with the
/// furnace out, the second runs no tick, and a descent is still allowed.
#[test]
fn replay_002_a_fast_forward_stops_at_zero() -> TestResult {
    let (_, views) = play("002-fast-forward-stops-at-zero")?;
    let first = at(&views, "before descent 1, step 1")?;
    assert_eq!(first.fuel_milli, 0);
    assert!(first.tick < 4000, "it stopped at {}", first.tick);
    let again = at(&views, "before descent 1, step 2")?;
    assert_eq!(
        again.tick, first.tick,
        "a fast-forward from zero fuel runs no tick"
    );
    let home = at(&views, "descent 1 home")?;
    let (_, stopped, _) = home.home.ok_or("a return")?;
    assert!(stopped, "with the furnace out, the hours away burn nothing");
    Ok(())
}

/// Out of fuel and back: the fuel runs out, the warm ring shrinks and sites go dormant, a descent
/// brings fuel home that lights the furnace again, and the sites wake as the ring reaches them.
#[test]
fn replay_003_a_zero_fuel_cycle() -> TestResult {
    let (_, views) = play("003-zero-fuel-cycle")?;
    let dead = at(&views, "before descent 1, step 2")?;
    assert_eq!(dead.fuel_milli, 0);
    assert!(dead.dormant > 0, "the ring shrank and sites are dormant");
    let home = at(&views, "descent 1 home")?;
    let (revived, _, _) = home.home.ok_or("a return")?;
    assert!(revived, "the haul lit the furnace again");
    assert!(home.fuel_milli > 0);
    let woke = at(&views, "before descent 2, step 1")?;
    assert!(
        woke.dormant < dead.dormant || woke.dormant == 0,
        "sites wake as the ring reaches them: {} dormant, then {}",
        dead.dormant,
        woke.dormant
    );
    Ok(())
}

/// The lantern bought: the relic is spent and the lantern is owned from then on.
#[test]
fn replay_004_the_lantern_bought() -> TestResult {
    let (_, views) = play("004-lantern-bought")?;
    let before = at(&views, "descent 1 home")?;
    assert!(!before.lantern && before.relics == 1);
    let bought = at(&views, "before descent 2, step 1")?;
    assert!(bought.lantern, "the lantern is bought");
    assert_eq!(bought.relics, 0, "and the relic is spent");
    Ok(())
}

/// A reorder: the order the replay sets is the order the settlement holds, each time.
#[test]
fn replay_005_a_reorder() -> TestResult {
    let (_, views) = play("005-reorder")?;
    use Job::{Stoker, Tender, Torchmaker, Woodcutter as W};
    let first = at(&views, "before descent 1, step 1")?;
    assert_eq!(first.order, [W, W, W, Stoker, Stoker, Torchmaker, Tender]);
    let second = at(&views, "before descent 2, step 1")?;
    assert_eq!(second.order, [Tender, Torchmaker, Stoker, Stoker, W, W, W]);
    assert_eq!(second.staffed, 7);
    Ok(())
}

/// A rescue with the settlement attached: the frozen party takes three workers off the sites
/// until the volunteers bring them home, and the pool and the staffing move once each way.
#[test]
fn replay_006_a_rescue_with_the_settlement_attached() -> TestResult {
    let (_, views) = play("006-rescue-with-settlement")?;
    let frozen = at(&views, "descent 1 home")?;
    assert_eq!((frozen.pool.frozen, frozen.pool.home), (3, 4));
    assert_eq!(frozen.staffed, 4, "three workers are off the sites");
    let rescued = at(&views, "descent 2 home")?;
    assert_eq!(rescued.pool, Pool::new(7), "the three are home");
    assert_eq!(rescued.staffed, 7);
    let (_, _, recovered) = rescued.home.ok_or("a return")?;
    assert_eq!(recovered, 3);
    Ok(())
}

// ---- the tool ------------------------------------------------------------------------

#[test]
fn a_surface_step_that_changed_is_named_with_its_descent() -> TestResult {
    let name = "002-fast-forward-stops-at-zero";
    let text = std::fs::read_to_string(file(name))?;
    // Change the last digit of the hash on both `ff` lines. The failure names the first of them.
    let broken: Vec<String> = text
        .lines()
        .map(|l| {
            if l.starts_with("ff 4000 campaign=0x") && l.ends_with('0') {
                format!("{}1", &l[..l.len() - 1])
            } else if l.starts_with("ff 4000 campaign=0x") {
                format!("{}0", &l[..l.len() - 1])
            } else {
                l.to_string()
            }
        })
        .collect();
    let replay = CampaignReplay::parse(&broken.join("\n"))?;
    let run = play_replay(&replay, &root())?;
    match check(&replay, &run, None) {
        Verdict::Failed { headline, .. } => {
            assert!(
                headline.contains("descent 1: surface step 1 (ff 4000)"),
                "{headline}"
            );
        }
        other => return Err(format!("expected a failure, got {other:?}").into()),
    }
    Ok(())
}

#[test]
fn the_surface_header_must_be_whole_and_a_step_needs_it() {
    let head = "rimedelve-replay 2\nruin rescuex\nrules assets/data/rules.txt\n";
    for (text, needle) in [
        (
            format!("{head}tick 5\ndescent party=villagers options=default\nkeys u\n"),
            "surface",
        ),
        (
            format!(
                "{head}surface assets/levels/settlement.txt\ndescent party=villagers options=default\nkeys u\n"
            ),
            "surface-ids",
        ),
        (
            format!(
                "{head}surface a\nsurface-ids b\nsettlement soon\ndescent party=villagers options=default\n"
            ),
            "first or settled",
        ),
        (
            format!(
                "{head}surface a\nsurface-ids b\nsettlement first\ndescent party=villagers options=default\ntick 5\nkeys u\n"
            ),
            "descent",
        ),
        (
            format!(
                "{head}surface a\nsurface-ids b\nsettlement first\ntick 0\ndescent party=villagers options=default\n"
            ),
            "ticks above 0",
        ),
        (
            format!(
                "{head}surface a\nsurface-ids b\nsettlement first\norder stoker\ndescent party=villagers options=default\n"
            ),
            "seven jobs",
        ),
        (
            format!(
                "{head}surface a\nsurface-ids b\nsettlement first\nbuy sword\ndescent party=villagers options=default\n"
            ),
            "lantern",
        ),
    ] {
        let err = CampaignReplay::parse(&text).expect_err(needle);
        assert!(err.to_string().contains(needle), "{needle}: {err}");
    }
}

#[test]
fn the_tool_prints_and_traces_a_settlement_replay() -> TestResult {
    let path = file("002-fast-forward-stops-at-zero");
    let p = path_str(&path)?;
    let (code, text) = tool(&["replay", "--print", p])?;
    assert_eq!(code, Some(0));
    assert_eq!(
        text,
        std::fs::read_to_string(&path)?,
        "--print is the committed file"
    );
    let (code, trace) = tool(&["replay", "--trace", p])?;
    assert_eq!(code, Some(0));
    assert_eq!(trace, std::fs::read_to_string(trace_path(&path))?);
    assert!(
        trace_text(&play_replay(&CampaignReplay::parse(&text)?, &root())?)
            .starts_with("rimedelve-trace 2")
    );
    Ok(())
}

/// The tool records a settlement replay from the arguments, to a new file only, and the file it
/// writes is the committed one byte for byte. Replay 002 is the quick one: its furnace is out.
#[test]
fn the_tool_records_a_settlement_replay_and_never_over_a_file() -> TestResult {
    let committed = file("002-fast-forward-stops-at-zero");
    let text = std::fs::read_to_string(&committed)?;
    let keys = text
        .lines()
        .find_map(|l| l.strip_prefix("keys "))
        .ok_or("keys")?
        .to_string();
    let dir =
        std::env::temp_dir().join(format!("rimedelve_tools_settlement_{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    let out = dir.join("002.replay");
    let o = path_str(&out)?;
    let descent = format!("volunteers:{keys}");
    let args = [
        "record",
        "--ruin",
        "rescuex",
        "--rules",
        "tests/replays/settlement/rules-fixture.txt",
        "--surface",
        "assets/levels/settlement.txt",
        "--surface-ids",
        "assets/levels/settlement-ids.txt",
        "--settlement",
        "settled",
        "--step",
        "ff:4000",
        "--step",
        "ff:4000",
        "--step",
        "tick:30",
        "--descent",
        descent.as_str(),
        "--out",
        o,
    ];
    let (code, said) = tool(&args)?;
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(
        std::fs::read_to_string(&out)?,
        text,
        "the recording is the committed replay"
    );
    // Never over an existing file without RIMEDELVE_BLESS=1.
    let (code, said) = tool(&args)?;
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("RIMEDELVE_BLESS=1"), "{said}");
    // A step without a settlement is refused, and nothing is recorded.
    let lonely = dir.join("x.replay");
    let (code, said) = tool(&[
        "record",
        "--ruin",
        "rescuex",
        "--step",
        "tick:3",
        "--descent",
        "villagers:u",
        "--out",
        path_str(&lonely)?,
    ])?;
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("--step needs --surface"), "{said}");
    assert!(!lonely.exists());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
