//! The ruin: several floor files, a manifest and an ids file, stacked into one [`Level`].
//!
//! The manifest is `assets/levels/ruin/ruin.txt`: `floor N NAME FILE` lines in order (N counts from
//! 1), `ids FILE` naming the ids file, `id_drift N` (see [`Manifest::id_drift`]), and `#` comments.
//! A name or a file is one word, and no two floors share a name. The `ids` and `id_drift` lines may
//! be left out, but not given twice. [`parse_ruin`] reads the files through a callback, so it needs
//! no file system and runs in the browser build too.

use crate::floor::{FloorParts, assemble, parse_floor};
use crate::ids::{Feature, IdKind, LevelIds, attach_ids, parse_ids};
use crate::level::{Level, LevelError};

/// What a manifest names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// `(name, file)` per floor, floor 1 first.
    pub floors: Vec<(String, String)>,
    /// The ids file, if the manifest names one.
    pub ids: Option<String>,
    /// `id_drift N`: how many tiles a feature may move in one edit and keep its id (read by
    /// `rimedelve_tools assign-ids`); `None` is the tool's default of 3.
    pub id_drift: Option<u16>,
}

/// Parses a manifest. A line that is not a floor, an `ids` line, an `id_drift` line or a comment is
/// [`LevelError::UnknownManifestLine`]; floors must be numbered 1, 2, 3 in order
/// ([`LevelError::FloorMissing`] otherwise).
pub fn parse_manifest(text: &str) -> Result<Manifest, LevelError> {
    let mut floors: Vec<(String, String)> = Vec::new();
    let mut ids = None;
    let mut id_drift: Option<u16> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let content = raw.split_once('#').map_or(raw, |(before, _)| before).trim();
        if content.is_empty() {
            continue;
        }
        let words: Vec<&str> = content.split_whitespace().collect();
        match words.as_slice() {
            ["floor", n, name, file] => {
                let n: usize = n
                    .parse()
                    .map_err(|_| LevelError::UnknownManifestLine { line })?;
                if n != floors.len() + 1 {
                    return Err(LevelError::FloorMissing {
                        floor: floors.len() + 1,
                    });
                }
                if floors.iter().any(|(seen, _)| seen == name) {
                    return Err(LevelError::DuplicateFloorName {
                        name: (*name).to_string(),
                    });
                }
                floors.push(((*name).to_string(), (*file).to_string()));
            }
            ["ids", file] if ids.is_none() => ids = Some((*file).to_string()),
            ["id_drift", n] if id_drift.is_none() => {
                id_drift = Some(
                    n.parse()
                        .map_err(|_| LevelError::UnknownManifestLine { line })?,
                );
            }
            _ => return Err(LevelError::UnknownManifestLine { line }),
        }
    }
    if floors.is_empty() {
        return Err(LevelError::FloorMissing { floor: 1 });
    }
    Ok(Manifest {
        floors,
        ids,
        id_drift,
    })
}

/// Reads a ruin: the manifest text, the ids file text (`None` when the manifest
/// names no ids file, or it could not be read), and `read`, which gives the
/// text of a floor file by the name the manifest uses.
///
/// A manifest with an `ids` line needs `ids` to be `Some` ([`LevelError::IdsFileUnreadable`]
/// otherwise) and every door, cache, relic, spot and ice block to have its id there; with no `ids`
/// line the features take reading-order ids, as a one-floor level does.
pub fn parse_ruin(
    manifest: &str,
    ids: Option<&str>,
    read: &dyn Fn(&str) -> Option<String>,
) -> Result<Level, LevelError> {
    let manifest = parse_manifest(manifest)?;
    let mut floors: Vec<(String, String)> = Vec::new();
    for (i, (name, file)) in manifest.floors.iter().enumerate() {
        let text = read(file).ok_or(LevelError::FloorMissing { floor: i + 1 })?;
        floors.push((name.clone(), text));
    }
    let ids = match (&manifest.ids, ids) {
        (Some(_), None) => return Err(LevelError::IdsFileUnreadable),
        (Some(_), Some(text)) => Some(text),
        (None, _) => None,
    };
    level_from_floors(&floors, ids)
}

/// Stacks named floor texts into a level; `ids` is the text of an ids file or
/// `None` for reading-order ids. The shared core of [`parse_ruin`] and of the
/// fixtures the tests build from strings.
pub fn level_from_floors(
    floors: &[(String, String)],
    ids: Option<&str>,
) -> Result<Level, LevelError> {
    // A floor name is part of a feature's identity in the ids file.
    for (i, (name, _)) in floors.iter().enumerate() {
        if floors.iter().take(i).any(|(earlier, _)| earlier == name) {
            return Err(LevelError::DuplicateFloorName { name: name.clone() });
        }
    }
    let mut parts: Vec<FloorParts> = Vec::new();
    for (i, (name, text)) in floors.iter().enumerate() {
        let floor = u8::try_from(i).map_err(|_| LevelError::TooLarge)?;
        let one = parse_floor(text, floor).map_err(|error| LevelError::InFloor {
            name: name.clone(),
            error: Box::new(error),
        })?;
        parts.push(one);
    }
    let features = features_of(floors, &parts);
    let mut level = assemble(parts)?;
    if let Some(text) = ids {
        let entries = parse_ids(text)?;
        let pick = |kind: IdKind| -> Vec<Feature> {
            features
                .iter()
                .filter(|f| f.kind == kind)
                .cloned()
                .collect()
        };
        let take = |kind: IdKind| attach_ids(&pick(kind), &entries);
        level.ids = LevelIds {
            doors: take(IdKind::Door)?
                .into_iter()
                .map(crate::ids::DoorId)
                .collect(),
            caches: take(IdKind::Cache)?
                .into_iter()
                .map(crate::ids::CacheId)
                .collect(),
            relics: take(IdKind::Relic)?
                .into_iter()
                .map(crate::ids::RelicId)
                .collect(),
            spots: take(IdKind::Spot)?
                .into_iter()
                .map(crate::ids::SpotId)
                .collect(),
            blocks: take(IdKind::Block)?
                .into_iter()
                .map(crate::ids::BlockId)
                .collect(),
        };
    }
    Ok(level)
}

/// The features that carry ids, in the order `assemble` lists them: floor by
/// floor, reading order within a floor.
pub fn features_of(floors: &[(String, String)], parts: &[FloorParts]) -> Vec<Feature> {
    let mut out = Vec::new();
    for ((name, _), floor) in floors.iter().zip(parts) {
        let mut add = |kind: IdKind, x: u16, y: u16| {
            out.push(Feature {
                kind,
                floor: name.clone(),
                x,
                y,
            });
        };
        for p in &floor.doors {
            add(IdKind::Door, p.x, p.y);
        }
        for p in &floor.fuel {
            add(IdKind::Cache, p.x, p.y);
        }
        for p in &floor.relics {
            add(IdKind::Relic, p.x, p.y);
        }
        for (p, _) in &floor.spawns {
            add(IdKind::Spot, p.x, p.y);
        }
        for p in &floor.ice_blocks {
            add(IdKind::Block, p.x, p.y);
        }
    }
    out
}

/// The features of floor texts, for `assign-ids` and tests: parses each floor
/// and lists what carries an id.
pub fn features_from_texts(floors: &[(String, String)]) -> Result<Vec<Feature>, LevelError> {
    let mut parts = Vec::new();
    for (i, (name, text)) in floors.iter().enumerate() {
        let floor = u8::try_from(i).map_err(|_| LevelError::TooLarge)?;
        parts.push(
            parse_floor(text, floor).map_err(|error| LevelError::InFloor {
                name: name.clone(),
                error: Box::new(error),
            })?,
        );
    }
    Ok(features_of(floors, &parts))
}

// ---- the authored ruin, embedded ------------------------------------------

/// The manifest of the authored ruin, `assets/levels/ruin/ruin.txt`.
pub const RUIN_MANIFEST: &str = include_str!("../../../assets/levels/ruin/ruin.txt");

/// The ids file of the authored ruin (`assign-ids` is its only writer).
pub const RUIN_IDS: &str = include_str!("../../../assets/levels/ruin/ids.txt");

/// The embedded floor files, by the file name the manifest uses: `(file, text)`.
pub const RUIN_FLOORS: [(&str, &str); 3] = [
    (
        "floor-1.txt",
        include_str!("../../../assets/levels/ruin/floor-1.txt"),
    ),
    (
        "floor-2.txt",
        include_str!("../../../assets/levels/ruin/floor-2.txt"),
    ),
    (
        "floor-3.txt",
        include_str!("../../../assets/levels/ruin/floor-3.txt"),
    ),
];

/// The authored ruin as a [`Level`]: [`RUIN_MANIFEST`], [`RUIN_FLOORS`] and [`RUIN_IDS`]
/// through [`parse_ruin`], so every target loads it with no file system.
///
/// It is not in [`crate::embedded_level`] on purpose: that gives one floor's text for
/// `parse_level`, and a ruin is several files. The replay tools tell a ruin from a one-floor
/// level by that function giving `None`.
pub fn ruin_level() -> Result<Level, LevelError> {
    let read = |file: &str| {
        RUIN_FLOORS
            .iter()
            .find(|(name, _)| *name == file)
            .map(|(_, text)| (*text).to_string())
    };
    parse_ruin(RUIN_MANIFEST, Some(RUIN_IDS), &read)
}
