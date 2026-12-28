//! Commands in, events out: what a player may ask of the game, and what the game answers.

/// One of eight directions on the grid, clockwise from north: where the party moves and faces. `N`
/// is `y - 1`, as in the sim's four-way `Facing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compass {
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
    NW,
}

impl Compass {
    /// Every direction, clockwise from north.
    pub const ALL: [Compass; 8] = [
        Compass::N,
        Compass::NE,
        Compass::E,
        Compass::SE,
        Compass::S,
        Compass::SW,
        Compass::W,
        Compass::NW,
    ];

    /// The `(dx, dy)` one step in this direction adds to a cell.
    pub fn delta(self) -> (i32, i32) {
        match self {
            Compass::N => (0, -1),
            Compass::NE => (1, -1),
            Compass::E => (1, 0),
            Compass::SE => (1, 1),
            Compass::S => (0, 1),
            Compass::SW => (-1, 1),
            Compass::W => (-1, 0),
            Compass::NW => (-1, -1),
        }
    }

    /// Whether a step changes both `x` and `y`.
    pub fn is_diagonal(self) -> bool {
        matches!(self, Compass::NE | Compass::SE | Compass::SW | Compass::NW)
    }
}

/// What the player asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// One step in a compass direction.
    Move(Compass),
    Wait,
    ToggleThermal,
    /// Climb out. Valid only on the entrance cell, where it ends the descent as `Extracted`;
    /// anywhere else it is free and answers `ClimbDenied`.
    Climb,
    /// Thaw one target the party has seen: a sealed door, an ice block or a frozen villager party.
    /// The target is the faced cell when it holds one, else the first orthogonal neighbour that
    /// does, in the order N, E, S, W, else a frozen party on the party's own cell. Free and denied
    /// when there is nothing to thaw or the torch cannot pay.
    Thaw,
}

/// What a `Thaw` acted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThawTarget {
    /// A sealed door at `(x, y, z)`: it melts for good.
    Door { x: u16, y: u16, z: u16 },
    /// An ice block at `(x, y, z)`: it opens for good.
    IceBlock { x: u16, y: u16, z: u16 },
    /// A frozen party whose marker stands at `(x, y, z)`: it thaws and comes home when the
    /// rescuers climb out.
    Party { x: u16, y: u16, z: u16 },
}

/// What a party carries home: a fuel cache or a relic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    FuelCache,
    Relic,
}

/// Why a `Thaw` did nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThawDenial {
    /// The torch holds less than the price.
    Torch,
    /// The party has seen nothing to thaw on the faced cell, on the four cells beside it or on its
    /// own cell.
    NothingThere,
}

/// Why thermal sight would not switch on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalDenial {
    /// The torch is out: the sight burns torch and cannot start without it.
    TorchOut,
    /// No Scout is standing to work the sight.
    NoScout,
}

/// A member of the party, front to back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Guard,
    Scout,
    Torchbearer,
}

impl Role {
    /// Every role, front to back.
    pub const ALL: [Role; 3] = [Role::Guard, Role::Scout, Role::Torchbearer];

    /// The position in [`Role::ALL`]: 0 is the front.
    pub fn index(self) -> usize {
        match self {
            Role::Guard => 0,
            Role::Scout => 1,
            Role::Torchbearer => 2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Guard => "Guard",
            Role::Scout => "Scout",
            Role::Torchbearer => "Torchbearer",
        }
    }
}

/// How a descent stands or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ongoing,
    /// The party climbed out at the entrance (`Command::Climb`).
    Extracted,
    /// All three members are down: the party freezes where it stands.
    Frozen,
}

/// What hurt a party member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitSource {
    /// A melee blow from enemy `id` of kind index `kind`.
    Enemy { id: u16, kind: u8 },
    /// A ranged shot from enemy `id` of kind index `kind`.
    Shot { id: u16, kind: u8 },
    /// The cold, once the torch is out.
    Cold,
}

/// What happened as a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The party moved to `(x, y, z)` and now faces `facing`.
    Moved {
        x: u16,
        y: u16,
        z: u16,
        facing: Compass,
    },
    Blocked,
    /// `spent` torch units burned (more than 0); `left` is what remains.
    TorchBurned {
        spent: u16,
        left: u16,
    },
    /// The torch just reached zero.
    TorchOut,
    ThermalSet {
        on: bool,
    },
    /// Thermal sight would not switch on; the toggle was free.
    ThermalDenied {
        why: ThermalDenial,
    },
    /// A member lost `damage` warmth to `by` and has `left`.
    PartyHit {
        by: HitSource,
        member: Role,
        damage: u8,
        left: u8,
    },
    /// A member's warmth reached zero.
    MemberDown {
        member: Role,
    },
    /// The party struck enemy `id` of kind index `kind` for `damage`; it has
    /// `left` hp.
    Attacked {
        id: u16,
        kind: u8,
        damage: u8,
        left: u8,
    },
    /// Enemy `id` died at `(x, y, z)`.
    EnemyDied {
        id: u16,
        kind: u8,
        x: u16,
        y: u16,
        z: u16,
    },
    /// Enemy `id` noticed the party and is hunting it.
    EnemyNoticed {
        id: u16,
        kind: u8,
    },
    /// Enemy `id` moved to `(x, y, z)`.
    EnemyMoved {
        id: u16,
        kind: u8,
        x: u16,
        y: u16,
        z: u16,
    },
    /// A ranged enemy began to aim: the warning before its shot.
    EnemyAimed {
        id: u16,
        kind: u8,
    },
    /// A ranged enemy lost its line or the range and lowered its aim.
    AimBroken {
        id: u16,
        kind: u8,
    },
    /// The descent is over; the party stood at `(x, y, z)`.
    DescentEnded {
        outcome: Outcome,
        x: u16,
        y: u16,
        z: u16,
    },
    /// The step is over. `tick` counts the sim's ticks (several to a step), `hash` is the sim's
    /// checksum and `state` the whole game's (`Game::state_hash`).
    Ticked {
        tick: u64,
        hash: u64,
        state: u64,
    },
    /// `Climb` away from the entrance cell: free, and nothing changed.
    ClimbDenied,
    /// The party stepped onto a stair and was carried from layer `from_z` to layer `to_z`; `Moved`
    /// follows with the landing cell.
    StairsTaken {
        from_z: u16,
        to_z: u16,
    },
    /// The cold sealed the door at `(x, y, z)`.
    DoorSealed {
        x: u16,
        y: u16,
        z: u16,
    },
    /// A `Thaw` melted the door at `(x, y, z)` for good.
    DoorMelted {
        x: u16,
        y: u16,
        z: u16,
    },
    /// The water at `(x, y, z)` froze into walkable ice.
    WaterFroze {
        x: u16,
        y: u16,
        z: u16,
    },
    /// The ice at `(x, y, z)` melted back to water.
    WaterThawed {
        x: u16,
        y: u16,
        z: u16,
    },
    /// A `Thaw` worked on `target`; the price is in the `TorchBurned` that follows.
    Thawed {
        target: ThawTarget,
    },
    /// A `Thaw` did nothing and was free.
    ThawDenied {
        why: ThawDenial,
    },
    /// The party stepped on the trigger and the boiler was cut.
    BoilerCut,
    /// The party took the `item` on the cell it stepped onto.
    PickedUp {
        item: Item,
    },
    /// The party stepped onto an `item` it cannot carry: the cap holds it back and
    /// the item stays where it is.
    HaulFull {
        item: Item,
    },
    /// The party froze at `(fell_x, fell_y, fell_z)`, but its marker stands at `(x, y, z)`: a
    /// rescuer might not reach the place where it fell and get home again, so the marker took the
    /// nearest place that is safe. Given only when the two places differ.
    FrozenPlaced {
        fell_x: u16,
        fell_y: u16,
        fell_z: u16,
        x: u16,
        y: u16,
        z: u16,
    },
    /// The rescuers climbed out and a thawed party of `members` came home with them.
    Recovered {
        members: u16,
    },
}

// ---- The settlement on the surface. It has commands and events of its own; `Command` and `Event`
// above belong to the descent. ----

/// A job of the settlement: four jobs on seven sites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Job {
    Woodcutter,
    Stoker,
    Torchmaker,
    Tender,
}

impl Job {
    /// Every job, in the order the rules file lists them.
    pub const ALL: [Job; 4] = [Job::Woodcutter, Job::Stoker, Job::Torchmaker, Job::Tender];

    /// The word the rules file uses.
    pub fn name(self) -> &'static str {
        match self {
            Job::Woodcutter => "woodcutter",
            Job::Stoker => "stoker",
            Job::Torchmaker => "torchmaker",
            Job::Tender => "tender",
        }
    }

    /// The job a rules-file word names.
    pub fn from_name(name: &str) -> Option<Job> {
        Job::ALL.into_iter().find(|j| j.name() == name)
    }
}

/// A purchase at the settlement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upgrade {
    /// The deeper lantern: a villager party's torch grows by a share. It costs relics, so it can
    /// be bought only when the settlement holds enough of them.
    Lantern,
}

/// A part of the settlement that opens during a new campaign's first minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    /// The stoker sites.
    Stoker,
    /// The torchmaker site.
    Torchmaker,
    /// The party panel.
    PartyPanel,
    /// The tender site, when the first party comes home.
    Tender,
    /// The first descent.
    FirstDescent,
}

/// What the player, or the client's tick feeder, asks of the surface. The surface never reads a
/// clock: it advances only by `Tick` and `FastForward`, and a pause is simply no ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceCommand {
    /// One surface tick: six minutes, a tenth of a surface hour, under the standard rules.
    Tick,
    /// Run `ticks` ticks in one call: never more than the rules' `max_fast_forward`, and none
    /// after the fuel has reached zero.
    FastForward { ticks: u32 },
    /// Replace the job priority with a complete order, slot 1 first. An order that names a job
    /// more or fewer times than it has sites is refused and costs nothing.
    SetOrder { order: [Job; 7] },
    /// Buy an upgrade with relics. Without enough of them it is refused and costs nothing.
    BuyUpgrade { upgrade: Upgrade },
}

/// What happened on the surface. A site is named by its stable id (a number), fuel by thousandths
/// of a unit. In one tick the order is: `Ticked`, `FuelWasted`, `FuelLow`, `FuelZero`,
/// `RingChanged`, then site flips in id order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceEvent {
    /// The surface advanced to tick `tick`.
    Ticked { tick: u64 },
    /// The fuel fell to `milli`, at or below the low mark. It is only a warning to show.
    FuelLow { milli: u32 },
    /// The fuel reached zero.
    FuelZero,
    /// `milli` thousandths of a unit were lost, because the store was full.
    FuelWasted { milli: u32 },
    /// The warm ring's radius (Chebyshev tiles from the furnace) is now `radius`.
    RingChanged { radius: u16 },
    /// Site `site` left the ring and went dormant.
    SiteDormant { site: u16 },
    /// The ring reached site `site` and it woke.
    SiteWoke { site: u16 },
    /// A new job order was set.
    OrderSet,
    /// An upgrade was bought.
    UpgradeBought { upgrade: Upgrade },
    /// Something opened.
    Unlocked { unlock: Unlock },
    /// A fast-forward ended early, or at zero fuel. The surface stands at tick `at`.
    FastForwardStopped { at: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_matches_the_compass() {
        let expected = [
            (Compass::N, (0, -1)),
            (Compass::NE, (1, -1)),
            (Compass::E, (1, 0)),
            (Compass::SE, (1, 1)),
            (Compass::S, (0, 1)),
            (Compass::SW, (-1, 1)),
            (Compass::W, (-1, 0)),
            (Compass::NW, (-1, -1)),
        ];
        for (dir, delta) in expected {
            assert_eq!(dir.delta(), delta, "{dir:?}");
        }
    }

    #[test]
    fn all_lists_eight_distinct_directions_clockwise_from_north() {
        assert_eq!(
            Compass::ALL,
            [
                Compass::N,
                Compass::NE,
                Compass::E,
                Compass::SE,
                Compass::S,
                Compass::SW,
                Compass::W,
                Compass::NW,
            ]
        );
        for (i, a) in Compass::ALL.iter().enumerate() {
            for b in &Compass::ALL[i + 1..] {
                assert_ne!(a, b);
                assert_ne!(a.delta(), b.delta());
            }
        }
    }

    #[test]
    fn roles_run_front_to_back() {
        assert_eq!(Role::ALL, [Role::Guard, Role::Scout, Role::Torchbearer]);
        for (i, role) in Role::ALL.iter().enumerate() {
            assert_eq!(role.index(), i);
        }
        let names: Vec<&str> = Role::ALL.iter().map(|r| r.name()).collect();
        assert_eq!(names, ["Guard", "Scout", "Torchbearer"]);
    }

    #[test]
    fn exactly_four_directions_are_diagonal() {
        let diagonal: Vec<Compass> = Compass::ALL
            .iter()
            .copied()
            .filter(|d| d.is_diagonal())
            .collect();
        assert_eq!(
            diagonal,
            vec![Compass::NE, Compass::SE, Compass::SW, Compass::NW]
        );
        for dir in Compass::ALL {
            let (dx, dy) = dir.delta();
            assert_eq!(dir.is_diagonal(), dx != 0 && dy != 0, "{dir:?}");
        }
    }
}
