//! The ruin validator and the id writer.
//!
//! - `rimedelve_tools validate-ruin <manifest> [--rules FILE] [--floor-limit N] [--hall-window N]
//!   [--id-drift N]`: the checks of [`ruin`], which look for places where ice could lock a party
//!   in.
//! - `rimedelve_tools assign-ids <manifest> [--check] [--id-drift N]`: the only writer of the
//!   ruin's ids file.
//!
//! Exit codes, as `validate-level` has them: 0 ok, 1 a violation or a file that cannot be read,
//! 2 bad usage.

pub mod ruin;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rimedelve_game::Rules;
use rimedelve_world::ids::{assign_ids, check_floor_stability, parse_ids, write_ids};
use rimedelve_world::ruin::{features_from_texts, parse_manifest};

use crate::bounded::{MAX_TEXT_BYTES, read_text_bounded};
use crate::default_root;
use crate::fsutil::{Mode, check_target, write_file};
use crate::replay::STANDARD_RULES_PATH;
use ruin::{DEFAULT_ID_DRIFT, Options, validate_texts};

pub const VALIDATE_RUIN_USAGE: &str = "usage: rimedelve_tools validate-ruin <manifest> [--rules FILE] [--floor-limit N] [--hall-window N] [--id-drift N]
  Looks for places where the ice of a ruin could lock a party in: V0 the files, the ids and that
  every door starts sealed; V1 the way home with doors sealed and water liquid; V2 the cells that
  only frozen water opens; V3 every cache, relic and enemy spot can be reached with everything
  open; V4 where a frozen party is placed; V5 no ice melts in the longest descent with every door
  open; V6 the hall freezes in time after the boiler is cut. Prints `ok` and a short report, or the
  first violation.
  --rules FILE      the rules (default: assets/data/rules.txt from the repository root)
  --floor-limit N   check V1, V2 and V4 for a descent that may enter only floors 1 to N
  --hall-window N   steps the hall may take to freeze after the cut (default 20)
  --id-drift N      overrides the manifest's `id_drift`";

pub const ASSIGN_IDS_USAGE: &str =
    "usage: rimedelve_tools assign-ids <manifest> [--check] [--id-drift N]
  Rewrites the ids file the manifest names (`ids FILE`): keeps every id whose feature is still where
  the file says or within id_drift tiles of it, gives a new feature the next unused id of its kind,
  retires an id whose feature is gone, never reuses an id. --check writes nothing and exits 1 when
  the file would change.";

fn usage(text: &str) -> ExitCode {
    eprintln!("{text}");
    ExitCode::from(2)
}

fn read_text(path: &Path) -> Result<String, String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    read_text_bounded(path, MAX_TEXT_BYTES)
}

/// Checks that a level parses and its exit can be reached from the party's start.
pub fn validate_level_command(args: &[String]) -> ExitCode {
    let [path] = args else {
        return usage("usage: rimedelve_tools validate-level <level>");
    };
    if path.starts_with("--") {
        return usage("usage: rimedelve_tools validate-level <level>");
    }
    let checked = read_text(Path::new(path)).and_then(|text| {
        let level = rimedelve_world::parse_level(&text).map_err(|error| error.to_string())?;
        rimedelve_world::check_connectivity(&level).map_err(|error| error.to_string())
    });
    match checked {
        Ok(()) => {
            println!("ok");
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{error}");
            ExitCode::from(1)
        }
    }
}

/// Reads the files that a manifest names, from the folder the manifest is in.
struct Files {
    dir: PathBuf,
}

impl Files {
    fn of(manifest: &Path) -> Files {
        let dir = manifest
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        Files { dir }
    }

    fn read(&self, name: &str) -> Option<String> {
        manifest_file(&self.dir, name)
            .and_then(|path| read_text(&path))
            .ok()
    }
}

/// `rimedelve_tools validate-ruin ...`
pub fn validate_ruin_command(args: &[String]) -> ExitCode {
    let mut manifest: Option<PathBuf> = None;
    let mut rules_path: Option<PathBuf> = None;
    let mut opts = Options::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--rules" => match it.next() {
                Some(v) => rules_path = Some(PathBuf::from(v)),
                None => return usage(VALIDATE_RUIN_USAGE),
            },
            "--floor-limit" => match it.next().and_then(|v| v.parse::<u8>().ok()) {
                Some(n) if n > 0 => opts.floor_limit = Some(n),
                _ => return usage(VALIDATE_RUIN_USAGE),
            },
            "--hall-window" => match it.next().and_then(|v| v.parse::<u32>().ok()) {
                Some(n) => opts.hall_window_steps = n,
                None => return usage(VALIDATE_RUIN_USAGE),
            },
            "--id-drift" => match it.next().and_then(|v| v.parse::<u16>().ok()) {
                Some(n) => opts.id_drift = Some(n),
                None => return usage(VALIDATE_RUIN_USAGE),
            },
            flag if flag.starts_with("--") => return usage(VALIDATE_RUIN_USAGE),
            path if manifest.is_none() => manifest = Some(PathBuf::from(path)),
            _ => return usage(VALIDATE_RUIN_USAGE),
        }
    }
    let Some(manifest) = manifest else {
        return usage(VALIDATE_RUIN_USAGE);
    };
    match run_validate(&manifest, rules_path, opts) {
        Ok(lines) => {
            println!("ok");
            for line in lines {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            println!("{message}");
            ExitCode::from(1)
        }
    }
}

fn load_rules(path: Option<PathBuf>) -> Result<Rules, String> {
    let path = path.unwrap_or_else(|| default_root().join(STANDARD_RULES_PATH));
    let text = read_text(&path)?;
    Rules::parse(&text)
        .map_err(|e| format!("rules {}: line {}: {:?}", path.display(), e.line, e.kind))
}

fn run_validate(
    manifest: &Path,
    rules_path: Option<PathBuf>,
    opts: Options,
) -> Result<Vec<String>, String> {
    let rules = load_rules(rules_path)?;
    let text = read_text(manifest)?;
    let files = Files::of(manifest);
    // The ids file is read only when the manifest names one. If that fails, `ids` stays `None`
    // and the validator reports the unreadable file as V0.
    let ids = parse_manifest(&text)
        .ok()
        .and_then(|m| m.ids)
        .and_then(|name| files.read(&name));
    let read = |name: &str| files.read(name);
    match validate_texts(&text, ids.as_deref(), &read, &rules, opts) {
        Ok(report) => Ok(report.lines()),
        Err(violation) => Err(format!("{violation}")),
    }
}

/// A file name and nothing else: not empty, not `.` or `..`, no path separator of either kind
/// and no drive or root, so joining it to a folder stays in the folder.
pub fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0', ':'])
}

/// A manifest can only name a regular file next to it. A missing file is allowed here
/// because the id writer can create it.
pub(crate) fn manifest_file(dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !is_plain_file_name(name) {
        return Err(format!(
            "`{name}` must be a plain file name beside the manifest"
        ));
    }
    let path = dir.join(name);
    check_target(&path, Mode::Replace)?;
    Ok(path)
}

/// `rimedelve_tools assign-ids ...`
pub fn assign_ids_command(args: &[String]) -> ExitCode {
    let mut manifest: Option<PathBuf> = None;
    let mut check = false;
    let mut drift: Option<u16> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--id-drift" => match it.next().and_then(|v| v.parse::<u16>().ok()) {
                Some(n) => drift = Some(n),
                None => return usage(ASSIGN_IDS_USAGE),
            },
            flag if flag.starts_with("--") => return usage(ASSIGN_IDS_USAGE),
            path if manifest.is_none() => manifest = Some(PathBuf::from(path)),
            _ => return usage(ASSIGN_IDS_USAGE),
        }
    }
    let Some(manifest) = manifest else {
        return usage(ASSIGN_IDS_USAGE);
    };
    match run_assign(&manifest, check, drift) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            println!("{message}");
            ExitCode::from(1)
        }
    }
}

fn run_assign(manifest: &Path, check: bool, drift: Option<u16>) -> Result<String, String> {
    let text = read_text(manifest)?;
    let parsed = parse_manifest(&text).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let Some(ids_name) = parsed.ids.clone() else {
        return Err(format!(
            "{} has no `ids FILE` line: add one first",
            manifest.display()
        ));
    };
    let files = Files::of(manifest);
    let ids_path = manifest_file(&files.dir, &ids_name)
        .map_err(|error| format!("{}: {error}", manifest.display()))?;
    let mut floors: Vec<(String, String)> = Vec::new();
    for (name, file) in &parsed.floors {
        let floor = files
            .read(file)
            .ok_or_else(|| format!("cannot read floor {name}: {file}"))?;
        floors.push((name.clone(), floor));
    }
    // A missing ids file is a ruin that has none yet; any other failure to read it is an error.
    let old_text = match std::fs::symlink_metadata(&ids_path) {
        Ok(_) => read_text(&ids_path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot look at {}: {e}", ids_path.display())),
    };
    let old = parse_ids(&old_text).map_err(|e| format!("{}: {e}", ids_path.display()))?;
    let features = features_from_texts(&floors).map_err(|e| e.to_string())?;
    let drift = drift.or(parsed.id_drift).unwrap_or(DEFAULT_ID_DRIFT);
    let new = assign_ids(&features, &old, drift).map_err(|e| e.to_string())?;
    check_floor_stability(&old, &new).map_err(|e| e.to_string())?;
    let new_text = write_ids(&new);
    let same = new_text == write_ids(&old);
    if check {
        return if same {
            Ok(format!("{} is up to date", ids_path.display()))
        } else {
            Err(format!(
                "{} would change: run `rimedelve_tools assign-ids {}` and commit the result",
                ids_path.display(),
                manifest.display()
            ))
        };
    }
    if same && !old_text.is_empty() {
        return Ok(format!("{} is up to date", ids_path.display()));
    }
    write_file(&ids_path, &new_text, Mode::Replace)?;
    Ok(format!(
        "wrote {}: {} features, {} ids retired",
        ids_path.display(),
        features.len(),
        new.iter().filter(|e| e.at.is_none()).count()
    ))
}
