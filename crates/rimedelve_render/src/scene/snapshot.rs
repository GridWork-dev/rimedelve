//! The frame snapshot: what the GPU scene reads from the game.
//!
//! [`Dressing::from_game`] and [`FrameSnapshot::build`] take `&Game`, so they cannot change it;
//! nothing the renderer holds flows back. The snapshot is the tile texture (one texel per tile),
//! the instance list (the debug dressing of the level, the party and the enemies on lit tiles) and
//! the camera focus.
//!
//! The tile texture holds sim light, whether the tile was seen, ice and heat. The shaders read only
//! the first two: ice and heat reach the graphics card but do not change this picture.
//!
//! The debug dressing turns the sim's wall and floor flags into grey boxes with a neutral
//! material: a floor slab on every open tile, a wall box on every solid tile, the exit's own slab.
//! It covers the whole floor the party is on, because the shaders, not the geometry, hide the tiles
//! the player has not seen.
//!
//! An enemy is drawn only on a tile with sim light above zero, as in the CPU view. The enemies that
//! only thermal sight finds are missing here: the CPU view draws them, this scene does not.

use super::geometry::Inst;
use super::materials::{
    CLOTH, ENEMY, EXIT, FIRE, FLOOR, GROUND, ICE, IRON, PARTY, PAVING, RUBBLE, STONE, TIMBER, WALL,
};
use super::math::V3;
use rimedelve_game::{Game, Pos};

/// Wall height in metres.
pub const WALL_HEIGHT: f32 = 2.0;
/// Floor slab thickness in metres; its top face is at `y = 0`.
pub const SLAB: f32 = 0.1;
/// Figure stand-in height in metres.
pub const FIGURE_HEIGHT: f32 = 1.2;

/// The world position of the centre of tile `(tx, ty)` at height `y`.
pub fn tile_centre(tx: u16, ty: u16, y: f32) -> V3 {
    [f32::from(tx) + 0.5, y, -(f32::from(ty) + 0.5)]
}

/// The tile that contains a world position, from the ground plane's `x` and `z`
/// (`z` in `(-ty - 1, -ty]` is row `ty`).
pub fn tile_of(x: f32, z: f32) -> (i32, i32) {
    (x.floor() as i32, (-z).floor() as i32)
}

/// A brightness byte for a tile, a pure function of its coordinates: world-locked variation.
pub fn tile_tint(tx: u16, ty: u16) -> u8 {
    let mut h = u32::from(tx).wrapping_mul(0x9e37_79b1) ^ u32::from(ty).wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    // 96 to 160: a gentle variation about the neutral 128
    96 + u8::try_from(h % 65).unwrap_or(0)
}

/// Which materials the debug dressing gives the tiles.
///
/// The default, which the game uses, is one neutral floor and one neutral wall material.
/// `Courtyard` is for tests that need many materials in one frame: a patchwork of the world
/// materials by tile position (a pure function of the coordinates, so it is world-locked). Its
/// `snow` is `SNOW_LIT` or `SNOW_FIXED` of [`super::materials`]; the two share every glyph and
/// knob, so a comparison of the two shows only the glyph source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaterialPlan {
    /// Neutral grey boxes.
    #[default]
    Neutral,
    /// The world materials in patches.
    Courtyard {
        /// The snow material: `SNOW_LIT` or `SNOW_FIXED`.
        snow: u8,
    },
}

impl MaterialPlan {
    /// The material of the floor slab or wall box on tile `(tx, ty)`.
    pub fn material(&self, tx: u16, ty: u16, solid: bool, base: u8) -> u8 {
        let MaterialPlan::Courtyard { snow } = *self else {
            return base;
        };
        let (px, py) = (u32::from(tx), u32::from(ty));
        if solid {
            // a pure function of the tile, mixing the materials along any run of wall
            match (px + 2 * py) % 6 {
                0 | 1 | 3 => STONE,
                2 => TIMBER,
                4 => IRON,
                _ => ICE,
            }
        } else if base != FLOOR {
            base
        } else if (px * 5 + py * 2) % 13 == 1 {
            // sparse single tiles of the small-patch materials, a pure function of the tile
            RUBBLE
        } else if (px * 3 + py * 5) % 17 == 2 {
            CLOTH
        } else if (px * 7 + py * 3) % 11 == 0 {
            FIRE
        } else {
            match ((px / 5) + (py / 4) * 3) % 5 {
                0 | 3 => snow,
                1 => PAVING,
                2 => GROUND,
                _ => ICE,
            }
        }
    }
}

/// The static instances of a level: one floor slab per open tile, one wall box per solid tile.
#[derive(Debug, Clone, PartialEq)]
pub struct Dressing {
    /// Level size in tiles.
    pub dims: (u16, u16),
    /// The static instances, row by row.
    pub instances: Vec<Inst>,
    /// A hash of `instances`, made once here: the shadow cubes that hold static geometry ask
    /// whether the level changed under them by comparing it.
    pub key: u64,
    /// The highest point of any static instance, metres (a bound: its position plus its
    /// bounding radius).
    pub top: f32,
}

/// The highest point an instance can reach, metres (a conservative bound).
fn top_of(i: &Inst) -> f32 {
    i.pos[1] + i.radius()
}

/// A 64-bit FNV-1a of the instances' bytes (a cache key, not a security hash).
fn instances_key(insts: &[Inst]) -> u64 {
    let mut bytes = Vec::with_capacity(insts.len() * 32);
    for i in insts {
        i.write(&mut bytes);
    }
    fnv1a(&bytes)
}

/// A 64-bit FNV-1a of `bytes` (a cache key, not a security hash).
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl Dressing {
    /// Dresses the level of `game` with the neutral materials.
    pub fn from_game(game: &Game) -> Dressing {
        Dressing::with_plan(game, MaterialPlan::Neutral)
    }

    /// Dresses the level of `game` with `plan`'s materials.
    pub fn with_plan(game: &Game, plan: MaterialPlan) -> Dressing {
        let dims = game.level().dims;
        let z = game.party().0.z;
        let mut instances = Vec::new();
        for ty in 0..dims.h {
            for tx in 0..dims.w {
                let pos = Pos { x: tx, y: ty, z };
                let tint = tile_tint(tx, ty);
                if game.sim().is_solid(pos) {
                    instances.push(Inst::boxed(
                        plan.material(tx, ty, true, WALL),
                        tint,
                        tile_centre(tx, ty, WALL_HEIGHT / 2.0),
                        [1.0, WALL_HEIGHT, 1.0],
                    ));
                } else {
                    let mat = if pos == game.level().exit {
                        EXIT
                    } else {
                        FLOOR
                    };
                    instances.push(Inst::boxed(
                        plan.material(tx, ty, false, mat),
                        tint,
                        tile_centre(tx, ty, -SLAB / 2.0),
                        [1.0, SLAB, 1.0],
                    ));
                }
            }
        }
        let key = instances_key(&instances);
        let top = instances.iter().map(top_of).fold(0.0_f32, f32::max);
        Dressing {
            dims: (dims.w, dims.h),
            instances,
            key,
            top,
        }
    }
}

/// One tile's texels in the tile texture: `[light, seen, ice, heat]`.
pub type TileTexel = [u8; 4];

/// Everything one GPU frame reads from the game.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameSnapshot {
    /// Level size in tiles.
    pub dims: (u16, u16),
    /// The tile texture, row-major: sim light level (0 to 6), seen (0 or 1), ice amount, and heat
    /// (the temperature in degrees plus 64, clamped to a byte). No shader reads ice or heat.
    pub tiles: Vec<TileTexel>,
    /// The dressing, then the figures.
    pub instances: Vec<Inst>,
    /// How many `instances`, counted from the first, are the level's static dressing; the rest are
    /// figures (the party, then the enemies on lit tiles). One shadow cube of the nearest fire
    /// holds the static part alone, so it is kept from frame to frame while figures move.
    pub static_len: usize,
    /// [`Dressing::key`] of the static part.
    pub static_key: u64,
    /// [`Dressing::top`] of the static part.
    pub static_top: f32,
    /// The index in `instances` of the party's figure, which the party's own torch does not
    /// cast a shadow from (it is held above the head).
    pub party_instance: Option<usize>,
    /// The identity of each figure in `instances[static_len..]`, in the same order: the party is
    /// `u32::MAX`, an enemy its game id. A figure pushed by hand (a test) has no entry and gets
    /// [`FrameSnapshot::drawn_figures`]'s fallback. The shadow cubes remember which figures they
    /// hold, so one the rules no longer draw stops casting at once.
    pub figure_ids: Vec<u32>,
    /// Where the camera looks: the party's tile centre on the ground.
    pub focus: V3,
    /// Whether thermal sight is on. The scene draws nothing for it; it only enters
    /// [`FrameSnapshot::change_key`].
    pub thermal: bool,
}

impl FrameSnapshot {
    /// Reads `game` into a snapshot, with the static `dressing` of its level.
    pub fn build(game: &Game, dressing: &Dressing) -> FrameSnapshot {
        let dims = dressing.dims;
        let (party, _) = game.party();
        let mut tiles = Vec::with_capacity(usize::from(dims.0) * usize::from(dims.1));
        for ty in 0..dims.1 {
            for tx in 0..dims.0 {
                let pos = Pos {
                    x: tx,
                    y: ty,
                    z: party.z,
                };
                let heat = i32::from(game.sim().temp(pos)) / 16 + 64;
                tiles.push([
                    game.sim().light(pos).min(6),
                    u8::from(game.seen(pos)),
                    game.sim().ice(pos),
                    u8::try_from(heat.clamp(0, 255)).unwrap_or(0),
                ]);
            }
        }
        let mut instances = dressing.instances.clone();
        let static_len = instances.len();
        let party_instance = Some(instances.len());
        let mut figure_ids = vec![u32::MAX];
        // The party's stand-in figure, on its tile.
        instances.push(Inst::boxed(
            PARTY,
            128,
            tile_centre(party.x, party.y, FIGURE_HEIGHT / 2.0),
            [0.5, FIGURE_HEIGHT, 0.5],
        ));
        for enemy in game.enemies() {
            if enemy.pos.z != party.z || game.sim().light(enemy.pos) == 0 {
                continue;
            }
            figure_ids.push(u32::from(enemy.id));
            instances.push(Inst::boxed(
                ENEMY,
                128,
                tile_centre(enemy.pos.x, enemy.pos.y, FIGURE_HEIGHT / 2.0),
                [0.5, FIGURE_HEIGHT, 0.5],
            ));
        }
        FrameSnapshot {
            dims,
            tiles,
            instances,
            static_len,
            static_key: dressing.key,
            static_top: dressing.top,
            party_instance,
            figure_ids,
            focus: tile_centre(party.x, party.y, 0.0),
            thermal: game.thermal(),
        }
    }

    /// A hash of the snapshot without the camera's focus: the tile texture, the static part's key,
    /// the figures (place, material, identity), the level's size and the thermal flag. The renderer
    /// compares it between frames to know whether a frame is a change or a repeat. Ice, heat and
    /// the thermal flag count as a change although the scene does not draw them. It is not hashed
    /// into anything the game keeps.
    pub fn change_key(&self) -> u64 {
        let mut bytes = Vec::with_capacity(self.tiles.len() * 4 + 64);
        for t in &self.tiles {
            bytes.extend_from_slice(t);
        }
        for i in self.instances.iter().skip(self.static_len) {
            i.write(&mut bytes);
        }
        for id in &self.figure_ids {
            bytes.extend_from_slice(&id.to_le_bytes());
        }
        bytes.extend_from_slice(&self.static_key.to_le_bytes());
        bytes.extend_from_slice(&self.dims.0.to_le_bytes());
        bytes.extend_from_slice(&self.dims.1.to_le_bytes());
        bytes.push(u8::from(self.thermal));
        fnv1a(&bytes)
    }

    /// The highest point of anything in the frame, metres: the static part's, and each figure's
    /// (and anything a test added after them). The moon map's depth range reaches it.
    pub fn top(&self) -> f32 {
        self.instances
            .iter()
            .skip(self.static_len)
            .map(top_of)
            .fold(self.static_top, f32::max)
    }

    /// The sorted identities of the figures drawn this frame. A figure with no entry in
    /// `figure_ids` gets `0x8000_0000 + its place among the figures`.
    pub fn drawn_figures(&self) -> Vec<u32> {
        let n = self.instances.len().saturating_sub(self.static_len);
        let mut ids: Vec<u32> = (0..n)
            .map(|k| {
                self.figure_ids
                    .get(k)
                    .copied()
                    .unwrap_or(0x8000_0000 + u32::try_from(k).unwrap_or(0))
            })
            .collect();
        ids.sort_unstable();
        ids
    }

    /// The tile texture as bytes, `dims.0 x dims.1` texels of four bytes.
    pub fn tile_bytes(&self) -> Vec<u8> {
        self.tiles.iter().flatten().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_game::{PROVING_LEVEL, SCAFFOLD_LEVEL, parse_level, parse_script, replay};

    fn game(level: &str, script: &str) -> Game {
        let level = parse_level(level).expect("level parses");
        replay(level, &parse_script(script)).expect("replay").0
    }

    #[test]
    fn tiles_and_world_positions_round_trip() {
        for (tx, ty) in [(0_u16, 0_u16), (3, 7), (39, 11)] {
            let c = tile_centre(tx, ty, 0.0);
            assert_eq!(tile_of(c[0], c[2]), (i32::from(tx), i32::from(ty)));
            // a tile owns its corner at the closed ends of both half-open ranges
            assert_eq!(
                tile_of(f32::from(tx), -f32::from(ty)),
                (i32::from(tx), i32::from(ty))
            );
        }
    }

    #[test]
    fn the_dressing_has_one_piece_per_tile() {
        let g = game(SCAFFOLD_LEVEL, "");
        let d = Dressing::from_game(&g);
        let dims = g.level().dims;
        assert_eq!(d.instances.len(), usize::from(dims.w) * usize::from(dims.h));
        let walls = d.instances.iter().filter(|i| i.mat == WALL).count();
        let solid = g.level().solid.iter().filter(|s| **s).count();
        assert_eq!(walls, solid);
        assert_eq!(d.instances.iter().filter(|i| i.mat == EXIT).count(), 1);
    }

    #[test]
    fn the_dressing_key_follows_its_instances_and_the_snapshot_carries_it() {
        let g = game(SCAFFOLD_LEVEL, "");
        let d = Dressing::from_game(&g);
        assert_eq!(d.key, Dressing::from_game(&g).key, "a pure function");
        let mut other = d.clone();
        other.instances[0].scale[1] += 1.0;
        assert_ne!(instances_key(&other.instances), d.key);
        let s = FrameSnapshot::build(&g, &d);
        assert_eq!(s.static_key, d.key);
    }

    #[test]
    fn the_figure_ids_follow_the_figure_instances() {
        let g = game(PROVING_LEVEL, "");
        let s = FrameSnapshot::build(&g, &Dressing::from_game(&g));
        assert_eq!(s.figure_ids.len(), s.instances.len() - s.static_len);
        assert_eq!(s.figure_ids[0], u32::MAX);
        let ids = s.drawn_figures();
        assert!(ids.windows(2).all(|w| w[0] < w[1]), "sorted, no repeats");
    }

    #[test]
    fn the_tile_texture_mirrors_the_sim_and_the_party_is_always_there() {
        let g = game(SCAFFOLD_LEVEL, "ww");
        let s = FrameSnapshot::build(&g, &Dressing::from_game(&g));
        let (party, _) = g.party();
        let at = |p: Pos| s.tiles[usize::from(p.y) * usize::from(s.dims.0) + usize::from(p.x)];
        let t = at(party);
        assert_eq!(t[0], g.sim().light(party));
        assert_eq!(t[1], 1, "the party's tile is seen");
        assert!(s.instances.iter().any(|i| i.mat == PARTY));
        assert_eq!(s.tile_bytes().len(), s.tiles.len() * 4);
    }

    #[test]
    fn building_a_snapshot_does_not_touch_the_game() {
        let g = game(PROVING_LEVEL, "s");
        let (state, sim) = (g.state_hash(), g.sim().hash());
        let d = Dressing::from_game(&g);
        for _ in 0..50 {
            let _ = FrameSnapshot::build(&g, &d);
        }
        assert_eq!((g.state_hash(), g.sim().hash()), (state, sim));
    }

    #[test]
    fn a_dark_enemy_is_not_in_the_instance_list() {
        // every enemy on a tile with no sim light is left out
        let g = game(PROVING_LEVEL, "");
        let s = FrameSnapshot::build(&g, &Dressing::from_game(&g));
        let visible = g
            .enemies()
            .iter()
            .filter(|e| g.sim().light(e.pos) > 0)
            .count();
        assert_eq!(
            s.instances.iter().filter(|i| i.mat == ENEMY).count(),
            visible
        );
        assert!(
            visible < g.enemies().len(),
            "the level has enemies out of the light"
        );
    }

    #[test]
    fn a_lit_enemy_on_another_floor_is_not_drawn() {
        use rimedelve_game::fixtures::{TWOFLOOR, ruin_of};

        let lower = "#######\n#.h*..#\n#..<..#\n#.....#\n#######\n";
        let level = ruin_of(&[TWOFLOOR[0], lower]).expect("ruin parses");
        let game = Game::new(level).expect("game starts");
        let enemies = game.enemies();
        let enemy = enemies.first().expect("Husk on the lower floor");
        assert_ne!(enemy.pos.z, game.party().0.z);
        assert!(game.sim().light(enemy.pos) > 0, "the fire lights the enemy");
        let snapshot = FrameSnapshot::build(&game, &Dressing::from_game(&game));
        assert_eq!(snapshot.figure_ids, [u32::MAX], "only the party is drawn");
    }

    #[test]
    fn the_tint_is_world_locked_and_stays_near_neutral() {
        assert_eq!(tile_tint(5, 9), tile_tint(5, 9));
        for tx in 0..40 {
            for ty in 0..12 {
                assert!((96..=160).contains(&tile_tint(tx, ty)));
            }
        }
    }
}
