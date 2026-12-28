//! Surface blocks of a format 2 replay.
//!
//! A ruin replay that names a `surface` plays on a campaign with a settlement: the descents are
//! taken home by `Campaign::return_home` (which burns the fuel for the hours away, stores the haul
//! and writes the summary) and the lines between them are surface commands, one per line, each
//! optionally followed by the campaign's hash after it:
//!
//! ```text
//! surface assets/levels/settlement.txt
//! surface-ids assets/levels/settlement-ids.txt
//! surface-hash 0x....
//! settlement first
//! tick 450 campaign=0x....        N surface ticks (N `Tick` commands, one hash after the batch)
//! ff 270 campaign=0x....          one `FastForward { ticks }`
//! order stoker,woodcutter,...     `SetOrder` with seven jobs
//! buy lantern                     `BuyUpgrade`
//! descent party=villagers options=default
//! ```
//!
//! `settlement first` builds the campaign with `Campaign::new_first` (the first ten minutes: only
//! `Tick` is offered until the schedule opens the rest) and `settlement settled` with
//! `Campaign::new_settled` (everything open). A surface step that is denied (a purchase without
//! relics, a command the first ten minutes have not opened) costs nothing, gives no event and
//! leaves the campaign's hash as it was; it is not an error.

use std::path::Path;

use rimedelve_game::{
    Campaign, Content, Job, Level, Rules, SurfaceCommand, Upgrade, campaign::SurfaceContent,
};
use rimedelve_world::Surface;

use super::{ReplayError, err, hex, parse_hex};

/// One surface command of a replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    /// `ticks` single `Tick` commands.
    Tick(u32),
    /// One `FastForward { ticks }`.
    FastForward(u32),
    SetOrder([Job; 7]),
    Buy(Upgrade),
}

/// A surface step and the campaign hash the replay expects after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub cmd: Cmd,
    pub expect: Option<u64>,
}

/// Which constructor builds the campaign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    First,
    Settled,
}

impl Start {
    pub fn name(self) -> &'static str {
        match self {
            Start::First => "first",
            Start::Settled => "settled",
        }
    }
}

/// The header lines of a replay with a settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub map: String,
    pub ids: String,
    pub hash: Option<u64>,
    pub start: Start,
}

/// The words that open a surface step.
pub fn is_step_word(word: &str) -> bool {
    matches!(word, "tick" | "ff" | "order" | "buy")
}

/// The text of a command, without the expectation.
pub fn cmd_text(cmd: Cmd) -> String {
    match cmd {
        Cmd::Tick(n) => format!("tick {n}"),
        Cmd::FastForward(n) => format!("ff {n}"),
        Cmd::SetOrder(order) => {
            let words: Vec<&str> = order.iter().map(|j| j.name()).collect();
            format!("order {}", words.join(","))
        }
        Cmd::Buy(Upgrade::Lantern) => "buy lantern".to_string(),
    }
}

impl Step {
    /// The line this step is written as.
    pub fn text(&self) -> String {
        match self.expect {
            Some(h) => format!("{} campaign={}", cmd_text(self.cmd), hex(h)),
            None => cmd_text(self.cmd),
        }
    }

    /// Parses `word rest` (the word is one of [`is_step_word`]).
    pub fn parse(line: usize, word: &str, rest: &str) -> Result<Step, ReplayError> {
        let (body, expect) = match rest.split_once(" campaign=") {
            Some((body, h)) => (body.trim(), Some(parse_hex(line, h)?)),
            None => (rest.trim(), None),
        };
        let count = |what: &str| -> Result<u32, ReplayError> {
            body.parse::<u32>()
                .ok()
                .filter(|n| *n >= 1)
                .ok_or(())
                .or_else(|()| {
                    err(
                        line,
                        format!("`{what}` wants a whole number of ticks above 0, got `{body}`"),
                    )
                })
        };
        let cmd = match word {
            "tick" => Cmd::Tick(count("tick")?),
            "ff" => Cmd::FastForward(count("ff")?),
            "order" => {
                let jobs: Option<Vec<Job>> =
                    body.split(',').map(|w| Job::from_name(w.trim())).collect();
                let jobs = jobs.ok_or(()).or_else(|()| {
                    err(
                        line,
                        format!("`order` wants job names joined by commas, got `{body}`"),
                    )
                })?;
                let order: [Job; 7] = jobs
                    .try_into()
                    .or_else(|_| err(line, "`order` wants exactly seven jobs"))?;
                Cmd::SetOrder(order)
            }
            "buy" if body == "lantern" => Cmd::Buy(Upgrade::Lantern),
            "buy" => return err(line, format!("`buy` wants `lantern`, got `{body}`")),
            other => return err(line, format!("unknown surface step `{other}`")),
        };
        Ok(Step { cmd, expect })
    }
}

/// A map and ids as the files hold them, with the surface they make.
#[derive(Debug, Clone)]
pub struct Files {
    pub surface: Surface,
}

impl Files {
    /// Reads the map and its ids from `root` (confined to it when `confined`) and parses them
    /// under `rules`' limits.
    pub fn load(
        header: &Header,
        rules: &Rules,
        root: &Path,
        confined: bool,
    ) -> Result<Files, String> {
        let read = |what: &str, file: &str| -> Result<String, String> {
            if confined {
                super::read_inside_root(what, file, root)
            } else {
                crate::bounded::read_explicit_text(&root.join(file), crate::bounded::MAX_TEXT_BYTES)
                    .map_err(|e| format!("{what}: {e}"))
            }
        };
        let map_text = read("surface map", &header.map)?;
        let ids_text = read("surface ids", &header.ids)?;
        let surface = rimedelve_world::parse_surface(
            &map_text,
            Some(&ids_text),
            &rules.settlement.surface_limits(),
        )
        .map_err(|e| format!("surface {}: {e}", header.map))?;
        Ok(Files { surface })
    }
}

/// The campaign a surface replay starts from.
pub fn start_campaign(content: &SurfaceContent, start: Start) -> Result<Campaign, String> {
    match start {
        Start::First => Campaign::new_first(content),
        Start::Settled => Campaign::new_settled(content),
    }
    .map_err(|e| e.to_string())
}

/// Applies one step to the campaign. A denied command is not an error.
pub fn apply(campaign: &mut Campaign, content: &SurfaceContent, cmd: Cmd) -> Result<(), String> {
    let run = |campaign: &mut Campaign, c: SurfaceCommand| {
        campaign
            .apply(content, c)
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    match cmd {
        Cmd::Tick(n) => {
            for _ in 0..n {
                run(campaign, SurfaceCommand::Tick)?;
            }
            Ok(())
        }
        Cmd::FastForward(ticks) => run(campaign, SurfaceCommand::FastForward { ticks }),
        Cmd::SetOrder(order) => run(campaign, SurfaceCommand::SetOrder { order }),
        Cmd::Buy(upgrade) => run(campaign, SurfaceCommand::BuyUpgrade { upgrade }),
    }
}

/// The content a surface replay plays on.
pub fn content<'a>(rules: &'a Rules, level: &'a Level, surface: &'a Surface) -> SurfaceContent<'a> {
    Content { rules, ruin: level }.with_surface(surface)
}
