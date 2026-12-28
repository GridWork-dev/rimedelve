//! The settlement's surface map.
//!
//! One tile a character, one floor, no party start:
//!
//! | char | meaning                                                       |
//! |------|---------------------------------------------------------------|
//! | `#`  | wall                                                          |
//! | `.`  | ground                                                        |
//! | `O`  | the furnace (exactly one)                                     |
//! | `W`  | woodcutter site                                               |
//! | `S`  | stoker site                                                   |
//! | `T`  | torchmaker site                                               |
//! | `N`  | tender site                                                   |
//! | `V`  | cold vent: held at the ambient temperature                    |
//! | `,`  | open sky: a ground tile the sky lights                        |
//! | `>`  | the stairs down to the ruin (exactly one)                     |
//!
//! All lines must have the same length, the map may be at most [`MAX_SIDE`] tiles wide and tall,
//! and there are no comments. How many sites of each kind it must have is set by the rules
//! ([`SurfaceLimits`]).
//!
//! The sim has no heat loss, so the vents are what stop a furnace warming the whole map given
//! time; a vent nearer than `vent_gap` to the furnace would cut into the ring of warm ground around
//! it, so it is a map error. A site's id comes from a file kept by hand beside the map
//! (`assets/levels/settlement-ids.txt`, one line `site ID surface X Y`), so a site keeps its id
//! when the map is edited. [`parse_surface`] checks the two files against each other.
//!
//! This crate depends only on `rimedelve_sim`, so the four jobs have an enum of their own here,
//! [`SiteKind`]; `rimedelve_game` maps it to `rimedelve_proto::Job`.

use std::fmt;

use rimedelve_sim::hash::Fnv1a;
use rimedelve_sim::{Dims, Pos, Sim, SimError, Temp};

use crate::ids::{Feature, IdEntry, IdKind, SiteId, attach_ids, parse_ids};
use crate::level::LevelError;

/// The authored surface map, embedded so every target can load it.
pub const SETTLEMENT_MAP: &str = include_str!("../../../assets/levels/settlement.txt");

/// The ids of its sites.
pub const SETTLEMENT_IDS: &str = include_str!("../../../assets/levels/settlement-ids.txt");

/// The name every site's id line gives for its floor: the surface has one.
pub const SURFACE_FLOOR: &str = "surface";

/// The most tiles a surface map may be wide or tall.
pub const MAX_SIDE: usize = 256;

/// What a work site does; the same four as `rimedelve_proto::Job`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SiteKind {
    Woodcutter,
    Stoker,
    Torchmaker,
    Tender,
}

impl SiteKind {
    /// Every kind, in the order the rules list the jobs.
    pub const ALL: [SiteKind; 4] = [
        SiteKind::Woodcutter,
        SiteKind::Stoker,
        SiteKind::Torchmaker,
        SiteKind::Tender,
    ];

    /// The map character of this kind.
    pub fn glyph(self) -> char {
        match self {
            SiteKind::Woodcutter => 'W',
            SiteKind::Stoker => 'S',
            SiteKind::Torchmaker => 'T',
            SiteKind::Tender => 'N',
        }
    }

    /// The job's word (`woodcutter`, `stoker`, `torchmaker`, `tender`).
    pub fn name(self) -> &'static str {
        match self {
            SiteKind::Woodcutter => "woodcutter",
            SiteKind::Stoker => "stoker",
            SiteKind::Torchmaker => "torchmaker",
            SiteKind::Tender => "tender",
        }
    }

    fn from_glyph(ch: char) -> Option<SiteKind> {
        SiteKind::ALL.into_iter().find(|k| k.glyph() == ch)
    }

    /// The position in [`SiteKind::ALL`].
    pub fn index(self) -> usize {
        match self {
            SiteKind::Woodcutter => 0,
            SiteKind::Stoker => 1,
            SiteKind::Torchmaker => 2,
            SiteKind::Tender => 3,
        }
    }
}

/// What the map's checks compare against: the rules' site counts (indexed as
/// [`SiteKind::ALL`]) and `vent_gap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceLimits {
    /// How many sites of each kind the map must have.
    pub sites: [u8; 4],
    /// A vent nearer than this (Chebyshev tiles) to the furnace is an error.
    pub vent_gap: u16,
}

/// A parsed surface map. Cells are indexed `x + w * y`; `dims.d` is 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surface {
    pub dims: Dims,
    /// Wall flags; every other tile is open ground.
    pub solid: Vec<bool>,
    pub furnace: Pos,
    /// The stairs down to the ruin.
    pub stairs: Pos,
    /// The work sites with their ids, in reading order.
    pub sites: Vec<(Pos, SiteKind, SiteId)>,
    /// Cold vents, reading order.
    pub vents: Vec<Pos>,
    /// Open-sky tiles, reading order.
    pub sky: Vec<Pos>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SurfaceError {
    /// No tiles at all.
    Empty,
    /// A line whose length differs from the first line's.
    Ragged {
        line: usize,
    },
    /// A character outside the format.
    UnknownChar {
        ch: char,
        line: usize,
        col: usize,
    },
    NoFurnace,
    /// A second `O`, at this line and column.
    ManyFurnaces {
        line: usize,
        col: usize,
    },
    NoStairs,
    /// A second `>`, at this line and column.
    ManyStairs {
        line: usize,
        col: usize,
    },
    /// The map has `found` sites of a kind and the rules say `wanted`.
    SiteCount {
        kind: SiteKind,
        found: usize,
        wanted: u8,
    },
    /// A vent nearer to the furnace than `vent_gap`, at `(x, y)`.
    VentTooClose {
        x: u16,
        y: u16,
    },
    /// Wider or taller than [`MAX_SIDE`].
    TooLarge,
    /// The ids file does not give the map's sites their ids.
    Ids(LevelError),
    /// A live line of the ids file for a site the map no longer has.
    IdStale {
        id: u16,
    },
    /// A line of the ids file for something that is not a site (a door, a cache,
    /// ...), at this line and column: the surface's file holds site ids only.
    IdsUnexpectedKind {
        line: usize,
        col: usize,
        kind: &'static str,
    },
}

impl fmt::Display for SurfaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SurfaceError::Empty => write!(f, "surface map is empty"),
            SurfaceError::Ragged { line } => {
                write!(f, "line {line} is not the same length as line 1")
            }
            SurfaceError::UnknownChar { ch, line, col } => {
                write!(f, "unknown character {ch:?} at line {line}, column {col}")
            }
            SurfaceError::NoFurnace => write!(f, "surface map has no furnace (O)"),
            SurfaceError::ManyFurnaces { line, col } => {
                write!(f, "a second furnace (O) at line {line}, column {col}")
            }
            SurfaceError::NoStairs => write!(f, "surface map has no stairs down (>)"),
            SurfaceError::ManyStairs { line, col } => {
                write!(f, "a second stairs (>) at line {line}, column {col}")
            }
            SurfaceError::SiteCount {
                kind,
                found,
                wanted,
            } => write!(
                f,
                "{found} {} sites ({}) where the rules say {wanted}",
                kind.name(),
                kind.glyph()
            ),
            SurfaceError::VentTooClose { x, y } => {
                write!(f, "the vent at ({x}, {y}) is too close to the furnace")
            }
            SurfaceError::TooLarge => {
                write!(f, "surface map is wider or taller than {MAX_SIDE} tiles")
            }
            SurfaceError::Ids(e) => write!(f, "site ids: {e}"),
            SurfaceError::IdStale { id } => {
                write!(f, "site id {id} is listed for a site the map does not have")
            }
            SurfaceError::IdsUnexpectedKind { line, col, kind } => write!(
                f,
                "ids line {line}, column {col}: a {kind} id in the surface's ids file (sites only)"
            ),
        }
    }
}

impl std::error::Error for SurfaceError {}

/// Parses a surface map. `ids` is the text of its ids file, or `None` for
/// reading-order ids (a map with no file, as a test fixture has). Never panics;
/// every malformed input is a [`SurfaceError`].
pub fn parse_surface(
    text: &str,
    ids: Option<&str>,
    limits: &SurfaceLimits,
) -> Result<Surface, SurfaceError> {
    let mut rows: Vec<&str> = text.lines().collect();
    while rows.last().is_some_and(|l| l.trim().is_empty()) {
        rows.pop();
    }
    let Some(first) = rows.first() else {
        return Err(SurfaceError::Empty);
    };
    let width = first.chars().count();
    if width == 0 {
        return Err(SurfaceError::Empty);
    }
    if width > MAX_SIDE || rows.len() > MAX_SIDE {
        return Err(SurfaceError::TooLarge);
    }
    let dims = Dims {
        w: u16::try_from(width).map_err(|_| SurfaceError::TooLarge)?,
        h: u16::try_from(rows.len()).map_err(|_| SurfaceError::TooLarge)?,
        d: 1,
    };

    let mut solid = vec![false; width * rows.len()];
    let mut furnace: Option<Pos> = None;
    let mut stairs: Option<Pos> = None;
    let mut sites: Vec<(Pos, SiteKind)> = Vec::new();
    let mut vents: Vec<Pos> = Vec::new();
    let mut sky: Vec<Pos> = Vec::new();

    for (y, row) in rows.iter().enumerate() {
        let line = y + 1;
        if row.chars().count() != width {
            return Err(SurfaceError::Ragged { line });
        }
        for (x, ch) in row.chars().enumerate() {
            let col = x + 1;
            let p = Pos {
                x: u16::try_from(x).map_err(|_| SurfaceError::TooLarge)?,
                y: u16::try_from(y).map_err(|_| SurfaceError::TooLarge)?,
                z: 0,
            };
            match ch {
                '#' => solid[x + width * y] = true,
                '.' => {}
                'O' => {
                    if furnace.replace(p).is_some() {
                        return Err(SurfaceError::ManyFurnaces { line, col });
                    }
                }
                '>' => {
                    if stairs.replace(p).is_some() {
                        return Err(SurfaceError::ManyStairs { line, col });
                    }
                }
                'V' => vents.push(p),
                ',' => sky.push(p),
                other => match SiteKind::from_glyph(other) {
                    Some(kind) => sites.push((p, kind)),
                    None => {
                        return Err(SurfaceError::UnknownChar {
                            ch: other,
                            line,
                            col,
                        });
                    }
                },
            }
        }
    }

    let furnace = furnace.ok_or(SurfaceError::NoFurnace)?;
    let stairs = stairs.ok_or(SurfaceError::NoStairs)?;
    for kind in SiteKind::ALL {
        let found = sites.iter().filter(|(_, k)| *k == kind).count();
        let wanted = limits.sites[kind.index()];
        if found != usize::from(wanted) {
            return Err(SurfaceError::SiteCount {
                kind,
                found,
                wanted,
            });
        }
    }
    for v in &vents {
        let gap = v.x.abs_diff(furnace.x).max(v.y.abs_diff(furnace.y));
        if gap < limits.vent_gap {
            return Err(SurfaceError::VentTooClose { x: v.x, y: v.y });
        }
    }

    let ids = site_ids(&sites, ids)?;
    let sites = sites
        .into_iter()
        .zip(ids)
        .map(|((p, kind), id)| (p, kind, id))
        .collect();

    Ok(Surface {
        dims,
        solid,
        furnace,
        stairs,
        sites,
        vents,
        sky,
    })
}

/// The id of each site, in the order of `sites`: from the ids file, or the
/// reading-order numbers when there is none.
fn site_ids(sites: &[(Pos, SiteKind)], ids: Option<&str>) -> Result<Vec<SiteId>, SurfaceError> {
    let Some(text) = ids else {
        return sites
            .iter()
            .enumerate()
            .map(|(i, _)| {
                u16::try_from(i).map(SiteId).map_err(|_| {
                    SurfaceError::Ids(LevelError::IdsExhausted {
                        kind: IdKind::Site.word(),
                    })
                })
            })
            .collect();
    };
    let entries: Vec<IdEntry> = parse_ids(text).map_err(SurfaceError::Ids)?;
    // The file holds site ids only: a door or a cache line is a mistake, named by
    // its line and column (the other errors below are about the whole map).
    for (index, raw) in text.lines().enumerate() {
        let content = raw.split_once('#').map_or(raw, |(before, _)| before);
        if let Some(word) = content.split_whitespace().next()
            && word != IdKind::Site.word()
            && let Some(kind) = IdKind::ALL.into_iter().find(|k| k.word() == word)
        {
            let col = raw.find(word).map_or(1, |at| at + 1);
            return Err(SurfaceError::IdsUnexpectedKind {
                line: index + 1,
                col,
                kind: kind.word(),
            });
        }
    }
    let features: Vec<Feature> = sites
        .iter()
        .map(|(p, _)| Feature {
            kind: IdKind::Site,
            floor: SURFACE_FLOOR.to_string(),
            x: p.x,
            y: p.y,
        })
        .collect();
    let ids = attach_ids(&features, &entries).map_err(SurfaceError::Ids)?;
    // A live id the map has no site for: the file and the map have drifted.
    for e in &entries {
        if let Some((floor, x, y)) = &e.at
            && !features
                .iter()
                .any(|f| f.floor == *floor && f.x == *x && f.y == *y)
        {
            return Err(SurfaceError::IdStale { id: e.id });
        }
    }
    Ok(ids.into_iter().map(SiteId).collect())
}

impl Surface {
    /// A canonical fingerprint of the whole map (FNV-1a, little endian, each
    /// list length-prefixed): the size, every wall, the furnace, the stairs, every
    /// site with its place, job and id, every vent and every open-sky tile. Two maps
    /// that differ in any of these have different fingerprints; a settlement stores it
    /// so it refuses a map other than the one it was built on.
    pub fn hash(&self) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u16(self.dims.w);
        h.write_u16(self.dims.h);
        h.write_u16(self.dims.d);
        h.write_u64(self.solid.len() as u64);
        for &wall in &self.solid {
            h.write_u8(u8::from(wall));
        }
        for p in [self.furnace, self.stairs] {
            h.write_u16(p.x);
            h.write_u16(p.y);
            h.write_u16(p.z);
        }
        h.write_u64(self.sites.len() as u64);
        for &(p, kind, id) in &self.sites {
            h.write_u16(p.x);
            h.write_u16(p.y);
            h.write_u8(u8::try_from(kind.index()).unwrap_or(u8::MAX));
            h.write_u16(id.0);
        }
        for list in [&self.vents, &self.sky] {
            h.write_u64(list.len() as u64);
            for p in list {
                h.write_u16(p.x);
                h.write_u16(p.y);
            }
        }
        h.finish()
    }

    /// The embedded settlement map with its ids, checked against `limits`.
    pub fn standard(limits: &SurfaceLimits) -> Result<Surface, SurfaceError> {
        parse_surface(SETTLEMENT_MAP, Some(SETTLEMENT_IDS), limits)
    }

    /// The index of a cell in `solid`, or `None` outside the map.
    pub fn index(&self, p: Pos) -> Option<usize> {
        if p.z != 0 {
            return None;
        }
        self.dims.index(p)
    }

    /// A sim of the map at `ambient`: walls solid, vents held at `ambient`.
    /// The furnace is not set: the settlement sets it from its fuel.
    pub fn to_sim(&self, ambient: Temp) -> Result<Sim, SimError> {
        let mut sim = Sim::new(self.dims, ambient)?;
        let w = usize::from(self.dims.w);
        for (i, &wall) in self.solid.iter().enumerate() {
            if wall {
                let p = Pos {
                    x: u16::try_from(i % w).map_err(|_| SimError::OutOfBounds)?,
                    y: u16::try_from(i / w).map_err(|_| SimError::OutOfBounds)?,
                    z: 0,
                };
                sim.set_solid(p, true)?;
            }
        }
        for &v in &self.vents {
            sim.set_source(v, Some(ambient))?;
        }
        Ok(sim)
    }
}

#[cfg(test)]
#[path = "surface_tests.rs"]
mod tests;
