//! The light list of a frame, read from the game.
//!
//! Everything here is a value taken from a shared borrow of `Game`: nothing flows back. The
//! torch's intensity and radius come from the same rule numbers the sim lights tiles with
//! (`torch.light`, through `Game::profile`); the static fires come from the level's `*` heat
//! sources, which the rules light as braziers (`light.brazier`). The torch and the fires flicker
//! in the picture; in the rules they do not.
//!
//! A caller may pass a light record: the moon, the sky and the fires it lists then take the place
//! of the defaults and the heat sources. The game has none and passes `None`. A record's `z` grows
//! south and the renderer's grows north (`x` east, `y` up), so `z` changes sign here.

use super::math::{V3, norm};
use super::snapshot::tile_centre;
use rimedelve_game::Game;

/// Height of the torch above the ground, metres: held over the party's head.
pub const TORCH_HEIGHT: f32 = 1.45;
/// Height of a fire derived from a heat source when no light record gives one.
pub const FIRE_HEIGHT: f32 = 1.2;
/// The torch's radiance at its own position, linear, at full level.
pub const TORCH_COLOUR: V3 = [2.0, 1.15, 0.50];
/// The radiance of a fire derived from a heat source, linear.
pub const FIRE_COLOUR: V3 = [2.0, 0.9, 0.2];
/// The moon's direction when no light record gives one.
pub const MOON_DIR: V3 = [-0.35, 0.8, -0.45];
/// The moon's radiance when no light record gives one.
pub const MOON_COLOUR: V3 = [0.62, 0.70, 0.95];
/// The sky's ambient radiance when no light record gives one.
pub const SKY_COLOUR: V3 = [0.17, 0.20, 0.29];
/// Most accent (unshadowed) lights a frame carries.
pub const MAX_ACCENTS: usize = 6;

/// A point light: where, how bright (linear radiance) and where it has fallen to nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointLight {
    /// World position.
    pub pos: V3,
    /// Radiance at the light, linear, flicker included.
    pub colour: V3,
    /// Distance at which its light is gone, metres.
    pub radius: f32,
}

/// The moon and the sky.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sky {
    /// Unit vector from a surface towards the moon.
    pub moon_dir: V3,
    /// The moon's radiance, linear.
    pub moon_colour: V3,
    /// The sky's flat ambient radiance, in linear colour.
    pub ambient: V3,
}

impl Default for Sky {
    fn default() -> Sky {
        Sky {
            moon_dir: norm(MOON_DIR),
            moon_colour: MOON_COLOUR,
            ambient: SKY_COLOUR,
        }
    }
}

/// The lights of one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct LightFeed {
    /// The moon and the sky.
    pub sky: Sky,
    /// The party's torch, `None` when it is out.
    pub torch: Option<PointLight>,
    /// The static fires, in the order of the level's heat sources or of the light record, flicker
    /// applied.
    pub fires: Vec<PointLight>,
    /// The render clock in seconds that the flicker was taken at.
    pub clock: f32,
}

impl Default for LightFeed {
    fn default() -> LightFeed {
        LightFeed {
            sky: Sky::default(),
            torch: None,
            fires: Vec::new(),
            clock: 0.0,
        }
    }
}

/// A deterministic flicker: 1 with a swing of less than a tenth either way, a pure function of the
/// clock and a seed. At a clock of 0 it is in general not exactly 1.
pub fn flicker(t: f32, seed: u32) -> f32 {
    let s = seed as f32 * 1.7;
    1.0 + 0.045 * (t * 9.1 + s).sin()
        + 0.03 * (t * 15.7 + s * 2.3).sin()
        + 0.02 * (t * 23.3 + s * 0.7).sin()
}

impl LightFeed {
    /// The lights of `game` at render clock `clock` seconds.
    pub fn from_game(game: &Game, clock: f32) -> LightFeed {
        let mut feed = LightFeed {
            clock,
            ..LightFeed::default()
        };
        // The torch: on while the party has torch units, at the rule's level.
        let (party, _) = game.party();
        if game.torch() > 0 {
            let level = f32::from(game.profile().light);
            let k = level / 6.0 * flicker(clock, 1);
            feed.torch = Some(PointLight {
                pos: tile_centre(party.x, party.y, TORCH_HEIGHT),
                colour: TORCH_COLOUR.map(|c| c * k),
                radius: level + 0.5,
            });
        }
        // The static fires. A fire is a direct source only once its tile is seen: an unseen one is
        // not a light, an accent or the origin of a shadow cube, so neither its place nor its
        // shadows can be read from the picture. Indices in `fires` are those of the seen ones.
        let brazier = game.rules().light.brazier;
        if brazier > 0 {
            for (i, (pos, _)) in game.level().sources.iter().enumerate() {
                // a fire on another floor does not light this one
                if pos.z != party.z || !game.seen(*pos) {
                    continue;
                }
                let fl = flicker(clock, 2 + i as u32);
                feed.fires.push(PointLight {
                    pos: tile_centre(pos.x, pos.y, FIRE_HEIGHT),
                    colour: FIRE_COLOUR.map(|c| c * fl),
                    radius: f32::from(brazier) + 0.5,
                });
            }
        }
        feed
    }

    /// The index of the fire nearest `focus` on the ground plane, if there is one.
    pub fn nearest_fire(&self, focus: V3) -> Option<usize> {
        let d2 = |p: V3| (p[0] - focus[0]).powi(2) + (p[2] - focus[2]).powi(2);
        self.fires
            .iter()
            .enumerate()
            .min_by(|a, b| d2(a.1.pos).total_cmp(&d2(b.1.pos)))
            .map(|(i, _)| i)
    }

    /// The accent lights: every fire but the shadowed one, nearest `focus` first, at most
    /// [`MAX_ACCENTS`]. The rest are dropped.
    pub fn accents(&self, shadowed: Option<usize>, focus: V3) -> Vec<PointLight> {
        let d2 = |p: V3| (p[0] - focus[0]).powi(2) + (p[2] - focus[2]).powi(2);
        // the nearest MAX_ACCENTS by insertion into a fixed array: no storage that grows with
        // the number of fires
        let mut best: [(f32, usize); MAX_ACCENTS] = [(f32::MAX, usize::MAX); MAX_ACCENTS];
        for (i, f) in self.fires.iter().enumerate() {
            if Some(i) == shadowed {
                continue;
            }
            let d = d2(f.pos);
            let mut at = MAX_ACCENTS;
            while at > 0 && (best[at - 1].1 == usize::MAX || d < best[at - 1].0) {
                at -= 1;
            }
            if at < MAX_ACCENTS {
                best.copy_within(at..MAX_ACCENTS - 1, at + 1);
                best[at] = (d, i);
            }
        }
        best.iter()
            .filter(|(_, i)| *i != usize::MAX)
            .filter_map(|(_, i)| self.fires.get(*i).copied())
            .collect()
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
    fn the_torch_follows_the_rule_level_and_the_party() {
        let g = game(SCAFFOLD_LEVEL, "");
        let feed = LightFeed::from_game(&g, 0.0);
        let torch = feed.torch.expect("a torch at the start");
        let (party, _) = g.party();
        assert_eq!(torch.pos, tile_centre(party.x, party.y, TORCH_HEIGHT));
        assert_eq!(torch.radius, f32::from(g.profile().light) + 0.5);
        // the light moves with the party
        let g2 = game(SCAFFOLD_LEVEL, "w");
        let t2 = LightFeed::from_game(&g2, 0.0).torch.expect("torch");
        assert_ne!(torch.pos, t2.pos);
    }

    #[test]
    fn a_dead_torch_gives_no_torch_light() {
        // a long wait burns the torch out; the sim keeps only the static light then
        let mut g = game(SCAFFOLD_LEVEL, "");
        for _ in 0..400 {
            g.apply(rimedelve_game::Command::Wait);
        }
        assert_eq!(g.torch(), 0);
        assert!(LightFeed::from_game(&g, 0.0).torch.is_none());
    }

    #[test]
    fn fires_come_from_the_heat_sources_when_there_is_no_record() {
        let g = game(PROVING_LEVEL, "");
        let feed = LightFeed::from_game(&g, 0.0);
        assert!(!feed.fires.is_empty());
        assert!(feed.fires.len() <= g.level().sources.len());
    }

    #[test]
    fn a_fire_on_another_floor_is_no_light_even_when_its_tile_is_seen() {
        use rimedelve_game::fixtures::{TWOFLOOR, ruin_of};
        let floors = [TWOFLOOR[0], "#######\n#.*...#\n#..<..#\n#.....#\n#######\n"];
        let g = Game::new(ruin_of(&floors).expect("parses")).expect("game");
        let (party, _) = g.party();
        let (src, _) = g.level().sources.first().copied().expect("a heat source");
        assert_ne!(src.z, party.z, "the fire is on the other floor");
        assert!(
            g.seen(src),
            "a brazier lights its tile, so it is seen from step 0"
        );
        let feed = LightFeed::from_game(&g, 0.0);
        assert!(feed.fires.is_empty(), "{:?}", feed.fires);
    }

    #[test]
    fn the_fires_of_the_floor_are_the_seen_ones_on_it() {
        let g = game(PROVING_LEVEL, "");
        let feed = LightFeed::from_game(&g, 0.0);
        let seen = g
            .level()
            .sources
            .iter()
            .filter(|(p, _)| g.seen(*p) && p.z == g.party().0.z)
            .count();
        // a brazier lights its own tile, so a source is seen from step 0 and every one counts;
        // the next test has a fire nobody has seen
        assert_eq!(feed.fires.len(), seen);
        assert!(seen > 0);
    }

    #[test]
    fn the_flicker_is_deterministic_and_small() {
        for i in 0..200 {
            let t = i as f32 * 0.05;
            let f = flicker(t, 1);
            assert_eq!(f, flicker(t, 1));
            assert!((0.9..=1.1).contains(&f), "{f}");
        }
        assert_ne!(flicker(1.0, 1), flicker(1.0, 2));
    }

    #[test]
    fn the_nearest_fire_and_the_accents_split_the_list() {
        let feed = LightFeed {
            fires: (0..9)
                .map(|i| PointLight {
                    pos: [i as f32 * 3.0, 1.0, 0.0],
                    colour: [1.0; 3],
                    radius: 4.0,
                })
                .collect(),
            ..LightFeed::default()
        };
        let focus = [7.0, 0.0, 0.0];
        let near = feed.nearest_fire(focus);
        assert_eq!(near, Some(2));
        let acc = feed.accents(near, focus);
        assert_eq!(acc.len(), MAX_ACCENTS);
        assert!(acc.iter().all(|a| a.pos != feed.fires[2].pos));
        assert_eq!(LightFeed::default().nearest_fire(focus), None);
    }
}
