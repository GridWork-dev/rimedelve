//! Replay files of whole descents.
//!
//! A replay is plain text: a header (level, rules path, party, rules hash), the
//! actions as `keys` lines, a `check` after the actions it covers and an `end`
//! line. Beside it a `.trace` file holds one line per action with the state
//! hash and a short digest per named part of the state, so a failing run can
//! name the first action, the tick and the part that differ.
//!
//! ```text
//! rimedelve-replay 1
//! level scaffold
//! rules assets/data/rules.txt
//! party villagers
//! level-hash 0x....
//! rules-hash 0x....
//! keys wwdwwddwwd
//! check 10 state=0x....
//! keys ddqq.t
//! end outcome=Extracted tick=88 state=0x....
//! ```
//!
//! Everything here is integer only and uses no hash map, so a run gives the
//! same bytes on every machine.

use rimedelve_game::{
    Command, Compass, Event, Facing, Fnv1a, Game, GameError, Level, Outcome, PartyKind, Pos, Rules,
    embedded_level, parse_level, parse_script,
};
use std::fmt;
use std::path::Path;

/// The first line of every replay file.
pub const MAGIC: &str = "rimedelve-replay 1";
/// The first line of every trace file.
pub const TRACE_MAGIC: &str = "rimedelve-trace 1";
/// A `check` line follows every this many actions.
pub const CHECK_EVERY: usize = 10;

/// A mistake in a replay or trace file. `line` is 1-based, or 0 for a whole-file error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for ReplayError {}

pub(crate) fn err<T>(line: usize, message: impl Into<String>) -> Result<T, ReplayError> {
    Err(ReplayError {
        line,
        message: message.into(),
    })
}

/// The state hash the replay expects after `at` actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Check {
    pub at: usize,
    pub state: u64,
}

/// What the replay expects at its end. `tick` and `state` are absent in a
/// replay that asserts the outcome only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End {
    pub outcome: Outcome,
    pub tick: Option<u64>,
    pub state: Option<u64>,
}

/// A parsed replay file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replay {
    /// An embedded level name (`scaffold`) or a path from the repository root.
    pub level: String,
    /// The rules file, as a path from the repository root.
    pub rules: String,
    pub party: PartyKind,
    /// `false` for `hash off`: the replay asserts the outcome only and
    /// survives rules tuning.
    pub hashed: bool,
    /// [`level_hash`] of the level when the file was recorded. Pinned in every
    /// replay that has an `end` line, `hash off` included: a changed level is
    /// not a tuning change, and the keys no longer mean what they meant.
    pub level_hash: Option<u64>,
    /// `Rules::hash` when the file was recorded; absent with `hash off`.
    pub rules_hash: Option<u64>,
    pub actions: Vec<Command>,
    pub checks: Vec<Check>,
    pub end: Option<End>,
}

/// The rules file every replay recorded so far uses.
pub const STANDARD_RULES_PATH: &str = "assets/data/rules.txt";

impl Replay {
    /// A replay with actions and nothing recorded yet.
    pub fn new(level: &str, rules: &str, party: PartyKind, actions: Vec<Command>) -> Replay {
        Replay {
            level: level.to_string(),
            rules: rules.to_string(),
            party,
            hashed: true,
            level_hash: None,
            rules_hash: None,
            actions,
            checks: Vec::new(),
            end: None,
        }
    }

    /// Parses a replay file. Strict: an unknown line, key or name is an error,
    /// because a typo that is silently skipped would change what is replayed.
    pub fn parse(text: &str) -> Result<Replay, ReplayError> {
        Replay::parse_with(text, true)
    }

    /// Parses a replay without requiring its pins (`level-hash`, `rules-hash`,
    /// the end tick and state). Only `--rerecord` uses it, to rewrite a file
    /// recorded before a pin existed; everything else needs the pins.
    pub fn parse_unpinned(text: &str) -> Result<Replay, ReplayError> {
        Replay::parse_with(text, false)
    }

    fn parse_with(text: &str, require_pins: bool) -> Result<Replay, ReplayError> {
        let mut level = None;
        let mut rules = None;
        let mut party = None;
        let mut hashed = true;
        let mut hash_seen = false;
        let mut level_hash = None;
        let mut rules_hash = None;
        let mut actions: Vec<Command> = Vec::new();
        let mut checks: Vec<Check> = Vec::new();
        let mut end = None;
        let mut started = false;
        let mut body = false;
        for (index, raw) in text.lines().enumerate() {
            let n = index + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if !started {
                if line != MAGIC {
                    return err(n, format!("expected `{MAGIC}` first, got `{line}`"));
                }
                started = true;
                continue;
            }
            if end.is_some() {
                return err(n, "nothing may follow the `end` line");
            }
            let (word, rest) = match line.split_once(char::is_whitespace) {
                Some((w, r)) => (w, r.trim()),
                None => (line, ""),
            };
            let header = matches!(
                word,
                "level" | "rules" | "party" | "hash" | "level-hash" | "rules-hash"
            );
            if header && body {
                return err(
                    n,
                    format!("`{word}` belongs in the header, before the actions"),
                );
            }
            match word {
                "level" => set_once(&mut level, n, word, non_empty(n, word, rest)?)?,
                "rules" => set_once(&mut rules, n, word, non_empty(n, word, rest)?)?,
                "party" => set_once(&mut party, n, word, parse_party(n, rest)?)?,
                "hash" => {
                    if hash_seen {
                        return err(n, "`hash` given twice");
                    }
                    hash_seen = true;
                    if rest != "off" {
                        return err(n, format!("`hash` takes `off`, got `{rest}`"));
                    }
                    hashed = false;
                }
                "level-hash" => set_once(&mut level_hash, n, word, parse_hex(n, rest)?)?,
                "rules-hash" => set_once(&mut rules_hash, n, word, parse_hex(n, rest)?)?,
                "keys" => {
                    body = true;
                    actions.extend(parse_keys(rest).or_else(|m| err(n, m))?);
                }
                "cmd" => {
                    body = true;
                    actions.push(parse_command(n, rest)?);
                }
                "check" => {
                    body = true;
                    if !hashed {
                        return err(n, "a replay with `hash off` has no `check` lines");
                    }
                    let (count, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                    let at: usize = count.parse().or_else(|_| {
                        err(n, format!("`check` needs an action count, got `{count}`"))
                    })?;
                    if at != actions.len() {
                        return err(
                            n,
                            format!("`check {at}` follows {} actions, not {at}", actions.len()),
                        );
                    }
                    if checks.last().is_some_and(|c| c.at >= at) {
                        return err(n, "`check` counts must increase");
                    }
                    let fields = parse_fields(n, tail)?;
                    if let Some((k, _)) = fields.iter().find(|(k, _)| *k != "state") {
                        return err(n, format!("unknown `check` field `{k}`"));
                    }
                    let state = field_hex(n, &fields, "state")?
                        .ok_or(())
                        .or_else(|()| err(n, "`check` needs `state=0x...`"))?;
                    checks.push(Check { at, state });
                }
                "end" => {
                    body = true;
                    let fields = parse_fields(n, rest)?;
                    let outcome = fields
                        .iter()
                        .find(|(k, _)| *k == "outcome")
                        .map(|(_, v)| parse_outcome(n, v))
                        .transpose()?
                        .ok_or(())
                        .or_else(|()| err(n, "`end` needs `outcome=`"))?;
                    let tick = fields
                        .iter()
                        .find(|(k, _)| *k == "tick")
                        .map(|(_, v)| v.parse::<u64>())
                        .transpose()
                        .or_else(|_| err(n, "`tick=` is not a whole number"))?;
                    let state = field_hex(n, &fields, "state")?;
                    for (k, _) in &fields {
                        if !matches!(*k, "outcome" | "tick" | "state") {
                            return err(n, format!("unknown `end` field `{k}`"));
                        }
                    }
                    if !hashed && (tick.is_some() || state.is_some()) {
                        return err(n, "a replay with `hash off` asserts `outcome=` only");
                    }
                    end = Some(End {
                        outcome,
                        tick,
                        state,
                    });
                }
                other => return err(n, format!("unknown line `{other}`")),
            }
        }
        if !started {
            return err(0, format!("empty file, expected `{MAGIC}`"));
        }
        let level = level.ok_or(()).or_else(|()| err(0, "no `level` line"))?;
        let rules = rules.ok_or(()).or_else(|()| err(0, "no `rules` line"))?;
        let party = party.ok_or(()).or_else(|()| err(0, "no `party` line"))?;
        // A hashed replay that has an `end` line pins the run: without the rules
        // hash, the end tick and the end state it would pass on its outcome alone.
        if require_pins && end.is_some() && level_hash.is_none() {
            return err(0, "a replay with an `end` line needs `level-hash`");
        }
        if require_pins
            && hashed
            && let Some(e) = &end
        {
            if rules_hash.is_none() {
                return err(
                    0,
                    "a hashed replay with an `end` line needs `rules-hash` (or `hash off`)",
                );
            }
            if e.tick.is_none() || e.state.is_none() {
                return err(
                    0,
                    "a hashed replay's `end` line needs `tick=` and `state=` (or `hash off`)",
                );
            }
        }
        Ok(Replay {
            level,
            rules,
            party,
            hashed,
            level_hash,
            rules_hash,
            actions,
            checks,
            end,
        })
    }

    /// The canonical text of this replay: `keys` lines split at each `check`,
    /// at most [`CHECK_EVERY`] letters to a line.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(MAGIC);
        out.push('\n');
        out.push_str(&format!("level {}\n", self.level));
        out.push_str(&format!("rules {}\n", self.rules));
        out.push_str(&format!("party {}\n", party_name(self.party)));
        if let Some(h) = self.level_hash {
            out.push_str(&format!("level-hash {}\n", hex(h)));
        }
        if self.hashed {
            if let Some(h) = self.rules_hash {
                out.push_str(&format!("rules-hash {}\n", hex(h)));
            }
        } else {
            out.push_str("hash off\n");
        }
        let mut done = 0;
        for check in &self.checks {
            write_actions(
                &mut out,
                &self.actions[done..check.at.min(self.actions.len())],
            );
            done = check.at.min(self.actions.len());
            out.push_str(&format!("check {} state={}\n", check.at, hex(check.state)));
        }
        write_actions(&mut out, &self.actions[done..]);
        if let Some(end) = &self.end {
            out.push_str(&format!("end outcome={:?}", end.outcome));
            if let Some(t) = end.tick {
                out.push_str(&format!(" tick={t}"));
            }
            if let Some(s) = end.state {
                out.push_str(&format!(" state={}", hex(s)));
            }
            out.push('\n');
        }
        out
    }

    /// This replay with its rules hash, checks and end filled in from `run`
    /// (what the game did). A `hash off` replay records the outcome only.
    pub fn recorded(&self, run: &Run) -> Replay {
        let mut out = self.clone();
        out.checks.clear();
        let last = run.steps.last();
        let outcome = run.game.outcome();
        out.level_hash = Some(level_hash(run.game.level()));
        if self.hashed {
            out.rules_hash = Some(run.game.rules().hash());
            let n = self.actions.len();
            let mut at = CHECK_EVERY;
            while at < n {
                if let Some(step) = run.steps.get(at) {
                    out.checks.push(Check {
                        at,
                        state: step.state,
                    });
                }
                at += CHECK_EVERY;
            }
            out.end = Some(End {
                outcome,
                tick: last.map(|s| s.tick),
                state: last.map(|s| s.state),
            });
        } else {
            out.rules_hash = None;
            out.end = Some(End {
                outcome,
                tick: None,
                state: None,
            });
        }
        out
    }
}

pub(crate) fn write_actions(out: &mut String, actions: &[Command]) {
    let mut letters = String::new();
    for &cmd in actions {
        match command_key(cmd) {
            Some(c) => {
                letters.push(c);
                if letters.len() == CHECK_EVERY {
                    out.push_str(&format!("keys {letters}\n"));
                    letters.clear();
                }
            }
            None => {
                if !letters.is_empty() {
                    out.push_str(&format!("keys {letters}\n"));
                    letters.clear();
                }
                out.push_str(&format!("cmd {}\n", command_name(cmd)));
            }
        }
    }
    if !letters.is_empty() {
        out.push_str(&format!("keys {letters}\n"));
    }
}

pub(crate) fn set_once<T>(
    slot: &mut Option<T>,
    line: usize,
    word: &str,
    value: T,
) -> Result<(), ReplayError> {
    if slot.is_some() {
        return err(line, format!("`{word}` given twice"));
    }
    *slot = Some(value);
    Ok(())
}

pub(crate) fn non_empty(line: usize, word: &str, rest: &str) -> Result<String, ReplayError> {
    if rest.is_empty() {
        return err(line, format!("`{word}` needs a value"));
    }
    Ok(rest.to_string())
}

pub(crate) fn parse_party(line: usize, rest: &str) -> Result<PartyKind, ReplayError> {
    match rest {
        "villagers" => Ok(PartyKind::Villagers),
        "volunteers" => Ok(PartyKind::Volunteers),
        other => err(
            line,
            format!("party is `villagers` or `volunteers`, got `{other}`"),
        ),
    }
}

/// The name of a party kind in a replay file.
pub fn party_name(kind: PartyKind) -> &'static str {
    match kind {
        PartyKind::Villagers => "villagers",
        PartyKind::Volunteers => "volunteers",
    }
}

fn parse_outcome(line: usize, value: &str) -> Result<Outcome, ReplayError> {
    match value {
        "Ongoing" => Ok(Outcome::Ongoing),
        "Extracted" => Ok(Outcome::Extracted),
        "Frozen" => Ok(Outcome::Frozen),
        other => err(line, format!("unknown outcome `{other}`")),
    }
}

/// `0x` and 16 lowercase hex digits.
pub fn hex(v: u64) -> String {
    format!("0x{v:016x}")
}

/// Parses `0x` followed by 1 to 16 hex digits.
pub fn parse_hex(line: usize, value: &str) -> Result<u64, ReplayError> {
    let digits = value.strip_prefix("0x").ok_or(()).or_else(|()| {
        err(
            line,
            format!("`{value}` is not a hash (`0x` and hex digits)"),
        )
    })?;
    if digits.is_empty() || digits.len() > 16 {
        return err(
            line,
            format!("`{value}` is not a hash (1 to 16 hex digits)"),
        );
    }
    u64::from_str_radix(digits, 16).or_else(|_| err(line, format!("`{value}` is not a hash")))
}

pub(crate) fn parse_fields(line: usize, rest: &str) -> Result<Vec<(&str, &str)>, ReplayError> {
    let mut fields: Vec<(&str, &str)> = Vec::new();
    for token in rest.split_whitespace() {
        match token.split_once('=') {
            Some((k, _)) if fields.iter().any(|(seen, _)| *seen == k) => {
                return err(line, format!("`{k}=` given twice"));
            }
            Some((k, v)) if !k.is_empty() => fields.push((k, v)),
            _ => return err(line, format!("`{token}` is not `name=value`")),
        }
    }
    Ok(fields)
}

pub(crate) fn field_hex(
    line: usize,
    fields: &[(&str, &str)],
    name: &str,
) -> Result<Option<u64>, ReplayError> {
    fields
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| parse_hex(line, v))
        .transpose()
}

/// The script letter of a command, or `None` for a command with no letter
/// (written as a `cmd` line).
pub fn command_key(cmd: Command) -> Option<char> {
    match cmd {
        Command::Move(Compass::N) => Some('w'),
        Command::Move(Compass::W) => Some('a'),
        Command::Move(Compass::S) => Some('s'),
        Command::Move(Compass::E) => Some('d'),
        Command::Move(Compass::NW) => Some('q'),
        Command::Move(Compass::NE) => Some('e'),
        Command::Move(Compass::SW) => Some('z'),
        Command::Move(Compass::SE) => Some('c'),
        Command::Wait => Some('.'),
        Command::ToggleThermal => Some('t'),
        Command::Climb => Some('u'),
        Command::Thaw => Some('f'),
    }
}

/// Parses script letters strictly: whitespace is skipped, any other character
/// that is not a script letter is an error (`parse_script` would ignore it).
pub fn parse_keys(keys: &str) -> Result<Vec<Command>, String> {
    let mut out = Vec::new();
    for c in keys.chars().filter(|c| !c.is_whitespace()) {
        match parse_script(&c.to_string()).as_slice() {
            [one] => out.push(*one),
            _ => return Err(format!("`{c}` is not a script letter")),
        }
    }
    Ok(out)
}

/// The `rimedelve_proto` name of a command, as a `cmd` line spells it:
/// `Wait`, `ToggleThermal`, `Climb`, `Thaw` or `Move N`.
pub fn command_name(cmd: Command) -> String {
    match cmd {
        Command::Move(dir) => format!("Move {dir:?}"),
        Command::Wait => "Wait".to_string(),
        Command::ToggleThermal => "ToggleThermal".to_string(),
        Command::Climb => "Climb".to_string(),
        Command::Thaw => "Thaw".to_string(),
    }
}

pub(crate) fn parse_command(line: usize, rest: &str) -> Result<Command, ReplayError> {
    let mut words = rest.split_whitespace();
    let name = words.next().unwrap_or("");
    let cmd = match name {
        "Wait" => Command::Wait,
        "ToggleThermal" => Command::ToggleThermal,
        "Climb" => Command::Climb,
        "Thaw" => Command::Thaw,
        "Move" => {
            let dir = words.next().unwrap_or("");
            match Compass::ALL.iter().find(|c| format!("{c:?}") == dir) {
                Some(&c) => Command::Move(c),
                None => return err(line, format!("`Move` needs a compass name, got `{dir}`")),
            }
        }
        other => return err(line, format!("unknown command `{other}`")),
    };
    if words.next().is_some() {
        return err(line, "too many words after the command");
    }
    Ok(cmd)
}

/// Where the trace of the replay at `path` lives: the same name with `.trace`.
pub fn trace_path(path: &Path) -> std::path::PathBuf {
    path.with_extension("trace")
}

/// The text of the embedded level called `name`, or of a bounded file beneath `root`.
pub fn load_level_text(name: &str, root: &Path) -> Result<String, String> {
    match embedded_level(name) {
        Some(text) => Ok(text.to_string()),
        None => read_inside_root("level", name, root),
    }
}

/// The embedded level called `name`, or the file at `root/name`.
pub fn load_level(name: &str, root: &Path) -> Result<Level, String> {
    let text = load_level_text(name, root)?;
    parse_level(&text).map_err(|e| format!("level {name}: {e}"))
}

/// Reads the text of a file a replay names, only if the name stays inside
/// `root`: it must be relative, hold no `..`, and (after links are resolved)
/// lie under the root. Both replay playback and browser input export accept
/// only regular UTF-8 files up to the text input limit.
pub(crate) fn read_inside_root(what: &str, name: &str, root: &Path) -> Result<String, String> {
    use std::path::Component;
    let relative = Path::new(name);
    if relative.is_absolute()
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!(
            "{what} `{name}` must be a path inside the repository root, relative and with no `..`"
        ));
    }
    let full = root.join(relative);
    let outside = || format!("{what} `{name}` resolves outside the repository root");
    let canonical_root = std::fs::canonicalize(root)
        .map_err(|e| format!("cannot resolve the root {}: {e}", root.display()))?;
    let canonical = std::fs::canonicalize(&full)
        .map_err(|e| format!("cannot read {what} {}: {e}", full.display()))?;
    if !canonical.starts_with(&canonical_root) {
        return Err(outside());
    }
    let metadata = std::fs::metadata(&canonical)
        .map_err(|e| format!("cannot read {what} {}: {e}", full.display()))?;
    if !metadata.is_file() {
        return Err(format!("{what} `{name}` is not a regular file"));
    }
    crate::bounded::read_text_bounded(&canonical, crate::bounded::MAX_TEXT_BYTES)
        .map_err(|e| format!("cannot read {what} `{name}`: {e}"))
}

/// The text of the rules file at `root/path`.
pub fn load_rules_text(path: &str, root: &Path) -> Result<String, String> {
    read_inside_root("rules", path, root)
}

/// The rules file at `root/path`.
pub fn load_rules(path: &str, root: &Path) -> Result<Rules, String> {
    let text = load_rules_text(path, root)?;
    Rules::parse(&text).map_err(|e| format!("rules {path}: line {}: {:?}", e.line, e.kind))
}

/// A short digest of one named part of the game state: the two halves of a
/// 64-bit FNV-1a folded together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub digest: u32,
}

/// FNV-1a over everything a level is, in a fixed order: the size, the walls,
/// the start cell and facing, the exit, the doors, the heat sources and the
/// enemy spawns. A replay pins it, so a changed level reports `LEVEL-CHANGED`.
/// It is the harness's own hash: `Game::state_hash` is untouched.
pub fn level_hash(level: &Level) -> u64 {
    let mut h = Fnv1a::new();
    let pos = |h: &mut Fnv1a, p: Pos| {
        h.write_u16(p.x);
        h.write_u16(p.y);
        h.write_u16(p.z);
    };
    h.write_u16(level.dims.w);
    h.write_u16(level.dims.h);
    h.write_u16(level.dims.d);
    for &solid in &level.solid {
        h.write_u8(u8::from(solid));
    }
    pos(&mut h, level.start);
    h.write_u8(match level.facing {
        Facing::N => 0,
        Facing::E => 1,
        Facing::S => 2,
        Facing::W => 3,
    });
    pos(&mut h, level.exit);
    h.write_u64(level.doors.len() as u64);
    for &d in &level.doors {
        pos(&mut h, d);
    }
    h.write_u64(level.sources.len() as u64);
    for &(p, temp) in &level.sources {
        pos(&mut h, p);
        h.write_i16(temp);
    }
    h.write_u64(level.spawns.len() as u64);
    for &(p, glyph) in &level.spawns {
        pos(&mut h, p);
        h.write(&u32::from(glyph).to_le_bytes());
    }
    // Open sky joins the hash only when a level has any, so every level without a `,` keeps the
    // hash its replays pinned.
    if !level.sky.is_empty() {
        h.write_u64(level.sky.len() as u64);
        for &p in &level.sky {
            pos(&mut h, p);
        }
    }
    // The ruin's features (format v2), each only when present and each behind its own tag byte, so
    // a `~` swapped for an `F` on the same cell still changes the hash, and every single-floor
    // descent level keeps the hash it had.
    let list = |h: &mut Fnv1a, tag: u8, cells: &[Pos]| {
        if !cells.is_empty() {
            h.write_u8(tag);
            h.write_u64(cells.len() as u64);
            for &p in cells {
                pos(h, p);
            }
        }
    };
    if level.floors > 1 {
        h.write_u8(b'f');
        h.write_u8(level.floors);
    }
    if !level.stairs.is_empty() {
        h.write_u8(b'>');
        h.write_u64(level.stairs.len() as u64);
        for s in &level.stairs {
            pos(&mut h, s.from);
            pos(&mut h, s.to);
            h.write_u8(u8::from(s.down));
        }
    }
    list(&mut h, b'~', &level.water);
    list(&mut h, b'F', &level.fuel);
    list(&mut h, b'R', &level.relics);
    list(&mut h, b'V', &level.vents);
    list(&mut h, b'I', &level.ice_blocks);
    let machine: Vec<Pos> = level.boiler.into_iter().collect();
    list(&mut h, b'&', &machine);
    let trigger: Vec<Pos> = level.trigger.into_iter().collect();
    list(&mut h, b'^', &trigger);
    // The ids, only when they are not the reading-order ids every level starts
    // with: a renumbered ruin must not pass as the same level.
    let default_ids = rimedelve_world::LevelIds::reading_order(
        level.doors.len(),
        level.fuel.len(),
        level.relics.len(),
        level.spawns.len(),
        level.ice_blocks.len(),
    )
    .ok();
    if default_ids.as_ref() != Some(&level.ids) {
        h.write_u8(b'#');
        for id in &level.ids.doors {
            h.write_u16(id.0);
        }
        h.write_u8(b'#');
        for id in &level.ids.caches {
            h.write_u16(id.0);
        }
        h.write_u8(b'#');
        for id in &level.ids.relics {
            h.write_u16(id.0);
        }
        h.write_u8(b'#');
        for id in &level.ids.spots {
            h.write_u16(id.0);
        }
        h.write_u8(b'#');
        for id in &level.ids.blocks {
            h.write_u16(id.0);
        }
    }
    h.finish()
}

fn fold(h: u64) -> u32 {
    ((h >> 32) ^ (h & 0xffff_ffff)) as u32
}

fn part(name: &str, f: impl FnOnce(&mut Fnv1a)) -> Part {
    let mut h = Fnv1a::new();
    f(&mut h);
    Part {
        name: name.to_string(),
        digest: fold(h.finish()),
    }
}

fn compass_number(c: Compass) -> u8 {
    Compass::ALL
        .iter()
        .position(|&x| x == c)
        .and_then(|i| u8::try_from(i).ok())
        .unwrap_or(u8::MAX)
}

fn outcome_number(o: Outcome) -> u8 {
    match o {
        Outcome::Ongoing => 0,
        Outcome::Extracted => 1,
        Outcome::Frozen => 2,
    }
}

/// The named parts of the state, in a fixed order, built from the game's
/// public accessors only: the party's pieces, then `contacts` (the last
/// thermal scan), then one `enemy.<id>.k<kind>` part per living enemy in id
/// order (its cell, hp, hunting and aiming). A dead enemy's part is gone, which
/// a divergence report says.
pub fn parts(game: &Game) -> Vec<Part> {
    let (pos, facing) = game.party();
    let dims = game.level().dims;
    let mut out = vec![
        part("sim", |h| h.write_u64(game.sim().hash())),
        part("party", |h| {
            h.write_u16(pos.x);
            h.write_u16(pos.y);
            h.write_u16(pos.z);
            h.write_u8(compass_number(facing));
        }),
        part("torch", |h| h.write_u16(game.torch())),
        part("thermal", |h| h.write_u8(u8::from(game.thermal()))),
        part("members", |h| {
            for m in game.members() {
                h.write_u8(m.warmth);
            }
        }),
        part("seen", |h| {
            for z in 0..dims.d {
                for y in 0..dims.h {
                    for x in 0..dims.w {
                        h.write_u8(u8::from(game.seen(Pos { x, y, z })));
                    }
                }
            }
        }),
        part("outcome", |h| h.write_u8(outcome_number(game.outcome()))),
        part("contacts", |h| {
            for c in game.contacts() {
                h.write_u16(c.id);
                h.write_u8(c.kind);
                h.write_u16(c.pos.x);
                h.write_u16(c.pos.y);
                h.write_u16(c.pos.z);
                h.write_u8(c.signal);
            }
        }),
    ];
    for e in game.enemies() {
        out.push(part(&format!("enemy.{}.k{}", e.id, e.kind), |h| {
            h.write_u16(e.pos.x);
            h.write_u16(e.pos.y);
            h.write_u16(e.pos.z);
            h.write_u8(e.hp);
            h.write_u8(u8::from(e.hunting));
            h.write_u8(u8::from(e.aiming));
        }));
    }
    out
}

/// What a part is called in a divergence line: `enemy.2.k1` reads
/// `enemy id 2 kind 1 (Spitter)`, the kind named from the rules; any other
/// part keeps its name.
pub fn part_label(name: &str, rules: &Rules) -> String {
    let mut pieces = name.split('.');
    if let (Some("enemy"), Some(id), Some(kind), None) =
        (pieces.next(), pieces.next(), pieces.next(), pieces.next())
        && let Some(index) = kind.strip_prefix('k').and_then(|k| k.parse::<usize>().ok())
    {
        let kind_name = rules.enemies.get(index).map_or_else(String::new, |k| {
            let mut chars = k.name.chars();
            let first: String = chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .collect();
            format!(" ({first}{})", chars.as_str())
        });
        return format!("enemy id {id} kind {index}{kind_name}");
    }
    name.to_string()
}

/// A readable line about the game, written after `#` in a trace so a diff of
/// two traces reads without a decoder. Never compared.
pub fn summary(game: &Game) -> String {
    let (pos, facing) = game.party();
    let [a, b, c] = game.members();
    let enemies: Vec<String> = game
        .enemies()
        .iter()
        .map(|e| format!("{}@{},{}:{}", e.id, e.pos.x, e.pos.y, e.hp))
        .collect();
    format!(
        "pos={},{},{} {:?} torch={} warmth={},{},{} thermal={} {:?} contacts={} enemies=[{}]",
        pos.x,
        pos.y,
        pos.z,
        facing,
        game.torch(),
        a.warmth,
        b.warmth,
        c.warmth,
        if game.thermal() { "on" } else { "off" },
        game.outcome(),
        game.contacts().len(),
        enemies.join(" ")
    )
}

/// The state after one action (index 0: before any action).
#[derive(Debug, Clone)]
pub struct Step {
    /// How many actions have run: 0 for the start.
    pub action: usize,
    pub tick: u64,
    pub state: u64,
    pub parts: Vec<Part>,
    pub summary: String,
    /// What this action reported. Empty for the start.
    pub events: Vec<Event>,
}

/// A replay played from the start.
pub struct Run {
    pub game: Game,
    /// `steps[0]` is the start; `steps[n]` is the state after `n` actions.
    pub steps: Vec<Step>,
}

pub(crate) fn step_of(game: &Game, action: usize, events: Vec<Event>) -> Step {
    Step {
        action,
        tick: game.sim().tick(),
        state: game.state_hash(),
        parts: parts(game),
        summary: summary(game),
        events,
    }
}

/// Plays `actions` on a fresh game and records every step.
pub fn play(
    level: Level,
    rules: Rules,
    party: PartyKind,
    actions: &[Command],
) -> Result<Run, GameError> {
    let mut game = Game::with_party(level, rules, party)?;
    let mut steps = Vec::with_capacity(actions.len() + 1);
    steps.push(step_of(&game, 0, Vec::new()));
    for (i, &cmd) in actions.iter().enumerate() {
        let events = game.apply(cmd);
        steps.push(step_of(&game, i + 1, events));
    }
    Ok(Run { game, steps })
}

/// Plays a replay's actions on the level and rules it names, loaded from `root`.
pub fn play_replay(replay: &Replay, root: &Path) -> Result<Run, String> {
    let level = load_level(&replay.level, root)?;
    let rules = load_rules(&replay.rules, root)?;
    play(level, rules, replay.party, &replay.actions).map_err(|e| e.to_string())
}

/// One line per step: the action count, the tick, the state hash and a digest
/// per part, then the readable summary after `#`.
pub fn trace_text(run: &Run) -> String {
    let mut out = String::new();
    out.push_str(TRACE_MAGIC);
    out.push('\n');
    for step in &run.steps {
        out.push_str(&format!(
            "{} tick={} state={}",
            step.action,
            step.tick,
            hex(step.state)
        ));
        for p in &step.parts {
            out.push_str(&format!(" {}={:08x}", p.name, p.digest));
        }
        out.push_str(&format!(" # {}\n", step.summary));
    }
    out
}

/// A recorded trace line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceLine {
    pub action: usize,
    pub tick: u64,
    pub state: u64,
    pub parts: Vec<Part>,
}

/// A parsed trace file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    pub lines: Vec<TraceLine>,
}

impl Trace {
    pub fn parse(text: &str) -> Result<Trace, ReplayError> {
        let mut lines = Vec::new();
        let mut started = false;
        for (index, raw) in text.lines().enumerate() {
            let n = index + 1;
            let body = raw.split('#').next().unwrap_or("").trim();
            if body.is_empty() {
                continue;
            }
            if !started {
                if body != TRACE_MAGIC {
                    return err(n, format!("expected `{TRACE_MAGIC}` first, got `{body}`"));
                }
                started = true;
                continue;
            }
            let (first, tail) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
            let action: usize = first
                .parse()
                .or_else(|_| err(n, "a trace line starts with the action count"))?;
            if action != lines.len() {
                return err(n, format!("expected action {}, got {action}", lines.len()));
            }
            let fields = parse_fields(n, tail)?;
            let mut tick = None;
            let mut state = None;
            let mut parts = Vec::new();
            for (k, v) in fields {
                match k {
                    "tick" => {
                        tick = Some(
                            v.parse::<u64>()
                                .or_else(|_| err(n, "`tick=` is not a whole number"))?,
                        );
                    }
                    "state" => state = Some(parse_hex(n, v)?),
                    name => {
                        let digest = u32::from_str_radix(v, 16)
                            .or_else(|_| err(n, format!("`{name}={v}` is not 8 hex digits")))?;
                        parts.push(Part {
                            name: name.to_string(),
                            digest,
                        });
                    }
                }
            }
            lines.push(TraceLine {
                action,
                tick: tick.ok_or(()).or_else(|()| err(n, "no `tick=`"))?,
                state: state.ok_or(()).or_else(|()| err(n, "no `state=`"))?,
                parts,
            });
        }
        if !started {
            return err(0, format!("empty file, expected `{TRACE_MAGIC}`"));
        }
        Ok(Trace { lines })
    }
}

/// The result of comparing a run with what its replay recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass {
        actions: usize,
        checks: usize,
    },
    /// The rules file changed since the replay was recorded. Nothing else is
    /// claimed about hashes: every state hash includes the rules hash, so none
    /// is comparable. The outcome carries no rules hash, so it is still
    /// compared: `outcome` is `(recorded, now)` when it changed too.
    RulesChanged {
        recorded: u64,
        now: u64,
        outcome: Option<(Outcome, Outcome)>,
    },
    /// The level changed since the replay was recorded (its [`level_hash`]
    /// differs): the keys no longer mean what they meant, so nothing else is
    /// compared. Not a tuning change: re-record on purpose or restore the level.
    LevelChanged {
        recorded: u64,
        now: u64,
    },
    /// The behaviour differs. `action` and `tick` name the first divergence
    /// when it is known; `headline` is the one line to print.
    Failed {
        action: Option<usize>,
        tick: Option<u64>,
        headline: String,
    },
}

fn names(list: &[String]) -> String {
    list.join(", ")
}

/// The actions a divergence lies in, given the last checkpoint that matched
/// (`after`, 0 being the initial state) and the one that failed (`to`).
/// Action 0 is the initial state, never an action: `window(0, 0)` is the
/// start, and a single action reads `action N`, not `N..N`.
fn window(after: usize, to: usize) -> String {
    if to == 0 {
        "the initial state, before any action".to_string()
    } else if after + 1 >= to {
        format!("action {to}")
    } else {
        format!("actions {}..{to}", after + 1)
    }
}

/// The first step where `run` and `trace` differ, as a headline, or `None`.
fn first_trace_divergence(run: &Run, trace: &Trace) -> Option<(usize, u64, String)> {
    first_divergence_in(&run.steps, run.game.rules(), trace)
}

/// [`first_trace_divergence`] on the steps and the rules alone, for a descent of a campaign
/// replay, whose game was handed to the campaign when it ended.
pub(crate) fn first_divergence_in(
    steps: &[Step],
    rules: &Rules,
    trace: &Trace,
) -> Option<(usize, u64, String)> {
    for (step, line) in steps.iter().zip(&trace.lines) {
        let mut differ: Vec<String> = Vec::new();
        let mut equal: Vec<String> = Vec::new();
        for p in &step.parts {
            let label = part_label(&p.name, rules);
            match line.parts.iter().find(|q| q.name == p.name) {
                Some(q) if q.digest == p.digest => equal.push(label),
                _ => differ.push(label),
            }
        }
        for q in &line.parts {
            if !step.parts.iter().any(|p| p.name == q.name) {
                differ.push(format!("{} (gone)", part_label(&q.name, rules)));
            }
        }
        let tick_differs = step.tick != line.tick;
        if differ.is_empty() && !tick_differs && step.state == line.state {
            continue;
        }
        let at = if step.action == 0 {
            "at the start, before any action".to_string()
        } else {
            format!("at action {} (tick {})", step.action, step.tick)
        };
        let mut what = Vec::new();
        if tick_differs {
            what.push(format!("tick {} became {}", line.tick, step.tick));
        }
        if differ.is_empty() {
            what.push(if step.state == line.state {
                "no part differs".to_string()
            } else {
                "state differs but no part does (unattributed)".to_string()
            });
        } else {
            let verb = if differ.len() == 1 {
                "differs"
            } else {
                "differ"
            };
            what.push(format!("{} {verb}", names(&differ)));
        }
        if !equal.is_empty() {
            what.push(format!("{} equal", names(&equal)));
        }
        return Some((
            step.action,
            step.tick,
            format!("first divergence {at}: {}", what.join("; ")),
        ));
    }
    None
}

/// Compares `run` with `replay` and the optional `trace`. The rules hash is
/// compared before any state, so a tuning change reports as `RulesChanged`.
pub fn check(replay: &Replay, run: &Run, trace: Option<&Trace>) -> Verdict {
    let Some(end) = replay.end else {
        return Verdict::Failed {
            action: None,
            tick: None,
            headline: "the replay has no `end` line".to_string(),
        };
    };
    // The level's identity first: a changed level makes every later comparison
    // meaningless, whether or not the replay is hashed.
    let now_level = level_hash(run.game.level());
    if let Some(recorded) = replay.level_hash
        && recorded != now_level
    {
        return Verdict::LevelChanged {
            recorded,
            now: now_level,
        };
    }
    let now_rules = run.game.rules().hash();
    let outcome = run.game.outcome();
    let outcome_note = (outcome != end.outcome).then(|| {
        format!(
            "outcome is {outcome:?}, the replay expects {:?}",
            end.outcome
        )
    });
    if replay.hashed
        && let Some(recorded) = replay.rules_hash
        && recorded != now_rules
    {
        return Verdict::RulesChanged {
            recorded,
            now: now_rules,
            outcome: (outcome != end.outcome).then_some((end.outcome, outcome)),
        };
    }
    let last = run.steps.last();
    if !replay.hashed {
        return match outcome_note {
            Some(headline) => Verdict::Failed {
                action: None,
                tick: last.map(|s| s.tick),
                headline,
            },
            None => Verdict::Pass {
                actions: replay.actions.len(),
                checks: 0,
            },
        };
    }
    let mut failing: Option<String> = None;
    let mut window_start = 0;
    for c in &replay.checks {
        match run.steps.get(c.at) {
            Some(step) if step.state == c.state => window_start = c.at,
            Some(step) => {
                failing = Some(format!(
                    "checkpoint {} state is {}, the replay expects {} (divergence in {})",
                    c.at,
                    hex(step.state),
                    hex(c.state),
                    window(window_start, c.at)
                ));
                break;
            }
            None => {
                failing = Some(format!("`check {}` is past the last action", c.at));
                break;
            }
        }
    }
    if failing.is_none()
        && let Some(last) = last
        && (end.tick.is_some_and(|t| t != last.tick) || end.state.is_some_and(|s| s != last.state))
    {
        let expected = format!(
            "tick {} state {}",
            end.tick.map_or_else(|| "-".to_string(), |t| t.to_string()),
            end.state.map_or_else(|| "-".to_string(), hex)
        );
        failing = Some(
            if window_start == last.action && !replay.checks.is_empty() {
                // The last checkpoint is the last action and it matched: the only
                // thing in conflict is the end line itself, so say that.
                format!(
                    "the end line expects {expected}, but the run at action {} is tick {} state {} \
                 and `check {}` already matches that state: the end line disagrees with its own check",
                    last.action,
                    last.tick,
                    hex(last.state),
                    window_start
                )
            } else {
                format!(
                    "the end is tick {} state {}, the replay expects {expected} (divergence in {})",
                    last.tick,
                    hex(last.state),
                    window(window_start, last.action)
                )
            },
        );
    }
    // An outcome that differs is a failure whatever else agrees, and the
    // first divergence (when a trace can name it) comes before it.
    if let Some(note) = &outcome_note {
        failing = Some(match failing {
            Some(f) => format!("{f}; {note}"),
            None => note.clone(),
        });
    }
    let traced = trace.and_then(|t| first_trace_divergence(run, t));
    let trace_complete = trace.is_some_and(|t| t.lines.len() == run.steps.len());
    match (failing, traced) {
        (failing, Some((action, tick, headline))) => Verdict::Failed {
            action: Some(action),
            tick: Some(tick),
            headline: match outcome_note.filter(|_| failing.is_some()) {
                Some(note) => format!("{headline}; {note}"),
                None => headline,
            },
        },
        (Some(headline), None) => Verdict::Failed {
            action: None,
            tick: None,
            headline: match trace {
                Some(_) if trace_complete => {
                    format!("{headline}; the trace agrees with this run, so it is stale")
                }
                Some(_) => format!("{headline}; the trace is shorter or longer than the run"),
                None => format!("{headline}; no trace to name the action"),
            },
        },
        (None, None) => {
            if trace.is_some() && !trace_complete {
                Verdict::Failed {
                    action: None,
                    tick: None,
                    headline: "the trace has a different number of lines than the run".to_string(),
                }
            } else {
                Verdict::Pass {
                    actions: replay.actions.len(),
                    checks: replay.checks.len(),
                }
            }
        }
    }
}

/// A text picture of the game for a divergence report: `#` wall, `.` floor,
/// `E` exit, `D` door, `*` heat source, `@` the party. Cells the torch never
/// lit are blank.
pub fn frame_text(game: &Game) -> String {
    let level = game.level();
    let dims = level.dims;
    let (party, _) = game.party();
    let mut out = String::new();
    for y in 0..dims.h {
        let mut row = String::new();
        for x in 0..dims.w {
            let pos = Pos { x, y, z: party.z };
            let glyph = if pos == party {
                '@'
            } else if !game.seen(pos) {
                ' '
            } else if dims
                .index(pos)
                .and_then(|i| level.solid.get(i))
                .copied()
                .unwrap_or(false)
            {
                '#'
            } else if pos == level.exit {
                'E'
            } else if level.doors.contains(&pos) {
                'D'
            } else if level.sources.iter().any(|(p, _)| *p == pos) {
                '*'
            } else if level.sky.contains(&pos) {
                ','
            } else {
                '.'
            };
            row.push(glyph);
        }
        out.push_str(row.trim_end());
        out.push('\n');
    }
    out
}

/// The text frames of the actual run just before and at `action`, for the
/// lines under a divergence headline.
pub fn frames_around(
    run_steps: &[Step],
    replay: &Replay,
    root: &Path,
    action: usize,
) -> Result<String, String> {
    let level = load_level(&replay.level, root)?;
    let rules = load_rules(&replay.rules, root)?;
    let mut out = String::new();
    for n in [action.saturating_sub(1), action] {
        let upto = replay.actions.get(..n).unwrap_or(&replay.actions);
        let run =
            play(level.clone(), rules.clone(), replay.party, upto).map_err(|e| e.to_string())?;
        let shown = run_steps
            .get(n)
            .map_or_else(String::new, |s| s.summary.clone());
        out.push_str(&format!("actual frame after action {n} ({shown})\n"));
        out.push_str(&frame_text(&run.game));
        if n == action {
            break;
        }
    }
    Ok(out)
}

pub mod campaign;
pub mod surface;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_campaign;
#[cfg(test)]
mod tests_descent;
