//! The campaign: the pool of villagers, the ruin's memory and the way a descent begins and ends.
//!
//! A descent is one [`Game`]; a campaign owns what outlives it. A campaign is plain data (see also
//! `ruin_state`): it holds neither the rules nor the level. A call that needs them gets them as
//! [`Content`].

use rimedelve_proto::Outcome;
use rimedelve_sim::Pos;
use rimedelve_sim::hash::Fnv1a;
use rimedelve_world::{BlockId, DoorId, Level, SpotId};

use crate::game::{Game, GameError, Start};
use crate::haul::{Haul, ItemId};
use crate::ruin_state::{FrozenParty, RuinState, RunState, restock};
use crate::rules::{PartyKind, Rules};
use crate::settlement::{Bonuses, Settlement, SettlementError};
use crate::terrain::Opened;

// The mode, the content with a surface and `Campaign::apply` live in their own module.
pub use crate::campaign_surface::{ApplyError, Mode, SurfaceContent};
// The way home from a descent.
pub use crate::campaign_return::{ReturnError, ReturnFailure, ReturnStep, Returned};

/// The size of a party: three members.
pub const PARTY_SIZE: u16 = 3;

/// The rules and the ruin a campaign runs on. Borrowed, so a campaign holds no `Rules` and no
/// `Level`.
#[derive(Debug, Clone, Copy)]
pub struct Content<'a> {
    pub rules: &'a Rules,
    pub ruin: &'a Level,
}

/// The villagers of the settlement. `home + out + frozen == start` always.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pool {
    pub start: u16,
    /// At home: the workers.
    pub home: u16,
    /// In a villager party that is descending now.
    pub out: u16,
    /// In frozen villager parties, three to a party.
    pub frozen: u16,
}

/// Why a party may not leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// A villager party leaves only while `floor` villagers stay home.
    KeepHome { home: u16, floor: u16 },
    /// A party is already down there.
    DescentOn,
}

/// Why a descent could not begin. Nothing changes in the campaign when it fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DescentError {
    Send(SendError),
    /// `DescentOptions::enemy_spots` names an id that is not an enemy spot of the ruin,
    /// or one with no enemy in it now.
    BadSpot(SpotId),
    /// `DescentOptions::floor_limit` is `Some(0)`: there is no floor 0.
    BadFloorLimit(u8),
    /// The game could not be built.
    Build(GameError),
    /// Every frozen-party id has been given out (`u32::MAX`): a party that froze could
    /// leave no marker with an id of its own, so no descent begins. Ids are never reused.
    FrozenIdsExhausted,
    /// The campaign's settlement was built under other rules than the ones passed in, so the jobs'
    /// bonuses cannot be read.
    Settlement(SettlementError),
    /// The first descent is not open yet: the surface clock has not reached it.
    Locked,
    /// Every descent attempt number has been given out: nothing could tell a new game from one
    /// given up.
    AttemptsExhausted,
}

impl From<SendError> for DescentError {
    fn from(e: SendError) -> DescentError {
        DescentError::Send(e)
    }
}

impl Pool {
    /// A pool of `start` villagers, all at home.
    pub fn new(start: u16) -> Pool {
        Pool {
            start,
            home: start,
            out: 0,
            frozen: 0,
        }
    }

    /// The villagers at work in the settlement.
    pub fn workers(&self) -> u16 {
        self.home
    }

    /// Whether a villager party may leave: `home - 3 >= keep_home`.
    pub fn can_send_villagers(&self, keep_home: u16) -> Result<(), SendError> {
        match self.home.checked_sub(PARTY_SIZE) {
            Some(left) if left >= keep_home => Ok(()),
            _ => Err(SendError::KeepHome {
                home: self.home,
                floor: keep_home,
            }),
        }
    }

    /// A villager party leaves. The caller has checked [`Pool::can_send_villagers`].
    pub fn send_villagers(&mut self) {
        let party = PARTY_SIZE.min(self.home);
        self.home -= party;
        self.out += party;
    }

    /// The party that is out comes home.
    pub fn return_party(&mut self) {
        self.home += self.out;
        self.out = 0;
    }

    /// The party that is out freezes where it fell.
    pub fn freeze_party(&mut self) {
        self.frozen += self.out;
        self.out = 0;
    }

    /// `members` frozen villagers are thawed and come home.
    pub fn recover(&mut self, members: u16) {
        let members = members.min(self.frozen);
        self.frozen -= members;
        self.home += members;
    }

    fn hash(&self, h: &mut Fnv1a) {
        h.write_u16(self.start);
        h.write_u16(self.home);
        h.write_u16(self.out);
        h.write_u16(self.frozen);
    }
}

/// How a descent differs from the ordinary one. The defaults change nothing; the first descent of
/// a campaign that starts with nothing unlocked uses other values
/// ([`Campaign::first_descent_options`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescentOptions {
    /// The starting torch as a whole percent of the one the party would get without this option,
    /// rounded down and never below 1.
    pub torch_percent: u16,
    /// `Some(ids)`: only these enemy spots spawn. Each must be a present enemy spot.
    pub enemy_spots: Option<Vec<SpotId>>,
    /// `Some(n)`: the party may enter floors 1 to `n`; every stair down from floor `n`
    /// is a wall.
    pub floor_limit: Option<u8>,
}

impl Default for DescentOptions {
    fn default() -> DescentOptions {
        DescentOptions {
            torch_percent: 100,
            enemy_spots: None,
            floor_limit: None,
        }
    }
}

impl DescentOptions {
    /// The starting torch without a bonus: `torch.start * torch_percent / 100` in integers, at
    /// least 1 and at most `u16::MAX`.
    pub fn torch(&self, rules: &Rules) -> u16 {
        self.torch_with(rules, Bonuses::NONE)
    }

    /// The starting torch with the jobs' and the lantern's percent: `torch.start * (100 +
    /// percents) / 100` first, then this option's percent of that result, each step an integer
    /// division, never 0 and never past a `u16`. With [`Bonuses::NONE`] it is
    /// [`DescentOptions::torch`] to the unit.
    pub fn torch_with(&self, rules: &Rules, bonuses: Bonuses) -> u16 {
        let built = u64::from(bonuses.torch(rules.torch.start));
        let torch = built * u64::from(self.torch_percent) / 100;
        u16::try_from(torch).unwrap_or(u16::MAX).max(1)
    }

    /// The enemy spots that spawn: the present ones, or the named ones.
    pub(crate) fn spawned(
        &self,
        level: &Level,
        ruin: &RuinState,
    ) -> Result<Vec<SpotId>, DescentError> {
        let mut spawned: Vec<SpotId> = match &self.enemy_spots {
            None => level
                .ids
                .spots
                .iter()
                .copied()
                .filter(|&id| RuinState::present(&ruin.enemies, id))
                .collect(),
            Some(named) => {
                for &id in named {
                    let known = level.ids.spots.contains(&id);
                    if !known || !RuinState::present(&ruin.enemies, id) {
                        return Err(DescentError::BadSpot(id));
                    }
                }
                named.clone()
            }
        };
        spawned.sort();
        spawned.dedup();
        Ok(spawned)
    }

    /// The stair cells that become walls: every `>` on floor `n`.
    pub(crate) fn sealed_stairs(&self, level: &Level) -> Result<Vec<Pos>, DescentError> {
        let Some(limit) = self.floor_limit else {
            return Ok(Vec::new());
        };
        if limit == 0 {
            return Err(DescentError::BadFloorLimit(0));
        }
        let layer = 2 * (u16::from(limit) - 1);
        Ok(level
            .stairs
            .iter()
            .filter(|s| s.down && s.from.z == layer)
            .map(|s| s.from)
            .collect())
    }
}

/// What a finished descent changed, for the after-action report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescentReport {
    pub outcome: Outcome,
    pub kind: PartyKind,
    /// What came home: the party's haul when it climbed out, plus the haul of every
    /// frozen party it brought home. Nothing when the party froze (see `stranded`)
    /// and nothing for a void descent.
    pub haul: Haul,
    /// What a party that froze carried and could not deliver: it waits on a villager party's
    /// marker for a rescue and is lost with a volunteer party's. Empty unless the party froze.
    pub stranded: Haul,
    /// The doors melted in this descent.
    pub melted: Vec<DoorId>,
    /// The ice blocks thawed in this descent.
    pub thawed_blocks: Vec<BlockId>,
    /// The enemy spots whose enemy died.
    pub killed: Vec<SpotId>,
    /// The caches and relics taken. They are gone from the ruin whatever became of the
    /// party that took them.
    pub taken: Vec<ItemId>,
    /// Where the party fell, when it froze.
    pub fell_at: Option<Pos>,
    /// Where its marker stands: where it fell, or else the nearest tile that a later party can
    /// always reach and come home from.
    pub placed_at: Option<Pos>,
    /// Every cell seen so far, in this descent or an earlier one. The campaign keeps them. Empty
    /// for a void descent.
    pub seen: Vec<bool>,
    /// The frozen villagers who came home with the rescuers (a multiple of three; 0
    /// when no thaw was claimed or the rescuers did not climb out). Their haul is
    /// already in `haul`, once.
    pub recovered: u16,
}

impl DescentReport {
    /// The report of a descent that never finished: nothing happened.
    fn void(kind: PartyKind) -> DescentReport {
        DescentReport {
            outcome: Outcome::Ongoing,
            kind,
            haul: Haul::default(),
            stranded: Haul::default(),
            melted: Vec::new(),
            thawed_blocks: Vec::new(),
            killed: Vec::new(),
            taken: Vec::new(),
            fell_at: None,
            placed_at: None,
            seen: Vec::new(),
            recovered: 0,
        }
    }
}

/// Why a finished game was not taken back. The campaign is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishError {
    /// No party is down.
    NotDescending,
    /// The game is not the one this campaign sent: another kind of party, another
    /// descent number, or a game built from another campaign state.
    NotThisDescent,
}

/// The party that is down now, and which game it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Descending {
    pub kind: PartyKind,
    /// The number of the descent, `ruin.descents + 1` when it began.
    pub number: u32,
    /// The state hash of the game when it began: it binds a game to the descent that
    /// issued it, so a game of another campaign state is refused even at the same
    /// descent number.
    pub origin: u64,
}

/// What a finished descent still has to do to the pool: the party home or frozen, and the
/// recovered villagers home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PoolMove {
    pub(crate) kind: PartyKind,
    pub(crate) outcome: Outcome,
    pub(crate) members: u16,
}

/// What a skipped rescue has cost so far, for the player to see: the villagers frozen now and the
/// descents since the oldest of them froze. A skip is free; this only tells the player what waiting
/// costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunningCost {
    pub workers_frozen: u16,
    /// Descents finished since the oldest frozen villager party froze (0 when none).
    pub descents: u32,
}

/// Everything that outlives a descent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Campaign {
    pub pool: Pool,
    pub ruin: RuinState,
    /// The party that is down there now, if any, and which game it is: a volunteer
    /// party changes no count in the pool, so the pool cannot say.
    pub descending: Option<Descending>,
    /// How the campaign ends, fixed when it starts.
    pub mode: Mode,
    /// The settlement around the descents: `None` for a campaign from [`Campaign::new`], which is
    /// the ruin alone, `Some` for one from [`Campaign::new_settled`] or [`Campaign::new_first`].
    pub settlement: Option<Settlement>,
}

impl Campaign {
    /// A campaign nobody has begun: every villager home, the ruin untouched,
    /// no settlement (see [`Campaign::new_settled`]), the mode standard.
    pub fn new(content: &Content) -> Campaign {
        Campaign {
            pool: Pool::new(content.rules.villagers.start),
            ruin: RuinState::new(content),
            descending: None,
            mode: Mode::Standard,
            settlement: None,
        }
    }

    /// The villagers at work in the settlement.
    pub fn workers(&self) -> u16 {
        self.pool.workers()
    }

    /// What leaving the frozen where they are has cost: how many workers are frozen and for how
    /// many descents. Volunteer markers are not counted.
    pub fn running_cost(&self) -> RunningCost {
        let oldest = self
            .ruin
            .frozen
            .iter()
            .filter(|f| f.kind == PartyKind::Villagers)
            .map(|f| f.since)
            .min();
        RunningCost {
            workers_frozen: self.pool.frozen,
            descents: oldest.map_or(0, |since| self.ruin.descents.saturating_sub(since)),
        }
    }

    /// The ruin as the next descent finds it: volunteer markers cleared and the haul they held
    /// lost, then restocked ([`restock`]).
    pub fn prepared(&self, content: &Content) -> RuinState {
        let mut ruin = self.ruin.clone();
        ruin.frozen.retain(|f| f.kind == PartyKind::Villagers);
        restock(&mut ruin, content);
        ruin
    }

    /// Sends a party down: checks the keep-home floor for villagers, builds the game
    /// from the ruin as the next descent finds it (volunteer markers cleared, restocked),
    /// then moves the villagers out. A failure leaves the campaign as it was.
    ///
    /// The restocked ruin is **staged, not stored**: `self.ruin` is as it was until the descent
    /// ends with a result (`Extracted` or `Frozen`). A descent that never ends
    /// ([`Campaign::finish_descent`] on an ongoing game, or [`Campaign::abandon`]) is a pure undo,
    /// so begin-and-void cycles refill nothing.
    pub fn begin_descent(
        &mut self,
        content: &Content,
        kind: PartyKind,
        opts: DescentOptions,
    ) -> Result<Game, DescentError> {
        let game = Game::descend(content, self, kind, opts)?;
        if kind == PartyKind::Villagers {
            self.pool.send_villagers();
        }
        self.descending = Some(Descending {
            kind,
            number: game.run.descent,
            origin: game.run.origin,
        });
        self.restaff(); // A villager party's three workers come off the jobs
        Ok(game)
    }

    /// The game was dropped, not finished: the party comes home and nothing changes
    /// in the ruin, as a void descent. Returns whether a party was down.
    pub fn abandon(&mut self) -> bool {
        let Some(down) = self.descending.take() else {
            return false;
        };
        if down.kind == PartyKind::Villagers {
            self.pool.return_party();
        }
        // The next descent is a new attempt, so the game that was given up cannot be returned
        // against it. The ruin and the pool are as they were.
        if let Some(s) = &mut self.settlement {
            s.attempt = s.attempt.saturating_add(1);
        }
        self.restaff();
        true
    }

    /// Takes the finished descent back: the pool, the ruin's memory and the report.
    ///
    /// The game must be the one this campaign sent: the party kind, the descent number and the
    /// state the game began from must match, else [`FinishError`] and nothing changes. A descent
    /// still ongoing is void, a pure undo: the party comes home, nothing it did is recorded and the
    /// report is empty. The report's haul is what came home.
    pub fn finish_descent(
        &mut self,
        content: &Content,
        game: Game,
    ) -> Result<DescentReport, FinishError> {
        let report = self.finish_descent_pool(content, game)?;
        self.restaff(); // Staffing follows the pool at once
        Ok(report)
    }

    /// Whether `game` is the one this campaign sent (the head of [`Campaign::finish_descent`]),
    /// changing nothing. `Campaign::return_home` asks it before it runs the away burn, so a game
    /// that will be refused burns nothing.
    pub(crate) fn check_finish(&self, game: &Game) -> Result<Descending, FinishError> {
        let Some(down) = self.descending else {
            return Err(FinishError::NotDescending);
        };
        if down.kind != game.party_kind()
            || down.number != game.run.descent
            || down.origin != game.run.origin
            || down.number != self.ruin.descents.saturating_add(1)
        {
            return Err(FinishError::NotThisDescent);
        }
        // A game given up with `abandon` is another attempt than the one now down.
        if self
            .settlement
            .as_ref()
            .is_some_and(|s| s.attempt != game.run.attempt)
        {
            return Err(FinishError::NotThisDescent);
        }
        Ok(down)
    }

    /// [`Campaign::finish_descent`] before the settlement's staffing follows the pool.
    fn finish_descent_pool(
        &mut self,
        content: &Content,
        game: Game,
    ) -> Result<DescentReport, FinishError> {
        let (report, pool_move) = self.finish_accounting(content, game)?;
        self.settle_pool(pool_move);
        Ok(report)
    }

    /// Where the party's members go when the descent ends: the last step of
    /// [`Campaign::finish_descent`], split out so `Campaign::return_home` can add the haul to the
    /// furnace before the members come home.
    pub(crate) fn settle_pool(&mut self, mv: PoolMove) {
        if mv.kind == PartyKind::Villagers {
            match mv.outcome {
                Outcome::Frozen => self.pool.freeze_party(),
                Outcome::Extracted | Outcome::Ongoing => self.pool.return_party(),
            }
        }
        self.pool.recover(mv.members);
    }

    /// [`Campaign::finish_descent`] up to the pool: the ruin's memory and the report, and what
    /// is left to do to the pool.
    pub(crate) fn finish_accounting(
        &mut self,
        content: &Content,
        game: Game,
    ) -> Result<(DescentReport, PoolMove), FinishError> {
        let down = self.check_finish(&game)?;
        let kind = game.party_kind();
        self.descending = None;
        let outcome = game.outcome();
        if outcome == Outcome::Ongoing {
            let void = PoolMove {
                kind,
                outcome,
                members: 0,
            };
            return Ok((DescentReport::void(kind), void));
        }
        // The ruin as this descent found it: what `begin_descent` staged.
        let mut ruin = self.prepared(content);
        let (pos, _) = game.party();
        let opened = game.opened();
        let melted: Vec<DoorId> = opened
            .doors
            .iter()
            .copied()
            .filter(|id| !ruin.melted.contains(id))
            .collect();
        let thawed_blocks: Vec<BlockId> = opened
            .blocks
            .iter()
            .copied()
            .filter(|id| !ruin.thawed_blocks.contains(id))
            .collect();
        let alive: Vec<u16> = game.enemies().iter().map(|e| e.id).collect();
        let killed: Vec<SpotId> = game
            .run
            .spawned
            .iter()
            .copied()
            .filter(|id| !alive.contains(&id.0))
            .collect();
        let taken = game.taken();
        // The frozen parties the descent ends with: the old ones and this one. A thaw that was
        // claimed by a descent that climbed out has brought its party home: the villagers leave
        // the frozen count, the haul joins the rescuers' and the marker is gone. Any other thaw
        // was cancelled when the party froze.
        let (recovered, kept): (Vec<FrozenParty>, Vec<FrozenParty>) = game
            .run
            .markers
            .iter()
            .copied()
            .partition(|m| outcome == Outcome::Extracted && m.pending.is_some());
        let members = PARTY_SIZE.saturating_mul(u16::try_from(recovered.len()).unwrap_or(u16::MAX));
        // A party that climbed out delivers what it carried and what it brought home; a
        // party that froze delivers nothing, and what it carried stays on its marker.
        let mut delivered = Haul::default();
        let mut stranded = Haul::default();
        if outcome == Outcome::Extracted {
            delivered = game.haul();
            for party in &recovered {
                delivered = delivered.plus(party.haul);
            }
        } else {
            stranded = game.haul();
        }
        let report = DescentReport {
            outcome,
            kind,
            haul: delivered,
            stranded,
            melted,
            thawed_blocks,
            killed,
            taken,
            fell_at: (outcome == Outcome::Frozen).then_some(pos),
            placed_at: if outcome == Outcome::Frozen {
                game.run.markers.last().map(|m| m.pos)
            } else {
                None
            },
            seen: game.seen.clone(),
            recovered: members,
        };

        let number = down.number;
        for &id in &opened.doors {
            ruin.melted.push(id);
        }
        for &id in &opened.blocks {
            ruin.thawed_blocks.push(id);
        }
        for item in &report.taken {
            match *item {
                ItemId::Cache(id) => RuinState::empty(&mut ruin.caches, id, number),
                ItemId::Relic(id) => RuinState::empty(&mut ruin.relics, id, number),
            }
        }
        for &id in &report.killed {
            RuinState::empty(&mut ruin.enemies, id, number);
        }
        for (known, now) in ruin.seen.iter_mut().zip(&game.seen) {
            *known = *known || *now;
        }
        ruin.descents = number;
        ruin.frozen = kept;
        ruin.next_frozen = game.run.next_frozen;
        ruin.sort();
        self.ruin = ruin;
        let pool_move = PoolMove {
            kind,
            outcome,
            members,
        };
        Ok((report, pool_move))
    }

    /// The hash of the whole campaign: the pool, who is down there, the ruin and, when
    /// there is a settlement, the mode and the settlement's hash.
    pub fn hash(&self) -> u64 {
        let mut h = Fnv1a::new();
        self.pool.hash(&mut h);
        match self.descending {
            None => h.write_u8(0),
            Some(down) => {
                h.write_u8(match down.kind {
                    PartyKind::Villagers => 1,
                    PartyKind::Volunteers => 2,
                });
                crate::ruin_state::write_u32(&mut h, down.number);
                h.write_u64(down.origin);
            }
        }
        h.write_u64(self.ruin.hash());
        // The mode counts only when there is a settlement: a campaign without one hashes the pool,
        // the party and the ruin alone.
        if let Some(settlement) = &self.settlement {
            h.write_u8(self.mode.code());
            h.write_u64(settlement.hash());
        }
        h.finish()
    }
}

impl Game {
    /// A descent of the ruin from the campaign's memory, the lower constructor that
    /// [`Campaign::begin_descent`] calls: the ruin as the next descent finds it
    /// (volunteer markers cleared, restocked), the doors and blocks earlier descents
    /// opened, the remembered layer, the spots that are full, the options. It checks
    /// the keep-home floor and that no party is already down, and changes nothing in
    /// `campaign`.
    pub fn descend(
        content: &Content,
        campaign: &Campaign,
        kind: PartyKind,
        opts: DescentOptions,
    ) -> Result<Game, DescentError> {
        if campaign.descending.is_some() {
            return Err(SendError::DescentOn.into());
        }
        // A campaign that starts with nothing unlocked keeps the descent shut until its tick.
        if let Some(s) = &campaign.settlement
            && !s.unlocked(rimedelve_proto::Unlock::FirstDescent)
        {
            return Err(DescentError::Locked);
        }
        // The first descent is built with the `[first]` options, whatever the caller passes.
        let opts = campaign.effective_options(content, opts);
        if let Some(s) = &campaign.settlement
            && s.attempt == u32::MAX
        {
            return Err(DescentError::AttemptsExhausted);
        }
        if kind == PartyKind::Villagers {
            campaign
                .pool
                .can_send_villagers(content.rules.villagers.keep_home)?;
        }
        // What the jobs and the lantern give the party is read now, with the full pool still at
        // home.
        let bonuses = campaign.descent_bonuses(content.rules, kind)?;
        let ruin = campaign.prepared(content);
        if ruin.next_frozen == u32::MAX {
            return Err(DescentError::FrozenIdsExhausted);
        }
        let level = content.ruin;
        let spawned = opts.spawned(level, &ruin)?;
        let sealed_stairs = opts.sealed_stairs(level)?;
        let workers = match kind {
            PartyKind::Villagers => campaign.pool.home.saturating_sub(PARTY_SIZE),
            PartyKind::Volunteers => campaign.pool.home,
        };
        let run = RunState {
            descent: ruin.descents.saturating_add(1),
            fuel: ruin.cache_phases(level),
            relics: ruin.relic_phases(level),
            spawned,
            workers: Some(workers),
            markers: ruin.frozen.clone(),
            next_frozen: ruin.next_frozen,
            origin: 0,
            attempt: campaign.settlement.as_ref().map_or(0, |s| s.attempt),
        };
        let start = Start {
            opened: Opened {
                doors: ruin.melted.clone(),
                blocks: ruin.thawed_blocks.clone(),
            },
            run,
            torch: opts.torch_with(content.rules, bonuses),
            warmth_bonus: bonuses.warmth_bonus,
            sealed_stairs,
            seen: ruin.seen.clone(),
        };
        let mut game = Game::start(level.clone(), content.rules.clone(), kind, start)
            .map_err(DescentError::Build)?;
        // The token that binds this game to the descent that issued it.
        game.run.origin = game.state_hash();
        Ok(game)
    }
}
