//! The replay commands from end to end: the committed replays pass, a broken one names its first
//! divergence, a rules change is reported apart, and `--rerecord` needs `RIMEDELVE_BLESS=1` and
//! always exits non-zero.

use rimedelve_game::{Event, STANDARD_RULES};
use rimedelve_tools::replay::{Replay, Trace, Verdict, check, play_replay, trace_path};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

type TestResult = Result<(), Box<dyn Error>>;

fn root() -> PathBuf {
    rimedelve_tools::default_root()
}

/// Every committed replay, in name order.
fn committed() -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root().join("tests/replays"))?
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

/// A fresh scratch directory for one test.
fn scratch(test: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!(
        "rimedelve_tools_harness_{}_{test}",
        std::process::id()
    ));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn path_str(p: &Path) -> Result<&str, Box<dyn Error>> {
    p.to_str().ok_or_else(|| "path is not utf-8".into())
}

const DESCENT: &str = "sssddddddddddddddddwwwu";

#[test]
fn every_committed_replay_passes_against_its_trace() -> TestResult {
    let files = committed()?;
    assert!(files.len() >= 5, "at least five replays are committed");
    for file in files {
        let replay = Replay::parse(&std::fs::read_to_string(&file)?)?;
        let run = play_replay(&replay, &root())?;
        let tpath = trace_path(&file);
        let trace = if replay.hashed {
            Some(Trace::parse(&std::fs::read_to_string(&tpath)?)?)
        } else {
            assert!(
                !tpath.exists(),
                "{} asserts the outcome only",
                file.display()
            );
            None
        };
        let verdict = check(&replay, &run, trace.as_ref());
        assert!(
            matches!(verdict, Verdict::Pass { .. }),
            "{}: {verdict:?}",
            file.display()
        );
    }
    Ok(())
}

#[test]
fn the_committed_replays_cover_the_outcomes_and_the_free_actions() -> TestResult {
    let mut outcomes = Vec::new();
    for file in committed()? {
        let replay = Replay::parse(&std::fs::read_to_string(&file)?)?;
        outcomes.push(replay.end.map(|e| format!("{:?}", e.outcome)));
    }
    let has = |name: &str| outcomes.iter().any(|o| o.as_deref() == Some(name));
    assert!(
        has("Extracted") && has("Frozen") && has("Ongoing"),
        "{outcomes:?}"
    );
    // Free actions: a committed replay has a blocked move and a thermal toggle
    // whose steps keep the tick.
    let file = root().join("tests/replays/004-scaffold-thermal-and-walls.replay");
    let replay = Replay::parse(&std::fs::read_to_string(file)?)?;
    let run = play_replay(&replay, &root())?;
    let free = |pred: fn(&Event) -> bool| {
        run.steps
            .windows(2)
            .any(|w| w[1].events.iter().any(pred) && w[1].tick == w[0].tick)
    };
    assert!(free(|e| matches!(e, Event::Blocked)), "a blocked move");
    assert!(
        free(|e| matches!(e, Event::ThermalSet { .. })),
        "a thermal toggle"
    );
    Ok(())
}

#[test]
fn record_refuses_a_trace_it_would_overwrite_and_an_out_without_replay() -> TestResult {
    let dir = scratch("trace_guard")?;
    // Only the trace is there. The replay's path is free, but the trace must not be overwritten.
    std::fs::write(dir.join("t.trace"), "keep me\n")?;
    let file = dir.join("t.replay");
    let (code, out) = tool(
        &[
            "record",
            "--level",
            "scaffold",
            "--keys",
            "ww",
            "--out",
            path_str(&file)?,
        ],
        false,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("t.trace exists"), "{out}");
    assert!(!file.exists(), "nothing was written");
    assert_eq!(std::fs::read_to_string(dir.join("t.trace"))?, "keep me\n");
    // An `--out` that is not a `.replay` would put the trace somewhere surprising.
    let odd = dir.join("t.new");
    let (code, out) = tool(
        &[
            "record",
            "--level",
            "scaffold",
            "--keys",
            "ww",
            "--out",
            path_str(&odd)?,
        ],
        false,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("must end in `.replay`"), "{out}");
    assert_eq!(std::fs::read_to_string(dir.join("t.trace"))?, "keep me\n");
    Ok(())
}

#[test]
fn a_hashed_replay_without_its_pins_is_an_error_not_a_pass() -> TestResult {
    let dir = scratch("unpinned")?;
    let file = dir.join("u.replay");
    std::fs::write(
        &file,
        "rimedelve-replay 1\nlevel scaffold\nrules assets/data/rules.txt\nparty villagers\nkeys wwdw\nend outcome=Ongoing\n",
    )?;
    let (code, out) = tool(&["replay", path_str(&file)?], false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("needs `level-hash`"), "{out}");
    // With the level pinned the missing rules hash is the next thing asked for.
    let level = rimedelve_tools::replay::level_hash(&rimedelve_tools::replay::load_level(
        "scaffold",
        &root(),
    )?);
    std::fs::write(
        &file,
        format!(
            "rimedelve-replay 1\nlevel scaffold\nrules assets/data/rules.txt\nparty villagers\nlevel-hash 0x{level:016x}\nkeys wwdw\nend outcome=Ongoing\n"
        ),
    )?;
    let (code, out) = tool(&["replay", path_str(&file)?], false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("needs `rules-hash`"), "{out}");
    Ok(())
}

#[test]
fn a_hashed_replay_with_no_trace_passes_but_says_so() -> TestResult {
    let dir = scratch("no_trace")?;
    let src = root().join("tests/replays/001-smoke-wwdw.replay");
    let file = dir.join("n.replay");
    std::fs::copy(src, &file)?;
    let (code, out) = tool(&["replay", path_str(&file)?], false)?;
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("(no trace file"), "{out}");
    Ok(())
}

#[test]
fn the_cli_passes_the_committed_replays() -> TestResult {
    let files: Vec<String> = committed()?
        .iter()
        .map(|p| path_str(p).map(str::to_owned))
        .collect::<Result<_, _>>()?;
    let mut args = vec!["replay"];
    args.extend(files.iter().map(String::as_str));
    let (code, out) = tool(&args, false)?;
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("PASS replay 002-scaffold-descent: 23 actions, 2 checks"),
        "{out}"
    );
    assert!(out.contains("0 failed, 0 with rules changed"), "{out}");
    Ok(())
}

#[test]
fn a_tampered_trace_names_the_first_action_tick_and_part() -> TestResult {
    let dir = scratch("trace")?;
    let src = root().join("tests/replays/002-scaffold-descent");
    let replay = dir.join("d.replay");
    std::fs::copy(src.with_extension("replay"), &replay)?;
    let trace = std::fs::read_to_string(src.with_extension("trace"))?;
    // Break the `party` digest of the line for action 5.
    let mut out = String::new();
    for line in trace.lines() {
        if line.starts_with("5 ") {
            let (head, tail) = line.split_once("party=").ok_or("no party part")?;
            let (_, rest) = tail.split_once(' ').ok_or("no space after party")?;
            out.push_str(&format!("{head}party=deadbeef {rest}\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    std::fs::write(trace_path(&replay), out)?;
    let (code, text) = tool(&["replay", path_str(&replay)?], false)?;
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("ERROR replay d: first divergence at action 5 (tick 20): party differs; "),
        "{text}"
    );
    assert!(text.contains("actual frame after action 4"), "{text}");
    assert!(text.contains("actual frame after action 5"), "{text}");
    Ok(())
}

#[test]
fn a_tampered_check_without_a_trace_names_the_window() -> TestResult {
    let dir = scratch("check")?;
    let text = std::fs::read_to_string(root().join("tests/replays/002-scaffold-descent.replay"))?;
    let broken: String = text
        .lines()
        .map(|l| {
            if l.starts_with("check 10 ") {
                "check 10 state=0x0000000000000001".to_string()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let file = dir.join("c.replay");
    std::fs::write(&file, broken)?;
    let (code, out) = tool(&["replay", path_str(&file)?], false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("ERROR replay c: checkpoint 10 state is 0x"),
        "{out}"
    );
    assert!(out.contains("actions 1..10"), "{out}");
    Ok(())
}

/// A scratch root holding a rules file named `tuned.txt`, so a replay can
/// point at rules this test is free to change.
fn tuned_root(test: &str, start: u16) -> Result<PathBuf, Box<dyn Error>> {
    let dir = scratch(test)?;
    let rules = STANDARD_RULES.replacen("start = 120", &format!("start = {start}"), 1);
    std::fs::write(dir.join("tuned.txt"), rules)?;
    Ok(dir)
}

#[test]
fn a_rules_change_exits_3_and_is_not_called_a_behaviour_change() -> TestResult {
    let dir = tuned_root("rules", 120)?;
    let root = path_str(&dir)?;
    let hashed = dir.join("h.replay");
    let (code, out) = tool(
        &[
            "record",
            "--root",
            root,
            "--level",
            "scaffold",
            "--rules",
            "tuned.txt",
            "--keys",
            DESCENT,
            "--out",
            path_str(&hashed)?,
        ],
        false,
    )?;
    assert_eq!(code, Some(0), "{out}");
    let off = dir.join("o.replay");
    let (code, out) = tool(
        &[
            "record",
            "--root",
            root,
            "--level",
            "scaffold",
            "--rules",
            "tuned.txt",
            "--keys",
            DESCENT,
            "--hash",
            "off",
            "--out",
            path_str(&off)?,
        ],
        false,
    )?;
    assert_eq!(code, Some(0), "{out}");
    assert!(
        !trace_path(&off).exists(),
        "a hash-off replay gets no trace"
    );

    // Unchanged rules pass.
    let (code, out) = tool(
        &[
            "replay",
            "--root",
            root,
            path_str(&hashed)?,
            path_str(&off)?,
        ],
        false,
    )?;
    assert_eq!(code, Some(0), "{out}");

    // Tune the rules: the hashed replay reports RULES-CHANGED, the outcome-only one still passes.
    std::fs::write(
        dir.join("tuned.txt"),
        STANDARD_RULES.replacen("start = 120", "start = 119", 1),
    )?;
    let (code, out) = tool(&["replay", "--root", root, path_str(&hashed)?], false)?;
    assert_eq!(code, Some(3), "{out}");
    assert!(
        out.contains("RULES-CHANGED replay h: the rules file changed"),
        "{out}"
    );
    assert!(
        !out.contains("ERROR"),
        "a rules change is not a behaviour failure: {out}"
    );
    let (code, out) = tool(&["replay", "--root", root, path_str(&off)?], false)?;
    assert_eq!(code, Some(0), "{out}");
    Ok(())
}

#[test]
fn rerecord_needs_the_bless_variable_and_always_exits_non_zero() -> TestResult {
    let dir = tuned_root("rerecord", 120)?;
    let root = path_str(&dir)?;
    let file = dir.join("r.replay");
    let (code, out) = tool(
        &[
            "record",
            "--root",
            root,
            "--level",
            "scaffold",
            "--rules",
            "tuned.txt",
            "--keys",
            DESCENT,
            "--out",
            path_str(&file)?,
        ],
        false,
    )?;
    assert_eq!(code, Some(0), "{out}");
    std::fs::write(
        dir.join("tuned.txt"),
        STANDARD_RULES.replacen("start = 120", "start = 119", 1),
    )?;
    let before = std::fs::read(&file)?;
    let trace_before = std::fs::read(trace_path(&file))?;

    // Without the variable: refused, nothing written, non-zero.
    let (code, out) = tool(
        &["replay", "--root", root, "--rerecord", path_str(&file)?],
        false,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("RIMEDELVE_BLESS=1"), "{out}");
    assert_eq!(std::fs::read(&file)?, before, "the replay is untouched");
    assert_eq!(
        std::fs::read(trace_path(&file))?,
        trace_before,
        "the trace is untouched"
    );

    // With it: rewritten, and still non-zero.
    let (code, out) = tool(
        &["replay", "--root", root, "--rerecord", path_str(&file)?],
        true,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("re-recorded replay r: 23 actions; run again to verify"),
        "{out}"
    );
    assert_ne!(std::fs::read(&file)?, before, "the replay was rewritten");

    // The run after it is the verification, and it passes.
    let (code, out) = tool(&["replay", "--root", root, path_str(&file)?], false)?;
    assert_eq!(code, Some(0), "{out}");
    Ok(())
}

#[test]
fn record_refuses_to_overwrite_and_bad_keys_write_nothing() -> TestResult {
    let dir = scratch("record")?;
    let file = dir.join("x.replay");
    let args = [
        "record",
        "--level",
        "scaffold",
        "--keys",
        "ww",
        "--out",
        path_str(&file)?,
    ];
    assert_eq!(tool(&args, false)?.0, Some(0));
    let before = std::fs::read(&file)?;
    let (code, out) = tool(&args, false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("RIMEDELVE_BLESS=1"), "{out}");
    assert_eq!(std::fs::read(&file)?, before);
    assert_eq!(tool(&args, true)?.0, Some(0), "blessed overwrite");

    let other = dir.join("y.replay");
    let (code, out) = tool(
        &[
            "record",
            "--level",
            "scaffold",
            "--keys",
            "wwx",
            "--out",
            path_str(&other)?,
        ],
        false,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("`x` is not a script letter"), "{out}");
    assert!(!other.exists());
    Ok(())
}

#[test]
fn replay_usage_errors_exit_2() -> TestResult {
    let file = root().join("tests/replays/001-smoke-wwdw.replay");
    let file = path_str(&file)?;
    assert_eq!(tool(&["replay"], false)?.0, Some(2));
    assert_eq!(tool(&["replay", "--bogus", file], false)?.0, Some(2));
    assert_eq!(tool(&["record"], false)?.0, Some(2));
    Ok(())
}
