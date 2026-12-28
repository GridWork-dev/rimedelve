//! The replay commands refuse a replay whose level has changed, write files safely (never through a
//! link, never the replay over its own trace), and read only named levels and rules from inside
//! the root.

use rimedelve_game::{SCAFFOLD_LEVEL, STANDARD_RULES};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

type TestResult = Result<(), Box<dyn Error>>;

const DESCENT: &str = "sssddddddddddddddddwwwu";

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

fn scratch(test: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!(
        "rimedelve_tools_safety_{}_{test}",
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

/// A scratch root with a copy of the scaffold level as `lvl.txt` and the
/// standard rules as `rules.txt`, both free for a test to change.
fn level_root(test: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = scratch(test)?;
    std::fs::write(dir.join("lvl.txt"), SCAFFOLD_LEVEL)?;
    std::fs::write(dir.join("rules.txt"), STANDARD_RULES)?;
    Ok(dir)
}

fn record_in(root: &Path, out: &Path, extra: &[&str]) -> Result<(), Box<dyn Error>> {
    let mut args = vec![
        "record",
        "--root",
        path_str(root)?,
        "--level",
        "lvl.txt",
        "--rules",
        "rules.txt",
        "--keys",
        DESCENT,
        "--out",
        path_str(out)?,
    ];
    args.extend_from_slice(extra);
    let (code, text) = tool(&args, false)?;
    assert_eq!(code, Some(0), "{text}");
    Ok(())
}

#[test]
fn explicit_replays_and_their_traces_have_size_limits() -> TestResult {
    let root = level_root("explicit_limits")?;
    let replay = root.join("limit.replay");
    record_in(&root, &replay, &[])?;
    let trace = replay.with_extension("trace");
    let args = ["replay", "--root", path_str(&root)?, path_str(&replay)?];
    for (path, limit) in [(&trace, 32 * 1024 * 1024), (&replay, 1024 * 1024)] {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)?
            .set_len(limit + 1)?;
        let (code, message) = tool(&args, false)?;
        assert_eq!(code, Some(1), "{message}");
        assert!(
            message.contains(path_str(path)?) && message.contains("byte limit"),
            "{message}"
        );
    }
    std::fs::remove_dir_all(root)?;
    Ok(())
}

/// Moves one wall of the copied level: a different level, still a valid one.
fn edit_level(root: &Path) -> Result<(), Box<dyn Error>> {
    let edited = SCAFFOLD_LEVEL.replacen("#.......########.......#", "#......#########.......#", 1);
    assert_ne!(edited, SCAFFOLD_LEVEL);
    std::fs::write(root.join("lvl.txt"), edited)?;
    Ok(())
}

#[test]
fn a_changed_level_is_level_changed_in_replay() -> TestResult {
    let root = level_root("level")?;
    let r = path_str(&root)?;
    let hashed = root.join("h.replay");
    let off = root.join("o.replay");
    record_in(&root, &hashed, &[])?;
    record_in(&root, &off, &["--hash", "off"])?;
    let (code, out) = tool(
        &["replay", "--root", r, path_str(&hashed)?, path_str(&off)?],
        false,
    )?;
    assert_eq!(code, Some(0), "{out}");

    edit_level(&root)?;
    for file in [&hashed, &off] {
        let (code, out) = tool(&["replay", "--root", r, path_str(file)?], false)?;
        assert_eq!(code, Some(1), "{out}");
        assert!(out.contains("LEVEL-CHANGED replay"), "{out}");
        assert!(out.contains("level lvl.txt changed"), "{out}");
        assert!(
            !out.contains("ERROR"),
            "a level change is its own word: {out}"
        );
    }
    // A blessed re-record accepts the new level; the run after it passes.
    let (code, _) = tool(
        &["replay", "--root", r, "--rerecord", path_str(&hashed)?],
        true,
    )?;
    assert_eq!(code, Some(1), "a re-record always exits non-zero");
    let (code, out) = tool(&["replay", "--root", r, path_str(&hashed)?], false)?;
    assert_eq!(code, Some(0), "{out}");
    Ok(())
}

#[test]
fn a_replay_without_a_level_hash_is_refused_until_it_is_re_recorded() -> TestResult {
    let root = level_root("old")?;
    let r = path_str(&root)?;
    let file = root.join("old.replay");
    record_in(&root, &file, &[])?;
    // Take the level hash out of the file.
    let text: String = std::fs::read_to_string(&file)?
        .lines()
        .filter(|l| !l.starts_with("level-hash"))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(&file, text)?;
    let (code, out) = tool(&["replay", "--root", r, path_str(&file)?], false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("needs `level-hash`"), "{out}");
    let (code, _) = tool(
        &["replay", "--root", r, "--rerecord", path_str(&file)?],
        true,
    )?;
    assert_eq!(code, Some(1));
    let (code, out) = tool(&["replay", "--root", r, path_str(&file)?], false)?;
    assert_eq!(code, Some(0), "{out}");
    Ok(())
}

#[test]
fn replay_level_rejects_parent_paths() -> TestResult {
    let dir = scratch("level-parent")?;
    let root = dir.join("root");
    std::fs::create_dir(&root)?;
    std::fs::write(dir.join("outside.txt"), SCAFFOLD_LEVEL)?;
    let error =
        rimedelve_tools::replay::load_level_text("../outside.txt", &root).expect_err("parent path");
    assert!(error.contains("no `..`"), "{error}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn replay_level_rejects_absolute_paths() -> TestResult {
    let root = level_root("level-absolute")?;
    let absolute = root.canonicalize()?.join("lvl.txt");
    let error = rimedelve_tools::replay::load_level_text(path_str(&absolute)?, &root)
        .expect_err("absolute path");
    assert!(error.contains("must be a path inside"), "{error}");
    let rules = root.canonicalize()?.join("rules.txt");
    assert!(rimedelve_tools::replay::load_rules_text(path_str(&rules)?, &root).is_err());
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn replay_level_rejects_links_that_leave_the_root() -> TestResult {
    let dir = scratch("level-link")?;
    let root = dir.join("root");
    std::fs::create_dir(&root)?;
    let outside = dir.join("outside.txt");
    std::fs::write(&outside, SCAFFOLD_LEVEL)?;
    std::os::unix::fs::symlink(outside, root.join("linked.txt"))?;
    let error =
        rimedelve_tools::replay::load_level_text("linked.txt", &root).expect_err("outside link");
    assert!(error.contains("resolves outside"), "{error}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn replay_level_limits_file_size() -> TestResult {
    let root = level_root("level-size")?;
    let big = std::fs::File::create(root.join("big.txt"))?;
    big.set_len(1024 * 1024 + 1)?;
    let error =
        rimedelve_tools::replay::load_level_text("big.txt", &root).expect_err("oversized file");
    assert!(error.contains("over the 1048576 byte limit"), "{error}");
    assert_eq!(
        rimedelve_tools::replay::load_level_text("lvl.txt", &root)?,
        SCAFFOLD_LEVEL
    );
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn record_and_rerecord_never_write_through_a_link_and_check_both_files_first() -> TestResult {
    let root = level_root("links")?;
    let r = path_str(&root)?;
    let victim = root.join("victim.txt");
    std::fs::write(&victim, "keep me\n")?;
    let file = root.join("x.replay");
    std::os::unix::fs::symlink(&victim, root.join("x.trace"))?;

    let args = [
        "record",
        "--root",
        r,
        "--level",
        "lvl.txt",
        "--rules",
        "rules.txt",
        "--keys",
        "ww",
        "--out",
        path_str(&file)?,
    ];
    // Without the variable the trace link counts as "exists".
    let (code, out) = tool(&args, false)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("x.trace exists"), "{out}");
    // With it the link is refused, and the replay is not written either.
    let (code, out) = tool(&args, true)?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("is a link"), "{out}");
    assert!(!file.exists(), "nothing was written before the refusal");
    assert_eq!(std::fs::read_to_string(&victim)?, "keep me\n");

    // A re-record of a real replay whose trace has become a link: refused, replay untouched.
    std::fs::remove_file(root.join("x.trace"))?;
    record_in(&root, &file, &[])?;
    let before = std::fs::read(&file)?;
    std::fs::remove_file(root.join("x.trace"))?;
    std::os::unix::fs::symlink(&victim, root.join("x.trace"))?;
    let (code, out) = tool(
        &["replay", "--root", r, "--rerecord", path_str(&file)?],
        true,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("is a link"), "{out}");
    assert_eq!(
        std::fs::read(&file)?,
        before,
        "the replay was not rewritten"
    );
    assert_eq!(std::fs::read_to_string(&victim)?, "keep me\n");

    // A replay that is itself a link is refused too.
    let linked = root.join("l.replay");
    std::os::unix::fs::symlink(&victim, &linked)?;
    let (code, out) = tool(
        &[
            "record",
            "--root",
            r,
            "--level",
            "lvl.txt",
            "--rules",
            "rules.txt",
            "--keys",
            "ww",
            "--out",
            path_str(&linked)?,
        ],
        true,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("is a link"), "{out}");
    assert_eq!(std::fs::read_to_string(&victim)?, "keep me\n");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_replay_and_a_trace_that_are_the_same_file_are_refused() -> TestResult {
    let root = level_root("same")?;
    let r = path_str(&root)?;
    let file = root.join("s.replay");
    record_in(&root, &file, &[])?;
    let trace = root.join("s.trace");
    std::fs::remove_file(&trace)?;
    std::fs::hard_link(&file, &trace)?;
    let before = std::fs::read(&file)?;

    let (code, out) = tool(
        &["replay", "--root", r, "--rerecord", path_str(&file)?],
        true,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("are the same file"), "{out}");
    assert_eq!(std::fs::read(&file)?, before);

    let (code, out) = tool(
        &[
            "record",
            "--root",
            r,
            "--level",
            "lvl.txt",
            "--rules",
            "rules.txt",
            "--keys",
            "ww",
            "--out",
            path_str(&file)?,
        ],
        true,
    )?;
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("are the same file"), "{out}");
    assert_eq!(std::fs::read(&file)?, before);
    Ok(())
}
