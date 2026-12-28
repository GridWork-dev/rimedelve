//! The command/event loop: input becomes a [`Command`], the game steps the sim
//! and answers with [`Event`]s. One turn is played in `Game::advance`.

use std::collections::VecDeque;
use std::fmt;

use rimedelve_proto::{
    Command, Compass, Event, HitSource, Outcome, Role, ThawDenial, ThawTarget, ThermalDenial,
};
use rimedelve_sim::hash::Fnv1a;
use rimedelve_sim::{Dims, Facing, Pos, Sim, SimError, Temp};
use rimedelve_world::{Level, reach};

use crate::enemy;
use crate::party::{Member, Members, Profile, profile, workers_home};
use crate::ruin_state::RunState;
use crate::rules::{PartyKind, Rules, RulesError, Strikes};
use crate::terrain::{DoorState, Opened, Terrain, TerrainState};
use crate::thermal::Contact;

/// How many ticks of heat and ice the sim runs in every turn.
pub const TICKS_PER_STEP: u32 = 4;
/// Ambient temperature of every level, in sixteenths of a degree.
pub const AMBIENT: Temp = -320;

/// Why a game could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameError {
    Sim(SimError),
    Rules(RulesError),
    /// A lowercase letter in the level that no `[enemy ..]` block claims.
    UnknownSpawn {
        glyph: char,
        x: u16,
        y: u16,
    },
    /// More spawns than there are enemy ids (`u16`).
    TooManyEnemies,
}

impl fmt::Display for GameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GameError::Sim(e) => write!(f, "{e}"),
            GameError::Rules(e) => write!(f, "{e}"),
            GameError::UnknownSpawn { glyph, x, y } => {
                write!(f, "no enemy is drawn as {glyph:?} (spawn at {x}, {y})")
            }
            GameError::TooManyEnemies => write!(f, "more than 65536 enemy spawns"),
        }
    }
}

impl std::error::Error for GameError {}

impl From<SimError> for GameError {
    fn from(e: SimError) -> GameError {
        GameError::Sim(e)
    }
}

impl From<RulesError> for GameError {
    fn from(e: RulesError) -> GameError {
        GameError::Rules(e)
    }
}

/// Where an entity stands.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Position(pub(crate) Pos);

/// Which way the party faces: the direction of its last move or attack.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Heading(pub(crate) Compass);

/// The index of a direction in [`Compass::ALL`], for hashing.
fn compass_index(dir: Compass) -> u8 {
    Compass::ALL
        .iter()
        .position(|&c| c == dir)
        .and_then(|i| u8::try_from(i).ok())
        .unwrap_or(0)
}

/// The party's first facing. A level gives it as one of the four values of
/// [`Facing`]; the game uses the eight directions of [`Compass`].
pub fn compass_of(f: Facing) -> Compass {
    match f {
        Facing::N => Compass::N,
        Facing::E => Compass::E,
        Facing::S => Compass::S,
        Facing::W => Compass::W,
    }
}

/// One cell from `pos` in `dir`, or `None` when it would leave `dims`. Checked
/// arithmetic throughout: never panics at the edge of a `u16` grid.
pub(crate) fn step_cell(pos: Pos, dir: Compass, dims: Dims) -> Option<Pos> {
    let (dx, dy) = dir.delta();
    let x = u16::try_from(i32::from(pos.x).checked_add(dx)?).ok()?;
    let y = u16::try_from(i32::from(pos.y).checked_add(dy)?).ok()?;
    let next = Pos { x, y, z: pos.z };
    dims.contains(next).then_some(next)
}

/// A cell as an ordered key, `(z, y, x)`: the reading order every list uses, for
/// the sorted sets that index who stands where.
pub(crate) fn cell_key(pos: Pos) -> (u16, u16, u16) {
    (pos.z, pos.y, pos.x)
}

/// The cell one step from `from` in `dir`, or `None` when the step leaves the grid or is a
/// diagonal cornered by a wall: either of the two orthogonal cells it passes between is solid or
/// off the grid (the corner rule). The target itself may be solid; the caller checks that.
pub(crate) fn lane(sim: &Sim, from: Pos, dir: Compass) -> Option<Pos> {
    lane_by(sim.dims(), &|p| sim.is_solid(p), from, dir)
}

/// [`lane`] with the corner test made by `blocked`: a walker's corner is anything
/// it cannot stand on (a wall, a sealed door, liquid water), not only a solid
/// cell, so no diagonal cuts across the corner of a water cell.
pub(crate) fn lane_by(
    dims: Dims,
    blocked: &dyn Fn(Pos) -> bool,
    from: Pos,
    dir: Compass,
) -> Option<Pos> {
    let target = step_cell(from, dir, dims)?;
    if dir.is_diagonal() {
        let (dx, dy) = dir.delta();
        let along_x = step_cell(from, if dx > 0 { Compass::E } else { Compass::W }, dims)?;
        let along_y = step_cell(from, if dy > 0 { Compass::S } else { Compass::N }, dims)?;
        if blocked(along_x) || blocked(along_y) {
            return None;
        }
    }
    Some(target)
}

/// The cell a move from `from` in `dir` reaches, or `None` when the move is
/// blocked: [`lane`] gives no cell, or the target is solid. The tests' reference
/// for the plain, solid-only walk; the game itself uses `Game::walk_lane`.
#[cfg(test)]
pub(crate) fn move_target(sim: &Sim, from: Pos, dir: Compass) -> Option<Pos> {
    let target = lane(sim, from, dir)?;
    if sim.is_solid(target) {
        return None;
    }
    Some(target)
}

/// The fuel left in the torch. It does not change how bright the torch is: the
/// light stays the same until the fuel is 0.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Torch(pub(crate) u16);

/// A `*` heat source of the level and the temperature it holds.
#[derive(Debug, Clone, Copy)]
struct HeatSource(Temp);

/// A descent in progress. The sim holds the walls, the heat, the ice and the light; the ECS world
/// holds the party, the enemies and the level's `*` heat sources.
///
/// There are two kinds. A *ruin descent* ([`Game::ruin_descent`], or one that a campaign begins)
/// has doors that freeze shut, water that freezes over and blocks of ice. A *plain game*
/// ([`Game::new`], [`Game::with_rules`], [`Game::with_party`]) has none of these: their tiles are
/// open floor, and the cold has not settled in before the first turn.
pub struct Game {
    pub(crate) world: hecs::World,
    pub(crate) party: hecs::Entity,
    pub(crate) sim: Sim,
    pub(crate) level: Level,
    pub(crate) rules: Rules,
    pub(crate) kind: PartyKind,
    pub(crate) outcome: Outcome,
    pub(crate) thermal: bool,
    /// The cells that have been lit in the start frame or at the end of a turn, and
    /// those an earlier descent of the campaign saw, in `Dims::index` order. Part of
    /// the state hash; the sim hash does not cover it.
    pub(crate) seen: Vec<bool>,
    /// The thermal contacts of the last scan, in enemy id order. Hashed.
    pub(crate) contacts: Vec<Contact>,
    /// The events of the last command that took a turn, for display. Not hashed.
    pub(crate) last: Vec<Event>,
    /// Why the last command, a denied thermal toggle, did nothing. Display
    /// only: the next command clears it. Not hashed, and never in `last`.
    pub(crate) denial: Option<ThermalDenial>,
    /// Whether the last command was a `Climb` away from the entrance. Display
    /// only, like `denial`: the next command clears it. Not hashed.
    pub(crate) climb_denied: bool,
    /// The sorted static light sources (`static_lights`), kept between turns: the
    /// level's lights change only when the trigger cuts the boiler.
    pub(crate) static_lit: Vec<(Pos, u8)>,
    /// Why the last command, a `Thaw`, did nothing. Display only, like `denial`.
    pub(crate) thaw_denial: Option<ThawDenial>,
    /// The doors, water and ice blocks of a ruin descent; `None` in a plain game. Hashed.
    pub(crate) terrain: Option<TerrainState>,
    /// The haul and the spots of the descent, and what the campaign gave it
    /// (`ruin_state`). Hashed.
    pub(crate) run: RunState,
    /// The stair cells that a floor limit turned into walls: no lamp, no light, no passage. Not
    /// hashed by themselves: the sim hash holds the walls.
    pub(crate) sealed_stairs: Vec<Pos>,
}

/// What a descent starts from beyond the level and the rules: what earlier descents
/// opened, the haul and spot state, the starting torch, the stairs a floor limit
/// seals and the cells already seen. [`Start::open`] is a ruin nobody has entered.
pub(crate) struct Start {
    pub(crate) opened: Opened,
    pub(crate) run: RunState,
    pub(crate) torch: u16,
    /// Warmth every member gains at departure when a tender works in the settlement.
    pub(crate) warmth_bonus: u8,
    pub(crate) sealed_stairs: Vec<Pos>,
    pub(crate) seen: Vec<bool>,
}

impl Start {
    /// The full torch, every spot present, nothing seen, no stair sealed.
    pub(crate) fn open(level: &Level, rules: &Rules, opened: &Opened) -> Start {
        Start {
            opened: opened.clone(),
            run: RunState::open(level),
            torch: rules.torch.start,
            warmth_bonus: 0,
            sealed_stairs: Vec::new(),
            seen: Vec::new(),
        }
    }
}

impl Game {
    /// Builds a game on the standard rules from `assets/data/rules.txt`.
    pub fn new(level: Level) -> Result<Game, GameError> {
        Game::with_rules(level, Rules::standard()?)
    }

    /// A villager party on `rules`.
    pub fn with_rules(level: Level, rules: Rules) -> Result<Game, GameError> {
        Game::with_party(level, rules, PartyKind::Villagers)
    }

    /// A plain game: builds the sim from `level`, places the party and lights the start frame.
    pub fn with_party(level: Level, rules: Rules, kind: PartyKind) -> Result<Game, GameError> {
        // `false` and `None`: the cold does not settle first, and there is no terrain state.
        let sim = Game::build_sim(&level, &rules, false)?;
        let start = Start::open(&level, &rules, &Opened::default());
        Game::assemble(level, rules, kind, sim, None, start)
    }

    /// A ruin descent. The sim is pre-aged: it runs `ice.settle_ticks` ticks before the party
    /// arrives. Then every door whose cell has ice of at least `door_seals_at` is `Sealed` and
    /// solid, water at `water_freezes_at` is `Ice` and the rest `Liquid`, and the ice blocks are
    /// solid. What `opened` names (doors melted and blocks thawed in earlier descents) starts open
    /// and stays open. Light and `seen` start after all of that, so nothing beyond a sealed door is
    /// lit or seen before the first turn.
    ///
    /// This descent has no campaign behind it: every cache, relic and enemy spot is present and
    /// nothing was seen before. `Game::descend` starts the same way, but takes all of this from the
    /// campaign's ruin state.
    pub fn ruin_descent(
        level: Level,
        rules: Rules,
        kind: PartyKind,
        opened: &Opened,
    ) -> Result<Game, GameError> {
        let start = Start::open(&level, &rules, opened);
        Game::start(level, rules, kind, start)
    }

    /// The start that [`Game::ruin_descent`] and the campaign share: the sim is built
    /// and pre-aged with the stairs that `start` seals closed, the state of each door,
    /// water cell and ice block is read from it, and the party, the enemies that spawn
    /// and the haul begin as `start` says.
    pub(crate) fn start(
        level: Level,
        rules: Rules,
        kind: PartyKind,
        start: Start,
    ) -> Result<Game, GameError> {
        let closed: Vec<Pos> = level
            .ice_blocks
            .iter()
            .zip(&level.ids.blocks)
            .filter(|(_, id)| !start.opened.blocks.contains(id))
            .map(|(&pos, _)| pos)
            .collect();
        let mut sim = Game::build_sim_with(&level, &rules, true, &closed, &start.sealed_stairs)?;
        let terrain = TerrainState::classify(&level, &rules, &mut sim, &start.opened);
        Game::assemble(level, rules, kind, sim, Some(terrain), start)
    }

    fn assemble(
        level: Level,
        rules: Rules,
        kind: PartyKind,
        mut sim: Sim,
        terrain: Option<TerrainState>,
        start: Start,
    ) -> Result<Game, GameError> {
        let mut world = hecs::World::new();
        let party = world.spawn((
            Position(level.start),
            Heading(compass_of(level.facing)),
            Torch(start.torch),
            // The bonus of a tender raises every member's warmth and its maximum.
            Members::new(
                rules
                    .party(kind)
                    .warmth
                    .map(|w| w.saturating_add(start.warmth_bonus)),
            ),
        ));
        for &(pos, temp) in &level.sources {
            world.spawn((Position(pos), HeatSource(temp)));
        }
        enemy::spawn_all(&mut world, &level, &rules, &start.run.spawned)?;
        // `Level::to_sim` has already set these cells; setting them again from the
        // entities keeps the two in agreement.
        for (position, source) in world.query_mut::<(&Position, &HeatSource)>() {
            sim.set_source(position.0, Some(source.0))?;
        }
        let cells = usize::try_from(level.dims.len()).unwrap_or(0);
        // What earlier descents saw starts seen. A list of another length does not belong to this
        // level (it is empty when there was no earlier descent) and is ignored.
        let seen = if start.seen.len() == cells {
            start.seen
        } else {
            vec![false; cells]
        };
        let mut game = Game {
            world,
            party,
            sim,
            level,
            rules,
            kind,
            outcome: Outcome::Ongoing,
            thermal: false,
            seen,
            contacts: Vec::new(),
            last: Vec::new(),
            denial: None,
            climb_denied: false,
            static_lit: Vec::new(),
            thaw_denial: None,
            terrain,
            run: start.run,
            sealed_stairs: start.sealed_stairs,
        };
        game.static_lit = game.static_lights();
        game.relight();
        Ok(game)
    }

    /// The sim of `level`: its walls (slabs included), `*` sources, the boiler and the cold vents
    /// from [`Level::to_sim`], and a lamp holding `ice.lamp_temp` on every stair cell (the lamp is
    /// a rule, so it is placed here and not stored in the level). With `settle` it then runs
    /// `ice.settle_ticks` ticks, so the cold is pre-aged: when the descent starts, a cell that no
    /// heat reaches has enough ice for a door to seal and for water to freeze. Without `settle`, a
    /// level with no stairs gets exactly the sim of `to_sim`.
    pub fn build_sim(level: &Level, rules: &Rules, settle: bool) -> Result<Sim, GameError> {
        Game::build_sim_with(level, rules, settle, &[], &[])
    }

    /// [`Game::build_sim`] with the `closed` ice-block cells made solid before the settle, so the
    /// cold and the heat see them as the walls they are, and the `sealed` stair cells made solid
    /// walls with no lamp (a floor limit).
    fn build_sim_with(
        level: &Level,
        rules: &Rules,
        settle: bool,
        closed: &[Pos],
        sealed: &[Pos],
    ) -> Result<Sim, GameError> {
        let mut sim = level.to_sim(AMBIENT)?;
        for stair in level.stairs.iter().filter(|s| !sealed.contains(&s.from)) {
            sim.set_source(stair.from, Some(rules.ice.lamp_temp))?;
        }
        for &pos in closed.iter().chain(sealed) {
            sim.set_solid(pos, true)?;
        }
        if settle {
            for _ in 0..rules.ice.settle_ticks {
                sim.step();
            }
        }
        Ok(sim)
    }

    /// The rules this game runs on.
    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    pub fn party_kind(&self) -> PartyKind {
        self.kind
    }

    /// How the descent stands: ongoing, extracted or frozen.
    pub fn outcome(&self) -> Outcome {
        self.outcome
    }

    /// The three members, front to back.
    pub fn members(&self) -> [Member; 3] {
        self.members_now().0
    }

    pub(crate) fn members_now(&self) -> Members {
        self.world
            .get::<&Members>(self.party)
            .map_or_else(|_| Members::new(self.rules.party(self.kind).warmth), |m| *m)
    }

    /// What the party can do now, from who stands.
    pub fn profile(&self) -> Profile {
        profile(
            &self.members_now(),
            self.rules.party(self.kind),
            &self.rules.torch,
        )
    }

    /// Villagers at work in the settlement, given how the descent stands.
    ///
    /// A descent that a campaign began knows who stayed home when the party went down. Once the
    /// party has climbed out, its three members are added if it is a villager party, and three
    /// more for every frozen party it thawed. A game with no campaign counts by the rules alone.
    /// The panel and the HUD read this number, because they are drawn from the game; the number
    /// that counts is the campaign's own (`Campaign::workers`).
    pub fn workers_home(&self) -> u16 {
        match self.run.workers {
            None => workers_home(&self.rules, self.kind, self.outcome),
            Some(home) => {
                let mut back = 0;
                if self.outcome == Outcome::Extracted {
                    if self.kind == PartyKind::Villagers {
                        back += crate::campaign::PARTY_SIZE;
                    }
                    let thawed = self.run.markers.iter().filter(|m| m.pending.is_some());
                    back += crate::campaign::PARTY_SIZE
                        .saturating_mul(u16::try_from(thawed.count()).unwrap_or(u16::MAX));
                }
                home.saturating_add(back)
            }
        }
    }

    /// The number of this descent in its campaign (1 for the first); 0 for a game
    /// with no campaign.
    pub fn descent(&self) -> u32 {
        self.run.descent
    }

    /// The events of the last command that took a turn, for display. A free
    /// command (a blocked move, a thermal toggle, a denied climb or thaw, anything
    /// after the end) leaves them as they were, so the panel keeps showing the last
    /// turn, the one that ended the descent included. Not part of the state hash.
    pub fn last_events(&self) -> &[Event] {
        &self.last
    }

    /// Why the last command, a thermal toggle, was denied: shown on the panel
    /// until the next command, which clears it. It is not in `last_events`
    /// and not part of the state hash.
    pub fn thermal_denial(&self) -> Option<ThermalDenial> {
        self.denial
    }

    /// Whether the last command was a `Climb` away from the entrance: shown
    /// on the panel until the next command. Not in `last_events`, not hashed.
    pub fn climb_denied(&self) -> bool {
        self.climb_denied
    }

    /// Why the last command, a `Thaw`, did nothing; shown on the panel until the
    /// next command. Not in `last_events`, not hashed.
    pub fn thaw_denial(&self) -> Option<ThawDenial> {
        self.thaw_denial
    }

    /// Forgets what the HUD shows of the last action: the events of `last_events` and the three
    /// refusals (`thermal_denial`, `climb_denied`, `thaw_denial`). It is for a game that was
    /// rebuilt by replaying its commands, which must not show the last of them as if the player
    /// had just given it. None of these fields is in the state hash, so the hash stays the same.
    pub fn clear_display(&mut self) {
        self.last.clear();
        self.denial = None;
        self.climb_denied = false;
        self.thaw_denial = None;
    }

    /// Applies one command and returns what happened, in order. After the
    /// descent has ended every command is blocked and free.
    pub fn apply(&mut self, cmd: Command) -> Vec<Event> {
        let events = if self.outcome != Outcome::Ongoing {
            vec![Event::Blocked]
        } else {
            match cmd {
                Command::Move(dir) => self.move_party(dir),
                Command::Wait => self.advance(Vec::new(), None, self.rules.cost.wait, false),
                Command::ToggleThermal => self.toggle_thermal(),
                Command::Climb => self.climb(),
                Command::Thaw => self.thaw(),
            }
        };
        // Display only: a lone denial is remembered for the panel until the next command.
        self.denial = match events.as_slice() {
            [Event::ThermalDenied { why }] => Some(*why),
            _ => None,
        };
        self.climb_denied = matches!(events.as_slice(), [Event::ClimbDenied]);
        self.thaw_denial = match events.as_slice() {
            [Event::ThawDenied { why }] => Some(*why),
            _ => None,
        };
        // A lone event of one of these kinds is the answer to a free command, which
        // took no turn. After the end of the descent every command gets `Blocked`.
        let nothing_happened = matches!(
            events.as_slice(),
            [Event::Blocked
                | Event::ThermalDenied { .. }
                | Event::ThermalSet { .. }
                | Event::ClimbDenied
                | Event::ThawDenied { .. }]
        );
        if !nothing_happened {
            self.last.clone_from(&events);
        }
        events
    }

    /// Climbing out, valid only on the entrance cell (`Level::exit`): it costs `cost.climb`, ends
    /// the descent as `Extracted` and gives the enemies no turn. Anywhere else it is free and
    /// changes nothing.
    fn climb(&mut self) -> Vec<Event> {
        let (pos, _) = self.party();
        if pos != self.level.exit {
            return vec![Event::ClimbDenied];
        }
        self.advance(Vec::new(), None, self.rules.cost.climb, true)
    }

    /// Thaws what [`Game::thaw_target`] names, for the price of [`Game::thaw_price`]: a door or an
    /// ice block opens for good, and a frozen party comes home when the rescuers climb out. With
    /// nothing to thaw, or a torch that holds less than the price, the command is denied and free.
    /// A thaw that works takes a turn, like a move.
    fn thaw(&mut self) -> Vec<Event> {
        let Some(target) = self.thaw_target() else {
            return vec![Event::ThawDenied {
                why: ThawDenial::NothingThere,
            }];
        };
        let price = self.thaw_price(target);
        if self.torch() < price {
            return vec![Event::ThawDenied {
                why: ThawDenial::Torch,
            }];
        }
        let mut events = vec![Event::Thawed { target }];
        if let ThawTarget::Party { x, y, z } = target {
            self.thaw_marker(Pos { x, y, z });
        }
        if let Some(terrain) = self.terrain.as_mut() {
            match target {
                ThawTarget::Door { x, y, z } => {
                    let pos = Pos { x, y, z };
                    if let Some(i) = self.level.doors.iter().position(|&d| d == pos)
                        && let Some(state) = terrain.doors.get_mut(i)
                    {
                        *state = DoorState::Melted;
                        if self.sim.set_solid(pos, false).is_ok() {
                            events.push(Event::DoorMelted { x, y, z });
                        }
                    }
                }
                ThawTarget::IceBlock { x, y, z } => {
                    let pos = Pos { x, y, z };
                    if let Some(i) = self.level.ice_blocks.iter().position(|&b| b == pos)
                        && let Some(thawed) = terrain.blocks.get_mut(i)
                    {
                        *thawed = true;
                        let _ = self.sim.set_solid(pos, false);
                    }
                }
                // Marked as thawed above: a frozen party is not part of the terrain.
                ThawTarget::Party { .. } => {}
            }
        }
        self.advance(events, None, price, false)
    }

    /// What a `Thaw` would open now, for the panel and for the command itself: the
    /// faced cell when it holds a sealed door, a closed ice block or a frozen party's
    /// marker, else the first such neighbour in the order N, E, S, W (a blocked move
    /// keeps the old facing, so a door in a corridor's side wall can never be
    /// faced), else the party's own cell when a frozen party lies there.
    ///
    /// Only what the party knows about counts. A cell that was never seen is not a
    /// target, and a door that sealed in the dark is not one until the party sees it
    /// again, so a denied `Thaw` never tells the player what is in a dark cell.
    pub fn thaw_target(&self) -> Option<ThawTarget> {
        let (pos, facing) = self.party();
        let dims = self.sim.dims();
        let marker_at = |cell: Pos| {
            self.thawable_marker(cell).map(|_| ThawTarget::Party {
                x: cell.x,
                y: cell.y,
                z: cell.z,
            })
        };
        let at = |dir: Compass| {
            let cell = step_cell(pos, dir, dims)?;
            if !self.seen(cell) {
                return None;
            }
            if let Some(target) = marker_at(cell) {
                return Some(target);
            }
            match (self.remembered_terrain(cell), self.terrain(cell)) {
                (Terrain::Door(DoorState::Sealed), Terrain::Door(DoorState::Sealed)) => {
                    Some(ThawTarget::Door {
                        x: cell.x,
                        y: cell.y,
                        z: cell.z,
                    })
                }
                (Terrain::IceBlock { thawed: false }, Terrain::IceBlock { thawed: false }) => {
                    Some(ThawTarget::IceBlock {
                        x: cell.x,
                        y: cell.y,
                        z: cell.z,
                    })
                }
                _ => None,
            }
        };
        at(facing)
            .or_else(|| {
                [Compass::N, Compass::E, Compass::S, Compass::W]
                    .into_iter()
                    .find_map(at)
            })
            // The party's own cell must have been seen, like any other.
            .or_else(|| marker_at(pos).filter(|_| self.seen(pos)))
    }

    /// What a `Thaw` of `target` costs: `thaw.party_percent` of the base torch for a frozen party,
    /// `thaw.block_percent` for a door or an ice block.
    pub fn thaw_price(&self, target: ThawTarget) -> u16 {
        let percent = match target {
            ThawTarget::Party { .. } => self.rules.thaw.party_percent,
            ThawTarget::Door { .. } | ThawTarget::IceBlock { .. } => self.rules.thaw.block_percent,
        };
        self.rules.thaw_price(percent)
    }

    /// What `pos` is made of now, whether the party can see it or not; `Plain` for
    /// every cell of a plain game. A view for the player uses
    /// [`Game::remembered_terrain`] instead, which shows only what was last seen.
    pub fn terrain(&self, pos: Pos) -> Terrain {
        self.terrain
            .as_ref()
            .map_or(Terrain::Plain, |terrain| terrain.at(pos))
    }

    /// What the party last saw at `pos`: the true state where the cell is lit, and elsewhere the
    /// state it had when it was last lit (a door that sealed in the dark still shows open on the
    /// map until the party sees it again). A cell that was never lit gives its state at the start
    /// of the descent; check [`Game::seen`] before showing it. `Plain` for every cell of a plain
    /// game. This is what the world view draws and what the panel may name.
    pub fn remembered_terrain(&self, pos: Pos) -> Terrain {
        self.terrain
            .as_ref()
            .map_or(Terrain::Plain, |terrain| terrain.remembered(pos))
    }

    /// The doors melted and the ice blocks thawed so far, by id: what the next
    /// descent on this ruin starts with open.
    pub fn opened(&self) -> Opened {
        self.terrain
            .as_ref()
            .map_or_else(Opened::default, |terrain| terrain.opened(&self.level))
    }

    /// Whether the trigger has cut the boiler in this descent.
    pub fn boiler_cut(&self) -> bool {
        self.terrain.as_ref().is_some_and(|terrain| terrain.cut)
    }

    /// The steps home: the length in moves of the shortest walk from the party
    /// to the entrance, or `None` when no walk exists. Zero on the entrance itself.
    /// It uses the cells the party could enter now, with doors, water and ice
    /// blocks as they really are, seen or not. Enemies are not obstacles here:
    /// they move, and a step into one is an attack, not a walk. A `u32`, not a
    /// `u16`: a sim may hold up to `1 << 22` cells, so a long walk can pass 65535.
    pub fn steps_home(&self) -> Option<u32> {
        let (start, _) = self.party();
        let goal = self.level.exit;
        let dims = self.sim.dims();
        let cells = usize::try_from(dims.len()).ok()?;
        let mut dist: Vec<Option<u32>> = vec![None; cells];
        let mut queue = VecDeque::new();
        *dist.get_mut(dims.index(start)?)? = Some(0);
        queue.push_back(start);
        while let Some(from) = queue.pop_front() {
            let here = dist.get(dims.index(from)?).copied().flatten()?;
            if from == goal {
                return Some(here);
            }
            for dir in Compass::ALL {
                let Some(next) = self.step_landing(from, dir) else {
                    continue;
                };
                let Some(slot) = dims.index(next).and_then(|i| dist.get_mut(i)) else {
                    continue;
                };
                if slot.is_none() {
                    *slot = Some(here.saturating_add(1));
                    queue.push_back(next);
                }
            }
        }
        None
    }

    /// Switching thermal sight on or off is free. It cannot start with the
    /// torch out or without a standing Scout.
    fn toggle_thermal(&mut self) -> Vec<Event> {
        if !self.thermal {
            if self.torch() == 0 {
                return vec![Event::ThermalDenied {
                    why: ThermalDenial::TorchOut,
                }];
            }
            if !self.profile().thermal {
                return vec![Event::ThermalDenied {
                    why: ThermalDenial::NoScout,
                }];
            }
        }
        self.thermal = !self.thermal;
        // Toggling either way clears the list: sight switched on shows nothing
        // until the scan at the end of the next turn.
        self.contacts.clear();
        vec![Event::ThermalSet { on: self.thermal }]
    }

    /// Takes `damage` from `member`: `PartyHit`, and `MemberDown` when that
    /// brings the member to 0.
    pub(crate) fn hurt(
        &mut self,
        by: HitSource,
        member: Role,
        damage: u8,
        events: &mut Vec<Event>,
    ) {
        let party = self.party;
        let Ok(members) = self.world.query_one_mut::<&mut Members>(party) else {
            return;
        };
        let was_standing = members.standing(member);
        let left = members.wound(member, damage);
        events.push(Event::PartyHit {
            by,
            member,
            damage,
            left,
        });
        if was_standing && left == 0 {
            events.push(Event::MemberDown { member });
        }
    }

    /// Thermal sight needs a standing Scout: switch it off when none is left.
    pub(crate) fn settle_thermal(&mut self, events: &mut Vec<Event>) {
        if self.thermal && !self.profile().thermal {
            self.thermal = false;
            events.push(Event::ThermalSet { on: false });
        }
    }

    /// Ends the descent with `outcome` where the party stands.
    fn end_descent(&mut self, outcome: Outcome, events: &mut Vec<Event>) {
        let (pos, _) = self.party();
        self.outcome = outcome;
        events.push(Event::DescentEnded {
            outcome,
            x: pos.x,
            y: pos.y,
            z: pos.z,
        });
        match outcome {
            Outcome::Frozen => self.place_marker(events),
            Outcome::Extracted => self.recover_thawed(events),
            Outcome::Ongoing => {}
        }
    }

    /// The checksum of the game's state: the rules, the sim and what the game keeps beside it
    /// (FNV-1a, little endian). What is there only for display, such as the last events, is not
    /// hashed.
    ///
    /// Two hashes can be compared only when both games run on the same level. The sim holds the
    /// walls, the heat and the light, but the `Level` itself is not hashed: two levels that differ
    /// only in where the entrance stands, or only in a `,` open-sky tile while `light.sky` is 0,
    /// give the same state hash. A replay file therefore holds a hash of the level as well.
    pub fn state_hash(&self) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u64(self.rules.hash());
        h.write_u64(self.sim.hash());
        h.write_u8(match self.kind {
            PartyKind::Villagers => 0,
            PartyKind::Volunteers => 1,
        });
        h.write_u8(match self.outcome {
            Outcome::Ongoing => 0,
            Outcome::Extracted => 1,
            Outcome::Frozen => 2,
        });
        let (pos, facing) = self.party();
        h.write_u16(pos.x);
        h.write_u16(pos.y);
        h.write_u16(pos.z);
        h.write_u8(compass_index(facing));
        h.write_u16(self.torch());
        h.write_u8(u8::from(self.thermal));
        for member in self.members() {
            h.write_u8(member.warmth);
        }
        for &seen in &self.seen {
            h.write_u8(u8::from(seen));
        }
        self.hash_enemies(&mut h);
        self.hash_contacts(&mut h);
        self.hash_ruin_parts(&mut h);
        h.finish()
    }

    /// The part of the state hash that describes the ruin. All numbers are little endian:
    ///
    /// 1. the number of floors (`u16`);
    /// 2. the doors, then the water cells, then the ice blocks: for each kind a count (`u64`) and
    ///    then `x`, `y`, `z` (`u16` each) and a state (`u8`) per cell, in reading order;
    /// 3. whether the boiler is cut (`u8`);
    /// 4. the cache and relic spots, then the frozen parties: a count (`u64`) and the entries;
    /// 5. the number of the descent (`u32`);
    /// 6. only in a campaign's descent, the values the campaign gave it.
    ///
    /// A plain game hashes zeros for parts 2 and 3. Recorded replays hold these hashes, so a new
    /// order or width here makes all of them out of date.
    fn hash_ruin_parts(&self, h: &mut Fnv1a) {
        h.write_u16(u16::from(self.level.floors));
        if let Some(terrain) = &self.terrain {
            terrain.hash(&self.level, h);
        } else {
            h.write_u64(0);
            h.write_u64(0);
            h.write_u64(0);
            h.write_u8(0);
        }
        self.hash_haul(h);
        self.hash_markers(h);
        h.write(&self.run.descent.to_le_bytes());
        // The enemy spots that spawned, the villagers at home and the next frozen id decide what
        // the campaign records when the descent ends. A game with no campaign has none of them.
        if self.run.descent != 0 {
            h.write_u64(u64::try_from(self.run.spawned.len()).unwrap_or(u64::MAX));
            for spot in &self.run.spawned {
                h.write_u16(spot.0);
            }
            match self.run.workers {
                None => h.write_u8(0),
                Some(workers) => {
                    h.write_u8(1);
                    h.write_u16(workers);
                }
            }
            h.write(&self.run.next_frozen.to_le_bytes());
        }
    }

    /// The party's cell and facing.
    pub fn party(&self) -> (Pos, Compass) {
        let mut query = self.world.query_one::<(&Position, &Heading)>(self.party);
        match query.get() {
            Ok((pos, heading)) => (pos.0, heading.0),
            // The party entity is spawned in `assemble` and never despawned.
            Err(_) => (self.level.start, compass_of(self.level.facing)),
        }
    }

    /// The fuel left in the torch, in torch units.
    pub fn torch(&self) -> u16 {
        self.world
            .get::<&Torch>(self.party)
            .map_or(0, |torch| torch.0)
    }

    /// Whether thermal sight is on.
    pub fn thermal(&self) -> bool {
        self.thermal
    }

    /// Whether `pos` has ever been lit, by the torch or by a fixed light, in this
    /// descent or an earlier one of the campaign. The start frame and lit walls
    /// count; thermal sight marks nothing; out of bounds is `false`.
    pub fn seen(&self, pos: Pos) -> bool {
        self.level
            .dims
            .index(pos)
            .and_then(|i| self.seen.get(i))
            .copied()
            .unwrap_or(false)
    }

    pub fn sim(&self) -> &Sim {
        &self.sim
    }

    pub fn level(&self) -> &Level {
        &self.level
    }

    /// One step in `dir`, or an attack when an enemy stands there. A blocked move
    /// reports `Blocked`, costs nothing and keeps the facing. Anything else turns
    /// the party to `dir` and takes a turn. An attack, a straight move and a
    /// diagonal move each have their own price in the rules.
    fn move_party(&mut self, dir: Compass) -> Vec<Event> {
        let (pos, _) = self.party();
        let Some(target) = self.walk_lane(pos, dir) else {
            return vec![Event::Blocked];
        };
        // An enemy on the target is attacked, never walked into.
        let enemy = self.enemy_at(target);
        if enemy.is_none() && !self.can_enter(target) {
            return vec![Event::Blocked];
        }
        let party = self.party;
        if let Ok(heading) = self.world.query_one_mut::<&mut Heading>(party) {
            heading.0 = dir;
        }
        if let Some(entity) = enemy {
            let mut events = Vec::new();
            let strike = self.profile().strike;
            self.party_attack(entity, strike, &mut events);
            return self.advance(events, None, self.rules.cost.attack, false);
        }
        let cost = if dir.is_diagonal() {
            self.rules.cost.move_diagonal
        } else {
            self.rules.cost.move_orthogonal
        };
        // A move onto a stair cell is an ordinary move that puts the party on the paired stair
        // cell; arriving does not trigger it.
        let landing = reach::arrival(&self.level, target);
        let mut events = Vec::new();
        if landing != target {
            events.push(Event::StairsTaken {
                from_z: pos.z,
                to_z: landing.z,
            });
        }
        self.advance(events, Some((landing, dir)), cost, false)
    }

    /// Whether the party or an enemy may stand on `pos`: it is not a wall, a slab,
    /// a sealed door, a closed ice block (all solid in the sim) or liquid water.
    pub(crate) fn can_enter(&self, pos: Pos) -> bool {
        !self.sim.is_solid(pos) && !self.terrain.as_ref().is_some_and(|t| t.is_liquid(pos))
    }

    /// [`lane`] for a walker: a diagonal's corner is blocked by anything the
    /// walker could not stand on, liquid water included.
    pub(crate) fn walk_lane(&self, from: Pos, dir: Compass) -> Option<Pos> {
        lane_by(self.sim.dims(), &|p| !self.can_enter(p), from, dir)
    }

    /// Whether `pos` is a stair cell. Enemies never take stairs and never stand on one, so the
    /// party never arrives on an occupied landing.
    pub(crate) fn is_stair(&self, pos: Pos) -> bool {
        self.level.stairs.iter().any(|s| s.from == pos)
    }

    /// Where a party standing on `from` ends up after a move in `dir`, or `None` when the move is
    /// blocked. Three rules decide: the corner rule (`walk_lane`), whether the party may enter the
    /// cell, and where a stair leads (`reach::arrival`). The party's own move, `steps_home` and the
    /// reachability checks of `rimedelve_world::reach` follow the same three. Public so that code
    /// outside this crate can plan a walk by the rules the party moves by.
    pub fn step_landing(&self, from: Pos, dir: Compass) -> Option<Pos> {
        let target = self.walk_lane(from, dir)?;
        if !self.can_enter(target) {
            return None;
        }
        Some(reach::arrival(&self.level, target))
    }

    /// The floor the party is on, 0-based (layer `z / 2`).
    pub fn floor(&self) -> u8 {
        u8::try_from(self.party().0.z / 2).unwrap_or(u8::MAX)
    }

    /// Plays one turn. Every command that is not free ends here: a move, an attack, a wait, a thaw
    /// and the climb out. The order is always the same:
    ///
    /// 1. **The party acts.** An attack or a thaw has already been carried out by the caller. A
    ///    move is made here: the party stands on its new cell, cuts the boiler if that cell is the
    ///    trigger, and picks up what lies there.
    /// 2. **The torch burns** the price of the action. This lowers the fuel, not the light: the
    ///    torch shines the same until the fuel is gone.
    /// 3. **The cold takes warmth** from the first member who still stands, but only if the torch
    ///    was already out when the turn began.
    /// 4. **The enemies on the party's floor act**, one after the other. They get no turn when the
    ///    party climbs out or when all its members are down.
    /// 5. **Heat spreads** for [`TICKS_PER_STEP`] ticks, and with it ice grows or melts.
    /// 6. **Doors and water change**: a door with enough ice seals, water freezes or thaws.
    /// 7. **The descent ends** if the party climbed out or all its members are down.
    /// 8. **The light is worked out again**, and every lit cell is remembered as seen.
    /// 9. **Thermal sight**, if it is on, looks for warm enemies.
    ///
    /// The last event is always `Ticked`, which carries the checksums of the finished turn.
    ///
    /// `events` holds what the caller has already reported. `moved_to` is the new cell and facing
    /// when the action is a move. `base_cost` is the price of the action alone; the extra price of
    /// thermal sight and of a pickup is added here. `climb` is true when the party climbs out.
    fn advance(
        &mut self,
        mut events: Vec<Event>,
        moved_to: Option<(Pos, Compass)>,
        base_cost: u16,
        climb: bool,
    ) -> Vec<Event> {
        let party = self.party;
        // Both are settled before the torch burns: a turn that begins with a burning torch is safe
        // from the cold, and thermal sight costs its extra price if it is on when the turn begins.
        let torch_was_out = self.torch() == 0;
        let mut cost = if self.thermal {
            base_cost.saturating_add(self.rules.cost.thermal_per_step)
        } else {
            base_cost
        };
        if let Some((cell, facing)) = moved_to
            && let Ok(position) = self.world.query_one_mut::<&mut Position>(party)
        {
            position.0 = cell;
            events.push(Event::Moved {
                x: cell.x,
                y: cell.y,
                z: cell.z,
                facing,
            });
            self.step_on_trigger(cell, &mut events);
            // A cache or relic on the cell is picked up at once; its price is added to the move's.
            cost = cost.saturating_add(self.pick_up(cell, &mut events));
        }
        // The torch pays the price, or what it has left if that is less.
        let mut torch_out = false;
        if let Ok(torch) = self.world.query_one_mut::<&mut Torch>(party) {
            let before = torch.0;
            let spent = cost.min(before);
            torch.0 = before - spent;
            if spent > 0 {
                events.push(Event::TorchBurned {
                    spent,
                    left: torch.0,
                });
            }
            if before > 0 && torch.0 == 0 {
                events.push(Event::TorchOut);
                torch_out = true;
            }
        }
        // Thermal sight needs a burning torch.
        if torch_out && self.thermal {
            self.thermal = false;
            events.push(Event::ThermalSet { on: false });
        }
        // The cold takes nothing in the turn that burns the last fuel, only in the turns after it.
        if torch_was_out && let Some(member) = self.members_now().target(Strikes::Front) {
            let bite = self.rules.cold.per_action;
            self.hurt(HitSource::Cold, member, bite, &mut events);
            self.settle_thermal(&mut events);
        }
        // The cold may have just brought the last member down. Then the enemies do not act.
        if !climb && !self.members_now().all_down() {
            self.enemy_phase(&mut events);
            self.settle_thermal(&mut events);
        }
        // Heat and ice first, then the doors and the water, because these follow the ice.
        for _ in 0..TICKS_PER_STEP {
            self.sim.step();
        }
        self.freeze_terrain(&mut events);
        // A climber whose last member the cold has just taken does not get out.
        if climb && !self.members_now().all_down() {
            self.end_descent(Outcome::Extracted, &mut events);
        }
        if self.members_now().all_down() {
            self.end_descent(Outcome::Frozen, &mut events);
        }
        // The light comes after the doors: a door that sealed in this turn already stops it, so
        // the party does not see past it.
        self.relight();
        // The scan comes before `Ticked`, because what it finds is part of `state_hash`.
        self.scan_thermal();
        events.push(Event::Ticked {
            tick: self.sim.tick(),
            hash: self.sim.hash(),
            state: self.state_hash(),
        });
        events
    }

    /// The first step onto the trigger `^` in a descent cuts the boiler: it stops
    /// being a heat source and a light until the descent ends.
    fn step_on_trigger(&mut self, cell: Pos, events: &mut Vec<Event>) {
        let Some(terrain) = self.terrain.as_mut() else {
            return;
        };
        if terrain.cut || self.level.trigger != Some(cell) {
            return;
        }
        terrain.cut = true;
        if let Some(boiler) = self.level.boiler {
            let _ = self.sim.set_source(boiler, None);
        }
        events.push(Event::BoilerCut);
        // The boiler stops being a light: the cached list changes.
        self.static_lit = self.static_lights();
    }

    /// Lets doors seal and water freeze or thaw, by the ice on their cells. A door
    /// does not seal and ice does not thaw while the party or an enemy stands there.
    fn freeze_terrain(&mut self, events: &mut Vec<Event>) {
        let Some(mut terrain) = self.terrain.take() else {
            return;
        };
        // Who stands where, indexed once: a cell lookup is a search of a sorted
        // set, not a walk over every enemy.
        let (party, _) = self.party();
        let mut occupied = self.enemy_cells();
        occupied.insert(cell_key(party));
        terrain.freeze(
            &self.level,
            &self.rules,
            &mut self.sim,
            |pos| occupied.contains(&cell_key(pos)),
            events,
        );
        self.terrain = Some(terrain);
    }

    /// The level's static light sources: every `*` heat source as a brazier at `light.brazier` and
    /// every `,` open-sky tile at `light.sky`, a source of level 0 left out, sorted by `(z, y, x)`
    /// so the order never depends on how the level was built. Every stair cell that is not sealed
    /// is also a lamp at `light.lamp`, and the boiler is a light at `light.boiler` until the
    /// trigger cuts it.
    pub(crate) fn static_lights(&self) -> Vec<(Pos, u8)> {
        let light = &self.rules.light;
        let mut lights: Vec<(Pos, u8)> = Vec::new();
        if light.lamp > 0 {
            lights.extend(
                self.level
                    .stairs
                    .iter()
                    .filter(|s| !self.sealed_stairs.contains(&s.from))
                    .map(|s| (s.from, light.lamp)),
            );
        }
        if light.boiler > 0
            && !self.boiler_cut()
            && let Some(boiler) = self.level.boiler
        {
            lights.push((boiler, light.boiler));
        }
        if light.brazier > 0 {
            lights.extend(
                self.level
                    .sources
                    .iter()
                    .map(|&(pos, _)| (pos, light.brazier)),
            );
        }
        if light.sky > 0 {
            lights.extend(self.level.sky.iter().map(|&pos| (pos, light.sky)));
        }
        lights.sort_by_key(|&(pos, _)| (pos.z, pos.y, pos.x));
        lights
    }

    /// Light from the static sources and from the party's cell while the torch
    /// burns, then remembers every cell the new light reaches. The torch's level
    /// does not depend on the fuel left: it is `torch.light`, or `torch.light_dim`
    /// while the Torchbearer is down. With the torch out only the static light is
    /// left. Each cell takes the brightest light that reaches it, so the order of
    /// the list does not matter.
    fn relight(&mut self) {
        let mut lights = Vec::with_capacity(self.static_lit.len() + 1);
        lights.extend_from_slice(&self.static_lit);
        if self.torch() > 0 {
            let (pos, _) = self.party();
            lights.push((pos, self.profile().light));
        }
        self.sim.relight(&lights);
        // One pass over the volume (index order is x + w * (y + h * z)) marks
        // what is lit as seen.
        let dims = self.level.dims;
        let mut i = 0_usize;
        for z in 0..dims.d {
            for y in 0..dims.h {
                for x in 0..dims.w {
                    if self.sim.light(Pos { x, y, z }) > 0
                        && let Some(cell) = self.seen.get_mut(i)
                    {
                        *cell = true;
                    }
                    i += 1;
                }
            }
        }
        // What the party now sees of the doors, water and ice blocks is what it
        // remembers of them.
        if let Some(terrain) = self.terrain.as_mut() {
            terrain.learn(&self.level, &self.sim);
        }
    }
}

/// Runs `cmds` from a fresh game and returns the final state with every event.
pub fn replay(level: Level, cmds: &[Command]) -> Result<(Game, Vec<Event>), GameError> {
    let mut game = Game::new(level)?;
    let mut events = Vec::new();
    for &cmd in cmds {
        events.extend(game.apply(cmd));
    }
    Ok((game, events))
}

/// Maps script letters to commands: `w a s d` move north, west, south and
/// east; `q e z c` move north-west, north-east, south-west and south-east;
/// `.` waits, `t` toggles thermal sight, `f` thaws and `u` climbs out (valid on the
/// entrance cell only). Every other character is ignored.
pub fn parse_script(s: &str) -> Vec<Command> {
    s.chars()
        .filter_map(|c| match c {
            'w' => Some(Command::Move(Compass::N)),
            'a' => Some(Command::Move(Compass::W)),
            's' => Some(Command::Move(Compass::S)),
            'd' => Some(Command::Move(Compass::E)),
            'q' => Some(Command::Move(Compass::NW)),
            'e' => Some(Command::Move(Compass::NE)),
            'z' => Some(Command::Move(Compass::SW)),
            'c' => Some(Command::Move(Compass::SE)),
            '.' => Some(Command::Wait),
            't' => Some(Command::ToggleThermal),
            'u' => Some(Command::Climb),
            'f' => Some(Command::Thaw),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::STANDARD_RULES;
    // The helper `lane` shadows the game's `lane` rule here; the rule is
    // called as `super::lane`.
    use crate::testkit::{at, lane, level, rules_with, set_torch, set_warmth, warmth};
    use rimedelve_world::SCAFFOLD_LEVEL;

    fn scaffold() -> Game {
        Game::new(level(SCAFFOLD_LEVEL)).expect("game builds")
    }

    fn lit_cells(game: &Game) -> usize {
        let d = game.sim().dims();
        let mut n = 0;
        for z in 0..d.d {
            for y in 0..d.h {
                for x in 0..d.w {
                    if game.sim().light(Pos { x, y, z }) > 0 {
                        n += 1;
                    }
                }
            }
        }
        n
    }

    const ROOM: &str = "#####\n#..E#\n#.@.#\n#...#\n#####\n";
    const CORNER_BOTH: &str = "#####\n#@###\n##.#E\n#####\n";
    const CORNER_E: &str = "#####\n#@#.#\n#..E#\n#####\n";
    const CORNER_S: &str = "#####\n#@..#\n##.E#\n#####\n";
    const EDGE: &str = "@..\n...\n..E\n";

    fn state(g: &Game) -> (Pos, Compass, u16, u64, u64) {
        let (pos, facing) = g.party();
        (pos, facing, g.torch(), g.sim().tick(), g.sim().hash())
    }

    #[test]
    fn new_lights_the_start_frame() {
        let g = scaffold();
        let (pos, facing) = g.party();
        assert_eq!(pos, Pos { x: 3, y: 3, z: 0 });
        assert_eq!(facing, Compass::N);
        let (start, light) = (g.rules().torch.start, g.rules().torch.light);
        assert_eq!(g.torch(), start);
        assert!(!g.thermal());
        assert_eq!(g.sim().tick(), 0);
        assert_eq!(g.sim().light(pos), light);
        assert_eq!(g.sim().light(Pos { x: 3, y: 2, z: 0 }), light - 1);
        assert_eq!(g.sim().temp(Pos { x: 12, y: 9, z: 0 }), 640, "heat source");
        assert_eq!(g.sim().temp(pos), AMBIENT);
        assert_eq!(g.level().exit, Pos { x: 19, y: 3, z: 0 });
    }

    #[test]
    fn move_into_wall_or_edge_is_blocked_and_free() {
        let mut g = Game::new(level("#####\n#@.E#\n#####\n")).expect("game");
        let before = state(&g);
        assert_eq!(g.apply(Command::Move(Compass::N)), vec![Event::Blocked]);
        assert_eq!(g.apply(Command::Move(Compass::S)), vec![Event::Blocked]);
        assert_eq!(g.apply(Command::Move(Compass::W)), vec![Event::Blocked]);
        assert_eq!(state(&g), before, "a blocked move costs nothing");

        // The edge of the grid blocks as well, with no wall in sight.
        let mut edge = Game::new(level("@.E\n")).expect("game");
        let before = state(&edge);
        assert_eq!(edge.apply(Command::Move(Compass::N)), vec![Event::Blocked]);
        assert_eq!(edge.apply(Command::Move(Compass::S)), vec![Event::Blocked]);
        assert_eq!(edge.apply(Command::Move(Compass::W)), vec![Event::Blocked]);
        assert_eq!(state(&edge), before);
    }

    #[test]
    fn move_burns_torch_and_ticks_four() {
        let mut g = scaffold();
        let events = g.apply(Command::Move(Compass::N));
        assert_eq!(
            events,
            vec![
                Event::Moved {
                    x: 3,
                    y: 2,
                    z: 0,
                    facing: Compass::N
                },
                Event::TorchBurned {
                    spent: 1,
                    left: g.rules().torch.start - 1
                },
                Event::Ticked {
                    tick: 4,
                    hash: g.sim().hash(),
                    state: g.state_hash()
                },
            ]
        );
        assert_eq!(g.party(), (Pos { x: 3, y: 2, z: 0 }, Compass::N));
        assert_eq!(g.torch(), g.rules().torch.start - 1);
        assert_eq!(g.sim().tick(), u64::from(TICKS_PER_STEP));
        let light = g.rules().torch.light;
        assert_eq!(g.sim().light(Pos { x: 3, y: 2, z: 0 }), light);
        assert_eq!(
            g.sim().light(Pos { x: 3, y: 3, z: 0 }),
            light - 1,
            "light follows the party"
        );

        // Moving back south turns the party to face south.
        let events = g.apply(Command::Move(Compass::S));
        assert_eq!(
            events.first(),
            Some(&Event::Moved {
                x: 3,
                y: 3,
                z: 0,
                facing: Compass::S
            })
        );
        assert_eq!(g.party(), (Pos { x: 3, y: 3, z: 0 }, Compass::S));
        assert_eq!(g.sim().tick(), 8);
    }

    #[test]
    fn wait_burns_one_and_ticks_four_without_moving() {
        let mut g = scaffold();
        let events = g.apply(Command::Wait);
        assert_eq!(
            events,
            vec![
                Event::TorchBurned {
                    spent: 1,
                    left: g.rules().torch.start - 1
                },
                Event::Ticked {
                    tick: 4,
                    hash: g.sim().hash(),
                    state: g.state_hash()
                },
            ]
        );
        assert_eq!(g.party().0, Pos { x: 3, y: 3, z: 0 });
    }

    #[test]
    fn thermal_toggle_is_free() {
        let mut g = scaffold();
        let hash = g.sim().hash();
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalSet { on: true }]
        );
        assert!(g.thermal());
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalSet { on: false }]
        );
        assert!(!g.thermal());
        assert_eq!(g.torch(), g.rules().torch.start);
        assert_eq!(g.sim().tick(), 0);
        assert_eq!(g.sim().hash(), hash, "free actions leave the sim untouched");
    }

    #[test]
    fn a_move_sets_the_facing() {
        let mut g = Game::new(level(ROOM)).expect("game");
        for dir in [Compass::E, Compass::S, Compass::W, Compass::N] {
            g.apply(Command::Move(dir));
            assert_eq!(g.party().1, dir, "after moving {dir:?}");
        }
    }

    #[test]
    fn blocked_move_costs_nothing_and_keeps_the_facing() {
        let mut g = Game::new(level(ROOM)).expect("game");
        g.apply(Command::Move(Compass::E));
        g.apply(Command::Move(Compass::N));
        assert_eq!(g.party(), (at(3, 1), Compass::N));
        let before = state(&g);
        assert_eq!(g.apply(Command::Move(Compass::E)), vec![Event::Blocked]);
        assert_eq!(g.apply(Command::Move(Compass::NE)), vec![Event::Blocked]);
        assert_eq!(state(&g), before);
        assert_eq!(g.party().1, Compass::N, "neither E nor NE");
    }

    #[test]
    fn diagonal_through_open_corners_moves_and_costs_one_step() {
        let mut g = Game::new(level(ROOM)).expect("game");
        let events = g.apply(Command::Move(Compass::NE));
        assert_eq!(
            events,
            vec![
                Event::Moved {
                    x: 3,
                    y: 1,
                    z: 0,
                    facing: Compass::NE
                },
                Event::TorchBurned {
                    spent: 1,
                    left: 119
                },
                Event::Ticked {
                    tick: 4,
                    hash: g.sim().hash(),
                    state: g.state_hash()
                },
            ]
        );
        assert_eq!(g.torch(), 119);
        assert_eq!(g.sim().tick(), 4);
        for (dir, cell) in [
            (Compass::SW, at(2, 2)),
            (Compass::SE, at(3, 3)),
            (Compass::NW, at(2, 2)),
        ] {
            g.apply(Command::Move(dir));
            assert_eq!(g.party(), (cell, dir), "after {dir:?}");
        }
    }

    #[test]
    fn diagonal_between_wall_corners_is_blocked_and_free() {
        for text in [CORNER_BOTH, CORNER_E, CORNER_S] {
            let mut g = Game::new(level(text)).expect("game");
            let before = state(&g);
            assert_eq!(
                g.apply(Command::Move(Compass::SE)),
                vec![Event::Blocked],
                "{text:?}"
            );
            assert_eq!(state(&g), before, "{text:?}");
            assert_eq!(g.party().1, Compass::N);
        }
    }

    #[test]
    fn diagonals_off_the_grid_edge_never_panic() {
        let mut g = Game::new(level(EDGE)).expect("game");
        let before = state(&g);
        for dir in [
            Compass::N,
            Compass::W,
            Compass::NW,
            Compass::NE,
            Compass::SW,
        ] {
            assert_eq!(g.apply(Command::Move(dir)), vec![Event::Blocked], "{dir:?}");
            assert_eq!(state(&g), before, "{dir:?}");
        }
        g.apply(Command::Move(Compass::SE));
        assert_eq!(g.party().0, at(1, 1));
    }

    #[test]
    fn step_cell_never_overflows() {
        let dims = Dims {
            w: u16::MAX,
            h: u16::MAX,
            d: 1,
        };
        let near_max = Pos {
            x: u16::MAX - 1,
            y: u16::MAX - 1,
            z: 0,
        };
        for dir in [Compass::N, Compass::W, Compass::NW] {
            assert!(step_cell(near_max, dir, dims).is_some(), "{dir:?}");
        }
        for dir in [
            Compass::NE,
            Compass::E,
            Compass::SE,
            Compass::S,
            Compass::SW,
        ] {
            assert_eq!(step_cell(near_max, dir, dims), None, "{dir:?}");
        }
        let origin = at(0, 0);
        for dir in [Compass::E, Compass::SE, Compass::S] {
            assert!(step_cell(origin, dir, dims).is_some(), "{dir:?}");
        }
        for dir in [
            Compass::N,
            Compass::NE,
            Compass::SW,
            Compass::W,
            Compass::NW,
        ] {
            assert_eq!(step_cell(origin, dir, dims), None, "{dir:?}");
        }
        // Every direction from every corner of the largest grid, nothing panics.
        for x in [0, 1, u16::MAX - 1, u16::MAX] {
            for y in [0, 1, u16::MAX - 1, u16::MAX] {
                for dir in Compass::ALL {
                    let _ = step_cell(Pos { x, y, z: 0 }, dir, dims);
                    let _ = step_cell(Pos { x, y, z: u16::MAX }, dir, dims);
                }
            }
        }
    }

    #[test]
    fn lane_allows_a_solid_target_but_not_a_cornered_one() {
        // CORNER_E: wall at (2, 1), floor at (2, 2).
        let sim = level(CORNER_E).to_sim(AMBIENT).expect("sim builds");
        let lane = super::lane;
        assert_eq!(
            lane(&sim, at(1, 1), Compass::E),
            Some(at(2, 1)),
            "solid target"
        );
        assert_eq!(move_target(&sim, at(1, 1), Compass::E), None);
        assert_eq!(
            lane(&sim, at(1, 1), Compass::SE),
            None,
            "cornered by (2, 1)"
        );
        assert_eq!(move_target(&sim, at(1, 1), Compass::SE), None);
        assert_eq!(lane(&sim, at(1, 1), Compass::S), Some(at(1, 2)));
        assert_eq!(move_target(&sim, at(1, 1), Compass::S), Some(at(1, 2)));
        // Off the grid, a solid target and a cornered diagonal are all different.
        let edge = level(EDGE).to_sim(AMBIENT).expect("sim builds");
        assert_eq!(lane(&edge, at(0, 0), Compass::N), None);
        assert_eq!(lane(&edge, at(0, 0), Compass::NW), None);
        assert_eq!(lane(&edge, at(0, 0), Compass::SE), Some(at(1, 1)));
    }

    #[test]
    fn torch_out_removes_light_and_never_underflows() {
        let mut g = scaffold();
        set_torch(&mut g, 2);
        // Two waits empty the torch and the cold bites in the other six, which is
        // enough to bring the Guard down but not to freeze the party.
        let mut events = Vec::new();
        for _ in 0..8 {
            events.extend(g.apply(Command::Wait));
        }
        assert_eq!(g.torch(), 0);
        // The torch gives no light; the scaffold's one brazier still does, so what is lit is
        // exactly what the brazier lights.
        assert_eq!(
            lit_cells(&g),
            brazier_lit(&g),
            "no light but the brazier's once the torch is out"
        );
        assert_eq!(g.sim().tick(), 8 * u64::from(TICKS_PER_STEP));

        let count = |wanted: fn(&Event) -> bool| events.iter().filter(|e| wanted(e)).count();
        assert_eq!(count(|e| matches!(e, Event::TorchOut)), 1, "reported once");
        assert_eq!(
            count(|e| matches!(e, Event::TorchBurned { .. })),
            2,
            "only real burns are reported"
        );
        assert_eq!(count(|e| matches!(e, Event::Ticked { .. })), 8);
        assert_eq!(
            events.last(),
            Some(&Event::Ticked {
                tick: 32,
                hash: g.sim().hash(),
                state: g.state_hash()
            })
        );
        assert_eq!(
            g.members().map(|m| m.warmth),
            [0, 4, 4],
            "the Guard is down"
        );

        // The game keeps going: moving in the dark still works and still ticks;
        // the cold now takes the Scout.
        let events = g.apply(Command::Move(Compass::N));
        assert_eq!(
            events,
            vec![
                Event::Moved {
                    x: 3,
                    y: 2,
                    z: 0,
                    facing: Compass::N
                },
                Event::PartyHit {
                    by: HitSource::Cold,
                    member: Role::Scout,
                    damage: 1,
                    left: 3
                },
                Event::Ticked {
                    tick: 36,
                    hash: g.sim().hash(),
                    state: g.state_hash()
                },
            ]
        );
        assert_eq!(g.torch(), 0);
        assert_eq!(lit_cells(&g), brazier_lit(&g), "still only the brazier's");
        assert_eq!(g.sim().tick(), 36);
    }

    /// How many cells the braziers of `game`'s level light on their own, worked
    /// out here from the level and `light.brazier` and not through the game.
    fn brazier_lit(game: &Game) -> usize {
        let level = game.level();
        let mut sim = level.to_sim(AMBIENT).expect("sim");
        let lights: Vec<(Pos, u8)> = level
            .sources
            .iter()
            .map(|&(pos, _)| (pos, game.rules().light.brazier))
            .collect();
        sim.relight(&lights);
        let d = sim.dims();
        let mut n = 0;
        for z in 0..d.d {
            for y in 0..d.h {
                for x in 0..d.w {
                    if sim.light(Pos { x, y, z }) > 0 {
                        n += 1;
                    }
                }
            }
        }
        n
    }

    /// A one-row level: `@`, `before` floor cells, one `*` (at x = before + 2),
    /// `after` floor cells and the exit.
    fn brazier_lane(before: usize, after: usize) -> Level {
        level(&lane(&format!(
            "@{}*{}E",
            ".".repeat(before),
            ".".repeat(after)
        )))
    }

    #[test]
    fn a_brazier_lights_its_neighbourhood_with_the_torch_out() {
        // The brazier is at x = 15; the party at x = 1 is 14 tiles away.
        let mut g = Game::new(brazier_lane(13, 8)).expect("game");
        assert_eq!(g.level().sources[0].0, at(15, 1));
        set_torch(&mut g, 0);
        g.relight();
        for x in 1..=24_u16 {
            let want = 5_u8.saturating_sub(u8::try_from(x.abs_diff(15)).expect("small"));
            assert_eq!(g.sim().light(at(x, 1)), want, "x = {x}");
        }
        // Nothing else is lit but the walls beside the lit floor.
        for x in 1..=24_u16 {
            for y in [0_u16, 2] {
                let beside = g.sim().light(at(x, 1)).saturating_sub(1);
                assert_eq!(g.sim().light(at(x, y)), beside, "wall ({x}, {y})");
            }
        }
        assert_eq!(lit_cells(&g), brazier_lit(&g));
        assert_eq!(lit_cells(&g), 9 + 2 * 7, "floor x 11..=19, walls x 12..=18");
    }

    #[test]
    fn the_torch_and_a_brazier_light_the_union() {
        // Party at x = 1 (torch 6), brazier at x = 6 (5): a cell takes the
        // higher of the two, as `Sim::relight` does.
        let g = Game::new(brazier_lane(4, 5)).expect("game");
        assert_eq!(g.level().sources[0].0, at(6, 1));
        for x in 1..=12_u16 {
            let d = |from: u16| u8::try_from(x.abs_diff(from)).expect("small");
            let torch = 6_u8.saturating_sub(d(1));
            let brazier = 5_u8.saturating_sub(d(6));
            assert_eq!(g.sim().light(at(x, 1)), torch.max(brazier), "x = {x}");
        }
        // x = 3 is the torch's, x = 5 the brazier's: both kinds are in the row.
        assert!(g.sim().light(at(3, 1)) > 5_u8.saturating_sub(3));
        assert!(g.sim().light(at(5, 1)) > 6_u8.saturating_sub(4));
    }

    /// A walled yard of `,` beside a room with one door-less gap at (4, 2).
    const YARD: &str = "#########\n#,,,#...#\n#,,,..@E#\n#,,,#...#\n#########\n";

    fn sky_game(sky: u8) -> Game {
        let rules = rules_with("sky = 2", &format!("sky = {sky}"));
        let mut g = Game::with_rules(level(YARD), rules).expect("game");
        set_torch(&mut g, 0);
        g.relight();
        g
    }

    #[test]
    fn sky_light_enters_a_room_through_an_opening_and_falls_off() {
        let g = sky_game(5);
        assert_eq!(g.level().sky.len(), 9);
        // The yard is lit at the sky's level; through the gap the light falls
        // one level per tile.
        for (x, want) in [(1, 5), (2, 5), (3, 5), (4, 4), (5, 3), (6, 2), (7, 1)] {
            assert_eq!(g.sim().light(at(x, 2)), want, "x = {x}, y = 2");
        }
        // Off the line it falls by taxicab distance from the gap.
        assert_eq!(g.sim().light(at(5, 1)), 2);
        assert_eq!(g.sim().light(at(6, 1)), 1);
        assert_eq!(g.sim().light(at(7, 1)), 0);
        // The standard sky level of 2 reaches one tile into the room.
        let g = sky_game(2);
        assert_eq!(g.sim().light(at(3, 2)), 2);
        assert_eq!(g.sim().light(at(4, 2)), 1);
        assert_eq!(g.sim().light(at(5, 2)), 0);
    }

    #[test]
    fn sky_does_not_light_through_walls() {
        let rules = rules_with("sky = 2", "sky = 5");
        let mut g = Game::with_rules(level("########\n#,#..@E#\n########\n"), rules).expect("game");
        set_torch(&mut g, 0);
        g.relight();
        assert_eq!(g.sim().light(at(1, 1)), 5);
        assert_eq!(g.sim().light(at(2, 1)), 4, "the wall's own face is lit");
        for x in 3..=6 {
            assert_eq!(g.sim().light(at(x, 1)), 0, "beyond the wall, x = {x}");
        }
    }

    #[test]
    fn seen_includes_static_lit_cells_at_step_zero() {
        // Brazier at x = 12; the torch (6) reaches x = 6, the brazier x = 8..=16.
        let g = Game::new(brazier_lane(10, 8)).expect("game");
        assert_eq!(g.level().sources[0].0, at(12, 1));
        for x in [1, 6, 8, 12, 16] {
            assert!(g.seen(at(x, 1)), "x = {x} is lit at step 0");
        }
        for x in [7, 17, 20] {
            assert!(!g.seen(at(x, 1)), "x = {x} is not lit by anything");
        }
        // And the sky: the yard is seen without the party going there.
        let g = Game::new(level(YARD)).expect("game");
        assert!(g.seen(at(1, 1)) && g.seen(at(2, 3)));
    }

    #[test]
    fn light_zero_turns_a_source_off() {
        // Sky at x = 1, brazier at x = 11: far enough apart that neither reaches
        // the other's tile.
        let text = "################\n#,@........*..E#\n################\n";
        let off = |from: &str, to: &str| {
            let r = Rules::parse(&STANDARD_RULES.replacen(from, to, 1)).expect("rules");
            let mut g = Game::with_rules(level(text), r).expect("game");
            set_torch(&mut g, 0);
            g.relight();
            g
        };
        let standard = off("sky = 2", "sky = 2");
        assert!(
            lit_cells(&standard) > 0,
            "both sources light with the standard values"
        );
        let no_brazier = off("brazier = 5", "brazier = 0");
        assert!(no_brazier.sim().light(at(1, 1)) > 0, "the sky still lights");
        assert_eq!(no_brazier.sim().light(at(11, 1)), 0, "the brazier is off");
        let no_sky = off("sky = 2", "sky = 0");
        assert_eq!(no_sky.sim().light(at(1, 1)), 0, "the sky is off");
        assert!(
            no_sky.sim().light(at(11, 1)) > 0,
            "the brazier still lights"
        );
        let both = STANDARD_RULES
            .replacen("brazier = 5", "brazier = 0", 1)
            .replacen("sky = 2", "sky = 0", 1);
        let mut g =
            Game::with_rules(level(text), Rules::parse(&both).expect("rules")).expect("game");
        assert!(g.static_lights().is_empty());
        set_torch(&mut g, 0);
        g.relight();
        assert_eq!(
            lit_cells(&g),
            0,
            "torch out and every static source off: dark"
        );
    }

    fn at3(x: u16, y: u16, z: u16) -> Pos {
        Pos { x, y, z }
    }

    #[test]
    fn stair_lamps_light_their_cells_and_a_lamp_is_a_heat_source() {
        use rimedelve_world::fixtures::{TWOFLOOR, ruin_of};
        let mut g = Game::new(ruin_of(&TWOFLOOR).expect("parses")).expect("game");
        // Both stair cells are lamps at `light.lamp` (4), sorted by (z, y, x).
        assert_eq!(
            g.static_lights(),
            vec![(at3(3, 2, 0), 4), (at3(3, 2, 2), 4)]
        );
        set_torch(&mut g, 0);
        g.relight();
        assert_eq!(g.sim().light(at3(3, 2, 0)), 4, "the `>` lamp");
        assert_eq!(g.sim().light(at3(3, 2, 2)), 4, "the `<` lamp, on floor 2");
        assert_eq!(g.sim().light(at3(1, 1, 0)), 1, "three tiles from a lamp");
        // The lamp also holds its cell at `ice.lamp_temp`.
        assert_eq!(g.sim().temp(at3(3, 2, 0)), g.rules().ice.lamp_temp);
        assert_eq!(g.sim().temp(at3(3, 2, 2)), g.rules().ice.lamp_temp);
        // Seen includes the lamp's cells, per layer.
        assert!(g.seen(at3(3, 2, 2)), "floor 2's lamp lit it at step 0");
        // `light.lamp = 0` turns the lamps off.
        let off = rules_with("lamp = 4", "lamp = 0");
        let g = Game::with_rules(ruin_of(&TWOFLOOR).expect("parses"), off).expect("game");
        assert!(g.static_lights().is_empty());
    }

    #[test]
    fn a_plain_game_starts_on_the_levels_own_sim_with_no_ticks_run() {
        // The reference is the level's own sim, lit by its brazier and the torch.
        let level = level(SCAFFOLD_LEVEL);
        let g = Game::new(level.clone()).expect("game");
        let mut reference = level.to_sim(AMBIENT).expect("sim");
        let mut lights: Vec<(Pos, u8)> = vec![
            (level.sources[0].0, g.rules().light.brazier),
            (level.start, 6),
        ];
        lights.sort_by_key(|&(p, _)| (p.z, p.y, p.x));
        reference.relight(&lights);
        assert_eq!(g.sim().hash(), reference.hash());
        assert_eq!(g.sim().tick(), 0, "nothing was settled");
        assert_eq!(g.sim().dims().d, 1);
    }

    /// The light a game would have from its torch alone: a fresh sim of the level, lit from the
    /// party's cell while the torch burns.
    fn torch_only_light(game: &Game) -> Vec<u8> {
        let mut sim = game.level().to_sim(AMBIENT).expect("sim");
        if game.torch() > 0 {
            sim.relight(&[(game.party().0, game.profile().light)]);
        } else {
            sim.relight(&[]);
        }
        let d = sim.dims();
        let mut out = Vec::new();
        for z in 0..d.d {
            for y in 0..d.h {
                for x in 0..d.w {
                    out.push(sim.light(Pos { x, y, z }));
                }
            }
        }
        out
    }

    fn light_of(game: &Game) -> Vec<u8> {
        let d = game.sim().dims();
        let mut out = Vec::new();
        for z in 0..d.d {
            for y in 0..d.h {
                for x in 0..d.w {
                    out.push(game.sim().light(Pos { x, y, z }));
                }
            }
        }
        out
    }

    #[test]
    fn a_level_without_fixed_lights_is_lit_by_the_torch_alone() {
        for text in [
            CORRIDOR,
            ROOM,
            "#######\n#@..#.#\n#.#...#\n#...#E#\n#######\n",
        ] {
            let lvl = level(text);
            assert!(lvl.sources.is_empty() && lvl.sky.is_empty(), "{text}");
            let mut g = Game::new(lvl).expect("game");
            assert_eq!(light_of(&g), torch_only_light(&g), "start of {text}");
            set_torch(&mut g, 3);
            for cmd in parse_script("dsdwa.dd.wsdd") {
                g.apply(cmd);
                assert_eq!(light_of(&g), torch_only_light(&g), "{text} after {cmd:?}");
            }
        }
    }

    #[test]
    fn parse_script_maps_keys() {
        assert_eq!(
            parse_script("wasdqezc.tuf"),
            vec![
                Command::Move(Compass::N),
                Command::Move(Compass::W),
                Command::Move(Compass::S),
                Command::Move(Compass::E),
                Command::Move(Compass::NW),
                Command::Move(Compass::NE),
                Command::Move(Compass::SW),
                Command::Move(Compass::SE),
                Command::Wait,
                Command::ToggleThermal,
                Command::Climb,
                Command::Thaw,
            ]
        );
        assert_eq!(parse_script(""), vec![]);
        assert_eq!(
            parse_script("w x1\nW?é d"),
            vec![Command::Move(Compass::N), Command::Move(Compass::E)],
            "other characters, including capitals and whitespace, are ignored"
        );
    }

    #[test]
    fn each_letter_on_its_own_gives_one_command() {
        for (script, command) in [
            ("w", Command::Move(Compass::N)),
            ("a", Command::Move(Compass::W)),
            ("s", Command::Move(Compass::S)),
            ("d", Command::Move(Compass::E)),
            (".", Command::Wait),
            ("t", Command::ToggleThermal),
        ] {
            assert_eq!(parse_script(script), vec![command], "{script}");
        }
    }

    #[test]
    fn the_scaffold_walk_keeps_its_simulation_hashes() {
        // The expected hashes are recorded values. They change when the scaffold level changes, or
        // the way its heat, ice or light is worked out.
        let (game, _) = replay(level(SCAFFOLD_LEVEL), &parse_script("")).expect("replay");
        assert_eq!(game.sim().hash(), 0x7e99_ce1a_6fa4_017d);

        let (game, _) = replay(level(SCAFFOLD_LEVEL), &parse_script("wwdw")).expect("replay");
        assert_eq!(game.party(), (Pos { x: 4, y: 1, z: 0 }, Compass::E));
        assert_eq!(game.torch(), 117);
        assert_eq!(game.sim().tick(), 12);
        assert_eq!(game.sim().hash(), 0xed48_9887_979b_ef76);
    }

    const CORRIDOR: &str = "############\n#@........E#\n############\n";

    fn seen_cells(game: &Game) -> usize {
        let d = game.sim().dims();
        let mut n = 0;
        for z in 0..d.d {
            for y in 0..d.h {
                for x in 0..d.w {
                    if game.seen(Pos { x, y, z }) {
                        n += 1;
                    }
                }
            }
        }
        n
    }

    #[test]
    fn new_marks_the_start_frame_seen() {
        let g = Game::new(level(CORRIDOR)).expect("game");
        let d = g.sim().dims();
        for y in 0..d.h {
            for x in 0..d.w {
                let pos = at(x, y);
                if g.sim().light(pos) > 0 {
                    assert!(g.seen(pos), "lit cell ({x}, {y}) is seen");
                }
            }
        }
        assert_eq!(seen_cells(&g), lit_cells(&g));
        assert!(lit_cells(&g) > 0);
        assert!(!g.seen(at(9, 1)), "far floor is not seen");
    }

    #[test]
    fn seen_survives_the_light_moving_on() {
        let mut g = Game::new(level(CORRIDOR)).expect("game");
        for _ in 0..8 {
            g.apply(Command::Move(Compass::E));
        }
        assert_eq!(g.party().0, at(9, 1));
        assert_eq!(g.sim().light(at(2, 1)), 0, "the light has moved on");
        assert!(g.seen(at(2, 1)), "the cell is remembered");
    }

    #[test]
    fn lit_walls_are_seen() {
        let g = Game::new(level(CORRIDOR)).expect("game");
        assert!(g.sim().light(at(1, 0)) > 0);
        assert!(g.seen(at(1, 0)), "the wall above the party");
    }

    #[test]
    fn cells_never_lit_are_not_seen() {
        let g = Game::new(level(CORRIDOR)).expect("game");
        for pos in [at(9, 1), at(10, 1), at(11, 1), at(9, 0), at(10, 2)] {
            assert_eq!(g.sim().light(pos), 0);
            assert!(!g.seen(pos), "{pos:?}");
        }
    }

    #[test]
    fn thermal_sight_does_not_mark_cells_seen() {
        let mut g = Game::new(level(CORRIDOR)).expect("game");
        let before = seen_cells(&g);
        g.apply(Command::ToggleThermal);
        assert!(g.thermal());
        assert_eq!(seen_cells(&g), before);
    }

    #[test]
    fn torch_out_marks_nothing_new() {
        let mut g = Game::new(level(CORRIDOR)).expect("game");
        let start = seen_cells(&g);
        set_torch(&mut g, 1);
        g.apply(Command::Move(Compass::E));
        assert_eq!(g.torch(), 0);
        let after_burn = seen_cells(&g);
        assert_eq!(after_burn, start, "the burning step added nothing either");
        for _ in 0..6 {
            g.apply(Command::Move(Compass::E));
        }
        assert_eq!(g.party().0, at(8, 1));
        assert_eq!(seen_cells(&g), after_burn, "no new cells in the dark");
        assert!(!g.seen(at(8, 1)), "the party's own cell was never lit");
    }

    /// The `(spent, left)` of the torch burn in `events`, if there was one.
    fn burned(events: &[Event]) -> Option<(u16, u16)> {
        events.iter().find_map(|e| match e {
            Event::TorchBurned { spent, left } => Some((*spent, *left)),
            _ => None,
        })
    }

    #[test]
    fn costs_come_from_the_rules() {
        let text = STANDARD_RULES
            .replacen("move_orthogonal = 1", "move_orthogonal = 3", 1)
            .replacen("move_diagonal = 1", "move_diagonal = 5", 1)
            .replacen("wait = 1", "wait = 2", 1)
            .replacen("attack = 2", "attack = 7", 1)
            .replacen("thermal_per_step = 1", "thermal_per_step = 4", 1);
        let rules = Rules::parse(&text).expect("rules parse");
        assert_eq!(
            (
                rules.cost.move_orthogonal,
                rules.cost.move_diagonal,
                rules.cost.wait,
                rules.cost.attack,
                rules.cost.thermal_per_step
            ),
            (3, 5, 2, 7, 4)
        );
        let mut g = Game::with_rules(level(ROOM), rules).expect("game");
        assert_eq!(
            burned(&g.apply(Command::Move(Compass::E))),
            Some((3, 117)),
            "a straight move"
        );
        assert_eq!(
            burned(&g.apply(Command::Move(Compass::NW))),
            Some((5, 112)),
            "a diagonal"
        );
        assert_eq!(burned(&g.apply(Command::Wait)), Some((2, 110)), "a wait");
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalSet { on: true }]
        );
        assert_eq!(burned(&g.apply(Command::Wait)), Some((6, 104)));
        assert_eq!(burned(&g.apply(Command::Move(Compass::W))), Some((7, 97)));
        assert_eq!(burned(&g.apply(Command::Move(Compass::SE))), Some((9, 88)));
        assert_eq!(g.torch(), 88);
    }

    #[test]
    fn a_costly_action_never_underflows() {
        let mut g = Game::with_rules(level(&lane("@..E")), rules_with("wait = 1", "wait = 2"))
            .expect("game");
        set_torch(&mut g, 1);
        let events = g.apply(Command::Wait);
        assert_eq!(
            &events[..2],
            &[Event::TorchBurned { spent: 1, left: 0 }, Event::TorchOut]
        );
        assert_eq!(g.torch(), 0);
        // With nothing left a further action burns nothing and reports nothing.
        let events = g.apply(Command::Wait);
        assert_eq!(burned(&events), None);
        assert!(!events.contains(&Event::TorchOut));
        assert_eq!(g.torch(), 0);
    }

    #[test]
    fn thermal_adds_one_a_step_and_switches_off_with_the_torch() {
        let mut g = Game::new(level(&lane("@......E"))).expect("game");
        set_torch(&mut g, 3);
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalSet { on: true }]
        );
        let events = g.apply(Command::Wait);
        assert_eq!(burned(&events), Some((2, 1)));
        assert!(g.thermal(), "still on with torch left");
        let events = g.apply(Command::Wait);
        assert_eq!(
            &events[..3],
            &[
                Event::TorchBurned { spent: 1, left: 0 },
                Event::TorchOut,
                Event::ThermalSet { on: false }
            ]
        );
        assert!(!g.thermal());
    }

    #[test]
    fn thermal_cannot_start_with_the_torch_out() {
        let mut g = Game::new(level(&lane("@..E"))).expect("game");
        set_torch(&mut g, 0);
        let before = state(&g);
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalDenied {
                why: ThermalDenial::TorchOut
            }]
        );
        assert!(!g.thermal());
        assert_eq!(state(&g), before, "a denied toggle is free");
    }

    #[test]
    fn state_hash_changes_with_party_torch_thermal_and_seen() {
        let base = scaffold().state_hash();
        assert_eq!(
            base,
            scaffold().state_hash(),
            "the same game, the same hash"
        );

        // A move.
        let mut moved = scaffold();
        moved.apply(Command::Move(Compass::N));
        assert_ne!(moved.state_hash(), base);

        // The torch alone: the sim hash is untouched.
        let mut dimmer = scaffold();
        set_torch(&mut dimmer, 50);
        assert_eq!(dimmer.sim().hash(), scaffold().sim().hash());
        assert_ne!(dimmer.state_hash(), base);

        // Thermal sight alone.
        let mut thermal = scaffold();
        thermal.apply(Command::ToggleThermal);
        assert_eq!(thermal.sim().hash(), scaffold().sim().hash());
        assert_ne!(thermal.state_hash(), base);

        // The seen cells alone.
        let mut remembered = scaffold();
        remembered.seen[0] = !remembered.seen[0];
        assert_eq!(remembered.sim().hash(), scaffold().sim().hash());
        assert_ne!(remembered.state_hash(), base);

        // The same script played twice gives the same hash.
        let (a, _) = replay(level(SCAFFOLD_LEVEL), &parse_script("wwdw")).expect("replay");
        let (b, _) = replay(level(SCAFFOLD_LEVEL), &parse_script("wwdw")).expect("replay");
        assert_eq!(a.state_hash(), b.state_hash());
        assert_ne!(a.state_hash(), base);

        // Different rules, different hash.
        let other = Game::with_rules(
            level(SCAFFOLD_LEVEL),
            rules_with("per_action = 1", "per_action = 2"),
        )
        .expect("game");
        assert_ne!(other.state_hash(), base);
    }

    #[test]
    fn state_hash_ends_the_step() {
        let mut g = scaffold();
        for cmd in parse_script("wwd.") {
            let events = g.apply(cmd);
            let Some(Event::Ticked { state, hash, .. }) = events.last() else {
                panic!("a step ends with Ticked: {events:?}");
            };
            assert_eq!(*state, g.state_hash());
            assert_eq!(*hash, g.sim().hash());
        }
    }

    /// The state hash of a plain game, written out by hand. After the contacts come the ruin parts:
    /// the number of floors and then only zeros.
    fn reference_hash(g: &Game) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u64(g.rules.hash());
        h.write_u64(g.sim.hash());
        h.write_u8(match g.kind {
            PartyKind::Villagers => 0,
            PartyKind::Volunteers => 1,
        });
        h.write_u8(match g.outcome {
            Outcome::Ongoing => 0,
            Outcome::Extracted => 1,
            Outcome::Frozen => 2,
        });
        let (pos, facing) = g.party();
        h.write_u16(pos.x);
        h.write_u16(pos.y);
        h.write_u16(pos.z);
        h.write_u8(compass_index(facing));
        h.write_u16(g.torch());
        h.write_u8(u8::from(g.thermal));
        for member in g.members() {
            h.write_u8(member.warmth);
        }
        for &seen in &g.seen {
            h.write_u8(u8::from(seen));
        }
        g.hash_enemies(&mut h);
        g.hash_contacts(&mut h);
        // The zeros: the counts of doors, water cells and ice blocks (`u64` each), the boiler-cut
        // flag (`u8`), the counts of haul spots and markers (`u64` each), the descent (`u32`).
        h.write(&u16::from(g.level.floors).to_le_bytes());
        h.write(&[0; 8 * 3 + 1 + 8 * 2 + 4]);
        h.finish()
    }

    #[test]
    fn the_state_hash_of_a_plain_game_has_empty_ruin_parts() {
        let mut g = scaffold();
        assert_eq!(g.state_hash(), reference_hash(&g));
        for cmd in parse_script("wwd.t") {
            g.apply(cmd);
            assert_eq!(g.state_hash(), reference_hash(&g), "after {cmd:?}");
        }
        let (proving, _) =
            replay(level(rimedelve_world::PROVING_LEVEL), &parse_script("ddd")).expect("replay");
        assert_eq!(proving.state_hash(), reference_hash(&proving));
    }

    fn cold_level() -> Level {
        level(&lane("@.......E"))
    }

    fn hit(by: HitSource, member: Role, damage: u8, left: u8) -> Event {
        Event::PartyHit {
            by,
            member,
            damage,
            left,
        }
    }

    #[test]
    fn the_cold_bites_front_first_once_the_torch_is_out() {
        let mut g = Game::new(cold_level()).expect("game");
        set_torch(&mut g, 2);
        let mut downs = Vec::new();
        for n in 1..=8 {
            let events = g.apply(Command::Wait);
            match n {
                1 | 2 => assert!(
                    !events.iter().any(|e| matches!(e, Event::PartyHit { .. })),
                    "wait {n} is not bitten"
                ),
                3 => assert_eq!(events[0], hit(HitSource::Cold, Role::Guard, 1, 5)),
                _ => {}
            }
            if events.contains(&Event::MemberDown {
                member: Role::Guard,
            }) {
                downs.push(n);
            }
        }
        assert_eq!(downs, vec![8], "the sixth bite brings the Guard down");
        assert_eq!(warmth(&g), [0, 4, 4]);
    }

    #[test]
    fn the_action_that_empties_the_torch_is_not_bitten() {
        let mut g = Game::new(cold_level()).expect("game");
        set_torch(&mut g, 1);
        let events = g.apply(Command::Wait);
        assert!(events.contains(&Event::TorchOut));
        assert!(!events.iter().any(|e| matches!(e, Event::PartyHit { .. })));
        assert_eq!(warmth(&g), [6, 4, 4]);
    }

    /// The cold level with the torch out, after 14 moves that alternate east and west.
    fn frozen_game() -> (Game, Vec<Event>) {
        let mut g = Game::new(cold_level()).expect("game");
        set_torch(&mut g, 0);
        let mut last = Vec::new();
        for n in 0..14 {
            let dir = if n % 2 == 0 { Compass::E } else { Compass::W };
            last = g.apply(Command::Move(dir));
        }
        (g, last)
    }

    #[test]
    fn a_party_frozen_by_the_cold_ends_the_descent() {
        let (g, events) = frozen_game();
        let tail = &events[events.len() - 3..];
        assert_eq!(
            tail,
            &[
                Event::MemberDown {
                    member: Role::Torchbearer
                },
                Event::DescentEnded {
                    outcome: Outcome::Frozen,
                    x: 1,
                    y: 1,
                    z: 0
                },
                Event::Ticked {
                    tick: 56,
                    hash: g.sim().hash(),
                    state: g.state_hash()
                },
            ]
        );
        assert_eq!(warmth(&g), [0, 0, 0]);
        assert_eq!(g.sim().tick(), 56);
        assert_eq!(g.outcome(), Outcome::Frozen);
    }

    #[test]
    fn after_the_end_everything_is_blocked_and_free() {
        let (mut g, _) = frozen_game();
        let before = g.state_hash();
        for cmd in [
            Command::Move(Compass::E),
            Command::Wait,
            Command::ToggleThermal,
            Command::Climb,
        ] {
            assert_eq!(g.apply(cmd), vec![Event::Blocked], "{cmd:?}");
            assert_eq!(g.state_hash(), before, "{cmd:?}");
        }
        assert_eq!(g.sim().tick(), 56);
    }

    #[test]
    fn climbing_on_the_entrance_ends_the_descent() {
        let mut g = Game::new(level(&lane("@.E.."))).expect("game");
        g.apply(Command::Move(Compass::E));
        g.apply(Command::Move(Compass::E));
        assert_eq!(g.party().0, at(3, 1));
        assert_eq!(
            g.outcome(),
            Outcome::Ongoing,
            "stepping on the exit is not leaving"
        );
        let events = g.apply(Command::Climb);
        assert_eq!(
            events,
            vec![
                Event::TorchBurned {
                    spent: 1,
                    left: 117
                },
                Event::DescentEnded {
                    outcome: Outcome::Extracted,
                    x: 3,
                    y: 1,
                    z: 0
                },
                Event::Ticked {
                    tick: 12,
                    hash: g.sim().hash(),
                    state: g.state_hash()
                },
            ]
        );
        assert_eq!(g.outcome(), Outcome::Extracted);
        assert_eq!(g.apply(Command::Wait), vec![Event::Blocked]);
        assert_eq!(g.apply(Command::Climb), vec![Event::Blocked]);
    }

    /// `@.E..` with the party standing on the entrance.
    fn on_the_entrance(rules: Rules) -> Game {
        let mut g = Game::with_rules(level(&lane("@.E..")), rules).expect("game");
        g.apply(Command::Move(Compass::E));
        g.apply(Command::Move(Compass::E));
        assert_eq!(g.party().0, at(3, 1));
        g
    }

    #[test]
    fn climb_costs_the_climb_key() {
        let mut g = on_the_entrance(rules_with("climb = 1", "climb = 3"));
        let events = g.apply(Command::Climb);
        assert_eq!(burned(&events), Some((3, 115)), "{events:?}");
        assert_eq!(g.outcome(), Outcome::Extracted);
    }

    #[test]
    fn waiting_on_the_entrance_does_not_climb_out() {
        let mut g = on_the_entrance(Rules::standard().expect("rules"));
        let events = g.apply(Command::Wait);
        assert_eq!(
            burned(&events),
            Some((1, 117)),
            "an ordinary wait: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::DescentEnded { .. })),
            "{events:?}"
        );
        assert_eq!(g.outcome(), Outcome::Ongoing);
        assert_eq!(g.party().0, at(3, 1));
        // And the climb is still there for the next command.
        g.apply(Command::Climb);
        assert_eq!(g.outcome(), Outcome::Extracted);
    }

    #[test]
    fn climb_elsewhere_is_free_and_denied() {
        let mut g = Game::new(level(&lane("@.E.."))).expect("game");
        let hash = g.state_hash();
        let tick = g.sim().tick();
        assert_eq!(g.apply(Command::Climb), vec![Event::ClimbDenied]);
        assert_eq!(g.state_hash(), hash, "a denied climb changes nothing");
        assert_eq!(g.sim().tick(), tick, "and runs no sim step");
        assert_eq!(g.outcome(), Outcome::Ongoing);
        assert!(g.climb_denied(), "the panel can say why");
        g.apply(Command::Move(Compass::E));
        assert!(!g.climb_denied(), "the next command clears it");
    }

    #[test]
    fn climb_with_the_torch_out_still_works_and_bites_once() {
        let mut g = on_the_entrance(Rules::standard().expect("rules"));
        set_torch(&mut g, 0);
        let events = g.apply(Command::Climb);
        assert_eq!(
            events[..2],
            [
                hit(HitSource::Cold, Role::Guard, 1, 5),
                Event::DescentEnded {
                    outcome: Outcome::Extracted,
                    x: 3,
                    y: 1,
                    z: 0
                }
            ],
            "{events:?}"
        );
        assert_eq!(events.len(), 3, "one bite, then the climb: {events:?}");
        assert_eq!(g.outcome(), Outcome::Extracted);
    }

    #[test]
    fn steps_home_equals_the_shortest_walk() {
        // The way round the wall is S S E E NE NE: 6 moves, two of them
        // diagonal (4-way it would be 8). The first NE out of (2, 3) towards
        // (3, 2) is cornered by the wall at (2, 2), so the walk goes via (3, 3).
        let g = Game::new(level("#######\n#@#..E#\n#.#...#\n#.....#\n#######\n")).expect("game");
        assert_eq!(g.steps_home(), Some(6));
        let mut g = g;
        for (dir, left) in [
            (Compass::S, 5),
            (Compass::S, 4),
            (Compass::E, 3),
            (Compass::E, 2),
            (Compass::NE, 1),
            (Compass::NE, 0),
        ] {
            g.apply(Command::Move(dir));
            assert_eq!(g.steps_home(), Some(left), "after {dir:?}");
        }
        assert_eq!(g.party().0, g.level().exit);
    }

    #[test]
    fn steps_home_is_none_when_walled_in() {
        let g = Game::new(level(&lane("@#E"))).expect("game");
        assert_eq!(g.steps_home(), None);
        // Without the wall there is a walk again, two moves long.
        let g = Game::new(level(&lane("@.E"))).expect("game");
        assert_eq!(g.steps_home(), Some(2));
    }

    #[test]
    fn stepping_on_the_exit_does_not_end_the_descent() {
        let mut g = Game::new(level(&lane("@.E.."))).expect("game");
        g.apply(Command::Move(Compass::E));
        let events = g.apply(Command::Move(Compass::E));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::DescentEnded { .. }))
        );
        assert_eq!(g.outcome(), Outcome::Ongoing);
        // Waiting anywhere else does not climb out either.
        let mut g = Game::new(level(&lane("@.E.."))).expect("game");
        let events = g.apply(Command::Wait);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::DescentEnded { .. }))
        );
    }

    #[test]
    fn volunteers_are_weaker_and_leave_the_pool_alone() {
        let rules = Rules::standard().expect("standard rules");
        let g = Game::with_party(cold_level(), rules.clone(), PartyKind::Volunteers).expect("game");
        assert_eq!(warmth(&g), [3, 3, 3]);
        assert_eq!(g.party_kind(), PartyKind::Volunteers);
        assert_eq!(g.profile().strike, 2);
        assert_eq!(g.workers_home(), 7, "ongoing");

        // Extracted.
        let mut out = Game::with_party(level(&lane("@E")), rules.clone(), PartyKind::Volunteers)
            .expect("game");
        out.apply(Command::Move(Compass::E));
        out.apply(Command::Climb);
        assert_eq!(out.outcome(), Outcome::Extracted);
        assert_eq!(out.workers_home(), 7);

        // Frozen: 9 bites.
        let mut cold = Game::with_party(cold_level(), rules, PartyKind::Volunteers).expect("game");
        set_torch(&mut cold, 0);
        for _ in 0..9 {
            cold.apply(Command::Wait);
        }
        assert_eq!(cold.outcome(), Outcome::Frozen);
        assert_eq!(cold.workers_home(), 7);

        // Villagers, for contrast: four are at home while the party is out, and still only four
        // after it has frozen.
        let mut villagers = Game::new(cold_level()).expect("game");
        assert_eq!(villagers.workers_home(), 4);
        set_torch(&mut villagers, 0);
        for _ in 0..14 {
            villagers.apply(Command::Wait);
        }
        assert_eq!(villagers.outcome(), Outcome::Frozen);
        assert_eq!(villagers.workers_home(), 4);
    }

    #[test]
    fn thermal_needs_a_standing_scout() {
        let mut g = Game::new(cold_level()).expect("game");
        set_warmth(&mut g, Role::Scout, 0);
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalDenied {
                why: ThermalDenial::NoScout
            }]
        );
        assert!(!g.thermal());
    }

    #[test]
    fn a_scout_going_down_switches_thermal_off() {
        let mut g = Game::new(cold_level()).expect("game");
        g.apply(Command::ToggleThermal);
        assert!(g.thermal());
        set_warmth(&mut g, Role::Scout, 1);
        let mut events = Vec::new();
        g.hurt(HitSource::Cold, Role::Scout, 1, &mut events);
        g.settle_thermal(&mut events);
        assert_eq!(
            events,
            vec![
                hit(HitSource::Cold, Role::Scout, 1, 0),
                Event::MemberDown {
                    member: Role::Scout
                },
                Event::ThermalSet { on: false },
            ]
        );
        assert!(!g.thermal());
        assert!(!g.profile().thermal);
    }

    #[test]
    fn a_torchbearer_down_dims_the_light() {
        let text = lane("@..........E");
        let mut normal = Game::new(level(&text)).expect("game");
        normal.apply(Command::Wait);
        assert!(
            normal.sim().light(at(6, 1)) > 0,
            "5 tiles on with a full torch"
        );
        let mut dim = Game::new(level(&text)).expect("game");
        set_warmth(&mut dim, Role::Torchbearer, 0);
        dim.apply(Command::Wait);
        assert!(dim.sim().light(at(3, 1)) > 0, "2 tiles on");
        assert_eq!(dim.sim().light(at(4, 1)), 0, "3 tiles is dark");
        assert_eq!(dim.profile().light, 3);
    }

    #[test]
    fn state_hash_covers_party_state() {
        let base = Game::new(cold_level()).expect("game").state_hash();
        // A warmth change.
        let mut g = Game::new(cold_level()).expect("game");
        set_warmth(&mut g, Role::Guard, 5);
        assert_ne!(g.state_hash(), base);
        // The outcome.
        let mut g = Game::new(cold_level()).expect("game");
        g.outcome = Outcome::Extracted;
        assert_ne!(g.state_hash(), base);
        let mut f = Game::new(cold_level()).expect("game");
        f.outcome = Outcome::Frozen;
        assert_ne!(f.state_hash(), g.state_hash());
        // The party kind alone: the same warmth values either way.
        let rules = Rules::standard().expect("standard rules");
        let mut v =
            Game::with_party(cold_level(), rules.clone(), PartyKind::Volunteers).expect("game");
        let mut w = Game::new(cold_level()).expect("game");
        for role in Role::ALL {
            set_warmth(&mut v, role, 4);
            set_warmth(&mut w, role, 4);
        }
        assert_ne!(v.state_hash(), w.state_hash());
    }

    #[test]
    fn clear_display_forgets_the_last_action_and_moves_no_hash() {
        // Events kept and a climb denied, then a thermal denial: all display only.
        let mut g = Game::new(cold_level()).expect("game");
        g.apply(Command::Wait);
        assert!(!g.last_events().is_empty());
        g.apply(Command::Climb);
        assert!(g.climb_denied(), "the party is not at the entrance");
        let (state, sim) = (g.state_hash(), g.sim().hash());
        g.clear_display();
        assert!(g.last_events().is_empty());
        assert!(!g.climb_denied());
        assert_eq!(g.thermal_denial(), None);
        assert_eq!(g.thaw_denial(), None);
        assert_eq!(g.state_hash(), state, "the state hash does not move");
        assert_eq!(g.sim().hash(), sim, "nor does the sim hash");
        let mut scoutless = Game::new(cold_level()).expect("game");
        set_warmth(&mut scoutless, Role::Scout, 0);
        scoutless.apply(Command::ToggleThermal);
        assert!(scoutless.thermal_denial().is_some());
        let before = scoutless.state_hash();
        scoutless.clear_display();
        assert_eq!(scoutless.thermal_denial(), None);
        assert_eq!(scoutless.state_hash(), before);
    }

    #[test]
    fn actions_that_change_nothing_keep_the_last_meaningful_events() {
        // A wait gives events; a blocked move, a free thermal toggle and a denied
        // toggle do not replace them.
        let mut g = Game::new(cold_level()).expect("game");
        assert!(g.last_events().is_empty(), "nothing has happened yet");
        g.apply(Command::Wait);
        let waited = g.last_events().to_vec();
        assert!(matches!(waited.last(), Some(Event::Ticked { .. })));

        assert_eq!(g.apply(Command::Move(Compass::N)), vec![Event::Blocked]);
        assert_eq!(g.last_events(), waited, "a blocked move");
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalSet { on: true }]
        );
        assert_eq!(g.last_events(), waited, "a free thermal toggle");
        assert_eq!(
            g.apply(Command::ToggleThermal),
            vec![Event::ThermalSet { on: false }]
        );
        assert_eq!(g.last_events(), waited, "switching off");

        set_torch(&mut g, 0);
        let denied = g.apply(Command::ToggleThermal);
        assert!(matches!(denied.as_slice(), [Event::ThermalDenied { .. }]));
        assert_eq!(g.last_events(), waited, "a denied toggle");

        // An action that does something replaces them.
        g.apply(Command::Wait);
        assert_ne!(g.last_events(), waited);
    }

    #[test]
    fn a_denied_toggle_is_remembered_for_the_panel_until_the_next_command() {
        // Torch out, then no Scout: both denials show their reason, and neither
        // reaches `last_events` or the state hash.
        let mut g = Game::new(cold_level()).expect("game");
        g.apply(Command::Wait);
        let waited = g.last_events().to_vec();
        assert_eq!(g.thermal_denial(), None, "nothing denied yet");

        set_torch(&mut g, 0);
        let before = g.state_hash();
        g.apply(Command::ToggleThermal);
        assert_eq!(g.thermal_denial(), Some(ThermalDenial::TorchOut));
        assert_eq!(g.last_events(), waited, "not in the last events");
        assert_eq!(g.state_hash(), before, "not in the state hash");

        // Asking again keeps showing it; a blocked move clears it.
        g.apply(Command::ToggleThermal);
        assert_eq!(g.thermal_denial(), Some(ThermalDenial::TorchOut));
        assert_eq!(g.apply(Command::Move(Compass::N)), vec![Event::Blocked]);
        assert_eq!(g.thermal_denial(), None, "the next command clears it");
        assert_eq!(g.last_events(), waited);
        assert_eq!(g.state_hash(), before);

        // Another game that never saw a denial hashes the same.
        let mut quiet = Game::new(cold_level()).expect("game");
        quiet.apply(Command::Wait);
        set_torch(&mut quiet, 0);
        assert_eq!(quiet.state_hash(), g.state_hash());
        g.apply(Command::ToggleThermal);
        assert_eq!(g.thermal_denial(), Some(ThermalDenial::TorchOut));
        assert_eq!(
            g.state_hash(),
            quiet.state_hash(),
            "a pending denial changes no hash"
        );

        // Any action that does something clears it, and a new denial can follow.
        g.apply(Command::Wait);
        assert_eq!(g.thermal_denial(), None, "a wait clears it");

        let mut scoutless = Game::new(cold_level()).expect("game");
        set_warmth(&mut scoutless, Role::Scout, 0);
        let before = scoutless.state_hash();
        scoutless.apply(Command::ToggleThermal);
        assert_eq!(scoutless.thermal_denial(), Some(ThermalDenial::NoScout));
        assert_eq!(scoutless.state_hash(), before);
        assert!(
            scoutless.last_events().is_empty(),
            "and not in the last events"
        );
        // A toggle that works clears it too.
        let mut ok = Game::new(cold_level()).expect("game");
        set_torch(&mut ok, 0);
        ok.apply(Command::ToggleThermal);
        assert!(ok.thermal_denial().is_some());
        set_torch(&mut ok, 50);
        assert_eq!(
            ok.apply(Command::ToggleThermal),
            vec![Event::ThermalSet { on: true }]
        );
        assert_eq!(ok.thermal_denial(), None, "a granted toggle clears it");
    }
}
