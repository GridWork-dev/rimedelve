//! The client's settlement mode: a campaign on the authored surface map, driven by the [`Token`]s
//! of a script and by a tick feeder, drawn as the simple text frame of
//! `rimedelve_render::settlement_frame`.
//!
//! Pure on every target: the window, the page and the headless dump all build one
//! [`SettlementSession`], so a script gives the same state hash and the same text frame wherever
//! it runs. Nothing here reads a clock: the feeder is a function of the readings its caller gives
//! it, and the game crates see only `SurfaceCommand::Tick`. A descent goes down the small fixture
//! ruin `rescuex`, not the authored ruin that `--level ruin` plays.

use std::fmt;

use rimedelve_game::{
    Campaign, Command, Content, DescentOptions, Game, Job, PartyKind, Rules, SITE_COUNT, Summary,
    SurfaceCommand, Upgrade, parse_script,
};
use rimedelve_render::CellBuffer;
use rimedelve_render::settlement_frame::{SettlementView, SurfaceTiles, settlement_frame};
use rimedelve_world::{Level, Surface, parse_ruin};

/// The fixture ruin a descent goes down: manifest, floors and ids, embedded so every target has
/// it.
const RUIN_MANIFEST: &str = include_str!("../../../assets/levels/fixtures/rescuex/ruin.txt");
const RUIN_FLOOR_1: &str = include_str!("../../../assets/levels/fixtures/rescuex/floor-1.txt");
const RUIN_FLOOR_2: &str = include_str!("../../../assets/levels/fixtures/rescuex/floor-2.txt");
const RUIN_IDS: &str = include_str!("../../../assets/levels/fixtures/rescuex/ids.txt");

/// The most single ticks one `tick:N` token may ask for; a longer stretch takes several tokens.
pub const MAX_TICK_TOKEN: u32 = 10_000;

/// The most keys one `play:` token may carry.
pub const MAX_PLAY_KEYS: usize = 4096;

/// One command of a settlement script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// `tick` and `tick:N`: `N` single surface ticks (`N` from 1 to [`MAX_TICK_TOKEN`]).
    Tick(u32),
    /// `ff:N`: one `FastForward` of `N` ticks.
    FastForward(u32),
    /// `order:a,b,c,d,e,f,g`: the job priority, seven job names, slot 1 first.
    Order([Job; SITE_COUNT]),
    /// `buy:lantern`.
    BuyLantern,
    /// `descend:villagers` and `descend:volunteers`: send a party down the ruin.
    Descend(PartyKind),
    /// `play:KEYS`: the party's moves in the ruin, the letters of the descent script
    /// (`w a s d q e z c . t u f`).
    Play(Vec<Command>),
    /// `return`: end the descent and go back to the surface.
    Return,
}

impl Token {
    /// The word the token starts with in a script (`tick`, `ff`, `order`, `buy`, `descend`,
    /// `play`, `return`); the page names each token's timing by it.
    pub fn name(&self) -> &'static str {
        match self {
            Token::Tick(_) => "tick",
            Token::FastForward(_) => "ff",
            Token::Order(_) => "order",
            Token::BuyLantern => "buy",
            Token::Descend(_) => "descend",
            Token::Play(_) => "play",
            Token::Return => "return",
        }
    }
}

/// A token the script grammar does not accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    pub token: String,
    pub wants: &'static str,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "settlement script: {:?} is not {}",
            self.token, self.wants
        )
    }
}

impl std::error::Error for ScriptError {}

/// Parses a settlement script: tokens separated by whitespace. The empty
/// script is no tokens. A token that is not in the grammar is an error that names it.
pub fn parse_settlement_script(text: &str) -> Result<Vec<Token>, ScriptError> {
    text.split_whitespace().map(parse_token).collect()
}

/// A whole number of ASCII digits and nothing else (no sign, no space).
fn number(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn parse_token(token: &str) -> Result<Token, ScriptError> {
    let bad = |wants: &'static str| ScriptError {
        token: token.to_string(),
        wants,
    };
    let (word, arg) = match token.split_once(':') {
        Some((word, arg)) => (word, Some(arg)),
        None => (token, None),
    };
    match (word, arg) {
        ("tick", None) => Ok(Token::Tick(1)),
        ("tick", Some(n)) => number(n)
            .filter(|n| (1..=MAX_TICK_TOKEN).contains(n))
            .map(Token::Tick)
            .ok_or_else(|| bad("tick:N with N from 1 to 10000")),
        ("ff", Some(n)) => number(n)
            .filter(|n| *n >= 1)
            .map(Token::FastForward)
            .ok_or_else(|| bad("ff:N with N a whole number from 1")),
        ("order", Some(list)) => {
            let jobs: Option<Vec<Job>> = list.split(',').map(Job::from_name).collect();
            jobs.and_then(|jobs| <[Job; SITE_COUNT]>::try_from(jobs).ok())
                .map(Token::Order)
                .ok_or_else(|| {
                    bad("order: and seven job names (woodcutter stoker torchmaker tender) with commas")
                })
        }
        ("buy", Some("lantern")) => Ok(Token::BuyLantern),
        ("descend", Some("villagers")) => Ok(Token::Descend(PartyKind::Villagers)),
        ("descend", Some("volunteers")) => Ok(Token::Descend(PartyKind::Volunteers)),
        ("play", Some(keys)) => {
            let valid = !keys.is_empty()
                && keys.len() <= MAX_PLAY_KEYS
                && keys.chars().all(|c| "wasdqezc.tuf".contains(c));
            if valid {
                Ok(Token::Play(parse_script(keys)))
            } else {
                Err(bad("play: and keys from w a s d q e z c . t u f"))
            }
        }
        ("return", None) => Ok(Token::Return),
        _ => Err(bad(
            "in the grammar (tick, tick:N, ff:N, order:.., buy:lantern, descend:.., play:.., return)",
        )),
    }
}

/// The tick feeder: how many surface ticks are owed at each reading of a clock.
///
/// The window feeds it the time since it opened, the page the animation frame's timestamp, both
/// in milliseconds; the game never sees a clock. One tick is owed for each full interval since
/// the last one, none while paused (the time that passes paused is not owed afterwards) and at
/// most [`Feeder::MAX_CATCH_UP`] after a long stall (a throttled tab, a stopped process): the
/// rest of the stall is dropped, never run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feeder {
    interval_ms: u64,
    last_ms: Option<u64>,
}

impl Feeder {
    /// The most ticks one reading owes.
    pub const MAX_CATCH_UP: u32 = 4;

    /// A feeder for `interval_ms` between ticks (`real_ms_per_tick` of the rules; 0 is read as 1).
    pub fn new(interval_ms: u64) -> Feeder {
        Feeder {
            interval_ms: interval_ms.max(1),
            last_ms: None,
        }
    }

    /// The ticks owed at `now_ms`. The first reading only starts the count.
    pub fn poll(&mut self, now_ms: u64, paused: bool) -> u32 {
        let last = match self.last_ms {
            Some(last) if !paused && now_ms >= last => last,
            _ => {
                self.last_ms = Some(now_ms);
                return 0;
            }
        };
        let owed = (now_ms - last) / self.interval_ms;
        if owed == 0 {
            return 0;
        }
        if owed > u64::from(Self::MAX_CATCH_UP) {
            self.last_ms = Some(now_ms);
            return Self::MAX_CATCH_UP;
        }
        self.last_ms = Some(last + owed * self.interval_ms);
        u32::try_from(owed).unwrap_or(Self::MAX_CATCH_UP)
    }

    /// Forgets the count: the next reading only starts it, so nothing is owed for the time
    /// before it. A page calls this when its tab is hidden and when it shows again, because a
    /// browser may stop the animation frames while it is hidden and the first frame after would
    /// otherwise owe up to [`Feeder::MAX_CATCH_UP`] ticks for time nobody saw.
    pub fn pause(&mut self) {
        self.last_ms = None;
    }

    /// Milliseconds from `now_ms` to the next tick that will be owed (for a timer), at most one
    /// interval; one interval when the count has not started.
    pub fn wait_ms(&self, now_ms: u64) -> u64 {
        match self.last_ms {
            Some(last) => last.saturating_add(self.interval_ms).saturating_sub(now_ms),
            None => self.interval_ms,
        }
    }
}

/// A campaign on the authored surface, with the rules, the surface map and the ruin it runs on.
pub struct SettlementSession {
    rules: Rules,
    ruin: Level,
    surface: Surface,
    campaign: Campaign,
    /// The party that is down the ruin now.
    game: Option<Game>,
    /// The last return's summary, until the next command.
    summary: Option<Summary>,
}

impl SettlementSession {
    /// A new campaign at tick 0 on the standard rules, the authored surface and the fixture ruin.
    /// Only the woodcutters can work at first; the other jobs, the lantern and the first descent
    /// open later.
    pub fn new() -> Result<SettlementSession, String> {
        let rules = Rules::standard().map_err(|e| format!("the standard rules: {e}"))?;
        let surface = Surface::standard(&rules.settlement.surface_limits())
            .map_err(|e| format!("the settlement map: {e}"))?;
        let read = |name: &str| match name {
            "floor-1.txt" => Some(RUIN_FLOOR_1.to_string()),
            "floor-2.txt" => Some(RUIN_FLOOR_2.to_string()),
            _ => None,
        };
        let ruin = parse_ruin(RUIN_MANIFEST, Some(RUIN_IDS), &read)
            .map_err(|e| format!("the fixture ruin: {e}"))?;
        let campaign = {
            let content = Content {
                rules: &rules,
                ruin: &ruin,
            }
            .with_surface(&surface);
            Campaign::new_first(&content).map_err(|e| format!("the settlement: {e}"))?
        };
        Ok(SettlementSession {
            rules,
            ruin,
            surface,
            campaign,
            game: None,
            summary: None,
        })
    }

    /// A campaign with everything open at tick 0 (`Campaign::new_settled`). The tests of a descent
    /// and its return use it, because a new campaign opens the first descent only at tick 450.
    #[cfg(test)]
    pub(crate) fn open() -> Result<SettlementSession, String> {
        let mut session = SettlementSession::new()?;
        let content = Content {
            rules: &session.rules,
            ruin: &session.ruin,
        }
        .with_surface(&session.surface);
        session.campaign =
            Campaign::new_settled(&content).map_err(|e| format!("the settlement: {e}"))?;
        Ok(session)
    }

    /// The campaign, for tests and the dump.
    pub fn campaign(&self) -> &Campaign {
        &self.campaign
    }

    /// Whether a party is down the ruin (the surface waits).
    pub fn party_below(&self) -> bool {
        self.game.is_some()
    }

    /// Milliseconds between ticks while the surface runs: `real_ms_per_tick` of the rules.
    pub fn real_ms_per_tick(&self) -> u64 {
        u64::from(self.rules.settlement.surface.real_ms_per_tick)
    }

    fn apply_surface(&mut self, cmd: SurfaceCommand) -> Result<(), String> {
        let content = Content {
            rules: &self.rules,
            ruin: &self.ruin,
        }
        .with_surface(&self.surface);
        self.campaign
            .apply(&content, cmd)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Runs one token. The last return's summary stays only until the next token. An error
    /// leaves the session as the failing command left it (a refused command changes nothing).
    pub fn run_token(&mut self, token: &Token) -> Result<(), String> {
        if !matches!(token, Token::Return) {
            self.summary = None;
        }
        match token {
            Token::Tick(n) => {
                for _ in 0..*n {
                    self.apply_surface(SurfaceCommand::Tick)?;
                }
                Ok(())
            }
            Token::FastForward(ticks) => {
                self.apply_surface(SurfaceCommand::FastForward { ticks: *ticks })
            }
            Token::Order(order) => self.apply_surface(SurfaceCommand::SetOrder { order: *order }),
            Token::BuyLantern => self.apply_surface(SurfaceCommand::BuyUpgrade {
                upgrade: Upgrade::Lantern,
            }),
            Token::Descend(kind) => {
                let content = Content {
                    rules: &self.rules,
                    ruin: &self.ruin,
                };
                let game = self
                    .campaign
                    .begin_descent(&content, *kind, DescentOptions::default())
                    .map_err(|e| format!("cannot descend: {e:?}"))?;
                self.game = Some(game);
                Ok(())
            }
            Token::Play(commands) => {
                let game = self
                    .game
                    .as_mut()
                    .ok_or_else(|| "no party is down the ruin".to_string())?;
                for cmd in commands {
                    game.apply(*cmd);
                }
                Ok(())
            }
            Token::Return => {
                let game = self
                    .game
                    .take()
                    .ok_or_else(|| "no party is down the ruin".to_string())?;
                let content = Content {
                    rules: &self.rules,
                    ruin: &self.ruin,
                }
                .with_surface(&self.surface);
                match self.campaign.return_home(&content, game) {
                    Ok(returned) => {
                        self.summary = Some(returned.summary);
                        Ok(())
                    }
                    Err(failure) => {
                        let message = failure.to_string();
                        self.game = failure.game.map(|g| *g);
                        Err(message)
                    }
                }
            }
        }
    }

    /// Runs the tokens in order and stops at the first error.
    pub fn run(&mut self, tokens: &[Token]) -> Result<(), String> {
        tokens.iter().try_for_each(|t| self.run_token(t))
    }

    /// One tick of the feeder: a surface tick, unless a party is down the ruin (the surface
    /// waits) or the return summary is showing (no tick is sent until a key dismisses it).
    /// Returns whether a tick ran.
    pub fn feed_tick(&mut self) -> Result<bool, String> {
        if self.game.is_some() || self.summary.is_some() {
            return Ok(false);
        }
        self.apply_surface(SurfaceCommand::Tick).map(|()| true)
    }

    /// Whether the feeder must send nothing now: the return summary is showing. The window and
    /// the page pause their feeder on it, so the time it was up is not owed afterwards.
    pub fn summary_showing(&self) -> bool {
        self.summary.is_some()
    }

    /// Dismisses the return summary (Enter or Escape). Returns whether one was showing.
    pub fn dismiss_summary(&mut self) -> bool {
        self.summary.take().is_some()
    }

    /// Whole days the fuel lasts at the burn of the stokers now working.
    pub fn days_left(&self) -> u32 {
        let Some(s) = self.campaign.settlement.as_ref() else {
            return 0;
        };
        let rules = &self.rules.settlement;
        let per_day = u64::from(rules.burn_per_tick(s.working(Job::Stoker)))
            .saturating_mul(u64::from(rules.surface.ticks_per_hour))
            .saturating_mul(24)
            .max(1);
        u32::try_from(u64::from(s.fuel_milli) / per_day).unwrap_or(u32::MAX)
    }

    /// The text frame on a `cols x rows` grid: the map, the summary if a return just ran, and the
    /// six panel rows.
    pub fn frame(&self, cols: u16, rows: u16) -> CellBuffer {
        let edge = self
            .campaign
            .settlement
            .as_ref()
            .map(|s| s.edge_cells(&self.surface))
            .unwrap_or_default();
        let view = SettlementView {
            campaign: &self.campaign,
            tiles: SurfaceTiles {
                w: self.surface.dims.w,
                h: self.surface.dims.h,
                solid: &self.surface.solid,
                vents: &self.surface.vents,
                sky: &self.surface.sky,
                stairs: self.surface.stairs,
                edge: &edge,
            },
            days_left: self.days_left(),
            ticks_per_hour: self.rules.settlement.surface.ticks_per_hour,
            cap_milli: self.rules.settlement.cap_milli(),
            summary: self.summary.as_ref(),
        };
        settlement_frame(&view, cols, rows)
    }

    /// The campaign's state hash as 16 lowercase hex digits (`Campaign::hash`: the villagers, which
    /// party is down the ruin, the ruin's memory, the mode and the settlement). What the party does
    /// down there is not in it until the descent ends.
    pub fn state_hex(&self) -> String {
        format!("{:016x}", self.campaign.hash())
    }

    /// The hash of a sim of the surface as it stands (`Settlement::sim`: the stored temperatures
    /// with the furnace and the sky lit) as 16 lowercase hex digits. An error when the campaign has
    /// no settlement or the sim refuses it: a hash of nothing is not printed as
    /// `0000000000000000`.
    pub fn hash_hex(&self) -> Result<String, String> {
        let settlement = self
            .campaign
            .settlement
            .as_ref()
            .ok_or_else(|| "the campaign has no settlement".to_string())?;
        let sim = settlement
            .sim(&self.rules, &self.surface)
            .map_err(|e| e.to_string())?;
        Ok(format!("{:016x}", sim.hash()))
    }
}

/// The headless settlement path (`--settlement --headless`): play the script, then with `--dump`
/// print the frame, `state <16 hex>` and `hash <16 hex>`; with `--dump-colour` the frame is
/// followed by `luma` and a `cells <16 hex>` checksum first, as the descent's dump does; without
/// `--dump` only the `hash` line.
pub fn run_headless(args: &crate::cli::Args) -> Result<String, String> {
    let tokens =
        parse_settlement_script(args.script.as_deref().unwrap_or("")).map_err(|e| e.to_string())?;
    let mut session = SettlementSession::new()?;
    session.run(&tokens)?;
    if args.dump {
        dump_text(&session, crate::cli::view_size(args), args.dump_colour)
    } else {
        Ok(format!("hash {}\n", session.hash_hex()?))
    }
}

/// The dump of a session on a `cols x rows` grid: the frame, with `colour` the `luma` plane and
/// the `cells` checksum after it, then `state <16 hex>` and `hash <16 hex>`. Every line ends
/// with a newline.
pub fn dump_text(
    session: &SettlementSession,
    view: (u16, u16),
    colour: bool,
) -> Result<String, String> {
    let (cols, rows) = view;
    if !rimedelve_render::view_within_limits(cols, rows) {
        return Err(format!("the view {cols}x{rows} is over the limit"));
    }
    let cells = session.frame(cols, rows);
    let mut out = String::new();
    out.push_str(&cells.to_text());
    out.push('\n');
    if colour {
        out.push_str("luma\n");
        out.push_str(&cells.to_luma_text());
        out.push('\n');
        out.push_str("cells ");
        out.push_str(&crate::cells_hex(&cells));
        out.push('\n');
    }
    out.push_str("state ");
    out.push_str(&session.state_hex());
    out.push('\n');
    out.push_str("hash ");
    out.push_str(&session.hash_hex()?);
    out.push('\n');
    Ok(out)
}

#[cfg(test)]
mod tests;
