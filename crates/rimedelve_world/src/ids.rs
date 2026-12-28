//! Stable ids for the features of a level that the game keeps track of.
//!
//! Doors, fuel caches, relics, enemy spots, ice blocks and the settlement's work sites have an id
//! that stays the same when a floor is edited, so whatever the game remembers about "door 2" still
//! means the same door. The ids live in a text file beside the floors. The
//! `rimedelve_tools assign-ids` command writes the file of a ruin with [`assign_ids`]. A level with
//! no ids file takes reading-order ids.
//!
//! One line a feature: `door 12 floor-1 14 7` (kind, id, floor name, x, y). The kinds are `door`,
//! `cache` (fuel), `relic`, `spot` (enemy), `block` (ice) and `site` (a work site, only in the ids
//! file of [`crate::surface`]). Each kind has its own ids, 0 to 65535; x and y count from 0. The
//! place is where the feature is now and changes with the map; the id never changes. A retired id
//! stays listed as `door 7 retired` and is never given out again. `#` starts a comment.

use crate::level::LevelError;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u16);
    };
}

id_type!(
    /// A door.
    DoorId
);
id_type!(
    /// A fuel cache spot.
    CacheId
);
id_type!(
    /// A relic spot.
    RelicId
);
id_type!(
    /// An enemy spot; the enemy's id in the game.
    SpotId
);
id_type!(
    /// An ice block.
    BlockId
);
id_type!(
    /// A work site of the settlement's surface.
    SiteId
);

/// The ids of a level's features, parallel to `Level::doors`, `Level::fuel`,
/// `Level::relics`, `Level::spawns` and `Level::ice_blocks`, in reading order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LevelIds {
    pub doors: Vec<DoorId>,
    pub caches: Vec<CacheId>,
    pub relics: Vec<RelicId>,
    pub spots: Vec<SpotId>,
    pub blocks: Vec<BlockId>,
}

impl LevelIds {
    /// Reading-order ids `0..n` for each kind: what a level with no ids file has.
    /// A kind with more than 65536 features has no room for distinct `u16` ids:
    /// [`LevelError::IdsExhausted`], never a saturated id that repeats.
    pub fn reading_order(
        doors: usize,
        caches: usize,
        relics: usize,
        spots: usize,
        blocks: usize,
    ) -> Result<LevelIds, LevelError> {
        let seq = |n: usize, kind: IdKind| -> Result<Vec<u16>, LevelError> {
            (0..n)
                .map(|i| {
                    u16::try_from(i).map_err(|_| LevelError::IdsExhausted { kind: kind.word() })
                })
                .collect()
        };
        Ok(LevelIds {
            doors: seq(doors, IdKind::Door)?.into_iter().map(DoorId).collect(),
            caches: seq(caches, IdKind::Cache)?
                .into_iter()
                .map(CacheId)
                .collect(),
            relics: seq(relics, IdKind::Relic)?
                .into_iter()
                .map(RelicId)
                .collect(),
            spots: seq(spots, IdKind::Spot)?.into_iter().map(SpotId).collect(),
            blocks: seq(blocks, IdKind::Block)?
                .into_iter()
                .map(BlockId)
                .collect(),
        })
    }
}

/// What an id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IdKind {
    Door,
    Cache,
    Relic,
    Spot,
    Block,
    /// A work site of the settlement's surface map.
    Site,
}

impl IdKind {
    /// Every kind, in the order an ids file lists them.
    pub const ALL: [IdKind; 6] = [
        IdKind::Door,
        IdKind::Cache,
        IdKind::Relic,
        IdKind::Spot,
        IdKind::Block,
        IdKind::Site,
    ];

    /// The word an ids file uses.
    pub fn word(self) -> &'static str {
        match self {
            IdKind::Door => "door",
            IdKind::Cache => "cache",
            IdKind::Relic => "relic",
            IdKind::Spot => "spot",
            IdKind::Block => "block",
            IdKind::Site => "site",
        }
    }

    fn from_word(word: &str) -> Option<IdKind> {
        IdKind::ALL.into_iter().find(|k| k.word() == word)
    }
}

/// A feature of a level as the ids care about it: its kind, the floor it is on
/// (by manifest name) and its cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    pub kind: IdKind,
    pub floor: String,
    pub x: u16,
    pub y: u16,
}

/// One line of an ids file: a live id at a place, or a retired id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdEntry {
    pub kind: IdKind,
    pub id: u16,
    /// `None` for a retired id.
    pub at: Option<(String, u16, u16)>,
}

/// Parses an ids file. Every mistake is a [`LevelError`] with its line;
/// nothing panics.
pub fn parse_ids(text: &str) -> Result<Vec<IdEntry>, LevelError> {
    let mut out = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let content = raw.split_once('#').map_or(raw, |(before, _)| before).trim();
        if content.is_empty() {
            continue;
        }
        let words: Vec<&str> = content.split_whitespace().collect();
        let bad = || LevelError::IdsFileBadLine { line };
        let kind = words
            .first()
            .and_then(|w| IdKind::from_word(w))
            .ok_or_else(bad)?;
        let id: u16 = words.get(1).and_then(|w| w.parse().ok()).ok_or_else(bad)?;
        let at = match words.as_slice() {
            [_, _, "retired"] => None,
            [_, _, floor, x, y] => {
                let x: u16 = x.parse().map_err(|_| bad())?;
                let y: u16 = y.parse().map_err(|_| bad())?;
                Some(((*floor).to_string(), x, y))
            }
            _ => return Err(bad()),
        };
        out.push(IdEntry { kind, id, at });
    }
    Ok(out)
}

/// The text of an ids file for `entries`, kinds in [`IdKind::ALL`] order and ids
/// ascending, so the file is the same whichever order the entries came in.
pub fn write_ids(entries: &[IdEntry]) -> String {
    let mut sorted: Vec<&IdEntry> = entries.iter().collect();
    sorted.sort_by_key(|e| (e.kind, e.id));
    let mut out = String::new();
    for e in sorted {
        match &e.at {
            Some((floor, x, y)) => {
                out.push_str(&format!("{} {} {floor} {x} {y}\n", e.kind.word(), e.id));
            }
            None => out.push_str(&format!("{} {} retired\n", e.kind.word(), e.id)),
        }
    }
    out
}

/// Gives every feature its id from `entries`, in the order of `features`:
/// each must have a live entry of its kind exactly at its place. A feature
/// with none is [`LevelError::IdMissing`]; an id given twice, or two entries
/// at one place, is [`LevelError::IdDuplicate`].
pub fn attach_ids(features: &[Feature], entries: &[IdEntry]) -> Result<Vec<u16>, LevelError> {
    for (i, a) in entries.iter().enumerate() {
        for b in &entries[i + 1..] {
            if a.kind == b.kind && (a.id == b.id || (a.at.is_some() && a.at == b.at)) {
                return Err(LevelError::IdDuplicate {
                    kind: a.kind.word(),
                    id: b.id,
                });
            }
        }
    }
    let mut out = Vec::with_capacity(features.len());
    for f in features {
        let found = entries.iter().find(|e| {
            e.kind == f.kind
                && e.at
                    .as_ref()
                    .is_some_and(|(floor, x, y)| *floor == f.floor && *x == f.x && *y == f.y)
        });
        match found {
            Some(e) => out.push(e.id),
            None => {
                return Err(LevelError::IdMissing {
                    kind: f.kind.word(),
                    floor: f.floor.clone(),
                    x: f.x,
                    y: f.y,
                });
            }
        }
    }
    Ok(out)
}

/// The writer's rule (`rimedelve_tools assign-ids`): keeps every id whose feature
/// is still where the file says, or within `id_drift` tiles of it on the same
/// floor; gives a new feature the next unused id of its kind; retires an id
/// whose feature is gone or moved farther, and never reuses a retired id. An
/// id never changes floor. `features` are in reading order, floor by floor.
/// Returns the entries of the new file, or [`LevelError::IdsExhausted`] when a
/// kind has no unused id left (it never saturates and never reuses an id, a
/// retired one included).
pub fn assign_ids(
    features: &[Feature],
    old: &[IdEntry],
    id_drift: u16,
) -> Result<Vec<IdEntry>, LevelError> {
    let mut out: Vec<IdEntry> = Vec::new();
    for kind in IdKind::ALL {
        let olds: Vec<&IdEntry> = old.iter().filter(|e| e.kind == kind).collect();
        let mut taken = vec![false; olds.len()];
        let mut next = olds.iter().map(|e| u32::from(e.id) + 1).max().unwrap_or(0);
        let mut assigned: Vec<Option<u16>> = Vec::new();
        let mine: Vec<&Feature> = features.iter().filter(|f| f.kind == kind).collect();
        // Exact matches first, so a feature that stayed put never loses its id
        // to a neighbour that moved onto it.
        for f in &mine {
            let exact = olds.iter().enumerate().find(|(i, e)| {
                !taken[*i]
                    && e.at
                        .as_ref()
                        .is_some_and(|(fl, x, y)| *fl == f.floor && *x == f.x && *y == f.y)
            });
            match exact {
                Some((i, e)) => {
                    taken[i] = true;
                    assigned.push(Some(e.id));
                }
                None => assigned.push(None),
            }
        }
        // Then the nearest unmatched live entry on the same floor within the drift.
        for (slot, f) in assigned.iter_mut().zip(&mine) {
            if slot.is_some() {
                continue;
            }
            let near = olds
                .iter()
                .enumerate()
                .filter(|(i, _)| !taken[*i])
                .filter_map(|(i, e)| {
                    let (fl, x, y) = e.at.as_ref()?;
                    if *fl != f.floor {
                        return None;
                    }
                    let d = x.abs_diff(f.x).max(y.abs_diff(f.y));
                    (d <= id_drift).then_some((d, e.id, i))
                })
                .min();
            if let Some((_, id, i)) = near {
                taken[i] = true;
                *slot = Some(id);
            }
        }
        for (slot, f) in assigned.iter().zip(&mine) {
            let id = match slot {
                Some(id) => *id,
                None => {
                    let id = u16::try_from(next)
                        .map_err(|_| LevelError::IdsExhausted { kind: kind.word() })?;
                    next += 1;
                    id
                }
            };
            out.push(IdEntry {
                kind,
                id,
                at: Some((f.floor.clone(), f.x, f.y)),
            });
        }
        // Every old id not kept is retired, and stays listed.
        for (i, e) in olds.iter().enumerate() {
            if !taken[i] {
                out.push(IdEntry {
                    kind,
                    id: e.id,
                    at: None,
                });
            }
        }
    }
    Ok(out)
}

/// Checks that no id of `new` changed floor since `old`, so a stored reference to a door still
/// means the same door. The ruin validator and `assign-ids` both run it.
pub fn check_floor_stability(old: &[IdEntry], new: &[IdEntry]) -> Result<(), LevelError> {
    for n in new {
        let Some((new_floor, _, _)) = &n.at else {
            continue;
        };
        for o in old {
            if o.kind == n.kind
                && o.id == n.id
                && let Some((old_floor, _, _)) = &o.at
                && old_floor != new_floor
            {
                return Err(LevelError::IdFloorChanged {
                    kind: n.kind.word(),
                    id: n.id,
                });
            }
        }
    }
    Ok(())
}
