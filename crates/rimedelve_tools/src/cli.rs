//! The `replay` and `record` subcommands.
//!
//! Exit codes of `replay`: 0 every replay passed; 1 a behaviour failure, a changed level, a bad
//! file or `--rerecord` (which always exits non-zero, because a re-recorded file is only verified
//! by the next run); 2 bad usage; 3 only the rules changed.

use crate::bounded::{MAX_TEXT_BYTES, read_explicit_text, read_optional_text};
use crate::default_root;
use crate::fsutil::{Mode as WriteMode, check_target, create_dir, ensure_distinct, write_file};
use crate::replay::campaign::{self, Block, CampaignReplay};
use crate::replay::surface;
use crate::replay::{
    Replay, STANDARD_RULES_PATH, Trace, Verdict, check, frames_around, hex, load_level, load_rules,
    parse_keys, play, play_replay, trace_path, trace_text,
};
use rimedelve_game::PartyKind;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Traces have a state record for every action, so they may be larger than the replay itself.
const MAX_TRACE_BYTES: u64 = 32 * 1024 * 1024;

pub const REPLAY_USAGE: &str = "usage: rimedelve_tools replay [--root DIR] [--rerecord | --print | --trace] <file.replay>...
  (no mode)    play each replay, compare with its checks, end and trace; print one line each
  --print      print the replay text the game produces now (what --rerecord would write); changes nothing
  --trace      print the trace text the game produces now; changes nothing
  --rerecord   rewrite the level and rules hashes, checks, end and trace; needs RIMEDELVE_BLESS=1; exits non-zero";

pub const RECORD_USAGE: &str =
    "usage: rimedelve_tools record --level NAME|PATH --keys LETTERS --out <file.replay>
                          [--rules PATH] [--party villagers|volunteers] [--hash off] [--root DIR]
       rimedelve_tools record --ruin NAME|PATH --descent PARTY:KEYS[:OPTIONS]... --out <file.replay>
                          [--rules PATH] [--root DIR]
                          [--surface MAP --surface-ids IDS --settlement first|settled [--step STEP]...]
  Plays the keys and writes the replay and its trace from what the game did. The second form
  plays each --descent in order on one new campaign over the ruin (a short name or a manifest
  path) and writes a format 2 replay; OPTIONS is `default`, or `torch=PERCENT`, `floor=N` and
  `spots=none|ID+ID` joined by commas. With a settlement (--surface, --surface-ids and
  --settlement together) each party returns to it after its descent, and each --step, given in
  order among the descents, is a surface command run before the descent that follows it (or
  after the last): `tick:N`, `ff:N`, `order:JOB,...` (seven jobs) or `buy:lantern`.
  Refuses to overwrite a file unless RIMEDELVE_BLESS=1.";

/// Whether `RIMEDELVE_BLESS=1` is set, which allows a recorded file to be overwritten.
pub fn blessed() -> bool {
    std::env::var("RIMEDELVE_BLESS").is_ok_and(|v| v == "1")
}

fn name_of(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("replay")
        .to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Check,
    Print,
    Trace,
    Rerecord,
}

/// `rimedelve_tools replay ...`
pub fn replay_command(args: &[String]) -> ExitCode {
    let mut root = default_root();
    let mut mode = Mode::Check;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--root" => match it.next() {
                Some(v) => root = PathBuf::from(v),
                None => return usage(REPLAY_USAGE),
            },
            "--rerecord" => mode = Mode::Rerecord,
            "--print" => mode = Mode::Print,
            "--trace" => mode = Mode::Trace,
            flag if flag.starts_with("--") => return usage(REPLAY_USAGE),
            file => files.push(PathBuf::from(file)),
        }
    }
    if files.is_empty() {
        return usage(REPLAY_USAGE);
    }
    if mode == Mode::Rerecord && !blessed() {
        println!(
            "ERROR replay: --rerecord needs RIMEDELVE_BLESS=1; nothing was written. \
             A re-record changes what the tests pin: read the diff before you keep it."
        );
        return ExitCode::from(1);
    }
    let (mut failed, mut rules_changed, mut rerecorded) = (0, 0, 0);
    for file in &files {
        match one(file, &root, mode) {
            Outcome::Pass => {}
            Outcome::Failed => failed += 1,
            Outcome::RulesChanged => rules_changed += 1,
            Outcome::Rerecorded => rerecorded += 1,
        }
    }
    if mode == Mode::Check {
        println!(
            "replays: {} passed, {failed} failed, {rules_changed} with rules changed",
            files.len() - failed - rules_changed
        );
    }
    if failed > 0 || rerecorded > 0 {
        ExitCode::from(1)
    } else if rules_changed > 0 {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    }
}

fn usage(text: &str) -> ExitCode {
    eprintln!("{text}");
    ExitCode::from(2)
}

enum Outcome {
    Pass,
    Failed,
    RulesChanged,
    Rerecorded,
}

fn one(file: &Path, root: &Path, mode: Mode) -> Outcome {
    let name = name_of(file);
    let fail = |message: String| {
        println!("ERROR replay {name}: {message}");
        Outcome::Failed
    };
    let text = match read_explicit_text(file, MAX_TEXT_BYTES) {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    // A format 2 file is a campaign of descents.
    if campaign::is_campaign(&text) {
        return one_campaign(file, root, mode, &text);
    }
    // Check mode uses the hashes and the end that the file holds. The others need no more
    // than the actions, so they also take a file in which these are missing.
    let needs_pins = matches!(mode, Mode::Check);
    let parsed = if needs_pins {
        Replay::parse(&text)
    } else {
        Replay::parse_unpinned(&text)
    };
    let replay = match parsed {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let run = match play_replay(&replay, root) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    match mode {
        Mode::Print => {
            print!("{}", replay.recorded(&run).to_text());
            Outcome::Pass
        }
        Mode::Trace => {
            print!("{}", trace_text(&run));
            Outcome::Pass
        }
        Mode::Rerecord => {
            let recorded = replay.recorded(&run);
            let tpath = trace_path(file);
            if let Err(e) = ensure_distinct(file, &tpath) {
                return fail(e);
            }
            // Check both files before writing either: a refusal on the trace must
            // not come after the replay was already rewritten.
            if let Err(e) = check_target(file, WriteMode::Replace) {
                return fail(e);
            }
            if replay.hashed
                && let Err(e) = check_target(&tpath, WriteMode::Replace)
            {
                return fail(e);
            }
            if let Err(e) = write_file(file, &recorded.to_text(), WriteMode::Replace) {
                return fail(e);
            }
            // A `hash off` replay asserts the outcome only: it has no trace,
            // because a trace would break on the next tuning change.
            if replay.hashed
                && let Err(e) = write_file(&tpath, &trace_text(&run), WriteMode::Replace)
            {
                return fail(e);
            }
            println!(
                "re-recorded replay {name}: {} actions; run again to verify",
                replay.actions.len()
            );
            Outcome::Rerecorded
        }
        Mode::Check => {
            let tpath = trace_path(file);
            let trace = match read_optional_text(&tpath, MAX_TRACE_BYTES) {
                Ok(Some(t)) => match Trace::parse(&t) {
                    Ok(t) => Some(t),
                    Err(e) => return fail(format!("{}: {e}", tpath.display())),
                },
                // Only a missing trace is "no trace": a trace that cannot be read is an error.
                Ok(None) => None,
                Err(e) => return fail(e),
            };
            match check(&replay, &run, trace.as_ref()) {
                Verdict::Pass { actions, checks } => {
                    let note = if replay.hashed && trace.is_none() {
                        " (no trace file: the first divergence cannot be named)"
                    } else {
                        ""
                    };
                    println!("PASS replay {name}: {actions} actions, {checks} checks{note}");
                    Outcome::Pass
                }
                Verdict::LevelChanged { recorded, now } => {
                    println!(
                        "LEVEL-CHANGED replay {name}: the level {} changed (level-hash {} then, {} now); \
                         nothing was compared, the keys no longer mean what they meant. If the change is \
                         meant, re-record with RIMEDELVE_BLESS=1 rimedelve_tools replay --rerecord {}",
                        replay.level,
                        hex(recorded),
                        hex(now),
                        file.display()
                    );
                    Outcome::Failed
                }
                Verdict::RulesChanged {
                    recorded,
                    now,
                    outcome,
                } => {
                    let also = outcome.map_or_else(String::new, |(then, now)| {
                        format!(" The outcome changed too: {then:?} then, {now:?} now.")
                    });
                    println!(
                        "RULES-CHANGED replay {name}: the rules file changed (rules-hash {} then, {} now); \
                         hashes were not compared.{also} If the change is meant, re-record with \
                         RIMEDELVE_BLESS=1 rimedelve_tools replay --rerecord {}",
                        hex(recorded),
                        hex(now),
                        file.display()
                    );
                    Outcome::RulesChanged
                }
                Verdict::Failed {
                    action, headline, ..
                } => {
                    println!("ERROR replay {name}: {headline}");
                    if let Some(n) = action
                        && let Ok(frames) = frames_around(&run.steps, &replay, root, n)
                    {
                        print!("{frames}");
                    }
                    Outcome::Failed
                }
            }
        }
    }
}

/// One format 2 file: the same modes as a format 1 file, over a campaign of descents.
fn one_campaign(file: &Path, root: &Path, mode: Mode, text: &str) -> Outcome {
    let name = name_of(file);
    let fail = |message: String| {
        println!("ERROR replay {name}: {message}");
        Outcome::Failed
    };
    let replay = match CampaignReplay::parse(text) {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let run = match campaign::play_replay(&replay, root) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    match mode {
        Mode::Print => {
            print!("{}", replay.recorded(&run).to_text());
            Outcome::Pass
        }
        Mode::Trace => {
            print!("{}", campaign::trace_text(&run));
            Outcome::Pass
        }
        Mode::Rerecord => {
            let tpath = trace_path(file);
            if let Err(e) = ensure_distinct(file, &tpath) {
                return fail(e);
            }
            for path in [file, tpath.as_path()] {
                if let Err(e) = check_target(path, WriteMode::Replace) {
                    return fail(e);
                }
            }
            if let Err(e) = write_file(file, &replay.recorded(&run).to_text(), WriteMode::Replace) {
                return fail(e);
            }
            if let Err(e) = write_file(&tpath, &campaign::trace_text(&run), WriteMode::Replace) {
                return fail(e);
            }
            println!(
                "re-recorded replay {name}: {} descents; run again to verify",
                replay.blocks.len()
            );
            Outcome::Rerecorded
        }
        Mode::Check => {
            let tpath = trace_path(file);
            let traces = match read_optional_text(&tpath, MAX_TRACE_BYTES) {
                Ok(Some(t)) => match campaign::parse_trace(&t) {
                    Ok(t) => Some(t),
                    Err(e) => return fail(format!("{}: {e}", tpath.display())),
                },
                Ok(None) => None,
                Err(e) => return fail(e),
            };
            match campaign::check(&replay, &run, traces.as_deref()) {
                Verdict::Pass { actions, checks } => {
                    let note = if traces.is_none() {
                        " (no trace file: the first divergence cannot be named)"
                    } else {
                        ""
                    };
                    println!(
                        "PASS replay {name}: {} descents, {actions} actions, {checks} checks{note}",
                        replay.blocks.len()
                    );
                    Outcome::Pass
                }
                Verdict::LevelChanged { recorded, now } => {
                    println!(
                        "LEVEL-CHANGED replay {name}: the ruin {} changed (ruin-hash {} then, {} now); \
                         nothing was compared, the keys no longer mean what they meant. If the change is \
                         meant, re-record with RIMEDELVE_BLESS=1 rimedelve_tools replay --rerecord {}",
                        replay.ruin,
                        hex(recorded),
                        hex(now),
                        file.display()
                    );
                    Outcome::Failed
                }
                Verdict::RulesChanged { recorded, now, .. } => {
                    println!(
                        "RULES-CHANGED replay {name}: the rules file changed (rules-hash {} then, {} now); \
                         hashes were not compared. If the change is meant, re-record with \
                         RIMEDELVE_BLESS=1 rimedelve_tools replay --rerecord {}",
                        hex(recorded),
                        hex(now),
                        file.display()
                    );
                    Outcome::RulesChanged
                }
                Verdict::Failed { headline, .. } => {
                    println!("ERROR replay {name}: {headline}");
                    Outcome::Failed
                }
            }
        }
    }
}

/// `record --ruin NAME|PATH --descent PARTY:KEYS[:OPTIONS]... --out FILE`: plays the
/// descents on a new campaign and writes the replay and its trace from what the game did.
fn record_campaign(
    ruin: &str,
    rules: &str,
    descents: &[(bool, String)],
    surface: Option<surface::Header>,
    out: &Path,
    root: &Path,
) -> ExitCode {
    let say = |message: String| {
        println!("ERROR record: {message}");
        ExitCode::from(1)
    };
    if out.extension().is_none_or(|x| x != "replay") {
        return say(format!(
            "--out must end in `.replay`, got {}; the trace goes beside it as `.trace`.",
            out.display()
        ));
    }
    let tpath = trace_path(out);
    if let Err(e) = ensure_distinct(out, &tpath) {
        return say(e);
    }
    for path in [out, tpath.as_path()] {
        if std::fs::symlink_metadata(path).is_ok() && !blessed() {
            return say(format!(
                "{} exists; overwriting needs RIMEDELVE_BLESS=1. Nothing was written.",
                path.display()
            ));
        }
    }
    let mut blocks: Vec<Block> = Vec::new();
    // The surface steps wait for the descent that follows them.
    let mut pending: Vec<surface::Step> = Vec::new();
    for (is_step, spec) in descents {
        if *is_step {
            if surface.is_none() {
                return say("--step needs --surface, --surface-ids and --settlement".to_string());
            }
            let (word, rest) = spec.split_once(':').unwrap_or((spec.as_str(), ""));
            if !surface::is_step_word(word) {
                return say(format!(
                    "--step wants tick:N, ff:N, order:JOB,..(seven) or buy:lantern, got `{spec}`"
                ));
            }
            match surface::Step::parse(0, word, rest) {
                Ok(step) => pending.push(step),
                Err(e) => return say(e.to_string()),
            }
            continue;
        }
        let mut parts = spec.splitn(3, ':');
        let (Some(party), Some(keys)) = (parts.next(), parts.next()) else {
            return say(format!(
                "--descent wants PARTY:KEYS[:OPTIONS], got `{spec}`"
            ));
        };
        let party = match crate::replay::parse_party(0, party) {
            Ok(p) => p,
            Err(e) => return say(e.to_string()),
        };
        let options = match campaign::parse_options(parts.next().unwrap_or("default")) {
            Ok(o) => o,
            Err(e) => return say(e),
        };
        let actions = match parse_keys(keys) {
            Ok(a) => a,
            Err(e) => return say(e),
        };
        let mut block = Block::new(party, options, actions);
        block.before = std::mem::take(&mut pending);
        blocks.push(block);
    }
    if blocks.is_empty() {
        return say("a replay needs at least one --descent".to_string());
    }
    let mut replay = CampaignReplay::new(ruin, rules, blocks);
    replay.surface = surface;
    replay.after = pending;
    let run = match campaign::play_replay(&replay, root) {
        Ok(r) => r,
        Err(e) => return say(e),
    };
    let recorded = replay.recorded(&run);
    if let Some(dir) = out.parent()
        && !dir.as_os_str().is_empty()
        && let Err(e) = create_dir(dir)
    {
        return say(e);
    }
    let mode = if blessed() {
        WriteMode::Replace
    } else {
        WriteMode::CreateNew
    };
    for path in [out, tpath.as_path()] {
        if let Err(e) = check_target(path, mode) {
            return say(e);
        }
    }
    if let Err(e) = write_file(out, &recorded.to_text(), mode) {
        return say(e);
    }
    if let Err(e) = write_file(&tpath, &campaign::trace_text(&run), mode) {
        return say(e);
    }
    let ends: Vec<String> = run
        .descents
        .iter()
        .map(|d| format!("{:?}", d.outcome))
        .collect();
    println!(
        "recorded {}: {} descents ({}); trace {}",
        out.display(),
        recorded.blocks.len(),
        ends.join(", "),
        tpath.display()
    );
    ExitCode::SUCCESS
}

/// `rimedelve_tools record ...`
pub fn record_command(args: &[String]) -> ExitCode {
    let mut root = default_root();
    let (mut level, mut keys, mut out) = (None, None, None);
    let mut ruin: Option<String> = None;
    // `--descent` and `--step`, in the order given: (a surface step, its text).
    let mut descents: Vec<(bool, String)> = Vec::new();
    let (mut surface_map, mut surface_ids, mut settlement): (Option<String>, Option<String>, _) =
        (None, None, None);
    let mut rules = STANDARD_RULES_PATH.to_string();
    let mut party = PartyKind::Villagers;
    let mut hashed = true;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let value = |it: &mut std::slice::Iter<'_, String>| it.next().cloned();
        match arg.as_str() {
            "--root" => match value(&mut it) {
                Some(v) => root = PathBuf::from(v),
                None => return usage(RECORD_USAGE),
            },
            "--ruin" => ruin = value(&mut it),
            "--descent" => match value(&mut it) {
                Some(v) => descents.push((false, v)),
                None => return usage(RECORD_USAGE),
            },
            "--step" => match value(&mut it) {
                Some(v) => descents.push((true, v)),
                None => return usage(RECORD_USAGE),
            },
            "--surface" => surface_map = value(&mut it),
            "--surface-ids" => surface_ids = value(&mut it),
            "--settlement" => match value(&mut it).as_deref() {
                Some("first") => settlement = Some(surface::Start::First),
                Some("settled") => settlement = Some(surface::Start::Settled),
                _ => return usage(RECORD_USAGE),
            },
            "--level" => level = value(&mut it),
            "--keys" => keys = value(&mut it),
            "--out" => out = value(&mut it),
            "--rules" => match value(&mut it) {
                Some(v) => rules = v,
                None => return usage(RECORD_USAGE),
            },
            "--party" => match value(&mut it).as_deref() {
                Some("villagers") => party = PartyKind::Villagers,
                Some("volunteers") => party = PartyKind::Volunteers,
                _ => return usage(RECORD_USAGE),
            },
            "--hash" => match value(&mut it).as_deref() {
                Some("off") => hashed = false,
                _ => return usage(RECORD_USAGE),
            },
            _ => return usage(RECORD_USAGE),
        }
    }
    if let Some(ruin) = ruin {
        // A campaign of descents: no single level, keys or party, and always hashed.
        let (None, None, Some(out), false, true) = (
            &level,
            &keys,
            &out,
            descents.iter().all(|(step, _)| *step),
            hashed,
        ) else {
            return usage(RECORD_USAGE);
        };
        // A settlement needs all three of its flags, and the flags need a settlement.
        let header = match (surface_map, surface_ids, settlement) {
            (None, None, None) => None,
            (Some(map), Some(ids), Some(start)) => Some(surface::Header {
                map,
                ids,
                hash: None,
                start,
            }),
            _ => return usage(RECORD_USAGE),
        };
        return record_campaign(&ruin, &rules, &descents, header, &PathBuf::from(out), &root);
    }
    if !descents.is_empty()
        || surface_map.is_some()
        || surface_ids.is_some()
        || settlement.is_some()
    {
        return usage(RECORD_USAGE);
    }
    let (Some(level), Some(keys), Some(out)) = (level, keys, out) else {
        return usage(RECORD_USAGE);
    };
    let out = PathBuf::from(out);
    if out.extension().is_none_or(|x| x != "replay") {
        println!(
            "ERROR record: --out must end in `.replay`, got {}; the trace goes beside it as `.trace`.",
            out.display()
        );
        return ExitCode::from(1);
    }
    // The trace must not be overwritten unasked either, so both paths are checked before anything
    // is written, and the two must not be the same file. (`symlink_metadata`, so a link, even a
    // dangling one, counts as "exists".)
    let tpath = trace_path(&out);
    if let Err(e) = ensure_distinct(&out, &tpath) {
        println!("ERROR record: {e}");
        return ExitCode::from(1);
    }
    for path in [&out, &tpath] {
        if std::fs::symlink_metadata(path).is_ok() && !blessed() {
            println!(
                "ERROR record: {} exists; overwriting needs RIMEDELVE_BLESS=1. Nothing was written.",
                path.display()
            );
            return ExitCode::from(1);
        }
    }
    let actions = match parse_keys(&keys) {
        Ok(a) => a,
        Err(e) => {
            println!("ERROR record: {e}");
            return ExitCode::from(1);
        }
    };
    let (lvl, rls) = match (load_level(&level, &root), load_rules(&rules, &root)) {
        (Ok(l), Ok(r)) => (l, r),
        (Err(e), _) | (_, Err(e)) => {
            println!("ERROR record: {e}");
            return ExitCode::from(1);
        }
    };
    let run = match play(lvl, rls, party, &actions) {
        Ok(r) => r,
        Err(e) => {
            println!("ERROR record: {e}");
            return ExitCode::from(1);
        }
    };
    let mut replay = Replay::new(&level, &rules, party, actions);
    replay.hashed = hashed;
    let recorded = replay.recorded(&run);
    if let Some(dir) = out.parent()
        && !dir.as_os_str().is_empty()
        && let Err(e) = create_dir(dir)
    {
        println!("ERROR record: {e}");
        return ExitCode::from(1);
    }
    let mode = if blessed() {
        WriteMode::Replace
    } else {
        WriteMode::CreateNew
    };
    // Check both files before writing either, for the same reason as a re-record.
    for path in [Some(&out), hashed.then_some(&tpath)].into_iter().flatten() {
        if let Err(e) = check_target(path, mode) {
            println!("ERROR record: {e}");
            return ExitCode::from(1);
        }
    }
    if let Err(e) = write_file(&out, &recorded.to_text(), mode) {
        println!("ERROR record: {e}");
        return ExitCode::from(1);
    }
    let trace_note = if hashed {
        if let Err(e) = write_file(&tpath, &trace_text(&run), mode) {
            println!("ERROR record: {e}");
            return ExitCode::from(1);
        }
        format!("trace {}", tpath.display())
    } else {
        "no trace (hash off)".to_string()
    };
    let end = recorded
        .end
        .map_or_else(String::new, |e| format!(" outcome={:?}", e.outcome));
    println!(
        "recorded {}: {} actions{end}; {trace_note}",
        out.display(),
        recorded.actions.len(),
    );
    ExitCode::SUCCESS
}
