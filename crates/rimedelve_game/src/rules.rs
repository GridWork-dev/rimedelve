//! The rules of the game as data: the numbers in `assets/data/rules.txt`, read here by a small
//! hand-written parser. The settlement's sections are in `rules/settlement.rs`.
//!
//! The format is `[section]` headers and `key = value` lines; `#` starts a comment. Values are
//! decimal integers, except for a few letters and words: an enemy's glyph, the member it strikes
//! and the jobs in the settlement's order. Every mistake is an error with its line number, or
//! line 0 when a whole section is missing. Nothing here panics on bad input and nothing falls
//! back to a silent default.

use std::fmt;
use std::str::FromStr;

use rimedelve_proto::Job;
use rimedelve_sim::Temp;
use rimedelve_sim::hash::Fnv1a;

mod settlement;
#[cfg(test)]
mod settlement_tests;
pub use settlement::{
    FirstRules, FuelRules, JobRules, LanternRules, OrderRules, SITE_COUNT, SettlementRules,
    StokerRules, SurfaceRules, TenderRules, TorchmakerRules, WoodcutterRules, job_index, job_of,
};

/// The standard rules, embedded at build time.
pub const STANDARD_RULES: &str = include_str!("../../../assets/data/rules.txt");

/// Who makes up the party.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyKind {
    /// Villagers of the settlement: a party that freezes in the ruin costs it three workers until
    /// it is rescued.
    Villagers,
    /// Volunteers from outside the settlement: weaker, but they cost it no workers.
    Volunteers,
}

/// Which party member an enemy's blow lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strikes {
    Front,
    Back,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorchRules {
    pub start: u16,
    pub light: u8,
    pub light_dim: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostRules {
    pub move_orthogonal: u16,
    pub move_diagonal: u16,
    pub wait: u16,
    pub attack: u16,
    pub thermal_per_step: u16,
    /// Climbing out at the entrance.
    pub climb: u16,
    /// Walking onto a fuel cache or a relic.
    pub pickup: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColdRules {
    pub per_action: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThermalRules {
    pub range: u8,
    pub max_walls: u8,
    pub wall_loss: u8,
    pub frost_threshold: Temp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VillagerRules {
    pub start: u16,
    /// A villager party leaves only while this many villagers stay home; at least 1.
    pub keep_home: u16,
}

/// How the sim's ice level becomes game rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IceRules {
    /// Sim ice level at which an unmelted door seals.
    pub door_seals_at: u8,
    /// Sim ice level at which water becomes walkable ice.
    pub water_freezes_at: u8,
    /// Ice at or below this, and no one on the cell: ice goes back to water.
    pub water_thaws_at: u8,
    /// Sim ticks a ruin descent runs before it starts (at most 4096).
    pub settle_ticks: u16,
    /// Chebyshev radius around a stair in which no door may stand: the stair's lamp keeps the cells
    /// near it warm, so a door there would never seal.
    pub stair_zone: u8,
    /// The heat source on every stair cell.
    pub lamp_temp: Temp,
}

/// Thaw prices as a whole-number percent of `torch.start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThawRules {
    /// A frozen party.
    pub party_percent: u8,
    /// A door or an ice block.
    pub block_percent: u8,
}

/// How many fuel caches a party may carry; 0 means no cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HaulRules {
    pub volunteers_fuel_caches: u8,
    pub villagers_fuel_caches: u8,
}

/// Light levels of the static sources; 0 turns a source off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightRules {
    /// Every `*` heat source is also a brazier lighting its tile.
    pub brazier: u8,
    /// Every stair cell.
    pub lamp: u8,
    /// The boiler until the trigger cuts it.
    pub boiler: u8,
    /// Every open-sky tile.
    pub sky: u8,
    /// The settlement's furnace tile while fuel is above 0.
    pub furnace: u8,
    /// The furnace tile at zero fuel; at most `furnace`.
    pub ember: u8,
}

/// Restock after a descent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestockRules {
    /// How many fuel caches (`F`) the ruin's map has in all. The level validator checks the map
    /// against it.
    pub caches_total: u16,
    /// The most emptied caches that refill per descent.
    pub fuel_caches: u16,
    /// Share of emptied enemy spots that refill, rounded up.
    pub enemy_spots_percent: u8,
    pub fuel_per_cache: u16,
    /// Nothing refills within this many tiles of a stair or a frozen party on the same floor.
    pub exclusion: u8,
}

/// A party's numbers; warmth is in front-to-back order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyRules {
    pub warmth: [u8; 3],
    pub strike: u8,
    pub bare_strike: u8,
}

/// One kind of enemy. `range` 0 is melee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnemyKind {
    pub name: String,
    pub glyph: char,
    pub hp: u8,
    pub damage: u8,
    pub period: u8,
    pub notice: u8,
    pub chase: u8,
    pub warmth: Temp,
    pub strikes: Strikes,
    pub range: u8,
    pub aim: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub torch: TorchRules,
    pub cost: CostRules,
    pub cold: ColdRules,
    pub thermal: ThermalRules,
    pub villagers: VillagerRules,
    pub ice: IceRules,
    pub thaw: ThawRules,
    pub haul: HaulRules,
    pub light: LightRules,
    pub restock: RestockRules,
    pub villager_party: PartyRules,
    pub volunteer_party: PartyRules,
    pub enemies: Vec<EnemyKind>,
    /// The settlement's sections.
    pub settlement: SettlementRules,
}

/// A rules file mistake; `line` is 1-based, or 0 for a whole-file error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RulesError {
    pub line: usize,
    pub kind: RulesErrorKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesErrorKind {
    UnknownSection(String),
    UnknownKey(String),
    DuplicateKey(String),
    DuplicateSection(String),
    MissingSection(String),
    MissingKey(String),
    BadValue {
        key: String,
        value: String,
    },
    ReservedGlyph(char),
    DuplicateGlyph(char),
    ZeroValue(String),
    TooFewVillagers {
        start: u16,
        needed: u16,
    },
    /// `settle_ticks` is below the larger of the two ice thresholds, so a
    /// cold door would still be open (or cold water liquid) at step 0.
    SettleTooShort {
        settle_ticks: u16,
        door_seals_at: u8,
        water_freezes_at: u8,
    },
    /// `keep_home` is above `start`: a new campaign would begin with fewer villagers than must stay
    /// at home.
    KeepHomeAboveStart {
        keep_home: u16,
        start: u16,
    },
    NoEnemies,
    KeyBeforeSection,
}

impl fmt::Display for RulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "rules line {}: ", self.line)?;
        } else {
            write!(f, "rules: ")?;
        }
        match &self.kind {
            RulesErrorKind::UnknownSection(s) => write!(f, "unknown section [{s}]"),
            RulesErrorKind::UnknownKey(k) => write!(f, "unknown key `{k}`"),
            RulesErrorKind::DuplicateKey(k) => write!(f, "key `{k}` given twice"),
            RulesErrorKind::DuplicateSection(s) => write!(f, "section [{s}] given twice"),
            RulesErrorKind::MissingSection(s) => write!(f, "section [{s}] is missing"),
            RulesErrorKind::MissingKey(k) => write!(f, "key `{k}` is missing"),
            RulesErrorKind::BadValue { key, value } => {
                write!(f, "`{value}` is not a valid value for `{key}`")
            }
            RulesErrorKind::ReservedGlyph(c) => write!(f, "glyph `{c}` is reserved"),
            RulesErrorKind::DuplicateGlyph(c) => write!(f, "glyph `{c}` is used twice"),
            RulesErrorKind::ZeroValue(k) => write!(f, "`{k}` must be at least 1"),
            RulesErrorKind::TooFewVillagers { start, needed } => {
                write!(f, "{start} villagers is too few, at least {needed} needed")
            }
            RulesErrorKind::SettleTooShort {
                settle_ticks,
                door_seals_at,
                water_freezes_at,
            } => write!(
                f,
                "settle_ticks {settle_ticks} is below door_seals_at {door_seals_at} and \
                 water_freezes_at {water_freezes_at}: it must be at least the larger of the two"
            ),
            RulesErrorKind::KeepHomeAboveStart { keep_home, start } => write!(
                f,
                "keep_home {keep_home} is above start {start}: the workers at home could \
                 never reach the floor"
            ),
            RulesErrorKind::NoEnemies => write!(f, "no [enemy NAME] section"),
            RulesErrorKind::KeyBeforeSection => write!(f, "a key before any section"),
        }
    }
}

impl std::error::Error for RulesError {}

/// The fewest villagers a campaign may start with: a frozen party of three must never leave zero
/// workers.
const MIN_VILLAGERS: u16 = 4;

const TORCH_KEYS: &[&str] = &["start", "light", "light_dim"];
const COST_KEYS: &[&str] = &[
    "move_orthogonal",
    "move_diagonal",
    "wait",
    "attack",
    "thermal_per_step",
    "climb",
    "pickup",
];
const COLD_KEYS: &[&str] = &["per_action"];
const THERMAL_KEYS: &[&str] = &["range", "max_walls", "wall_loss", "frost_threshold"];
const VILLAGER_KEYS: &[&str] = &["start", "keep_home"];
const ICE_KEYS: &[&str] = &[
    "door_seals_at",
    "water_freezes_at",
    "water_thaws_at",
    "settle_ticks",
    "stair_zone",
    "lamp_temp",
];
const THAW_KEYS: &[&str] = &["party_percent", "block_percent"];
const HAUL_KEYS: &[&str] = &["volunteers_fuel_caches", "villagers_fuel_caches"];
const LIGHT_KEYS: &[&str] = &["brazier", "lamp", "boiler", "sky", "furnace", "ember"];
const RESTOCK_KEYS: &[&str] = &[
    "caches_total",
    "fuel_caches",
    "enemy_spots_percent",
    "fuel_per_cache",
    "exclusion",
];

/// The largest `settle_ticks` a rules file may ask for.
const MAX_SETTLE_TICKS: u16 = 4096;
/// The highest light level a rules file may ask for.
const MAX_LIGHT: u8 = 15;
const PARTY_KEYS: &[&str] = &["guard", "scout", "torchbearer", "strike", "bare_strike"];
const ENEMY_KEYS: &[&str] = &[
    "glyph", "hp", "damage", "period", "notice", "chase", "warmth", "strikes", "range", "aim",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum SectionId {
    Torch,
    Cost,
    Cold,
    Thermal,
    Villagers,
    Ice,
    Thaw,
    Haul,
    Light,
    Restock,
    PartyVillagers,
    PartyVolunteers,
    Enemy(String),
    // The settlement's sections (`rules/settlement.rs`).
    Surface,
    Fuel,
    Job(Job),
    Order,
    UpgradeLantern,
    First,
}

impl SectionId {
    /// The section named by the text between the brackets.
    fn from_header(inner: &str) -> Option<SectionId> {
        let words: Vec<&str> = inner.split_whitespace().collect();
        match words.as_slice() {
            ["torch"] => Some(SectionId::Torch),
            ["cost"] => Some(SectionId::Cost),
            ["cold"] => Some(SectionId::Cold),
            ["thermal"] => Some(SectionId::Thermal),
            ["villagers"] => Some(SectionId::Villagers),
            ["ice"] => Some(SectionId::Ice),
            ["thaw"] => Some(SectionId::Thaw),
            ["haul"] => Some(SectionId::Haul),
            ["light"] => Some(SectionId::Light),
            ["restock"] => Some(SectionId::Restock),
            ["party", "villagers"] => Some(SectionId::PartyVillagers),
            ["party", "volunteers"] => Some(SectionId::PartyVolunteers),
            ["enemy", name] => Some(SectionId::Enemy((*name).to_string())),
            ["surface"] => Some(SectionId::Surface),
            ["fuel"] => Some(SectionId::Fuel),
            ["job", name] => Job::from_name(name).map(SectionId::Job),
            ["order"] => Some(SectionId::Order),
            ["upgrade", "lantern"] => Some(SectionId::UpgradeLantern),
            ["first"] => Some(SectionId::First),
            _ => None,
        }
    }

    fn label(&self) -> String {
        match self {
            SectionId::Torch => "torch".to_string(),
            SectionId::Cost => "cost".to_string(),
            SectionId::Cold => "cold".to_string(),
            SectionId::Thermal => "thermal".to_string(),
            SectionId::Villagers => "villagers".to_string(),
            SectionId::Ice => "ice".to_string(),
            SectionId::Thaw => "thaw".to_string(),
            SectionId::Haul => "haul".to_string(),
            SectionId::Light => "light".to_string(),
            SectionId::Restock => "restock".to_string(),
            SectionId::PartyVillagers => "party villagers".to_string(),
            SectionId::PartyVolunteers => "party volunteers".to_string(),
            SectionId::Enemy(name) => format!("enemy {name}"),
            SectionId::Surface => "surface".to_string(),
            SectionId::Fuel => "fuel".to_string(),
            SectionId::Job(job) => format!("job {}", job.name()),
            SectionId::Order => "order".to_string(),
            SectionId::UpgradeLantern => "upgrade lantern".to_string(),
            SectionId::First => "first".to_string(),
        }
    }

    fn keys(&self) -> &'static [&'static str] {
        match self {
            SectionId::Torch => TORCH_KEYS,
            SectionId::Cost => COST_KEYS,
            SectionId::Cold => COLD_KEYS,
            SectionId::Thermal => THERMAL_KEYS,
            SectionId::Villagers => VILLAGER_KEYS,
            SectionId::Ice => ICE_KEYS,
            SectionId::Thaw => THAW_KEYS,
            SectionId::Haul => HAUL_KEYS,
            SectionId::Light => LIGHT_KEYS,
            SectionId::Restock => RESTOCK_KEYS,
            SectionId::PartyVillagers | SectionId::PartyVolunteers => PARTY_KEYS,
            SectionId::Enemy(_) => ENEMY_KEYS,
            SectionId::Surface => settlement::SURFACE_KEYS,
            SectionId::Fuel => settlement::FUEL_KEYS,
            SectionId::Job(job) => settlement::job_keys(*job),
            SectionId::Order => settlement::ORDER_KEYS,
            SectionId::UpgradeLantern => settlement::LANTERN_KEYS,
            SectionId::First => settlement::FIRST_KEYS,
        }
    }
}

struct Entry {
    key: String,
    value: String,
    line: usize,
}

struct RawSection {
    id: SectionId,
    line: usize,
    entries: Vec<Entry>,
}

fn err(line: usize, kind: RulesErrorKind) -> RulesError {
    RulesError { line, kind }
}

/// Which numbers may be negative and which may be zero.
#[derive(Clone, Copy)]
struct Shape {
    signed: bool,
    nonzero: bool,
}

const UNSIGNED: Shape = Shape {
    signed: false,
    nonzero: false,
};
const POSITIVE: Shape = Shape {
    signed: false,
    nonzero: true,
};
const SIGNED: Shape = Shape {
    signed: true,
    nonzero: false,
};

impl RawSection {
    fn entry(&self, key: &str) -> Result<&Entry, RulesError> {
        self.entries
            .iter()
            .find(|e| e.key == key)
            .ok_or_else(|| err(self.line, RulesErrorKind::MissingKey(key.to_string())))
    }

    /// A required number and the line it stands on.
    fn num<T>(&self, key: &str, shape: Shape) -> Result<(T, usize), RulesError>
    where
        T: FromStr + Default + PartialEq,
    {
        let entry = self.entry(key)?;
        let bad = || {
            err(
                entry.line,
                RulesErrorKind::BadValue {
                    key: key.to_string(),
                    value: entry.value.clone(),
                },
            )
        };
        let digits = if shape.signed {
            entry.value.strip_prefix('-').unwrap_or(&entry.value)
        } else {
            entry.value.as_str()
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        let value: T = entry.value.parse().map_err(|_| bad())?;
        if shape.nonzero && value == T::default() {
            return Err(err(entry.line, RulesErrorKind::ZeroValue(key.to_string())));
        }
        Ok((value, entry.line))
    }

    fn value<T>(&self, key: &str, shape: Shape) -> Result<T, RulesError>
    where
        T: FromStr + Default + PartialEq,
    {
        self.num(key, shape).map(|(v, _)| v)
    }
}

fn read_sections(text: &str) -> Result<Vec<RawSection>, RulesError> {
    let mut sections: Vec<RawSection> = Vec::new();
    for (index, raw_line) in text.lines().enumerate() {
        let line = index + 1;
        let content = raw_line
            .split_once('#')
            .map_or(raw_line, |(before, _)| before);
        let content = content.trim();
        if content.is_empty() {
            continue;
        }
        if let Some(rest) = content.strip_prefix('[') {
            let unknown = || err(line, RulesErrorKind::UnknownSection(rest.to_string()));
            let inner = rest.strip_suffix(']').ok_or_else(unknown)?;
            let inner = inner.trim();
            let id = SectionId::from_header(inner)
                .ok_or_else(|| err(line, RulesErrorKind::UnknownSection(inner.to_string())))?;
            if sections.iter().any(|s| s.id == id) {
                return Err(err(line, RulesErrorKind::DuplicateSection(id.label())));
            }
            sections.push(RawSection {
                id,
                line,
                entries: Vec::new(),
            });
            continue;
        }
        let Some(section) = sections.last_mut() else {
            return Err(err(line, RulesErrorKind::KeyBeforeSection));
        };
        let (key, value) = content
            .split_once('=')
            .ok_or_else(|| err(line, RulesErrorKind::UnknownKey(content.to_string())))?;
        let key = key.trim();
        let value = value.trim();
        if !section.id.keys().contains(&key) {
            return Err(err(line, RulesErrorKind::UnknownKey(key.to_string())));
        }
        if section.entries.iter().any(|e| e.key == key) {
            return Err(err(line, RulesErrorKind::DuplicateKey(key.to_string())));
        }
        section.entries.push(Entry {
            key: key.to_string(),
            value: value.to_string(),
            line,
        });
    }
    Ok(sections)
}

fn fixed<'a>(sections: &'a [RawSection], id: &SectionId) -> Result<&'a RawSection, RulesError> {
    sections
        .iter()
        .find(|s| &s.id == id)
        .ok_or_else(|| err(0, RulesErrorKind::MissingSection(id.label())))
}

fn party_rules(section: &RawSection) -> Result<PartyRules, RulesError> {
    Ok(PartyRules {
        warmth: [
            // A party never starts with a member down: 0 warmth is an error.
            section.value("guard", POSITIVE)?,
            section.value("scout", POSITIVE)?,
            section.value("torchbearer", POSITIVE)?,
        ],
        strike: section.value("strike", UNSIGNED)?,
        bare_strike: section.value("bare_strike", UNSIGNED)?,
    })
}

/// A value outside what its key allows, reported at the key's line.
fn bad_value(line: usize, key: &str, value: impl fmt::Display) -> RulesError {
    err(
        line,
        RulesErrorKind::BadValue {
            key: key.to_string(),
            value: value.to_string(),
        },
    )
}

/// A whole-number percent, 1 to 100.
fn percent(section: &RawSection, key: &str) -> Result<u8, RulesError> {
    let (value, line): (u8, usize) = section.num(key, POSITIVE)?;
    if value > 100 {
        return Err(bad_value(line, key, value));
    }
    Ok(value)
}

/// A light level, 0 (off) to [`MAX_LIGHT`].
fn light_level(section: &RawSection, key: &str) -> Result<u8, RulesError> {
    let (value, line): (u8, usize) = section.num(key, UNSIGNED)?;
    if value > MAX_LIGHT {
        return Err(bad_value(line, key, value));
    }
    Ok(value)
}

fn ice_rules(section: &RawSection) -> Result<IceRules, RulesError> {
    let door_seals_at: u8 = section.value("door_seals_at", UNSIGNED)?;
    let water_freezes_at: u8 = section.value("water_freezes_at", UNSIGNED)?;
    let (water_thaws_at, thaws_line): (u8, usize) = section.num("water_thaws_at", UNSIGNED)?;
    if water_thaws_at >= water_freezes_at {
        return Err(bad_value(thaws_line, "water_thaws_at", water_thaws_at));
    }
    let (settle_ticks, settle_line): (u16, usize) = section.num("settle_ticks", UNSIGNED)?;
    if settle_ticks > MAX_SETTLE_TICKS {
        return Err(bad_value(settle_line, "settle_ticks", settle_ticks));
    }
    // A cold cell gains 1 ice a tick from 0, so a shorter settle leaves a cold door open and cold
    // water liquid at step 0.
    if settle_ticks < u16::from(door_seals_at.max(water_freezes_at)) {
        return Err(err(
            settle_line,
            RulesErrorKind::SettleTooShort {
                settle_ticks,
                door_seals_at,
                water_freezes_at,
            },
        ));
    }
    Ok(IceRules {
        door_seals_at,
        water_freezes_at,
        water_thaws_at,
        settle_ticks,
        stair_zone: section.value("stair_zone", POSITIVE)?,
        lamp_temp: section.value("lamp_temp", SIGNED)?,
    })
}

fn restock_rules(section: &RawSection) -> Result<RestockRules, RulesError> {
    let (caches_total, total_line): (u16, usize) = section.num("caches_total", UNSIGNED)?;
    let fuel_caches: u16 = section.value("fuel_caches", UNSIGNED)?;
    if caches_total < fuel_caches {
        return Err(bad_value(total_line, "caches_total", caches_total));
    }
    Ok(RestockRules {
        caches_total,
        fuel_caches,
        // 1 to 100, as the thaw percents are: a share of the emptied spots.
        enemy_spots_percent: percent(section, "enemy_spots_percent")?,
        fuel_per_cache: section.value("fuel_per_cache", UNSIGNED)?,
        exclusion: section.value("exclusion", POSITIVE)?,
    })
}

fn enemy_kind(section: &RawSection, name: &str, taken: &[char]) -> Result<EnemyKind, RulesError> {
    let glyph_entry = section.entry("glyph")?;
    let mut chars = glyph_entry.value.chars();
    let glyph = match (chars.next(), chars.next()) {
        (Some(c), None) => c,
        _ => {
            return Err(err(
                glyph_entry.line,
                RulesErrorKind::BadValue {
                    key: "glyph".to_string(),
                    value: glyph_entry.value.clone(),
                },
            ));
        }
    };
    if !glyph.is_ascii_lowercase() || glyph == 'e' {
        return Err(err(glyph_entry.line, RulesErrorKind::ReservedGlyph(glyph)));
    }
    if taken.contains(&glyph) {
        return Err(err(glyph_entry.line, RulesErrorKind::DuplicateGlyph(glyph)));
    }
    let hp = section.value("hp", POSITIVE)?;
    let damage = section.value("damage", POSITIVE)?;
    let period = section.value("period", POSITIVE)?;
    let notice = section.value("notice", POSITIVE)?;
    let chase: u8 = section.value("chase", POSITIVE)?;
    let warmth = section.value("warmth", SIGNED)?;
    let strikes_entry = section.entry("strikes")?;
    let strikes = match strikes_entry.value.as_str() {
        "front" => Strikes::Front,
        "back" => Strikes::Back,
        other => {
            return Err(err(
                strikes_entry.line,
                RulesErrorKind::BadValue {
                    key: "strikes".to_string(),
                    value: other.to_string(),
                },
            ));
        }
    };
    let (range, range_line): (u8, usize) = section.num("range", UNSIGNED)?;
    let (aim, aim_line): (u8, usize) = section.num("aim", UNSIGNED)?;
    if aim > 0 && range == 0 {
        return Err(err(
            aim_line,
            RulesErrorKind::BadValue {
                key: "aim".to_string(),
                value: aim.to_string(),
            },
        ));
    }
    if range > chase {
        return Err(err(
            range_line,
            RulesErrorKind::BadValue {
                key: "range".to_string(),
                value: range.to_string(),
            },
        ));
    }
    Ok(EnemyKind {
        name: name.to_string(),
        glyph,
        hp,
        damage,
        period,
        notice,
        chase,
        warmth,
        strikes,
        range,
        aim,
    })
}

impl Rules {
    /// Parse a rules file. Every section and key must be present once.
    pub fn parse(text: &str) -> Result<Rules, RulesError> {
        let sections = read_sections(text)?;

        let torch_section = fixed(&sections, &SectionId::Torch)?;
        let (start, _): (u16, usize) = torch_section.num("start", POSITIVE)?;
        let light = torch_section.value("light", UNSIGNED)?;
        let (light_dim, light_dim_line): (u8, usize) = torch_section.num("light_dim", UNSIGNED)?;
        if light_dim > light {
            return Err(err(
                light_dim_line,
                RulesErrorKind::BadValue {
                    key: "light_dim".to_string(),
                    value: light_dim.to_string(),
                },
            ));
        }
        let torch = TorchRules {
            start,
            light,
            light_dim,
        };

        let cost_section = fixed(&sections, &SectionId::Cost)?;
        let cost = CostRules {
            move_orthogonal: cost_section.value("move_orthogonal", UNSIGNED)?,
            move_diagonal: cost_section.value("move_diagonal", UNSIGNED)?,
            wait: cost_section.value("wait", UNSIGNED)?,
            attack: cost_section.value("attack", UNSIGNED)?,
            thermal_per_step: cost_section.value("thermal_per_step", UNSIGNED)?,
            climb: cost_section.value("climb", UNSIGNED)?,
            pickup: cost_section.value("pickup", UNSIGNED)?,
        };

        let cold_section = fixed(&sections, &SectionId::Cold)?;
        let cold = ColdRules {
            // A cold that takes nothing would still report a zero-damage hit.
            per_action: cold_section.value("per_action", POSITIVE)?,
        };

        let thermal_section = fixed(&sections, &SectionId::Thermal)?;
        let thermal = ThermalRules {
            range: thermal_section.value("range", POSITIVE)?,
            max_walls: thermal_section.value("max_walls", UNSIGNED)?,
            wall_loss: thermal_section.value("wall_loss", UNSIGNED)?,
            frost_threshold: thermal_section.value("frost_threshold", SIGNED)?,
        };

        let villager_section = fixed(&sections, &SectionId::Villagers)?;
        let (villager_start, villager_line): (u16, usize) =
            villager_section.num("start", UNSIGNED)?;
        if villager_start < MIN_VILLAGERS {
            return Err(err(
                villager_line,
                RulesErrorKind::TooFewVillagers {
                    start: villager_start,
                    needed: MIN_VILLAGERS,
                },
            ));
        }

        // At least 1, so a villager always stays at home, whatever the start count is.
        let (keep_home, keep_home_line): (u16, usize) =
            villager_section.num("keep_home", POSITIVE)?;
        if keep_home > villager_start {
            return Err(err(
                keep_home_line,
                RulesErrorKind::KeepHomeAboveStart {
                    keep_home,
                    start: villager_start,
                },
            ));
        }

        let ice = ice_rules(fixed(&sections, &SectionId::Ice)?)?;

        let thaw_section = fixed(&sections, &SectionId::Thaw)?;
        let thaw = ThawRules {
            party_percent: percent(thaw_section, "party_percent")?,
            block_percent: percent(thaw_section, "block_percent")?,
        };

        let haul_section = fixed(&sections, &SectionId::Haul)?;
        let haul = HaulRules {
            volunteers_fuel_caches: haul_section.value("volunteers_fuel_caches", UNSIGNED)?,
            villagers_fuel_caches: haul_section.value("villagers_fuel_caches", UNSIGNED)?,
        };

        let light_section = fixed(&sections, &SectionId::Light)?;
        let light = LightRules {
            brazier: light_level(light_section, "brazier")?,
            lamp: light_level(light_section, "lamp")?,
            boiler: light_level(light_section, "boiler")?,
            sky: light_level(light_section, "sky")?,
            furnace: light_level(light_section, "furnace")?,
            ember: light_level(light_section, "ember")?,
        };
        if light.ember > light.furnace {
            let line = light_section.entry("ember")?.line;
            return Err(bad_value(line, "ember", light.ember));
        }

        let restock = restock_rules(fixed(&sections, &SectionId::Restock)?)?;

        let villager_party = party_rules(fixed(&sections, &SectionId::PartyVillagers)?)?;
        let volunteer_party = party_rules(fixed(&sections, &SectionId::PartyVolunteers)?)?;

        let mut enemies: Vec<EnemyKind> = Vec::new();
        let mut glyphs: Vec<char> = Vec::new();
        for section in &sections {
            if let SectionId::Enemy(name) = &section.id {
                let kind = enemy_kind(section, name, &glyphs)?;
                glyphs.push(kind.glyph);
                enemies.push(kind);
            }
        }
        if enemies.is_empty() {
            return Err(err(0, RulesErrorKind::NoEnemies));
        }

        let settlement = settlement::parse(&sections)?;

        Ok(Rules {
            torch,
            cost,
            cold,
            thermal,
            villagers: VillagerRules {
                start: villager_start,
                keep_home,
            },
            ice,
            thaw,
            haul,
            light,
            restock,
            villager_party,
            volunteer_party,
            enemies,
            settlement,
        })
    }

    /// The standard rules from `assets/data/rules.txt`.
    pub fn standard() -> Result<Rules, RulesError> {
        Rules::parse(STANDARD_RULES)
    }

    /// FNV-1a over every value in struct order, enemy names as bytes. It goes
    /// into the game's state hash, so two games with different rules differ.
    pub fn hash(&self) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u16(self.torch.start);
        h.write_u8(self.torch.light);
        h.write_u8(self.torch.light_dim);
        h.write_u16(self.cost.move_orthogonal);
        h.write_u16(self.cost.move_diagonal);
        h.write_u16(self.cost.wait);
        h.write_u16(self.cost.attack);
        h.write_u16(self.cost.thermal_per_step);
        h.write_u16(self.cost.climb);
        h.write_u16(self.cost.pickup);
        h.write_u8(self.cold.per_action);
        h.write_u8(self.thermal.range);
        h.write_u8(self.thermal.max_walls);
        h.write_u8(self.thermal.wall_loss);
        h.write_i16(self.thermal.frost_threshold);
        h.write_u16(self.villagers.start);
        h.write_u16(self.villagers.keep_home);
        h.write_u8(self.ice.door_seals_at);
        h.write_u8(self.ice.water_freezes_at);
        h.write_u8(self.ice.water_thaws_at);
        h.write_u16(self.ice.settle_ticks);
        h.write_u8(self.ice.stair_zone);
        h.write_i16(self.ice.lamp_temp);
        h.write_u8(self.thaw.party_percent);
        h.write_u8(self.thaw.block_percent);
        h.write_u8(self.haul.volunteers_fuel_caches);
        h.write_u8(self.haul.villagers_fuel_caches);
        h.write_u8(self.light.brazier);
        h.write_u8(self.light.lamp);
        h.write_u8(self.light.boiler);
        h.write_u8(self.light.sky);
        h.write_u8(self.light.furnace);
        h.write_u8(self.light.ember);
        h.write_u16(self.restock.caches_total);
        h.write_u16(self.restock.fuel_caches);
        h.write_u8(self.restock.enemy_spots_percent);
        h.write_u16(self.restock.fuel_per_cache);
        h.write_u8(self.restock.exclusion);
        for party in [&self.villager_party, &self.volunteer_party] {
            for w in party.warmth {
                h.write_u8(w);
            }
            h.write_u8(party.strike);
            h.write_u8(party.bare_strike);
        }
        h.write_u64(self.enemies.len() as u64);
        for e in &self.enemies {
            h.write_u64(e.name.len() as u64);
            h.write(e.name.as_bytes());
            h.write(&u32::from(e.glyph).to_le_bytes());
            h.write_u8(e.hp);
            h.write_u8(e.damage);
            h.write_u8(e.period);
            h.write_u8(e.notice);
            h.write_u8(e.chase);
            h.write_i16(e.warmth);
            h.write_u8(match e.strikes {
                Strikes::Front => 0,
                Strikes::Back => 1,
            });
            h.write_u8(e.range);
            h.write_u8(e.aim);
        }
        self.settlement.write_hash(&mut h);
        h.finish()
    }

    /// A thaw price: `percent` of the base torch (`torch.start`), rounded down and never below 1.
    pub fn thaw_price(&self, percent: u8) -> u16 {
        let price = u32::from(self.torch.start) * u32::from(percent) / 100;
        u16::try_from(price).unwrap_or(u16::MAX).max(1)
    }

    pub fn party(&self, kind: PartyKind) -> &PartyRules {
        match kind {
            PartyKind::Villagers => &self.villager_party,
            PartyKind::Volunteers => &self.volunteer_party,
        }
    }

    /// The kind index (file order) of the enemy drawn with this level letter.
    pub fn enemy_for_glyph(&self, glyph: char) -> Option<u8> {
        let index = self.enemies.iter().position(|e| e.glyph == glyph)?;
        u8::try_from(index).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The standard text with the first `from` replaced by `to`.
    fn edit(from: &str, to: &str) -> String {
        assert!(
            STANDARD_RULES.contains(from),
            "no `{from}` in the standard text"
        );
        STANDARD_RULES.replacen(from, to, 1)
    }

    /// The 1-based line of the `nth` (from 1) line that starts with `prefix`.
    fn line_no(text: &str, prefix: &str, nth: usize) -> usize {
        text.lines()
            .enumerate()
            .filter(|(_, l)| l.trim_start().starts_with(prefix))
            .nth(nth - 1)
            .map(|(i, _)| i + 1)
            .unwrap_or_else(|| panic!("no line starting `{prefix}`"))
    }

    /// The text without the first line that starts with `prefix`.
    fn without_line(text: &str, prefix: &str) -> String {
        let skip = line_no(text, prefix, 1) - 1;
        text.lines()
            .enumerate()
            .filter(|(i, _)| *i != skip)
            .map(|(_, l)| format!("{l}\n"))
            .collect()
    }

    /// The text without a section: its header up to the next blank line.
    fn without_section(text: &str, header: &str) -> String {
        let mut skipping = false;
        let mut out = String::new();
        for l in text.lines() {
            if l.trim_start().starts_with(header) {
                skipping = true;
            }
            if skipping && l.trim().is_empty() {
                skipping = false;
            }
            if !skipping {
                out.push_str(l);
                out.push('\n');
            }
        }
        out
    }

    fn expect(text: &str, line: usize, kind: RulesErrorKind) {
        match Rules::parse(text) {
            Ok(_) => panic!("expected {kind:?}, but the text parsed"),
            Err(e) => assert_eq!(e, RulesError { line, kind }, "{e}"),
        }
    }

    #[test]
    fn standard_torch_cost_party_and_enemy_values_are_pinned() {
        let r = Rules::standard().expect("standard rules");
        assert_eq!(
            r.torch,
            TorchRules {
                start: 120,
                light: 6,
                light_dim: 3
            }
        );
        assert_eq!(
            r.cost,
            CostRules {
                move_orthogonal: 1,
                move_diagonal: 1,
                wait: 1,
                attack: 2,
                thermal_per_step: 1,
                climb: 1,
                pickup: 0
            }
        );
        assert_eq!(r.cold.per_action, 1);
        assert_eq!(
            r.thermal,
            ThermalRules {
                range: 6,
                max_walls: 1,
                wall_loss: 2,
                frost_threshold: -160
            }
        );
        assert_eq!(r.villagers.start, 7);
        assert_eq!(r.villagers.keep_home, 2);
        assert_eq!(
            r.villager_party,
            PartyRules {
                warmth: [6, 4, 4],
                strike: 3,
                bare_strike: 1
            }
        );
        assert_eq!(
            r.volunteer_party,
            PartyRules {
                warmth: [3, 3, 3],
                strike: 2,
                bare_strike: 1
            }
        );
        assert_eq!(r.party(PartyKind::Villagers), &r.villager_party);
        assert_eq!(r.party(PartyKind::Volunteers), &r.volunteer_party);
        let kinds: Vec<_> = r
            .enemies
            .iter()
            .map(|e| {
                (
                    e.name.as_str(),
                    e.glyph,
                    e.hp,
                    e.damage,
                    e.period,
                    e.notice,
                    e.chase,
                    e.warmth,
                    e.strikes,
                    e.range,
                    e.aim,
                )
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("husk", 'h', 4, 1, 1, 5, 12, 480, Strikes::Front, 0, 0),
                ("spitter", 'p', 3, 2, 1, 6, 10, 520, Strikes::Front, 5, 1),
                ("shade", 's', 4, 1, 1, 3, 10, -320, Strikes::Back, 0, 0),
            ]
        );
    }

    #[test]
    fn standard_rules_hold_each_ruin_section_once() {
        let r = Rules::standard().expect("standard rules");
        // The file itself holds every section: none is filled in with a default.
        for header in ["[ice]", "[thaw]", "[haul]", "[light]", "[restock]"] {
            assert!(STANDARD_RULES.contains(header), "{header}");
            assert_eq!(STANDARD_RULES.matches(header).count(), 1, "{header}");
        }
        assert_eq!(r.ice.settle_ticks, 256);
        assert_eq!(r.light.sky, 2);
    }

    #[test]
    fn standard_ice_thaw_haul_restock_and_light_values_are_pinned() {
        let r = Rules::standard().expect("standard rules");
        assert_eq!(
            r.ice,
            IceRules {
                door_seals_at: 40,
                water_freezes_at: 40,
                water_thaws_at: 0,
                settle_ticks: 256,
                stair_zone: 3,
                lamp_temp: 640,
            }
        );
        assert_eq!(
            r.thaw,
            ThawRules {
                party_percent: 25,
                block_percent: 5
            }
        );
        assert_eq!(
            r.haul,
            HaulRules {
                volunteers_fuel_caches: 2,
                villagers_fuel_caches: 0
            }
        );
        assert_eq!(
            r.restock,
            RestockRules {
                caches_total: 13,
                fuel_caches: 4,
                enemy_spots_percent: 40,
                fuel_per_cache: 10,
                exclusion: 6,
            }
        );
        assert_eq!(
            r.light,
            LightRules {
                brazier: 5,
                lamp: 4,
                boiler: 4,
                sky: 2,
                furnace: 6,
                ember: 2
            }
        );
        assert_eq!(r.villagers.keep_home, 2);
        assert_eq!((r.cost.climb, r.cost.pickup), (1, 0));
    }

    #[test]
    fn thaw_price_is_a_percent_of_the_base_torch() {
        let r = Rules::standard().expect("standard rules");
        assert_eq!(r.thaw_price(r.thaw.party_percent), 30, "a quarter of 120");
        assert_eq!(r.thaw_price(r.thaw.block_percent), 6, "5% of 120");
        let big = Rules::parse(&edit("start = 120", "start = 360")).expect("360 torch parses");
        assert_eq!(big.thaw_price(big.thaw.party_percent), 90);
        assert_eq!(big.thaw_price(big.thaw.block_percent), 18);
        // Rounded down, and never 0 or past a u16.
        let small = Rules::parse(&edit("start = 120", "start = 7")).expect("7 torch parses");
        assert_eq!(small.thaw_price(5), 1, "5% of 7 is 0.35: the price is 1");
        assert_eq!(small.thaw_price(25), 1, "25% of 7 rounds down to 1");
        let tiny = Rules::parse(&edit("start = 120", "start = 1")).expect("1 torch parses");
        assert_eq!(tiny.thaw_price(1), 1);
        let huge = Rules::parse(&edit("start = 120", "start = 65535")).expect("huge torch parses");
        assert_eq!(huge.thaw_price(100), 65535);
    }

    #[test]
    fn each_ruin_section_mistake_has_its_error_and_line() {
        let bad = |key: &str, value: &str| RulesErrorKind::BadValue {
            key: key.to_string(),
            value: value.to_string(),
        };
        // A missing section, reported as a whole-file error.
        for (header, name) in [
            ("[ice]", "ice"),
            ("[thaw]", "thaw"),
            ("[haul]", "haul"),
            ("[light]", "light"),
            ("[restock]", "restock"),
        ] {
            expect(
                &without_section(STANDARD_RULES, header),
                0,
                RulesErrorKind::MissingSection(name.to_string()),
            );
        }
        // A missing key, reported at its section's header.
        for (header, key) in [
            ("[cost]", "climb"),
            ("[cost]", "pickup"),
            ("[villagers]", "keep_home"),
            ("[ice]", "settle_ticks"),
            ("[ice]", "lamp_temp"),
            ("[thaw]", "block_percent"),
            ("[haul]", "villagers_fuel_caches"),
            ("[light]", "sky"),
            ("[restock]", "exclusion"),
        ] {
            let text = without_line(STANDARD_RULES, &format!("{key} = "));
            expect(
                &text,
                line_no(&text, header, 1),
                RulesErrorKind::MissingKey(key.to_string()),
            );
        }
        // A duplicate key and a duplicate section.
        let text = edit("stair_zone = 3", "stair_zone = 3\nstair_zone = 4");
        expect(
            &text,
            line_no(&text, "stair_zone", 2),
            RulesErrorKind::DuplicateKey("stair_zone".to_string()),
        );
        let text = format!("{STANDARD_RULES}\n[light]\nsky = 1\n");
        expect(
            &text,
            line_no(&text, "[light]", 2),
            RulesErrorKind::DuplicateSection("light".to_string()),
        );
        // A key in the wrong section is unknown there.
        let text = edit("climb = 1", "climb = 1\nbrazier = 3");
        expect(
            &text,
            line_no(&text, "brazier = 3", 1),
            RulesErrorKind::UnknownKey("brazier".to_string()),
        );
        // A thaw percent is 1 to 100.
        for key in ["party_percent", "block_percent"] {
            let from = if key == "party_percent" {
                "party_percent = 25"
            } else {
                "block_percent = 5"
            };
            let text = edit(from, &format!("{key} = 0"));
            expect(
                &text,
                line_no(&text, key, 1),
                RulesErrorKind::ZeroValue(key.to_string()),
            );
            let text = edit(from, &format!("{key} = 101"));
            expect(&text, line_no(&text, key, 1), bad(key, "101"));
            assert!(Rules::parse(&edit(from, &format!("{key} = 100"))).is_ok());
            assert!(Rules::parse(&edit(from, &format!("{key} = 1"))).is_ok());
        }
        // At least one villager must stay at home.
        let text = edit("keep_home = 2", "keep_home = 0");
        expect(
            &text,
            line_no(&text, "keep_home", 1),
            RulesErrorKind::ZeroValue("keep_home".to_string()),
        );
        // `keep_home` may not be above the number of villagers at the start (7).
        let text = edit("keep_home = 2", "keep_home = 8");
        expect(
            &text,
            line_no(&text, "keep_home", 1),
            RulesErrorKind::KeepHomeAboveStart {
                keep_home: 8,
                start: 7,
            },
        );
        assert!(Rules::parse(&edit("keep_home = 2", "keep_home = 7")).is_ok());
        let text = edit("start = 7", "start = 4").replacen("keep_home = 2", "keep_home = 5", 1);
        assert!(Rules::parse(&text).is_err(), "start 4 with keep_home 5");
        // The thaw point is below the freeze point.
        let text = edit("water_thaws_at = 0", "water_thaws_at = 40");
        expect(
            &text,
            line_no(&text, "water_thaws_at", 1),
            bad("water_thaws_at", "40"),
        );
        let text = edit("water_thaws_at = 0", "water_thaws_at = 41");
        expect(
            &text,
            line_no(&text, "water_thaws_at", 1),
            bad("water_thaws_at", "41"),
        );
        assert!(Rules::parse(&edit("water_thaws_at = 0", "water_thaws_at = 39")).is_ok());
        // Zones and radii of at least 1.
        for key in ["stair_zone", "exclusion"] {
            let from = if key == "stair_zone" {
                "stair_zone = 3"
            } else {
                "exclusion = 6"
            };
            let text = edit(from, &format!("{key} = 0"));
            expect(
                &text,
                line_no(&text, key, 1),
                RulesErrorKind::ZeroValue(key.to_string()),
            );
        }
        // The settle is at most 4096, and at least both thresholds.
        let text = edit("settle_ticks = 256", "settle_ticks = 5000");
        expect(
            &text,
            line_no(&text, "settle_ticks", 1),
            bad("settle_ticks", "5000"),
        );
        assert!(Rules::parse(&edit("settle_ticks = 256", "settle_ticks = 4096")).is_ok());
        let text = edit("settle_ticks = 256", "settle_ticks = 39");
        expect(
            &text,
            line_no(&text, "settle_ticks", 1),
            RulesErrorKind::SettleTooShort {
                settle_ticks: 39,
                door_seals_at: 40,
                water_freezes_at: 40,
            },
        );
        assert!(Rules::parse(&edit("settle_ticks = 256", "settle_ticks = 40")).is_ok());
        // The larger threshold counts: here the door's, at 90.
        let text = edit("door_seals_at = 40", "door_seals_at = 90").replacen(
            "settle_ticks = 256",
            "settle_ticks = 89",
            1,
        );
        expect(
            &text,
            line_no(&text, "settle_ticks", 1),
            RulesErrorKind::SettleTooShort {
                settle_ticks: 89,
                door_seals_at: 90,
                water_freezes_at: 40,
            },
        );
        // The error names both thresholds.
        let shown = Rules::parse(&text).expect_err("short settle").to_string();
        assert!(
            shown.contains("door_seals_at") && shown.contains("water_freezes_at"),
            "{shown}"
        );
        // More fuel caches refill than exist.
        let text = edit("caches_total = 13", "caches_total = 3");
        expect(
            &text,
            line_no(&text, "caches_total", 1),
            bad("caches_total", "3"),
        );
        assert!(Rules::parse(&edit("caches_total = 13", "caches_total = 4")).is_ok());
        // Too few villagers at the start.
        let text = edit("start = 7", "start = 3");
        expect(
            &text,
            line_no(&text, "start = 3", 1),
            RulesErrorKind::TooFewVillagers {
                start: 3,
                needed: 4,
            },
        );
    }

    #[test]
    fn light_values_are_checked() {
        for (key, from) in [
            ("brazier", "brazier = 5"),
            ("lamp", "lamp = 4"),
            ("boiler", "boiler = 4"),
            ("sky", "sky = 2"),
        ] {
            for ok in ["0", "15"] {
                let r = Rules::parse(&edit(from, &format!("{key} = {ok}")))
                    .unwrap_or_else(|e| panic!("{key} = {ok}: {e}"));
                let got = match key {
                    "brazier" => r.light.brazier,
                    "lamp" => r.light.lamp,
                    "boiler" => r.light.boiler,
                    _ => r.light.sky,
                };
                assert_eq!(got, ok.parse::<u8>().expect("number"), "{key}");
            }
            for bad_value in ["16", "255", "x", "-1", "4.5", ""] {
                let text = edit(from, &format!("{key} = {bad_value}"));
                expect(
                    &text,
                    line_no(&text, &format!("{key} ="), 1),
                    RulesErrorKind::BadValue {
                        key: key.to_string(),
                        value: bad_value.to_string(),
                    },
                );
            }
        }
        // A value that does not fit a byte is a bad value too, with the line.
        let text = edit("sky = 2", "sky = 256");
        expect(
            &text,
            line_no(&text, "sky =", 1),
            RulesErrorKind::BadValue {
                key: "sky".to_string(),
                value: "256".to_string(),
            },
        );
        // A settle of 0 is refused: nothing would be sealed or frozen at step 0.
        let text = edit("settle_ticks = 256", "settle_ticks = 0");
        expect(
            &text,
            line_no(&text, "settle_ticks", 1),
            RulesErrorKind::SettleTooShort {
                settle_ticks: 0,
                door_seals_at: 40,
                water_freezes_at: 40,
            },
        );
    }

    #[test]
    fn enemy_spots_percent_is_one_to_one_hundred_like_the_thaw_percents() {
        let from = "enemy_spots_percent = 40";
        for ok in [1_u8, 40, 100] {
            let r = Rules::parse(&edit(from, &format!("enemy_spots_percent = {ok}")))
                .unwrap_or_else(|e| panic!("{ok}: {e}"));
            assert_eq!(r.restock.enemy_spots_percent, ok);
        }
        let text = edit(from, "enemy_spots_percent = 0");
        expect(
            &text,
            line_no(&text, "enemy_spots_percent", 1),
            RulesErrorKind::ZeroValue("enemy_spots_percent".to_string()),
        );
        for bad in ["101", "255", "256", "-1", "x"] {
            let text = edit(from, &format!("enemy_spots_percent = {bad}"));
            expect(
                &text,
                line_no(&text, "enemy_spots_percent", 1),
                RulesErrorKind::BadValue {
                    key: "enemy_spots_percent".to_string(),
                    value: bad.to_string(),
                },
            );
        }
    }

    #[test]
    fn enemy_for_glyph_finds_kinds() {
        let r = Rules::standard().expect("standard rules");
        assert_eq!(r.enemy_for_glyph('h'), Some(0));
        assert_eq!(r.enemy_for_glyph('p'), Some(1));
        assert_eq!(r.enemy_for_glyph('s'), Some(2));
        assert_eq!(r.enemy_for_glyph('b'), None, "no enemy is drawn as b");
        assert_eq!(r.enemy_for_glyph('x'), None);
        assert_eq!(r.enemy_for_glyph('H'), None);
    }

    #[test]
    fn villagers_below_four_is_an_error_naming_the_line() {
        let text = edit("start = 7", "start = 3");
        let line = line_no(&text, "start = 3", 1);
        expect(
            &text,
            line,
            RulesErrorKind::TooFewVillagers {
                start: 3,
                needed: 4,
            },
        );
        assert!(Rules::parse(&edit("start = 7", "start = 4")).is_ok());
    }

    #[test]
    fn a_party_cannot_start_with_a_member_down_and_the_cold_must_take_something() {
        // Villagers are the first `[party ..]` block, volunteers the second.
        for (key, nth) in [
            ("guard = ", 1),
            ("scout = ", 1),
            ("torchbearer = ", 1),
            ("guard = ", 2),
            ("scout = ", 2),
            ("torchbearer = ", 2),
        ] {
            let name = key.trim_end_matches(" = ");
            let at = STANDARD_RULES
                .match_indices(key)
                .nth(nth - 1)
                .map(|(at, _)| at + key.len())
                .expect("the standard text has the key");
            // Replace the one digit after `key` with 0.
            let text = format!("{}0{}", &STANDARD_RULES[..at], &STANDARD_RULES[at + 1..]);
            expect(
                &text,
                line_no(&text, key, nth),
                RulesErrorKind::ZeroValue(name.to_string()),
            );
        }
        let text = edit("per_action = 1", "per_action = 0");
        expect(
            &text,
            line_no(&text, "per_action", 1),
            RulesErrorKind::ZeroValue("per_action".to_string()),
        );
        assert!(Rules::parse(&edit("per_action = 1", "per_action = 2")).is_ok());
    }

    #[test]
    fn each_mistake_has_its_error_and_line() {
        // An unknown section.
        let text = format!("{STANDARD_RULES}\n[weather]\nx = 1\n");
        expect(
            &text,
            line_no(&text, "[weather]", 1),
            RulesErrorKind::UnknownSection("weather".to_string()),
        );
        // An unknown key.
        let text = edit("wait = 1", "wait = 1\nfoo = 2");
        expect(
            &text,
            line_no(&text, "foo", 1),
            RulesErrorKind::UnknownKey("foo".to_string()),
        );
        // A duplicate key.
        let text = edit("wait = 1\n", "wait = 1\nwait = 2\n");
        expect(
            &text,
            line_no(&text, "wait", 2),
            RulesErrorKind::DuplicateKey("wait".to_string()),
        );
        // A duplicate section.
        let text = format!("{STANDARD_RULES}\n[cold]\nper_action = 1\n");
        expect(
            &text,
            line_no(&text, "[cold]", 2),
            RulesErrorKind::DuplicateSection("cold".to_string()),
        );
        // A missing section.
        expect(
            &without_section(STANDARD_RULES, "[cold]"),
            0,
            RulesErrorKind::MissingSection("cold".to_string()),
        );
        // A missing key, reported at its section's header.
        let text = without_line(STANDARD_RULES, "wait = ");
        expect(
            &text,
            line_no(&text, "[cost]", 1),
            RulesErrorKind::MissingKey("wait".to_string()),
        );
        // Values that are not numbers, or are negative where they may not be.
        for bad in ["x", "-1", "+4", "", "4.5", "300"] {
            let text = edit("hp = 4", &format!("hp = {bad}"));
            expect(
                &text,
                line_no(&text, "hp =", 1),
                RulesErrorKind::BadValue {
                    key: "hp".to_string(),
                    value: bad.to_string(),
                },
            );
        }
        let text = edit("hp = 4", "hp = 0");
        expect(
            &text,
            line_no(&text, "hp =", 1),
            RulesErrorKind::ZeroValue("hp".to_string()),
        );
        // A key before any section.
        let text = format!("start = 1\n{STANDARD_RULES}");
        expect(&text, 1, RulesErrorKind::KeyBeforeSection);
        // Reserved glyphs: the exit's letter `E`, its small form and a digit.
        for (glyph, c) in [("E", 'E'), ("e", 'e'), ("1", '1')] {
            let text = edit("glyph = h", &format!("glyph = {glyph}"));
            expect(
                &text,
                line_no(&text, "glyph", 1),
                RulesErrorKind::ReservedGlyph(c),
            );
        }
        // A repeated glyph is reported at its second use.
        let text = edit("glyph = p", "glyph = h");
        expect(
            &text,
            line_no(&text, "glyph", 2),
            RulesErrorKind::DuplicateGlyph('h'),
        );
        // No enemy block.
        let before_enemies = STANDARD_RULES
            .split("[enemy husk]")
            .next()
            .unwrap_or_default();
        expect(before_enemies, 0, RulesErrorKind::NoEnemies);
        // The dim light may not outshine the full light.
        let text = edit("light_dim = 3", "light_dim = 7");
        expect(
            &text,
            line_no(&text, "light_dim", 1),
            RulesErrorKind::BadValue {
                key: "light_dim".to_string(),
                value: "7".to_string(),
            },
        );
        // An aim with no range: the husk is a melee kind.
        let text = edit("aim = 0", "aim = 1");
        expect(
            &text,
            line_no(&text, "aim", 1),
            RulesErrorKind::BadValue {
                key: "aim".to_string(),
                value: "1".to_string(),
            },
        );
        // A range above the kind's own chase.
        let text = edit("range = 5", "range = 11");
        expect(
            &text,
            line_no(&text, "range = 11", 1),
            RulesErrorKind::BadValue {
                key: "range".to_string(),
                value: "11".to_string(),
            },
        );
        // A missing range or aim key.
        let text = without_line(STANDARD_RULES, "range = 0");
        expect(
            &text,
            line_no(&text, "[enemy husk]", 1),
            RulesErrorKind::MissingKey("range".to_string()),
        );
        let text = without_line(STANDARD_RULES, "aim = 0");
        expect(
            &text,
            line_no(&text, "[enemy husk]", 1),
            RulesErrorKind::MissingKey("aim".to_string()),
        );
        let text = edit("range = 0", "range = -1");
        expect(
            &text,
            line_no(&text, "range = -1", 1),
            RulesErrorKind::BadValue {
                key: "range".to_string(),
                value: "-1".to_string(),
            },
        );
        // A bad strikes word.
        let text = edit("strikes = front", "strikes = middle");
        expect(
            &text,
            line_no(&text, "strikes", 1),
            RulesErrorKind::BadValue {
                key: "strikes".to_string(),
                value: "middle".to_string(),
            },
        );
        // A melee kind with range 0 and aim 0 is fine: the husk.
        let r = Rules::standard().expect("standard rules");
        assert_eq!((r.enemies[0].range, r.enemies[0].aim), (0, 0));
    }

    #[test]
    fn comments_blank_lines_and_spacing_are_ignored() {
        let noisy = STANDARD_RULES
            .lines()
            .map(|l| match l.split_once('=') {
                Some((k, v)) if !l.trim_start().starts_with('#') => {
                    format!("\n   {}   =\t{}   # extra\n", k.trim(), v)
                }
                _ => l.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(Rules::parse(&noisy), Rules::standard());
    }

    #[test]
    fn hash_changes_with_every_value() {
        let base = Rules::standard().expect("standard rules").hash();
        let mut changed = 0;
        for (i, line) in STANDARD_RULES.lines().enumerate() {
            let content = line.split_once('#').map_or(line, |(a, _)| a);
            let Some((key, value)) = content.split_once('=') else {
                continue;
            };
            let Ok(n) = value.trim().parse::<i32>() else {
                continue;
            };
            let edited: String = STANDARD_RULES
                .lines()
                .enumerate()
                .map(|(j, l)| {
                    if j == i {
                        format!("{} = {}\n", key.trim(), n + 1)
                    } else {
                        format!("{l}\n")
                    }
                })
                .collect();
            if let Ok(rules) = Rules::parse(&edited) {
                assert_ne!(rules.hash(), base, "line {}: {}", i + 1, line);
                changed += 1;
            }
        }
        assert!(changed > 40, "only {changed} values were checked");
    }

    #[test]
    fn never_panics_on_junk() {
        let many = "[".repeat(10_000);
        let junk = [
            "",
            "[",
            "]",
            "=",
            "[enemy ]",
            "[enemy]",
            "[party]",
            many.as_str(),
            "\u{e9}\u{0}\u{2603}",
            "[\u{2603}]\n\u{e9} = \u{2603}",
            "[torch]\n\u{2603} = 1",
            "[torch]\nstart = \u{2603}",
            "[enemy \u{e9}]\nglyph = \u{e9}",
            "# only a comment",
        ];
        for text in junk {
            assert!(Rules::parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn errors_print_with_their_line() {
        let text = edit("hp = 4", "hp = x");
        let e = Rules::parse(&text).expect_err("bad hp");
        assert!(e.to_string().contains("line"), "{e}");
    }
}
