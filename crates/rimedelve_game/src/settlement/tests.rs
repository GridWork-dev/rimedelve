//! Tests of the settlement on three maps: `authored` (the embedded `settlement.txt`, 65 x 41, for
//! the map itself and how far its ring reaches), `small` (33 x 21, for the ring's behaviour) and
//! `mini` (24 x 14, for the fuel and the events). The authored map is slow to simulate, so only
//! the tests that need it run there.

use super::*;
use crate::testkit::rules_with;
use rimedelve_proto::Upgrade;
use rimedelve_world::{SurfaceLimits, parse_surface};

fn at(x: u16, y: u16) -> Pos {
    Pos { x, y, z: 0 }
}

/// A map `w` x `h`: a wall round it, a ring of cold vents one tile inside and ground within that,
/// with the `special` characters laid over it.
fn grid(w: usize, h: usize, special: &[(usize, usize, char)]) -> String {
    let mut out = String::new();
    for y in 0..h {
        for x in 0..w {
            let mut c = if y == 0 || y == h - 1 || x == 0 || x == w - 1 {
                '#'
            } else if y == 1 || y == h - 2 || x == 1 || x == w - 2 {
                'V'
            } else {
                '.'
            };
            if let Some(&(_, _, ch)) = special.iter().find(|&&(sx, sy, _)| sx == x && sy == y) {
                c = ch;
            }
            out.push(c);
        }
        out.push('\n');
    }
    out
}

/// 24 x 14: the furnace at (12, 6), vents 5 tiles away at the nearest.
fn mini_text() -> String {
    grid(
        24,
        14,
        &[
            (12, 6, 'O'),
            (10, 6, 'S'),
            (14, 6, 'S'),
            (12, 4, 'T'),
            (12, 8, 'N'),
            (8, 6, 'W'),
            (16, 6, 'W'),
            (12, 3, 'W'),
            (18, 9, '>'),
            (3, 3, ','),
            (4, 3, ','),
        ],
    )
}

/// 33 x 21: the furnace at (16, 10), vents 9 tiles away at the nearest.
fn small_text() -> String {
    grid(
        33,
        21,
        &[
            (16, 10, 'O'),
            (13, 10, 'S'),
            (19, 10, 'S'),
            (16, 7, 'T'),
            (16, 13, 'N'),
            (10, 10, 'W'),
            (22, 10, 'W'),
            (16, 4, 'W'),
            (26, 15, '>'),
            (5, 5, ','),
        ],
    )
}

/// Rules, a map and a settlement on it.
struct Fx {
    rules: Rules,
    surface: Surface,
    set: Settlement,
}

impl Fx {
    fn on(rules: Rules, map: &str) -> Fx {
        let limits: SurfaceLimits = rules.settlement.surface_limits();
        let surface = parse_surface(map, None, &limits).expect("the map parses");
        let set = Settlement::new(&rules, &surface).expect("a settlement");
        Fx {
            rules,
            surface,
            set,
        }
    }

    /// The standard rules on the embedded settlement map and its ids.
    fn authored() -> Fx {
        let rules = Rules::standard().expect("standard rules");
        let surface = Surface::standard(&rules.settlement.surface_limits()).expect("authored map");
        let set = Settlement::new(&rules, &surface).expect("a settlement");
        Fx {
            rules,
            surface,
            set,
        }
    }

    fn mini() -> Fx {
        Fx::on(rules_with("vent_gap = 18", "vent_gap = 5"), &mini_text())
    }

    fn small() -> Fx {
        Fx::on(rules_with("vent_gap = 18", "vent_gap = 9"), &small_text())
    }

    /// One tick, with its events.
    fn tick(&mut self) -> Vec<SurfaceEvent> {
        let mut events = Vec::new();
        self.set
            .advance(&self.rules, &self.surface, &mut events)
            .expect("a tick");
        events
    }

    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.tick();
        }
    }

    fn apply(&mut self, cmd: SurfaceCommand) -> Vec<SurfaceEvent> {
        self.set
            .apply(&self.rules, &self.surface, cmd)
            .expect("a command")
    }

    fn fuel(&self) -> u32 {
        self.set.fuel_milli
    }

    fn site(&self, x: u16, y: u16) -> &SiteState {
        self.set
            .sites
            .iter()
            .find(|s| s.x == x && s.y == y)
            .expect("a site there")
    }

    fn ring_at(&self, x: u16, y: u16) -> bool {
        self.set.index(at(x, y)).is_some_and(|i| self.set.ring[i])
    }

    fn set_temp(&mut self, x: u16, y: u16, t: Temp) {
        let i = self.set.index(at(x, y)).expect("a cell");
        self.set.temps[i] = t;
    }
}

/// The standard rules with each `(from, to)` replaced once, in order.
fn rules_edit(edits: &[(&str, &str)]) -> Rules {
    let mut text = crate::rules::STANDARD_RULES.to_string();
    for (from, to) in edits {
        assert!(text.contains(from), "no `{from}` in the rules");
        text = text.replacen(from, to, 1);
    }
    Rules::parse(&text).expect("edited rules parse")
}

/// The standard rules with the burn so small that fuel stays where a test
/// puts it, and `sim` sim ticks to a surface tick.
fn steady(sim: u8) -> Rules {
    let text = crate::rules::STANDARD_RULES
        .replacen("burn_per_hour = 2500", "burn_per_hour = 100", 1)
        .replacen("vent_gap = 18", "vent_gap = 5", 1)
        .replacen(
            "sim_ticks_per_tick = 16",
            &format!("sim_ticks_per_tick = {sim}"),
            1,
        );
    Rules::parse(&text).expect("steady rules parse")
}

// ---- The map, the ring and the sites -----------------------------------------------

#[test]
fn the_authored_map_parses_with_the_standard_rules() {
    let rules = Rules::standard().expect("standard rules");
    let limits = rules.settlement.surface_limits();
    // The rimedelve_world tests hard-code these two numbers: pin that they are the rules'.
    assert_eq!(limits.sites, [3, 2, 1, 1]);
    assert_eq!(limits.vent_gap, 18);
    let surface = Surface::standard(&limits).expect("the authored map parses");
    assert!(Settlement::new(&rules, &surface).is_ok());
}

#[test]
fn the_map_keeps_the_vents_away_from_the_furnace() {
    let fx = Fx::authored();
    let gap = fx.rules.settlement.surface.vent_gap;
    assert!(!fx.surface.vents.is_empty());
    for v in &fx.surface.vents {
        let d =
            v.x.abs_diff(fx.surface.furnace.x)
                .max(v.y.abs_diff(fx.surface.furnace.y));
        assert!(
            d >= gap,
            "the vent at ({}, {}) is {d} from the furnace",
            v.x,
            v.y
        );
    }
    // The parser makes this check: with a gap of 20 a vent 19 tiles away is refused.
    let text = grid(65, 41, &[(32, 20, 'O'), (44, 28, '>')]);
    let limits = SurfaceLimits {
        sites: [0, 0, 0, 0],
        vent_gap: 20,
    };
    assert!(matches!(
        parse_surface(&text, None, &limits),
        Err(rimedelve_world::SurfaceError::VentTooClose { .. })
    ));
}

#[test]
fn a_new_settlement_starts_cold_with_the_furnace_burning() {
    let fx = Fx::authored();
    let s = &fx.set;
    assert_eq!(s.tick, 0);
    assert_eq!(s.fuel_milli, 200_000);
    assert_eq!(s.sites.len(), 7);
    // Every cell is at the ambient but the furnace tile, which holds the full heat.
    let furnace = s.index(s.furnace).expect("furnace cell");
    for (i, &t) in s.temps.iter().enumerate() {
        let want = if i == furnace { 640 } else { AMBIENT };
        assert_eq!(t, want, "cell {i}");
    }
    // The ring is the furnace tile alone, and no site is warm yet.
    assert_eq!(s.ring_cells(), [s.furnace]);
    assert_eq!(s.ring_radius(), 0);
    assert!(s.sites.iter().all(|site| !site.warm));
    // Seven villagers, seven sites: all staffed.
    assert!(s.sites.iter().all(|site| site.staffed));
    // The sites are sorted by id.
    assert!(s.sites.windows(2).all(|w| w[0].id < w[1].id));
}

#[test]
fn a_map_that_disagrees_with_the_rules_is_refused() {
    let rules = Rules::standard().expect("standard rules");
    let limits = SurfaceLimits {
        sites: [2, 2, 1, 2],
        vent_gap: 18,
    };
    let text = grid(
        65,
        41,
        &[
            (32, 20, 'O'),
            (30, 20, 'W'),
            (31, 21, 'W'),
            (34, 20, 'S'),
            (35, 21, 'S'),
            (32, 17, 'T'),
            (32, 23, 'N'),
            (33, 23, 'N'),
            (44, 28, '>'),
        ],
    );
    let surface = parse_surface(&text, None, &limits).expect("a map with 2 2 1 2");
    assert_eq!(
        Settlement::new(&rules, &surface),
        Err(SettlementError::SiteCount {
            job: Job::Woodcutter,
            found: 2,
            wanted: 3
        })
    );
    // A ring threshold at or below the ambient would make the walls warm.
    let low = rules_with("ring_off = -176", "ring_off = -320");
    let fx = Fx::mini();
    assert_eq!(
        Settlement::new(&low, &fx.surface),
        Err(SettlementError::RingBelowAmbient)
    );
}

/// A settlement used on other rules or another map is refused, and nothing changes.
#[test]
fn a_wrong_pairing_is_an_error_and_changes_nothing() {
    let mut fx = Fx::mini();
    fx.run(2);
    let before = fx.set.clone();
    let other_rules = rules_with("vent_gap = 18", "vent_gap = 4");
    let mut events = Vec::new();
    assert_eq!(
        fx.set.advance(&other_rules, &fx.surface, &mut events),
        Err(SettlementError::WrongContent)
    );
    let small = Fx::small();
    assert_eq!(
        fx.set.advance(&fx.rules, &small.surface, &mut events),
        Err(SettlementError::WrongContent)
    );
    assert!(events.is_empty());
    assert_eq!(fx.set, before);
}

/// The mini map with one character replaced.
fn mini_variant(x: usize, y: usize, ch: char) -> String {
    let text = mini_text();
    let w = 24 + 1; // a line and its newline
    let mut bytes = text.into_bytes();
    bytes[x + w * y] = u8::try_from(ch).expect("an ascii character");
    String::from_utf8(bytes).expect("ascii")
}

/// Every command validates its content before it changes anything: a map that differs
/// only in a vent, or in two sites that traded jobs, or other rules, is `WrongContent`
/// for `Tick`, `FastForward`, `SetOrder` and `BuyUpgrade` alike, and the state is kept.
#[test]
fn a_map_that_differs_in_one_vent_or_one_job_is_refused_by_every_command() {
    let mut fx = Fx::mini();
    fx.run(3);
    let before = fx.set.clone();
    let limits = fx.rules.settlement.surface_limits();
    // One vent moved a tile south, out of the top row of vents (7 tiles from the furnace before and
    // after): the same counts, the same sites, a different map.
    let moved_vent = mini_variant(5, 1, '.');
    let moved_vent = {
        let mut bytes = moved_vent.into_bytes();
        bytes[5 + 25 * 2] = b'V';
        String::from_utf8(bytes).expect("ascii")
    };
    // Two sites traded jobs in place: (10, 6) was a stoker, (8, 6) a woodcutter.
    let swapped = {
        let mut bytes = mini_variant(10, 6, 'W').into_bytes();
        bytes[8 + 25 * 6] = b'S';
        String::from_utf8(bytes).expect("ascii")
    };
    let other_rules = rules_with("vent_gap = 18", "vent_gap = 4");
    let order = fx.set.order;
    let commands = [
        SurfaceCommand::Tick,
        SurfaceCommand::FastForward { ticks: 5 },
        SurfaceCommand::SetOrder { order },
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    ];
    for (name, text) in [("a moved vent", &moved_vent), ("a swapped job", &swapped)] {
        let surface = parse_surface(text, None, &limits).expect("the variant parses");
        assert_ne!(surface.hash(), fx.surface.hash(), "{name}");
        for cmd in commands {
            assert_eq!(
                fx.set.apply(&fx.rules, &surface, cmd),
                Err(SettlementError::WrongContent),
                "{name}: {cmd:?}"
            );
            assert_eq!(fx.set, before, "{name}: {cmd:?} changed the state");
        }
        assert_eq!(
            fx.set.set_order(&fx.rules, &surface, order),
            Err(SettlementError::WrongContent)
        );
        assert!(fx.set.sim(&fx.rules, &surface).is_err());
    }
    for cmd in commands {
        assert_eq!(
            fx.set.apply(&other_rules, &fx.surface, cmd),
            Err(SettlementError::WrongContent),
            "other rules: {cmd:?}"
        );
        assert_eq!(fx.set, before, "other rules: {cmd:?} changed the state");
    }
    // The right pairing still works.
    assert!(
        fx.set
            .apply(&fx.rules, &fx.surface, SurfaceCommand::Tick)
            .is_ok()
    );
}

#[test]
fn a_tick_counter_at_the_end_of_its_range_is_refused_before_anything_changes() {
    let mut fx = Fx::mini();
    fx.run(2);
    fx.set.tick = u64::MAX;
    let before = fx.set.clone();
    let mut events = Vec::new();
    assert_eq!(
        fx.set.advance(&fx.rules, &fx.surface, &mut events),
        Err(SettlementError::TickOverflow)
    );
    assert!(events.is_empty());
    assert_eq!(
        fx.set, before,
        "the temperatures and the fuel are untouched"
    );
    assert_eq!(
        fx.set.apply(&fx.rules, &fx.surface, SurfaceCommand::Tick),
        Err(SettlementError::TickOverflow)
    );
    assert_eq!(fx.set, before);
    // One tick short of the end is the last one that runs.
    fx.set.tick = u64::MAX - 1;
    assert!(fx.tick().contains(&SurfaceEvent::Ticked { tick: u64::MAX }));
}

#[test]
fn a_fast_forward_that_would_pass_the_end_of_the_tick_range_changes_nothing() {
    // Three ticks fit, five do not: the run is refused whole, before its first tick, not
    // run for three and then refused.
    let mut fx = mini_fast();
    fx.set.tick = u64::MAX - 3;
    let before = fx.set.clone();
    let mut events = Vec::new();
    assert_eq!(
        fx.set.run_ticks(&fx.rules, &fx.surface, 5, &mut events),
        Err(SettlementError::TickOverflow)
    );
    assert!(events.is_empty());
    assert_eq!(fx.set, before);
    assert_eq!(
        fx.set.apply(
            &fx.rules,
            &fx.surface,
            SurfaceCommand::FastForward { ticks: 5 }
        ),
        Err(SettlementError::TickOverflow)
    );
    assert_eq!(fx.set, before);
    // Even a huge ask: the command caps it first, then the same check applies.
    assert_eq!(
        fx.set.apply(
            &fx.rules,
            &fx.surface,
            SurfaceCommand::FastForward { ticks: u32::MAX }
        ),
        Err(SettlementError::TickOverflow)
    );
    assert_eq!(fx.set, before);
    // Exactly the three that fit run, and the tick counter ends on the last value.
    let events = fx.apply(SurfaceCommand::FastForward { ticks: 3 });
    assert_eq!(fx.set.tick, u64::MAX);
    assert_eq!(events.iter().filter(|e| is_ticked(e)).count(), 3);
}

#[test]
fn the_ring_is_bounded_with_vents() {
    // 10 000 sim ticks at full fuel: the radius is within 1 of the radius at 6 000.
    let mut fx = Fx::on(steady(32), &small_text());
    fx.run(6000 / 32);
    let at_6000 = fx.set.ring_radius();
    fx.run((10_000 - 6000) / 32);
    let at_10000 = fx.set.ring_radius();
    assert!(
        at_10000.abs_diff(at_6000) <= 1,
        "r{at_6000} at 6000 and r{at_10000} at 10000"
    );
    // This is why the vents exist. With the vents turned to ground nothing takes the heat away: the
    // ring keeps growing with time and passes the size at which the vented ring stopped.
    let mut open = Fx::on(steady(32), &small_text().replace('V', "."));
    open.run(320 / 32);
    let early = open.set.ring_radius();
    open.run((1280 - 320) / 32);
    let later = open.set.ring_radius();
    open.run((6000 - 1280) / 32);
    let late = open.set.ring_radius();
    println!("vented r{at_6000} r{at_10000}; open r{early} (320) r{later} (1280) r{late} (6000)");
    assert!(
        later > early + 1,
        "without vents the ring grew from r{early} (320) to r{later} (1280)"
    );
    assert!(
        late > at_10000 + 1,
        "and it ends wider than the vented ring (r{at_10000})"
    );
}

#[test]
fn the_ember_ring_is_smaller() {
    let mut full = Fx::on(steady(32), &small_text());
    full.run(2000 / 32);
    let mut ember = Fx::on(steady(32), &small_text());
    ember.set.set_fuel_milli(&ember.rules, 0);
    ember.run(2000 / 32);
    assert!(
        ember.set.ring_radius() + 2 <= full.set.ring_radius(),
        "ember r{}, full r{}",
        ember.set.ring_radius(),
        full.set.ring_radius()
    );
    assert!(ember.set.ring_cells().len() < full.set.ring_cells().len());
}

/// Sets up one reading of the ring by hand, on the small map: no cell is in the ring yet, the
/// furnace burns, the cells `(x, 10)` of its row have the given temperatures, and all else is at
/// the ambient.
fn corridor(fx: &mut Fx, temps: &[(u16, Temp)]) {
    fx.set.temps.fill(AMBIENT);
    fx.set.ring.fill(false);
    fx.set_temp(16, 10, 640);
    for &(x, t) in temps {
        fx.set_temp(x, 10, t);
    }
}

#[test]
fn ring_cells_are_connected_to_the_furnace() {
    let mut fx = Fx::small();
    // A warm cell not joined to the furnace by warm cells is not in the ring,
    // however warm it is.
    corridor(&mut fx, &[(17, -100), (18, -100), (20, -100), (5, 0)]);
    fx.set.read_ring(&fx.rules);
    let ring = fx.set.ring_cells();
    assert_eq!(ring, [at(16, 10), at(17, 10), at(18, 10)]);
    // Walls are never in the ring: the map's edge stays out.
    assert!(!fx.ring_at(0, 10));
}

#[test]
fn a_site_wakes_only_through_the_connected_ring() {
    // The small map with its east woodcutter moved into a box of walls in the north-east. Its cell
    // is warm, and above the threshold for the whole run, but the ring never reaches it.
    let mut special = vec![
        (16, 10, 'O'),
        (13, 10, 'S'),
        (19, 10, 'S'),
        (16, 7, 'T'),
        (16, 13, 'N'),
        (10, 10, 'W'),
        (16, 4, 'W'),
        (28, 5, 'W'),
        (26, 15, '>'),
    ];
    for x in 27..=29 {
        for y in 4..=6 {
            if (x, y) != (28, 5) {
                special.push((x, y, '#'));
            }
        }
    }
    let mut fx = Fx::on(
        rules_with("vent_gap = 18", "vent_gap = 9"),
        &grid(33, 21, &special),
    );
    fx.set_temp(28, 5, 160);
    let boxed = fx.site(28, 5).id;
    let mut woke = Vec::new();
    for _ in 0..120 {
        let events = fx.tick();
        woke.extend(events.into_iter().filter_map(|e| match e {
            SurfaceEvent::SiteWoke { site } => Some(site),
            _ => None,
        }));
        assert!(fx.set.temps[fx.set.index(at(28, 5)).expect("cell")] > -160);
        assert!(!fx.site(28, 5).warm, "the boxed site woke");
        assert!(!fx.ring_at(28, 5));
    }
    assert!(!woke.contains(&boxed.0));
    // The others did wake as the ring reached them.
    assert!(fx.site(13, 10).warm && fx.site(19, 10).warm);
    assert!(woke.len() >= 3, "{woke:?}");
}

#[test]
fn edge_cells_are_the_ring_cells_with_a_cold_neighbour() {
    let mut fx = Fx::small();
    fx.run(40);
    let ring = fx.set.ring_cells();
    assert!(ring.len() > 10);
    let edge = fx.set.edge_cells(&fx.surface);
    // The definition, stated independently of the code: a ring cell with an
    // open four-neighbour that is not in the ring.
    let in_ring = |p: Pos| ring.contains(&p);
    let open = |p: Pos| fx.surface.index(p).is_some_and(|i| !fx.surface.solid[i]);
    let want: Vec<Pos> = ring
        .iter()
        .copied()
        .filter(|p| {
            [
                (p.x.wrapping_sub(1), p.y),
                (p.x + 1, p.y),
                (p.x, p.y.wrapping_sub(1)),
                (p.x, p.y + 1),
            ]
            .into_iter()
            .map(|(x, y)| at(x, y))
            .any(|n| open(n) && !in_ring(n))
        })
        .collect();
    assert_eq!(edge, want);
    assert!(!edge.is_empty() && edge.len() < ring.len());
    // The furnace, inside the ring, is not an edge.
    assert!(!edge.contains(&fx.set.furnace));
}

/// The stay-in band, read on crafted temperatures: `(20, 10)` is between `ring_off` and `ring_on`.
fn band_checks(rules: Rules) {
    let off = rules.settlement.surface.ring_off;
    let on = rules.settlement.surface.ring_on;
    let mut fx = Fx::on(rules, &small_text());
    let in_band = off + (on - off) / 2;
    let beyond: Temp = -100;
    // First time: a cell in the band does not join, and what lies beyond it is cut off.
    corridor(
        &mut fx,
        &[
            (17, -100),
            (18, -100),
            (19, -100),
            (20, in_band),
            (21, beyond),
        ],
    );
    fx.set.read_ring(&fx.rules);
    assert_eq!(
        fx.ring_at(20, 10),
        in_band > on,
        "a new cell joins only above ring_on"
    );
    // A cell that was in the ring stays while above ring_off ...
    corridor(
        &mut fx,
        &[
            (17, -100),
            (18, -100),
            (19, -100),
            (20, in_band),
            (21, beyond),
        ],
    );
    let i = fx.set.index(at(20, 10)).expect("cell");
    fx.set.ring[i] = true;
    fx.set.read_ring(&fx.rules);
    assert_eq!(
        fx.ring_at(20, 10),
        in_band > off,
        "a ring cell stays above ring_off"
    );
    // ... and when it stays the cell behind it joins through it.
    assert_eq!(fx.ring_at(21, 10), in_band > off);
    // At ring_off or below it leaves.
    corridor(
        &mut fx,
        &[(17, -100), (18, -100), (19, -100), (20, off), (21, beyond)],
    );
    let i = fx.set.index(at(20, 10)).expect("cell");
    fx.set.ring[i] = true;
    fx.set.read_ring(&fx.rules);
    assert!(!fx.ring_at(20, 10) && !fx.ring_at(21, 10));
}

#[test]
fn the_one_degree_band_is_set_by_ring_off_alone() {
    // Wake above -10 C (-160), sleep only at -11 C (-176) or below.
    band_checks(rules_edit(&[("vent_gap = 18", "vent_gap = 9")]));
    // With `ring_off` equal to `ring_on` there is no band, and the same checks pass.
    band_checks(rules_edit(&[
        ("vent_gap = 18", "vent_gap = 9"),
        ("ring_off = -176", "ring_off = -160"),
    ]));
}

#[test]
fn a_site_leaves_when_the_ring_leaves_it() {
    // Settle at full fuel, put the furnace out and watch every tick: a site is
    // warm exactly while its tile is in the ring, and a ring cell is above
    // ring_off, so no site stays working once the ring has left it.
    let rules = steady(32);
    let mut fx = Fx::on(rules, &small_text());
    fx.run(3000 / 32);
    assert!(
        fx.site(22, 10).warm,
        "the far woodcutter is warm at full fuel"
    );
    fx.set.set_fuel_milli(&fx.rules, 0);
    let off = fx.rules.settlement.surface.ring_off;
    let mut slept = false;
    for _ in 0..(3000 / 32) {
        let events = fx.tick();
        slept |= events
            .iter()
            .any(|e| matches!(e, SurfaceEvent::SiteDormant { .. }));
        for site in &fx.set.sites {
            let i = fx.set.index(at(site.x, site.y)).expect("cell");
            assert_eq!(
                site.warm, fx.set.ring[i],
                "a site is warm exactly when in the ring"
            );
            if site.warm {
                assert!(fx.set.temps[i] > off, "a warm site is above ring_off");
            }
            if fx.set.temps[i] <= off {
                assert!(!site.warm);
            }
        }
    }
    assert!(slept, "a site went dormant as the ring shrank");
    assert!(!fx.site(22, 10).warm);
}

#[test]
fn furnace_source_is_set_each_tick_from_the_fuel() {
    let mut fx = Fx::mini();
    let furnace = fx.set.index(fx.set.furnace).expect("cell");
    fx.tick();
    assert_eq!(
        fx.set.temps[furnace], 640,
        "fuel above zero holds furnace_full"
    );
    fx.set.set_fuel_milli(&fx.rules, 0);
    assert_eq!(fx.set.temps[furnace], 0, "the tile takes the ember at once");
    fx.tick();
    assert_eq!(fx.set.temps[furnace], 0, "at zero it holds the ember");
    // New fuel lights it again at once, before any tick.
    fx.set.set_fuel_milli(&fx.rules, 10_000);
    assert_eq!(fx.set.temps[furnace], 640);
    fx.tick();
    assert_eq!(fx.set.temps[furnace], 640);
    // The tile changes in the tick the fuel does: the 100 left are less than one tick burns.
    fx.set.set_fuel_milli(&fx.rules, 100);
    fx.tick();
    assert_eq!(fx.fuel(), 0);
    assert_eq!(fx.set.temps[furnace], 0);
}

#[test]
fn the_furnace_light_follows_the_fuel_state() {
    let mut fx = Fx::mini();
    let lit = |fx: &Fx| fx.set.sim(&fx.rules, &fx.surface).expect("a sim");
    let sim = lit(&fx);
    let f = fx.set.furnace;
    // Full light while fuel is left; one less a tile outwards.
    assert_eq!(sim.light(f), fx.rules.light.furnace);
    assert_eq!(sim.light(at(f.x + 1, f.y)), fx.rules.light.furnace - 1);
    fx.set.set_fuel_milli(&fx.rules, 0);
    let sim = lit(&fx);
    assert_eq!(sim.light(f), fx.rules.light.ember);
    // Far from the ember (light 2) and from the sky the light is 0.
    assert_eq!(sim.light(at(21, 12)), 0);
    assert!(sim.light(at(f.x + 1, f.y)) > 0);
}

#[test]
fn sky_tiles_light_the_surface() {
    let fx = Fx::mini();
    let sim = fx.set.sim(&fx.rules, &fx.surface).expect("a sim");
    let sky = fx.rules.light.sky;
    assert!(sky > 0);
    for p in &fx.surface.sky {
        assert!(sim.light(*p) >= sky, "{p:?}");
    }
    // The sky does not need the furnace: with the furnace out it still lights.
    let mut dark = Fx::mini();
    dark.set.set_fuel_milli(&dark.rules, 0);
    let sim = dark.set.sim(&dark.rules, &dark.surface).expect("a sim");
    assert_eq!(sim.light(at(3, 3)), sky);
    // With the sky switched off the same tile is dark: the furnace's light does not reach it.
    let off = Fx::on(
        rules_edit(&[("vent_gap = 18", "vent_gap = 5"), ("sky = 2", "sky = 0")]),
        &mini_text(),
    );
    let sim = off.set.sim(&off.rules, &off.surface).expect("a sim");
    assert_eq!(sim.light(at(3, 3)), 0);
}

#[test]
fn the_ring_is_wider_than_the_melted_core() {
    let mut fx = Fx::on(steady(32), &small_text());
    fx.run(3000 / 32);
    let ring = fx.set.ring_cells();
    let melted = fx.set.melted_cells();
    // The ring starts at -10 C, so it includes cells below freezing: the melted core (above 0) is
    // a strict subset, and it holds the furnace.
    assert!(!melted.is_empty());
    assert!(melted.len() < ring.len());
    assert!(melted.iter().all(|p| ring.contains(p)));
    for p in &melted {
        assert!(fx.set.temps[fx.set.index(*p).expect("cell")] > 0);
    }
    assert!(melted.contains(&fx.set.furnace));
    // At the ember (0 C source) there is no melted core at all.
    let mut ember = Fx::on(steady(32), &small_text());
    ember.set.set_fuel_milli(&ember.rules, 0);
    ember.run(3000 / 32);
    assert!(ember.set.melted_cells().is_empty());
    assert!(!ember.set.ring_cells().is_empty());
}

#[test]
fn settlement_is_plain_data() {
    fn plain<T: Clone + std::fmt::Debug + PartialEq + Eq + Send + Sync + 'static>() {}
    plain::<Settlement>();
    plain::<SiteState>();
    let mut fx = Fx::mini();
    fx.run(5);
    let copy = fx.set.clone();
    assert_eq!(copy, fx.set);
    assert_eq!(copy.hash(), fx.set.hash());
    // Built again from the public fields alone, it is the same settlement.
    let rebuilt = Settlement {
        rules_hash: fx.set.rules_hash,
        map_hash: fx.set.map_hash,
        dims: fx.set.dims,
        furnace: fx.set.furnace,
        tick: fx.set.tick,
        fuel_milli: fx.set.fuel_milli,
        order: fx.set.order,
        temps: fx.set.temps.clone(),
        ring: fx.set.ring.clone(),
        sites: fx.set.sites.clone(),
        relics: fx.set.relics,
        lantern: fx.set.lantern,
        unlocks: fx.set.unlocks,
        attempt: fx.set.attempt,
    };
    assert_eq!(rebuilt.hash(), fx.set.hash());
}

#[test]
fn a_copied_settlement_continues_identically() {
    let mut a = Fx::mini();
    a.run(20);
    let mut b = Fx {
        rules: a.rules.clone(),
        surface: a.surface.clone(),
        set: a.set.clone(),
    };
    a.run(500);
    b.run(500);
    assert_eq!(a.set.hash(), b.set.hash());
    assert_eq!(a.set, b.set);
}

#[test]
fn the_state_hash_covers_every_stored_field() {
    let mut fx = Fx::mini();
    fx.run(6);
    let base = fx.set.clone();
    let h0 = base.hash();
    type Change = Box<dyn Fn(&mut Settlement)>;
    let changes: Vec<(&str, Change)> = vec![
        ("rules_hash", Box::new(|s| s.rules_hash ^= 1)),
        ("map_hash", Box::new(|s| s.map_hash ^= 1)),
        ("dims", Box::new(|s| s.dims.w += 1)),
        ("furnace", Box::new(|s| s.furnace.x += 1)),
        ("tick", Box::new(|s| s.tick += 1)),
        ("fuel", Box::new(|s| s.fuel_milli += 1)),
        ("order", Box::new(|s| s.order.swap(0, 1))),
        ("a temperature", Box::new(|s| s.temps[7] += 1)),
        (
            "the last temperature",
            Box::new(|s| {
                let n = s.temps.len();
                s.temps[n - 1] += 1;
            }),
        ),
        ("the ring", Box::new(|s| s.ring[7] = !s.ring[7])),
        ("the relic stock", Box::new(|s| s.relics += 1)),
        ("the lantern", Box::new(|s| s.lantern = !s.lantern)),
        ("the unlocks", Box::new(|s| s.unlocks ^= 1)),
        ("the attempt", Box::new(|s| s.attempt += 1)),
        ("a site id", Box::new(|s| s.sites[3].id = SiteId(99))),
        ("a site job", Box::new(|s| s.sites[3].job = Job::Tender)),
        ("a site x", Box::new(|s| s.sites[3].x += 1)),
        ("a site y", Box::new(|s| s.sites[3].y += 1)),
        (
            "a warm flag",
            Box::new(|s| s.sites[3].warm = !s.sites[3].warm),
        ),
        (
            "a staffed flag",
            Box::new(|s| s.sites[3].staffed = !s.sites[3].staffed),
        ),
        (
            "fewer sites",
            Box::new(|s| {
                s.sites.pop();
            }),
        ),
        (
            "fewer temps",
            Box::new(|s| {
                s.temps.pop();
            }),
        ),
    ];
    let mut seen = vec![h0];
    for (name, change) in &changes {
        let mut s = base.clone();
        change(&mut s);
        let h = s.hash();
        assert!(
            !seen.contains(&h),
            "changing {name} left the hash where it was"
        );
        seen.push(h);
    }
}

#[test]
fn the_staffing_follows_the_order() {
    let mut fx = Fx::mini();
    let staffed = |fx: &Fx| -> Vec<Job> {
        fx.set
            .sites
            .iter()
            .filter(|s| s.staffed)
            .map(|s| s.job)
            .collect()
    };
    fx.set.staff(0);
    assert!(staffed(&fx).is_empty());
    // One worker takes slot 1, a stoker; four take the stoker and three woodcutters.
    fx.set.staff(1);
    assert_eq!(staffed(&fx), [Job::Stoker]);
    fx.set.staff(4);
    let mut jobs = staffed(&fx);
    jobs.sort();
    assert_eq!(
        jobs,
        [
            Job::Woodcutter,
            Job::Woodcutter,
            Job::Woodcutter,
            Job::Stoker
        ]
    );
    // More workers than sites fill the sites and no more.
    fx.set.staff(50);
    assert_eq!(staffed(&fx).len(), 7);
    // A valid new order is taken and keeps the head count; a wrong one is refused.
    fx.set.staff(2);
    let mut order = fx.set.order;
    order.swap(0, 6);
    assert_eq!(fx.set.set_order(&fx.rules, &fx.surface, order), Ok(true));
    assert_eq!(fx.set.staffed_count(), 2);
    let mut wrong = fx.set.order;
    wrong[0] = Job::Tender;
    assert_eq!(fx.set.set_order(&fx.rules, &fx.surface, wrong), Ok(false));
    assert_eq!(fx.set.order, order);
}

#[test]
fn working_needs_a_warm_and_staffed_site() {
    let mut fx = Fx::mini();
    assert_eq!(fx.set.working(Job::Woodcutter), 0, "all cold at the start");
    fx.run(30);
    assert_eq!(fx.set.working(Job::Woodcutter), 3);
    assert_eq!(fx.set.working(Job::Stoker), 2);
    fx.set.staff(0);
    assert_eq!(fx.set.working(Job::Woodcutter), 0, "warm but unstaffed");
    // Staffed again, and cold again: a site that is not warm does not work.
    fx.set.staff(7);
    for s in &mut fx.set.sites {
        s.warm = false;
    }
    assert_eq!(fx.set.working(Job::Woodcutter), 0, "staffed but cold");
}

// ---- The stay-in band, the ring front and the connection ---------------------------

/// Every site flip in `events` is the ring arriving at, or leaving, that site: a wake
/// only where the tile is now in the ring and above `ring_on` (a cell joins the ring
/// above `ring_on` and nothing else wakes a site), a sleep only where it is out.
fn assert_flips_follow_the_ring(fx: &Fx, events: &[SurfaceEvent]) {
    let on = fx.rules.settlement.surface.ring_on;
    let find = |id: u16| {
        fx.set
            .sites
            .iter()
            .find(|s| s.id.0 == id)
            .expect("a site with that id")
    };
    for e in events {
        match *e {
            SurfaceEvent::SiteWoke { site } => {
                let s = find(site);
                let i = fx.set.index(at(s.x, s.y)).expect("cell");
                assert!(
                    s.warm && fx.set.ring[i],
                    "site {site} woke outside the ring"
                );
                assert!(
                    fx.set.temps[i] > on,
                    "site {site} woke at {} (ring_on {on})",
                    fx.set.temps[i]
                );
            }
            SurfaceEvent::SiteDormant { site } => {
                let s = find(site);
                let i = fx.set.index(at(s.x, s.y)).expect("cell");
                assert!(
                    !s.warm && !fx.set.ring[i],
                    "site {site} slept inside the ring"
                );
            }
            _ => {}
        }
    }
}

/// A cold start, then 150 surface ticks each of growing at full fuel, shrinking with the
/// furnace out and regrowing with it lit again, on the small map at 4 sim ticks a tick
/// (where the ring front crosses a site over several ticks). Returns, per site and per
/// phase, how many times its flag flipped; every flip is checked against the ring.
fn flips_by_phase(ring_off: Temp) -> Vec<[u32; 3]> {
    let rules = rules_edit(&[
        ("vent_gap = 18", "vent_gap = 9"),
        ("burn_per_hour = 2500", "burn_per_hour = 100"),
        ("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 4"),
        ("ring_off = -176", &format!("ring_off = {ring_off}")),
    ]);
    let mut fx = Fx::on(rules, &small_text());
    let mut flips = vec![[0u32; 3]; fx.set.sites.len()];
    let cap = fx.rules.settlement.cap_milli();
    // The fuel each phase starts with: what a new settlement has, none, then a full store.
    for (phase, fuel) in [None, Some(0), Some(cap)].into_iter().enumerate() {
        if let Some(fuel) = fuel {
            fx.set.set_fuel_milli(&fx.rules, fuel);
        }
        for _ in 0..150 {
            let events = fx.tick();
            assert_flips_follow_the_ring(&fx, &events);
            for e in &events {
                if let SurfaceEvent::SiteWoke { site } | SurfaceEvent::SiteDormant { site } = e {
                    let at = fx
                        .set
                        .sites
                        .iter()
                        .position(|s| s.id.0 == *site)
                        .expect("a site");
                    if let Some(count) = flips.get_mut(at).and_then(|f| f.get_mut(phase)) {
                        *count += 1;
                    }
                }
            }
        }
    }
    flips
}

#[test]
fn the_band_removes_the_flicker_as_the_ring_front_passes() {
    // This is what the band is for: with it a site flips once a phase (wakes while the ring grows,
    // sleeps while it shrinks, wakes when it regrows); without it some site on the ring's front
    // flips more than once in a phase.
    let band = flips_by_phase(-176);
    let plain = flips_by_phase(-160);
    let most = |f: &[[u32; 3]]| f.iter().flatten().copied().max().unwrap_or(0);
    let total = |f: &[[u32; 3]]| f.iter().flatten().sum::<u32>();
    assert!(
        most(&band) <= 1,
        "with the band a site flipped twice in one phase: {band:?}"
    );
    assert!(
        most(&plain) >= 2,
        "without the band no site flickered, so the test proves nothing: {plain:?}"
    );
    assert!(
        total(&band) < total(&plain),
        "{} flips with the band, {} without",
        total(&band),
        total(&plain)
    );
    // With the band each site the ring reaches flips exactly once in each phase: wakes,
    // sleeps, wakes. Site 0, the north woodcutter, is never reached: the small map's
    // vents are 9 tiles away and squash the ring to under 6 tiles in that direction.
    assert_eq!(band[0], [0, 0, 0], "{band:?}");
    assert!(band.iter().skip(1).all(|f| *f == [1, 1, 1]), "{band:?}");
}

#[test]
fn refuelling_never_wakes_a_site_by_itself() {
    // With the furnace out the ember ring of the small map is too small to reach any site. Lighting
    // the furnace changes no flag at once; each site wakes later, when the ring reaches it.
    let mut fx = Fx::on(steady(32), &small_text());
    fx.set.set_fuel_milli(&fx.rules, 0);
    fx.run(3000 / 32);
    let sleeping: Vec<u16> = fx
        .set
        .sites
        .iter()
        .filter(|s| !s.warm)
        .map(|s| s.id.0)
        .collect();
    assert!(!sleeping.is_empty(), "some site sleeps at the ember");
    let (flags, ring) = (fx.set.sites.clone(), fx.set.ring.clone());
    let cap = fx.rules.settlement.cap_milli();
    fx.set.set_fuel_milli(&fx.rules, cap);
    assert_eq!(fx.set.sites, flags, "a refuel moved a site flag");
    assert_eq!(fx.set.ring, ring, "a refuel moved the ring");
    let mut woke = Vec::new();
    for _ in 0..(3000 / 32) {
        let events = fx.tick();
        assert_flips_follow_the_ring(&fx, &events);
        woke.extend(events.iter().filter_map(|e| match e {
            SurfaceEvent::SiteWoke { site } => Some(*site),
            _ => None,
        }));
    }
    // Each site woke at most once, only one that was asleep, and the ones that woke are
    // exactly the ones warm now (the north woodcutter is out of the squashed ring's reach).
    woke.sort_unstable();
    assert!(
        woke.windows(2).all(|w| w[0] < w[1]),
        "a site woke twice: {woke:?}"
    );
    assert!(woke.iter().all(|id| sleeping.contains(id)));
    let warm_now: Vec<u16> = fx
        .set
        .sites
        .iter()
        .filter(|s| s.warm)
        .map(|s| s.id.0)
        .collect();
    assert_eq!(woke, warm_now);
    assert!(woke.len() >= 5, "{woke:?}");
}

// ---- The authored map: how far the ring reaches and how fast it moves --------------
//
// At full fuel the ring settles at a radius of 15 tiles after about 6000 sim ticks. To stay short,
// none of these tests waits for that: after 2560 sim ticks the radius is 14.

/// Surface ticks for `sim` sim ticks at the standard 16 to a tick.
fn to_ticks(sim: u32) -> u32 {
    sim / 16
}

#[test]
fn at_full_every_site_is_warm_and_the_ring_clears_the_vents() {
    let mut fx = Fx::on_authored_steady();
    assert_eq!(fx.rules.settlement.surface.sim_ticks_per_tick, 16);
    fx.run(to_ticks(2560));
    assert!(
        fx.set.sites.iter().all(|s| s.warm),
        "at full every site is warm"
    );
    // The ring is almost as wide as it gets and keeps VENT_CLEARANCE tiles from every vent.
    assert!(fx.set.ring_radius() >= 13, "r{}", fx.set.ring_radius());
    for c in fx.set.ring_cells() {
        for v in &fx.surface.vents {
            let d = c.x.abs_diff(v.x).max(c.y.abs_diff(v.y));
            assert!(
                d >= VENT_CLEARANCE,
                "ring cell {c:?} is {d} from the vent {v:?}"
            );
        }
    }
    // The ring (above -10 C) is wider than the melted core (above 0 C).
    assert!(!fx.set.melted_cells().is_empty());
    assert!(fx.set.melted_cells().len() < fx.set.ring_cells().len());
}

#[test]
fn at_the_ember_every_woodcutter_is_dormant_and_the_rest_work() {
    // The furnace is out from the first tick: the ember ring grows from the ambient.
    let mut fx = Fx::on_authored_steady();
    fx.set.set_fuel_milli(&fx.rules, 0);
    fx.run(to_ticks(2560));
    for s in &fx.set.sites {
        assert_eq!(s.warm, s.job != Job::Woodcutter, "{s:?} at the ember");
    }
    // The stokers, the torchmaker and the tender still work; no woodcutter does.
    assert_eq!(fx.set.working(Job::Woodcutter), 0);
    assert_eq!(fx.set.working(Job::Stoker), 2);
    assert!(
        fx.set.ring_radius() <= EMBER_GROWN_RADIUS,
        "r{}",
        fx.set.ring_radius()
    );
    // The ember is at 0 C, so nothing is above it and there is no melted core.
    assert!(fx.set.melted_cells().is_empty());
}

// ---- The fuel clock and the surface commands ---------------------------------------

/// The mini map with one sim tick to a surface tick: the fuel arithmetic without
/// waiting for a ring.
fn mini_fast() -> Fx {
    Fx::on(
        rules_edit(&[
            ("vent_gap = 18", "vent_gap = 5"),
            ("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 1"),
        ]),
        &mini_text(),
    )
}

/// `mini_fast` with a burn so small that the fuel lasts for 4000 ticks.
fn mini_steady() -> Fx {
    Fx::on(
        rules_edit(&[
            ("vent_gap = 18", "vent_gap = 5"),
            ("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 1"),
            ("burn_per_hour = 2500", "burn_per_hour = 100"),
        ]),
        &mini_text(),
    )
}

/// Marks exactly the sites of `jobs` warm.
fn warm_only(fx: &mut Fx, jobs: &[Job]) {
    for s in &mut fx.set.sites {
        s.warm = jobs.contains(&s.job);
    }
}

fn is_ticked(e: &SurfaceEvent) -> bool {
    matches!(e, SurfaceEvent::Ticked { .. })
}

#[test]
fn a_tick_burns_the_furnace_rate() {
    let mut fx = mini_fast();
    let start = fx.fuel();
    assert_eq!(start, 200_000);
    // No site is warm on the first tick, so no stoker works: the plain rate,
    // 2.5 units an hour at 10 ticks an hour, in thousandths.
    let events = fx.tick();
    assert_eq!(start - fx.fuel(), 2500 / 10);
    assert_eq!(events[0], SurfaceEvent::Ticked { tick: 1 });
    assert_eq!(fx.set.tick, 1);
}

#[test]
fn stokers_cut_the_burn() {
    // Zero, one and two working stokers: 100, 92 and 84 percent of 250.
    for (workers, working) in [(0u16, 0u32), (1, 1), (7, 2)] {
        let mut fx = mini_fast();
        warm_only(&mut fx, &[Job::Stoker]);
        fx.set.staff(workers);
        assert_eq!(u32::from(fx.set.working(Job::Stoker)), working);
        let before = fx.fuel();
        fx.tick();
        let want = 250 * (100 - 8 * working) / 100;
        assert_eq!(before - fx.fuel(), want, "{working} stokers");
    }
}

#[test]
fn woodcutters_add_their_yield() {
    for (workers, working) in [(2u16, 1u32), (4, 3)] {
        let mut fx = mini_fast();
        warm_only(&mut fx, &[Job::Woodcutter]);
        fx.set.staff(workers);
        assert_eq!(u32::from(fx.set.working(Job::Woodcutter)), working);
        let before = fx.fuel();
        fx.tick();
        assert_eq!(
            fx.fuel(),
            before - 250 + 43 * working,
            "{working} woodcutters"
        );
    }
    // A woodcutter that is warm but has no villager adds nothing.
    let mut fx = mini_fast();
    warm_only(&mut fx, &[Job::Woodcutter]);
    fx.set.staff(0);
    let before = fx.fuel();
    fx.tick();
    assert_eq!(before - fx.fuel(), 250);
}

#[test]
fn fuel_never_goes_below_zero_or_above_the_cap() {
    // With no woodcutter at work yet the fuel falls to 0 and stays there, with one FuelZero.
    let mut fx = mini_fast();
    fx.set.set_fuel_milli(&fx.rules, 1000);
    let mut zeros = 0;
    for _ in 0..12 {
        let events = fx.tick();
        zeros += events
            .iter()
            .filter(|e| matches!(e, SurfaceEvent::FuelZero))
            .count();
        assert!(fx.fuel() <= 1000);
    }
    assert_eq!(fx.fuel(), 0);
    assert_eq!(zeros, 1);

    // A rules variant whose woodcutter yield exceeds the burn (at the standard
    // rates even two stokers and three woodcutters net a loss) hits the cap, and
    // FuelWasted carries the amount.
    let rules = rules_edit(&[
        ("vent_gap = 18", "vent_gap = 5"),
        ("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 1"),
        ("yield_per_tick = 43", "yield_per_tick = 2000"),
    ]);
    let mut fx = Fx::on(rules, &mini_text());
    let cap = fx.rules.settlement.cap_milli();
    assert_eq!(cap, 600_000);
    fx.set.set_fuel_milli(&fx.rules, cap - 100);
    for _ in 0..3 {
        warm_only(&mut fx, &[Job::Woodcutter]);
        fx.set.staff(4);
        let before = fx.fuel();
        let events = fx.tick();
        let raw = i64::from(before) + 3 * 2000 - 250;
        let wasted = u32::try_from(raw - i64::from(cap)).expect("positive");
        assert_eq!(fx.fuel(), cap);
        assert!(
            events.contains(&SurfaceEvent::FuelWasted { milli: wasted }),
            "{events:?}"
        );
    }
    // set_fuel_milli caps, too, and says how much it dropped.
    assert_eq!(fx.set.set_fuel_milli(&fx.rules, cap + 5), 5);
    assert_eq!(fx.fuel(), cap);
}

#[test]
fn fuel_low_is_given_once_at_the_crossing() {
    let mut fx = mini_fast();
    fx.set.set_fuel_milli(&fx.rules, 40_200);
    let first = fx.tick();
    assert!(
        first.contains(&SurfaceEvent::FuelLow { milli: 39_950 }),
        "{first:?}"
    );
    let second = fx.tick();
    assert!(
        !second
            .iter()
            .any(|e| matches!(e, SurfaceEvent::FuelLow { .. }))
    );
}

#[test]
fn zero_fuel_is_absorbing_for_production() {
    // A settled ring with every woodcutter staffed and warm. The fuel runs out. The woodcutters
    // stay warm for a while as the ring cools, but they add nothing: only a haul lifts the stock.
    let mut fx = Fx::mini();
    fx.run(40);
    assert_eq!(fx.set.working(Job::Woodcutter), 3, "every woodcutter works");
    // Two stokers cut the burn to 210; the three woodcutters add 129: 50 is not enough.
    fx.set.set_fuel_milli(&fx.rules, 50);
    let events = fx.tick();
    assert!(events.contains(&SurfaceEvent::FuelZero));
    assert_eq!(fx.fuel(), 0);
    // They are still warm on the first ticks after depletion: the rule, not
    // dormancy, is what holds the stock at zero.
    assert_eq!(fx.set.working(Job::Woodcutter), 3);
    for t in 0..500 {
        fx.tick();
        assert_eq!(fx.fuel(), 0, "the stock rose on tick {t} after depletion");
        if t == 1 {
            assert!(fx.set.working(Job::Woodcutter) > 0, "still warm on tick 2");
        }
    }
    // The way out is a haul: the furnace lights at once.
    fx.set.set_fuel_milli(&fx.rules, 50_000);
    assert_eq!(fx.fuel(), 50_000);
    assert_eq!(
        fx.set.temps[fx.set.index(fx.set.furnace).expect("cell")],
        640
    );
}

#[test]
fn fast_forward_equals_single_ticks() {
    let mut a = Fx::mini();
    let mut b = Fx::mini();
    let ff = a.apply(SurfaceCommand::FastForward { ticks: 40 });
    let mut singles = Vec::new();
    for _ in 0..40 {
        singles.extend(b.apply(SurfaceCommand::Tick));
    }
    // The fuel never ran out, so there is no Stopped event: the event lists
    // are the same list.
    assert_eq!(ff, singles);
    assert_eq!(a.set.hash(), b.set.hash());
    assert_eq!(a.set, b.set);
    assert_eq!(a.set.tick, 40);
}

#[test]
fn fast_forward_stops_at_zero() {
    let mut fx = mini_fast();
    fx.set.set_fuel_milli(&fx.rules, 1000);
    let events = fx.apply(SurfaceCommand::FastForward { ticks: 100 });
    // Four ticks of 250: the fuel is 0 at tick 4, the rest are not run.
    assert_eq!(fx.set.tick, 4);
    assert_eq!(fx.fuel(), 0);
    assert_eq!(
        events.last(),
        Some(&SurfaceEvent::FastForwardStopped { at: 4 })
    );
    let mut single = mini_fast();
    single.set.set_fuel_milli(&single.rules, 1000);
    let mut want = Vec::new();
    for _ in 0..4 {
        want.extend(single.apply(SurfaceCommand::Tick));
    }
    assert_eq!(&events[..events.len() - 1], &want[..]);
    assert_eq!(fx.set.hash(), single.set.hash());
}

#[test]
fn fast_forward_of_u32_max_does_not_hang() {
    // Where the fuel lasts, a direct command runs exactly max_fast_forward ticks.
    let mut fx = mini_steady();
    let cap = fx.rules.settlement.surface.max_fast_forward;
    assert_eq!(cap, 4000);
    let events = fx.apply(SurfaceCommand::FastForward { ticks: u32::MAX });
    assert_eq!(fx.set.tick, u64::from(cap));
    assert_eq!(
        events.last(),
        Some(&SurfaceEvent::FastForwardStopped { at: 4000 })
    );
    assert_eq!(events.iter().filter(|e| is_ticked(e)).count(), 4000);
    // Where it does not, it stops at zero first.
    let mut fx = mini_fast();
    let events = fx.apply(SurfaceCommand::FastForward { ticks: u32::MAX });
    assert!(fx.set.tick <= u64::from(cap));
    assert!(matches!(
        events.last(),
        Some(SurfaceEvent::FastForwardStopped { .. })
    ));
    // A fast-forward under the cap with fuel to spare has no Stopped event.
    let mut fx = mini_steady();
    let events = fx.apply(SurfaceCommand::FastForward { ticks: 270 });
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SurfaceEvent::FastForwardStopped { .. }))
    );
    assert_eq!(fx.set.tick, 270);
}

/// The place of an event in a tick's fixed order.
fn rank(e: &SurfaceEvent) -> u8 {
    match e {
        SurfaceEvent::Ticked { .. } => 0,
        SurfaceEvent::FuelWasted { .. } => 1,
        SurfaceEvent::FuelLow { .. } => 2,
        SurfaceEvent::FuelZero => 3,
        SurfaceEvent::RingChanged { .. } => 4,
        SurfaceEvent::SiteWoke { .. } | SurfaceEvent::SiteDormant { .. } => 5,
        _ => 9,
    }
}

#[test]
fn events_are_in_a_fixed_order() {
    // With the low mark at 0 both fuel events fall in one tick: low first, then zero.
    let mut fx = Fx::on(
        rules_edit(&[("vent_gap = 18", "vent_gap = 5"), ("low = 40", "low = 0")]),
        &mini_text(),
    );
    fx.set.set_fuel_milli(&fx.rules, 100);
    let events = fx.tick();
    assert_eq!(
        events[..3],
        [
            SurfaceEvent::Ticked { tick: 1 },
            SurfaceEvent::FuelLow { milli: 0 },
            SurfaceEvent::FuelZero
        ]
    );
    assert!(
        matches!(events[3], SurfaceEvent::RingChanged { .. }),
        "{events:?}"
    );

    // Over a whole cold start the ranks never go backwards inside a tick, and
    // the sites flip in id order.
    let mut fx = Fx::mini();
    let mut woke = 0;
    for _ in 0..60 {
        let events = fx.tick();
        let ranks: Vec<u8> = events.iter().map(rank).collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{events:?}");
        assert_eq!(ranks[0], 0);
        let flips: Vec<u16> = events
            .iter()
            .filter_map(|e| match e {
                SurfaceEvent::SiteWoke { site } | SurfaceEvent::SiteDormant { site } => Some(*site),
                _ => None,
            })
            .collect();
        assert!(flips.windows(2).all(|w| w[0] < w[1]), "{flips:?}");
        woke += flips.len();
    }
    assert_eq!(woke, 7, "every site woke once as the ring reached it");
    // A tick at the cap puts the waste right after Ticked (a yield above the burn
    // is what reaches the cap).
    let mut fx = Fx::on(
        rules_edit(&[
            ("vent_gap = 18", "vent_gap = 5"),
            ("sim_ticks_per_tick = 16", "sim_ticks_per_tick = 1"),
            ("yield_per_tick = 43", "yield_per_tick = 2000"),
        ]),
        &mini_text(),
    );
    fx.set
        .set_fuel_milli(&fx.rules, fx.rules.settlement.cap_milli());
    warm_only(&mut fx, &[Job::Woodcutter]);
    fx.set.staff(4);
    let events = fx.tick();
    assert_eq!(events[0], SurfaceEvent::Ticked { tick: 1 });
    assert_eq!(
        events[1],
        SurfaceEvent::FuelWasted {
            milli: 3 * 2000 - 250
        }
    );
}

#[test]
fn commands_set_the_order_and_refuse_a_wrong_one() {
    let mut fx = Fx::mini();
    let before = fx.set.clone();
    let mut order = fx.set.order;
    order.swap(1, 4);
    assert_eq!(
        fx.apply(SurfaceCommand::SetOrder { order }),
        [SurfaceEvent::OrderSet]
    );
    assert_eq!(fx.set.order, order);
    // Seven slots, but a stoker too many: refused, free, nothing moved.
    let mut wrong = order;
    wrong[2] = Job::Stoker;
    let kept = fx.set.clone();
    assert!(
        fx.apply(SurfaceCommand::SetOrder { order: wrong })
            .is_empty()
    );
    assert_eq!(fx.set, kept);
    assert_ne!(kept, before);
    // The upgrade with no relics in the stock: free and denied, nothing changes.
    assert!(
        fx.apply(SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern
        })
        .is_empty()
    );
    assert_eq!(fx.set, kept);
}

/// The most the ember ring's radius reaches on the authored map (a 0 C furnace against a -20 C
/// ambient) when the ring grows from the cold: 4 tiles after 2560 sim ticks, 5 when it has settled.
const EMBER_GROWN_RADIUS: u16 = 5;
/// A ring cell must be at least this many tiles from every vent. The settled full ring keeps 7.
const VENT_CLEARANCE: u16 = 4;

impl Fx {
    /// The authored map under the standard rules, with the burn so small that
    /// the fuel stays where the test puts it.
    fn on_authored_steady() -> Fx {
        let text =
            crate::rules::STANDARD_RULES.replacen("burn_per_hour = 2500", "burn_per_hour = 100", 1);
        let rules = Rules::parse(&text).expect("steady rules parse");
        let surface = Surface::standard(&rules.settlement.surface_limits()).expect("authored map");
        let set = Settlement::new(&rules, &surface).expect("a settlement");
        Fx {
            rules,
            surface,
            set,
        }
    }
}
