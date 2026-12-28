//! Replay format 2: a campaign of descents.
//!
//! A format 1 replay is one descent of one level. A ruin is not: a party that froze leaves a
//! marker, a door that was melted stays melted, a cache that was taken waits to be restocked. A
//! format 2 replay is a list of descents on one ruin and one campaign. [`play`] plays them in
//! order: `Campaign::begin_descent`, the commands, `Campaign::finish_descent`.
//!
//! ```text
//! rimedelve-replay 2
//! ruin assets/levels/fixtures/rescuex/ruin.txt
//! rules assets/data/rules.txt
//! ruin-hash 0x....
//! rules-hash 0x....
//! campaign-start 0x....
//! descent party=villagers options=default
//! keys dddddddd..
//! check 10 state=0x....
//! keys ....
//! end outcome=Frozen tick=.. state=0x.... campaign=0x....
//! descent party=volunteers options=torch=150
//! keys dddddddu
//! end outcome=Extracted tick=.. state=0x.... campaign=0x....
//! campaign state=0x....
//! ```
//!
//! `options=` is `default` or a comma list of `torch=PERCENT`, `floor=N` and
//! `spots=none` or `spots=ID+ID`, the three fields of `DescentOptions`. A descent that
//! cannot begin (too few villagers would stay at home, or an enemy spot does not exist) is an
//! error of the replay, not a descent. The trace beside it holds, for each descent, the same
//! per-action lines as a format 1 trace under a `descent N` line and the campaign hash after it.
//! Format 1 files are read by [`super::Replay`], and [`surface`] describes the extra lines of a
//! replay with a settlement.
//!
//! Integers only and no hash map: a run gives the same bytes on every machine.

use std::path::{Path, PathBuf};

use rimedelve_game::{
    Campaign, Command, Content, DescentOptions, DescentReport, Level, Outcome, PartyKind, Rules,
};
use rimedelve_world::SpotId;
use rimedelve_world::ruin::{parse_manifest, parse_ruin};

use super::surface::{self, Start, Step as SurfaceStep};
use super::{
    Check, ReplayError, Step, Trace, Verdict, err, field_hex, first_divergence_in, hex, level_hash,
    non_empty, parse_command, parse_fields, parse_hex, parse_keys, parse_party, party_name,
    set_once, step_of, write_actions,
};

/// The first line of every format 2 replay.
pub const MAGIC: &str = "rimedelve-replay 2";
/// The first line of every format 2 trace.
pub const TRACE_MAGIC: &str = "rimedelve-trace 2";

/// Whether `text` is a format 2 replay: its first line (comments and blanks skipped) is
/// [`MAGIC`].
pub fn is_campaign(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        == Some(MAGIC)
}

// ---- the ruin's files --------------------------------------------------------------

/// The manifest path of a ruin that has a short name.
pub fn ruin_alias(name: &str) -> Option<&'static str> {
    match name {
        "ruin" => Some("assets/levels/ruin/ruin.txt"),
        "rescuex" => Some("assets/levels/fixtures/rescuex/ruin.txt"),
        _ => None,
    }
}

/// A ruin as the files hold it: the manifest, the floors, the ids, and the level they make.
#[derive(Debug, Clone)]
pub struct RuinFiles {
    /// The path the manifest was read from, as named relative to the root.
    pub path: String,
    pub manifest: String,
    /// `(floor name, file name, text)` in manifest order.
    pub floors: Vec<(String, String, String)>,
    /// `(file name, text)` of the ids file, when the manifest names one.
    pub ids: Option<(String, String)>,
    pub level: Level,
}

impl RuinFiles {
    /// Reads the ruin `name` (a short name or a path from `root`; an absolute path is read
    /// as it is). With `confined` the manifest and every file it names must be relative,
    /// hold no `..` and lie under `root`: a replay may not
    /// read a file outside the repository.
    pub fn load(name: &str, root: &Path, confined: bool) -> Result<RuinFiles, String> {
        let path = ruin_alias(name).unwrap_or(name).to_string();
        let read = |what: &str, file: &str| -> Result<String, String> {
            if confined {
                super::read_inside_root(what, file, root)
            } else {
                crate::bounded::read_explicit_text(&root.join(file), crate::bounded::MAX_TEXT_BYTES)
                    .map_err(|e| format!("{what}: {e}"))
            }
        };
        let manifest = read("ruin manifest", &path)?;
        let parsed = parse_manifest(&manifest).map_err(|e| format!("ruin {path}: {e}"))?;
        let dir: PathBuf = Path::new(&path)
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        let read_entry = |what: &str, file: &str| {
            crate::validate::manifest_file(&root.join(&dir), file)?;
            read(what, &dir.join(file).to_string_lossy())
        };
        let mut floors = Vec::new();
        for (floor, file) in &parsed.floors {
            floors.push((floor.clone(), file.clone(), read_entry("floor", file)?));
        }
        let ids = match &parsed.ids {
            Some(file) => Some((file.clone(), read_entry("ids file", file)?)),
            None => None,
        };
        let level = {
            let read_floor = |file: &str| {
                floors
                    .iter()
                    .find(|(_, f, _)| f == file)
                    .map(|(_, _, text)| text.clone())
            };
            parse_ruin(
                &manifest,
                ids.as_ref().map(|(_, text)| text.as_str()),
                &read_floor,
            )
            .map_err(|e| format!("ruin {path}: {e}"))?
        };
        Ok(RuinFiles {
            path,
            manifest,
            floors,
            ids,
            level,
        })
    }
}

// ---- options -------------------------------------------------------------------------

/// The text of `options=`: `default`, or the fields that are not the default, comma
/// separated.
pub fn options_text(options: &DescentOptions) -> String {
    let mut parts: Vec<String> = Vec::new();
    if options.torch_percent != 100 {
        parts.push(format!("torch={}", options.torch_percent));
    }
    if let Some(n) = options.floor_limit {
        parts.push(format!("floor={n}"));
    }
    if let Some(spots) = &options.enemy_spots {
        if spots.is_empty() {
            parts.push("spots=none".to_string());
        } else {
            let ids: Vec<String> = spots.iter().map(|s| s.0.to_string()).collect();
            parts.push(format!("spots={}", ids.join("+")));
        }
    }
    if parts.is_empty() {
        "default".to_string()
    } else {
        parts.join(",")
    }
}

/// Parses the text [`options_text`] writes. Strict: an unknown key is an error.
pub fn parse_options(text: &str) -> Result<DescentOptions, String> {
    let mut out = DescentOptions::default();
    if text == "default" {
        return Ok(out);
    }
    for part in text.split(',') {
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| format!("`{part}` is not `key=value`"))?;
        match key {
            "torch" => {
                out.torch_percent = value
                    .parse()
                    .map_err(|_| format!("torch= wants a whole percent, got `{value}`"))?;
            }
            "floor" => {
                out.floor_limit = Some(
                    value
                        .parse()
                        .map_err(|_| format!("floor= wants a floor number, got `{value}`"))?,
                );
            }
            "spots" if value == "none" => out.enemy_spots = Some(Vec::new()),
            "spots" => {
                let mut ids = Vec::new();
                for id in value.split('+') {
                    ids.push(SpotId(
                        id.parse()
                            .map_err(|_| format!("spots= wants spot ids, got `{id}`"))?,
                    ));
                }
                out.enemy_spots = Some(ids);
            }
            other => return Err(format!("unknown option `{other}` (torch, floor, spots)")),
        }
    }
    Ok(out)
}

// ---- the file ------------------------------------------------------------------------

/// What a descent of a replay expects at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockEnd {
    pub outcome: Outcome,
    pub tick: u64,
    pub state: u64,
    /// The campaign's hash after the descent was finished.
    pub campaign: u64,
}

/// One descent of a replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub party: PartyKind,
    pub options: DescentOptions,
    pub actions: Vec<Command>,
    pub checks: Vec<Check>,
    pub end: Option<BlockEnd>,
    /// The surface steps before this descent (a replay with a `surface` only).
    pub before: Vec<SurfaceStep>,
}

impl Block {
    /// A descent with nothing recorded and no surface step before it.
    pub fn new(party: PartyKind, options: DescentOptions, actions: Vec<Command>) -> Block {
        Block {
            party,
            options,
            actions,
            checks: Vec::new(),
            end: None,
            before: Vec::new(),
        }
    }
}

/// A parsed format 2 replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignReplay {
    /// A short name or a path from the repository root.
    pub ruin: String,
    pub rules: String,
    pub ruin_hash: Option<u64>,
    pub rules_hash: Option<u64>,
    /// The hash of the campaign the replay starts from: `Campaign::new`, or with a `surface` line
    /// `Campaign::new_first` or `Campaign::new_settled`.
    pub start: Option<u64>,
    pub blocks: Vec<Block>,
    /// The campaign's hash after the last descent or surface step.
    pub last: Option<u64>,
    /// The settlement the replay plays on, when it has one.
    pub surface: Option<surface::Header>,
    /// The surface steps after the last descent.
    pub after: Vec<SurfaceStep>,
}

impl CampaignReplay {
    /// A replay of `blocks` with nothing recorded yet.
    pub fn new(ruin: &str, rules: &str, blocks: Vec<Block>) -> CampaignReplay {
        CampaignReplay {
            ruin: ruin.to_string(),
            rules: rules.to_string(),
            ruin_hash: None,
            rules_hash: None,
            start: None,
            blocks,
            last: None,
            surface: None,
            after: Vec::new(),
        }
    }

    /// Parses a format 2 replay. Strict, like format 1: an unknown line or key is an error.
    pub fn parse(text: &str) -> Result<CampaignReplay, ReplayError> {
        let (mut ruin, mut rules) = (None, None);
        let (mut ruin_hash, mut rules_hash, mut start, mut last) = (None, None, None, None);
        let mut blocks: Vec<Block> = Vec::new();
        let mut started = false;
        // A settlement, and the surface steps waiting for the next descent.
        let (mut map, mut ids, mut map_hash, mut first) = (None, None, None, None);
        let mut pending: Vec<SurfaceStep> = Vec::new();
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
            if last.is_some() {
                return err(n, "nothing may follow the `campaign` line");
            }
            let (word, rest) = match line.split_once(char::is_whitespace) {
                Some((w, r)) => (w, r.trim()),
                None => (line, ""),
            };
            let header = matches!(
                word,
                "ruin"
                    | "rules"
                    | "ruin-hash"
                    | "rules-hash"
                    | "campaign-start"
                    | "surface"
                    | "surface-ids"
                    | "surface-hash"
                    | "settlement"
            );
            if header && !blocks.is_empty() {
                return err(
                    n,
                    format!("`{word}` belongs in the header, before the first descent"),
                );
            }
            match word {
                "ruin" => set_once(&mut ruin, n, word, non_empty(n, word, rest)?)?,
                "rules" => set_once(&mut rules, n, word, non_empty(n, word, rest)?)?,
                "ruin-hash" => set_once(&mut ruin_hash, n, word, parse_hex(n, rest)?)?,
                "rules-hash" => set_once(&mut rules_hash, n, word, parse_hex(n, rest)?)?,
                "campaign-start" => set_once(&mut start, n, word, parse_hex(n, rest)?)?,
                "surface" => set_once(&mut map, n, word, non_empty(n, word, rest)?)?,
                "surface-ids" => set_once(&mut ids, n, word, non_empty(n, word, rest)?)?,
                "surface-hash" => set_once(&mut map_hash, n, word, parse_hex(n, rest)?)?,
                "settlement" => {
                    let which = match rest {
                        "first" => Start::First,
                        "settled" => Start::Settled,
                        other => {
                            return err(
                                n,
                                format!("`settlement` is first or settled, got `{other}`"),
                            );
                        }
                    };
                    set_once(&mut first, n, word, which)?;
                }
                w if surface::is_step_word(w) => {
                    if map.is_none() {
                        return err(
                            n,
                            format!(
                                "`{w}` is a surface step: the replay needs a `surface` line first"
                            ),
                        );
                    }
                    pending.push(SurfaceStep::parse(n, w, rest)?);
                }
                "descent" => {
                    let fields = parse_fields(n, rest)?;
                    let party = fields
                        .iter()
                        .find(|(k, _)| *k == "party")
                        .map(|(_, v)| parse_party(n, v))
                        .transpose()?
                        .ok_or(())
                        .or_else(|()| err(n, "`descent` needs `party=`"))?;
                    let options = match fields.iter().find(|(k, _)| *k == "options") {
                        Some((_, v)) => parse_options(v).or_else(|m| err(n, m))?,
                        None => DescentOptions::default(),
                    };
                    if let Some((k, _)) = fields
                        .iter()
                        .find(|(k, _)| !matches!(*k, "party" | "options"))
                    {
                        return err(n, format!("unknown `descent` field `{k}`"));
                    }
                    let mut block = Block::new(party, options, Vec::new());
                    block.before = std::mem::take(&mut pending);
                    blocks.push(block);
                }
                "keys" | "cmd" | "check" | "end" => {
                    if !pending.is_empty() {
                        return err(
                            n,
                            format!(
                                "`{word}` follows a surface step: a `descent` line must come first"
                            ),
                        );
                    }
                    let Some(block) = blocks.last_mut() else {
                        return err(n, format!("`{word}` needs a `descent` line before it"));
                    };
                    if block.end.is_some() {
                        return err(n, "nothing may follow a descent's `end` line");
                    }
                    match word {
                        "keys" => block
                            .actions
                            .extend(parse_keys(rest).or_else(|m| err(n, m))?),
                        "cmd" => block.actions.push(parse_command(n, rest)?),
                        "check" => {
                            let (count, tail) =
                                rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                            let at: usize = count.parse().or_else(|_| {
                                err(n, format!("`check` needs an action count, got `{count}`"))
                            })?;
                            if at != block.actions.len() {
                                return err(
                                    n,
                                    format!(
                                        "`check {at}` follows {} actions, not {at}",
                                        block.actions.len()
                                    ),
                                );
                            }
                            if block.checks.last().is_some_and(|c| c.at >= at) {
                                return err(n, "`check` counts must increase");
                            }
                            let fields = parse_fields(n, tail)?;
                            if let Some((k, _)) = fields.iter().find(|(k, _)| *k != "state") {
                                return err(n, format!("unknown `check` field `{k}`"));
                            }
                            let state = field_hex(n, &fields, "state")?
                                .ok_or(())
                                .or_else(|()| err(n, "`check` needs `state=0x...`"))?;
                            block.checks.push(Check { at, state });
                        }
                        _ => {
                            let fields = parse_fields(n, rest)?;
                            for (k, _) in &fields {
                                if !matches!(*k, "outcome" | "tick" | "state" | "campaign") {
                                    return err(n, format!("unknown `end` field `{k}`"));
                                }
                            }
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
                                .or_else(|_| err(n, "`tick=` is not a whole number"))?
                                .ok_or(())
                                .or_else(|()| err(n, "`end` needs `tick=`"))?;
                            let state = field_hex(n, &fields, "state")?
                                .ok_or(())
                                .or_else(|()| err(n, "`end` needs `state=0x...`"))?;
                            let campaign = field_hex(n, &fields, "campaign")?
                                .ok_or(())
                                .or_else(|()| err(n, "`end` needs `campaign=0x...`"))?;
                            block.end = Some(BlockEnd {
                                outcome,
                                tick,
                                state,
                                campaign,
                            });
                        }
                    }
                }
                "campaign" => {
                    let fields = parse_fields(n, rest)?;
                    if let Some((k, _)) = fields.iter().find(|(k, _)| *k != "state") {
                        return err(n, format!("unknown `campaign` field `{k}`"));
                    }
                    last = Some(
                        field_hex(n, &fields, "state")?
                            .ok_or(())
                            .or_else(|()| err(n, "`campaign` needs `state=0x...`"))?,
                    );
                }
                other => return err(n, format!("unknown line `{other}`")),
            }
        }
        if !started {
            return err(0, format!("empty file, expected `{MAGIC}`"));
        }
        let ruin = ruin.ok_or(()).or_else(|()| err(0, "no `ruin` line"))?;
        let rules = rules.ok_or(()).or_else(|()| err(0, "no `rules` line"))?;
        if blocks.is_empty() {
            return err(0, "a replay needs at least one `descent`");
        }
        let ended = blocks.iter().any(|b| b.end.is_some());
        if ended && (ruin_hash.is_none() || rules_hash.is_none() || start.is_none()) {
            return err(
                0,
                "a replay with an `end` line needs `ruin-hash`, `rules-hash` and `campaign-start`",
            );
        }
        if blocks.iter().any(|b| b.end.is_none()) && ended {
            return err(0, "every descent needs an `end` line, or none does");
        }
        if ended && last.is_none() {
            return err(
                0,
                "a replay with `end` lines needs a closing `campaign state=` line",
            );
        }
        let surface = match (map, ids, first) {
            (None, None, None) => None,
            (Some(map), Some(ids), Some(start)) => Some(surface::Header {
                map,
                ids,
                hash: map_hash,
                start,
            }),
            _ => {
                return err(
                    0,
                    "a replay with a settlement needs `surface`, `surface-ids` and `settlement`",
                );
            }
        };
        if surface.is_none() && map_hash.is_some() {
            return err(0, "`surface-hash` needs a `surface` line");
        }
        Ok(CampaignReplay {
            ruin,
            rules,
            ruin_hash,
            rules_hash,
            start,
            blocks,
            last,
            surface,
            after: pending,
        })
    }

    /// The canonical text of this replay.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(MAGIC);
        out.push('\n');
        out.push_str(&format!("ruin {}\n", self.ruin));
        out.push_str(&format!("rules {}\n", self.rules));
        if let Some(h) = self.ruin_hash {
            out.push_str(&format!("ruin-hash {}\n", hex(h)));
        }
        if let Some(h) = self.rules_hash {
            out.push_str(&format!("rules-hash {}\n", hex(h)));
        }
        if let Some(h) = self.start {
            out.push_str(&format!("campaign-start {}\n", hex(h)));
        }
        if let Some(s) = &self.surface {
            out.push_str(&format!("surface {}\n", s.map));
            out.push_str(&format!("surface-ids {}\n", s.ids));
            if let Some(h) = s.hash {
                out.push_str(&format!("surface-hash {}\n", hex(h)));
            }
            out.push_str(&format!("settlement {}\n", s.start.name()));
        }
        for block in &self.blocks {
            for step in &block.before {
                out.push_str(&step.text());
                out.push('\n');
            }
            out.push_str(&format!(
                "descent party={} options={}\n",
                party_name(block.party),
                options_text(&block.options)
            ));
            let mut done = 0;
            for check in &block.checks {
                let upto = check.at.min(block.actions.len());
                write_actions(&mut out, &block.actions[done..upto]);
                done = upto;
                out.push_str(&format!("check {} state={}\n", check.at, hex(check.state)));
            }
            write_actions(&mut out, &block.actions[done..]);
            if let Some(e) = &block.end {
                out.push_str(&format!(
                    "end outcome={:?} tick={} state={} campaign={}\n",
                    e.outcome,
                    e.tick,
                    hex(e.state),
                    hex(e.campaign)
                ));
            }
        }
        for step in &self.after {
            out.push_str(&step.text());
            out.push('\n');
        }
        if let Some(h) = self.last {
            out.push_str(&format!("campaign state={}\n", hex(h)));
        }
        out
    }

    /// This replay with its hashes, checks and ends filled in from `run`.
    pub fn recorded(&self, run: &CampaignRun) -> CampaignReplay {
        let mut out = self.clone();
        out.ruin_hash = Some(run.ruin_hash);
        out.rules_hash = Some(run.rules_hash);
        out.start = Some(run.start);
        out.last = Some(run.last);
        if let (Some(s), Some(h)) = (&mut out.surface, run.surface_hash) {
            s.hash = Some(h);
        }
        for (step, hash) in out.after.iter_mut().zip(&run.after) {
            step.expect = Some(*hash);
        }
        for (block, done) in out.blocks.iter_mut().zip(&run.descents) {
            for (step, hash) in block.before.iter_mut().zip(&done.before) {
                step.expect = Some(*hash);
            }
            block.checks.clear();
            let n = block.actions.len();
            let mut at = super::CHECK_EVERY;
            while at < n {
                if let Some(step) = done.steps.get(at) {
                    block.checks.push(Check {
                        at,
                        state: step.state,
                    });
                }
                at += super::CHECK_EVERY;
            }
            let last = done.steps.last();
            block.end = Some(BlockEnd {
                outcome: done.outcome,
                tick: last.map_or(0, |s| s.tick),
                state: last.map_or(0, |s| s.state),
                campaign: done.campaign,
            });
        }
        out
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

// ---- the driver ----------------------------------------------------------------------

/// One descent to play: who goes, how, and what the party does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub party: PartyKind,
    pub options: DescentOptions,
    pub actions: Vec<Command>,
    /// The surface steps before it (a replay with a settlement).
    pub before: Vec<SurfaceStep>,
}

impl Plan {
    /// The plans of a replay's blocks.
    pub fn of(replay: &CampaignReplay) -> Vec<Plan> {
        replay
            .blocks
            .iter()
            .map(|b| Plan {
                party: b.party,
                options: b.options.clone(),
                actions: b.actions.clone(),
                before: b.before.clone(),
            })
            .collect()
    }
}

/// One descent as it was played.
#[derive(Debug, Clone)]
pub struct DescentRun {
    pub party: PartyKind,
    /// `steps[0]` is the start, `steps[n]` the state after `n` actions.
    pub steps: Vec<Step>,
    pub outcome: Outcome,
    /// The campaign's hash after the descent was finished (taken home, with a settlement).
    pub campaign: u64,
    /// What finishing the descent reported to the campaign.
    pub report: DescentReport,
    /// The campaign's hash after each surface step that came before the descent.
    pub before: Vec<u64>,
}

/// A campaign as it was played.
#[derive(Debug, Clone)]
pub struct CampaignRun {
    /// The hash of the campaign the replay starts from.
    pub start: u64,
    pub descents: Vec<DescentRun>,
    /// The hash after the last descent or surface step (`start` when there was none).
    pub last: u64,
    pub ruin_hash: u64,
    pub rules_hash: u64,
    /// The rules, for the labels of a divergence line.
    pub rules: Rules,
    /// The campaign at the end of the run.
    pub campaign: Campaign,
    /// The campaign's hash after each surface step that came after the last descent.
    pub after: Vec<u64>,
    /// The settlement map's hash, when the replay has a settlement.
    pub surface_hash: Option<u64>,
}

/// The settlement a run plays on: the map and how the campaign is built.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceSetup<'a> {
    pub surface: &'a rimedelve_world::Surface,
    pub start: Start,
}

/// Plays `plans` in order on a new campaign over `level` and `rules`: for each, begin the
/// descent, apply its commands, finish it.
pub fn play(level: &Level, rules: &Rules, plans: &[Plan]) -> Result<CampaignRun, String> {
    play_on(level, rules, None, plans, &[])
}

/// [`play`], with a settlement when `surface` is given: the campaign starts settled or in its
/// first ten minutes, the surface steps of each plan run before its descent, the descent is taken
/// home with `Campaign::return_home` (which burns the fuel for the hours away, stores the haul and
/// writes the summary) and `after` runs last.
pub fn play_on(
    level: &Level,
    rules: &Rules,
    surface: Option<SurfaceSetup>,
    plans: &[Plan],
    after: &[SurfaceStep],
) -> Result<CampaignRun, String> {
    play_observed(level, rules, surface, plans, after, &mut |_, _| {})
}

/// What an observer of [`play_observed`] is told, with the campaign as it stands.
#[derive(Debug)]
pub enum Observed<'a> {
    /// Surface step `index` (0-based) of the steps before descent `descent` (1-based; the
    /// last descent plus one for the steps at the end) has run.
    Step {
        descent: usize,
        index: usize,
        cmd: surface::Cmd,
    },
    /// Descent `descent` was taken home.
    Home {
        descent: usize,
        returned: &'a rimedelve_game::Returned,
    },
}

/// [`play_on`], telling `observe` after every surface step and every return home, so a test can
/// read the settlement at the moment it asks about.
pub fn play_observed(
    level: &Level,
    rules: &Rules,
    surface: Option<SurfaceSetup>,
    plans: &[Plan],
    after: &[SurfaceStep],
    observe: &mut dyn FnMut(&Observed, &Campaign),
) -> Result<CampaignRun, String> {
    let content = Content { rules, ruin: level };
    let with_surface = surface.map(|s| content.with_surface(s.surface));
    let mut campaign = match (&with_surface, surface) {
        (Some(c), Some(s)) => surface::start_campaign(c, s.start)?,
        _ => Campaign::new(&content),
    };
    let start = campaign.hash();
    let step_through = |campaign: &mut Campaign,
                        observe: &mut dyn FnMut(&Observed, &Campaign),
                        steps: &[SurfaceStep],
                        descent: usize,
                        what: &str|
     -> Result<Vec<u64>, String> {
        let mut hashes = Vec::with_capacity(steps.len());
        for (k, step) in steps.iter().enumerate() {
            let Some(c) = &with_surface else {
                return Err(format!("{what}: a surface step needs a settlement"));
            };
            surface::apply(campaign, c, step.cmd).map_err(|e| {
                format!(
                    "{what} surface step {} ({}): {e}",
                    k + 1,
                    surface::cmd_text(step.cmd)
                )
            })?;
            hashes.push(campaign.hash());
            observe(
                &Observed::Step {
                    descent,
                    index: k,
                    cmd: step.cmd,
                },
                campaign,
            );
        }
        Ok(hashes)
    };
    let mut descents = Vec::with_capacity(plans.len());
    for (i, plan) in plans.iter().enumerate() {
        let number = i + 1;
        let before = step_through(
            &mut campaign,
            &mut *observe,
            &plan.before,
            number,
            &format!("descent {number}"),
        )?;
        let mut game = campaign
            .begin_descent(&content, plan.party, plan.options.clone())
            .map_err(|e| format!("descent {number} cannot begin: {e:?}"))?;
        let mut steps = Vec::with_capacity(plan.actions.len() + 1);
        steps.push(step_of(&game, 0, Vec::new()));
        for (k, &cmd) in plan.actions.iter().enumerate() {
            let events = game.apply(cmd);
            steps.push(step_of(&game, k + 1, events));
        }
        let outcome = game.outcome();
        let report = match &with_surface {
            Some(c) => {
                let returned = campaign
                    .return_home(c, game)
                    .map_err(|e| format!("descent {number} cannot be taken home: {e}"))?;
                observe(
                    &Observed::Home {
                        descent: number,
                        returned: &returned,
                    },
                    &campaign,
                );
                returned.report
            }
            None => campaign
                .finish_descent(&content, game)
                .map_err(|e| format!("descent {number} cannot be finished: {e:?}"))?,
        };
        descents.push(DescentRun {
            party: plan.party,
            steps,
            outcome,
            campaign: campaign.hash(),
            report,
            before,
        });
    }
    let after_hashes = step_through(
        &mut campaign,
        &mut *observe,
        after,
        plans.len() + 1,
        "the end",
    )?;
    Ok(CampaignRun {
        start,
        last: campaign.hash(),
        descents,
        ruin_hash: level_hash(level),
        rules_hash: rules.hash(),
        rules: rules.clone(),
        campaign,
        after: after_hashes,
        surface_hash: surface.map(|s| s.surface.hash()),
    })
}

/// Plays a replay's descents on the ruin and rules it names, loaded from `root`. A replay with
/// a settlement plays on its surface map too.
pub fn play_replay(replay: &CampaignReplay, root: &Path) -> Result<CampaignRun, String> {
    play_replay_observed(replay, root, &mut |_, _| {})
}

/// [`play_replay`], telling `observe` after every surface step and every return home.
pub fn play_replay_observed(
    replay: &CampaignReplay,
    root: &Path,
    observe: &mut dyn FnMut(&Observed, &Campaign),
) -> Result<CampaignRun, String> {
    let files = RuinFiles::load(&replay.ruin, root, true)?;
    let rules = super::load_rules(&replay.rules, root)?;
    match &replay.surface {
        None => play_observed(&files.level, &rules, None, &Plan::of(replay), &[], observe),
        Some(header) => {
            let map = surface::Files::load(header, &rules, root, true)?;
            let setup = SurfaceSetup {
                surface: &map.surface,
                start: header.start,
            };
            play_observed(
                &files.level,
                &rules,
                Some(setup),
                &Plan::of(replay),
                &replay.after,
                observe,
            )
        }
    }
}

// ---- the trace -----------------------------------------------------------------------

/// The trace of a run: per descent, a `descent N` line, the per-action lines of a format 1
/// trace, and the campaign's hash after it.
pub fn trace_text(run: &CampaignRun) -> String {
    let mut out = String::new();
    out.push_str(TRACE_MAGIC);
    out.push('\n');
    for (i, d) in run.descents.iter().enumerate() {
        out.push_str(&format!(
            "descent {} party={}\n",
            i + 1,
            party_name(d.party)
        ));
        for step in &d.steps {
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
        out.push_str(&format!("campaign {}\n", hex(d.campaign)));
    }
    out
}

/// One descent of a format 2 trace: what its `descent N party=..` header says, its per-action
/// lines and the campaign's hash its `campaign 0x..` line gives for the end of the descent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceBlock {
    pub number: usize,
    pub party: PartyKind,
    pub trace: Trace,
    pub campaign: u64,
}

/// Parses a format 2 trace into one [`TraceBlock`] per descent. A header with no number or
/// party, a descent with no `campaign` line, or a `campaign` line outside a descent is an error.
pub fn parse_trace(text: &str) -> Result<Vec<TraceBlock>, ReplayError> {
    // (number, party, the chunk of per-action lines, the campaign hash once read)
    type Chunk = (usize, PartyKind, String, Option<u64>);
    let mut chunks: Vec<Chunk> = Vec::new();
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
        if let Some(rest) = body.strip_prefix("descent ") {
            let (number, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let number: usize = number
                .parse()
                .or_else(|_| err(n, format!("`descent {number}`: not a descent number")))?;
            if number != chunks.len() + 1 {
                return err(
                    n,
                    format!("expected descent {}, got {number}", chunks.len() + 1),
                );
            }
            let fields = parse_fields(n, tail.trim())?;
            let party = fields
                .iter()
                .find(|(k, _)| *k == "party")
                .map(|(_, v)| parse_party(n, v))
                .transpose()?
                .ok_or(())
                .or_else(|()| err(n, "a `descent` line needs `party=`"))?;
            chunks.push((number, party, format!("{}\n", super::TRACE_MAGIC), None));
        } else if let Some(rest) = body.strip_prefix("campaign ") {
            let Some(chunk) = chunks.last_mut() else {
                return err(n, "a `campaign` line before the first `descent`");
            };
            if chunk.3.is_some() {
                return err(n, "two `campaign` lines in one descent");
            }
            chunk.3 = Some(parse_hex(n, rest.trim())?);
        } else if let Some(chunk) = chunks.last_mut() {
            if chunk.3.is_some() {
                return err(n, "a trace line after the descent's `campaign` line");
            }
            chunk.2.push_str(raw);
            chunk.2.push('\n');
        } else {
            return err(n, "a trace line before the first `descent`");
        }
    }
    if !started {
        return err(0, format!("empty file, expected `{TRACE_MAGIC}`"));
    }
    chunks
        .into_iter()
        .map(|(number, party, text, campaign)| {
            Ok(TraceBlock {
                number,
                party,
                trace: Trace::parse(&text)?,
                campaign: campaign
                    .ok_or(())
                    .or_else(|()| err(0, format!("descent {number} has no `campaign` line")))?,
            })
        })
        .collect()
}

// ---- the verdict ---------------------------------------------------------------------

fn failed(action: Option<usize>, tick: Option<u64>, headline: String) -> Verdict {
    Verdict::Failed {
        action,
        tick,
        headline,
    }
}

/// The first surface step whose campaign hash is not the one the replay expects, as a headline.
fn surface_divergence(steps: &[SurfaceStep], hashes: &[u64], label: &str) -> Option<String> {
    steps
        .iter()
        .zip(hashes)
        .enumerate()
        .find_map(|(k, (step, now))| {
            let want = step.expect?;
            (want != *now).then(|| {
                format!(
                    "{label}: surface step {} ({}): the campaign is {}, the replay expects {}",
                    k + 1,
                    surface::cmd_text(step.cmd),
                    hex(*now),
                    hex(want)
                )
            })
        })
}

/// Compares `run` with `replay` and, when there is one, its trace. The ruin and the rules
/// are compared before any state, so a changed ruin or changed rules are reported as such.
pub fn check(replay: &CampaignReplay, run: &CampaignRun, traces: Option<&[TraceBlock]>) -> Verdict {
    if replay.blocks.iter().all(|b| b.end.is_none()) {
        return failed(None, None, "the replay has no `end` lines".to_string());
    }
    if let Some(recorded) = replay.ruin_hash
        && recorded != run.ruin_hash
    {
        return Verdict::LevelChanged {
            recorded,
            now: run.ruin_hash,
        };
    }
    if let Some(recorded) = replay.rules_hash
        && recorded != run.rules_hash
    {
        return Verdict::RulesChanged {
            recorded,
            now: run.rules_hash,
            outcome: None,
        };
    }
    if replay.start.is_some_and(|s| s != run.start) {
        return failed(
            None,
            None,
            format!(
                "the starting campaign is {}, the replay expects {}",
                hex(run.start),
                replay.start.map_or_else(String::new, hex)
            ),
        );
    }
    if replay.blocks.len() != run.descents.len() {
        return failed(
            None,
            None,
            "the run has another number of descents".to_string(),
        );
    }
    // The settlement's map must be the recorded one, and every surface step's hash is checked
    // before the descent that follows it, so a surface change is named at its step.
    if let (Some(recorded), Some(now)) = (
        replay.surface.as_ref().and_then(|s| s.hash),
        run.surface_hash,
    ) && recorded != now
    {
        return failed(
            None,
            None,
            format!(
                "the settlement map changed (surface-hash {} then, {} now); nothing was compared",
                hex(recorded),
                hex(now)
            ),
        );
    }
    let mut checks = 0;
    for (i, (block, done)) in replay.blocks.iter().zip(&run.descents).enumerate() {
        let number = i + 1;
        if let Some(headline) =
            surface_divergence(&block.before, &done.before, &format!("descent {number}"))
        {
            return failed(None, None, headline);
        }
        let mut problem: Option<String> = None;
        let mut window_start = 0;
        for c in &block.checks {
            match done.steps.get(c.at) {
                Some(step) if step.state == c.state => {
                    window_start = c.at;
                    checks += 1;
                }
                Some(step) => {
                    problem = Some(format!(
                        "checkpoint {} state is {}, the replay expects {} (divergence in actions {}..{})",
                        c.at,
                        hex(step.state),
                        hex(c.state),
                        window_start + 1,
                        c.at
                    ));
                    break;
                }
                None => {
                    problem = Some(format!("`check {}` is past the last action", c.at));
                    break;
                }
            }
        }
        if problem.is_none()
            && let (Some(end), Some(last)) = (block.end, done.steps.last())
        {
            if end.outcome != done.outcome {
                problem = Some(format!(
                    "outcome is {:?}, the replay expects {:?}",
                    done.outcome, end.outcome
                ));
            } else if end.tick != last.tick || end.state != last.state {
                problem = Some(format!(
                    "the end is tick {} state {}, the replay expects tick {} state {}",
                    last.tick,
                    hex(last.state),
                    end.tick,
                    hex(end.state)
                ));
            } else if end.campaign != done.campaign {
                problem = Some(format!(
                    "the campaign after it is {}, the replay expects {}",
                    hex(done.campaign),
                    hex(end.campaign)
                ));
            }
        }
        let traced = traces
            .and_then(|t| t.get(i))
            .and_then(|t| first_divergence_in(&done.steps, &run.rules, &t.trace));
        match (problem, traced) {
            (_, Some((action, tick, headline))) => {
                return failed(
                    Some(action),
                    Some(tick),
                    format!("descent {number}: {headline}"),
                );
            }
            (Some(problem), None) => {
                let note = match traces {
                    Some(_) => "; the trace agrees with this run, so it is stale",
                    None => "; no trace to name the action",
                };
                return failed(None, None, format!("descent {number}: {problem}{note}"));
            }
            (None, None) => {}
        }
        // A trace that stops short (or runs on) is not this run's, even when what it holds agrees.
        if let Some(t) = traces.and_then(|t| t.get(i)) {
            if t.trace.lines.len() != done.steps.len() {
                return failed(
                    None,
                    None,
                    format!(
                        "descent {number}: the trace has a different number of lines than the run"
                    ),
                );
            }
            // What the trace says about the descent itself: its number, its party and the
            // campaign's hash after it, which the replay's own `end` line also holds.
            if t.number != number || t.party != done.party {
                return failed(
                    None,
                    None,
                    format!(
                        "descent {number}: the trace's header says descent {} of {}, the run's is {}",
                        t.number,
                        party_name(t.party),
                        party_name(done.party)
                    ),
                );
            }
            if t.campaign != done.campaign {
                return failed(
                    None,
                    None,
                    format!(
                        "descent {number}: the trace says the campaign is {} after it, the run's is {}",
                        hex(t.campaign),
                        hex(done.campaign)
                    ),
                );
            }
        }
    }
    if traces.is_some_and(|t| t.len() != run.descents.len()) {
        return failed(
            None,
            None,
            "the trace has a different number of descents than the run".to_string(),
        );
    }
    if replay.last.is_some_and(|h| h != run.last) {
        return failed(
            None,
            None,
            format!(
                "the campaign ends at {}, the replay expects {}",
                hex(run.last),
                replay.last.map_or_else(String::new, hex)
            ),
        );
    }
    if let Some(headline) = surface_divergence(&replay.after, &run.after, "the end") {
        return failed(None, None, headline);
    }
    let actions = replay.blocks.iter().map(|b| b.actions.len()).sum();
    Verdict::Pass { actions, checks }
}
