//! The settlement on the campaign: what a command checks before it runs, and jobs and staffing from
//! the pool. Other campaign tests use the fixture here too: `campaign_dormant_tests` covers zero
//! fuel and `campaign_upgrade_tests` the upgrade.
//!
//! The tests run on a 41 x 21 test map under the standard rules (`vent_gap` 9 for it). The game's
//! own settlement map has three times the cells and is slow to tick in a debug build, and a settled
//! ring needs more than a hundred ticks, so only one test in `campaign_dormant_tests` uses it. The
//! ruin is a one-floor lane (`@E..F.R....`: the entrance at x 2, a cache at 5, a relic at 7), small
//! enough that a descent costs next to nothing. Standard rules: 7 villagers, `keep_home` 2.

use rimedelve_proto::{Command, Job, SurfaceCommand, SurfaceEvent, Upgrade};
use rimedelve_sim::hash::Fnv1a;
use rimedelve_sim::{Pos, Temp};
use rimedelve_world::fixtures::one_floor;
use rimedelve_world::{Level, Surface, parse_surface};

use crate::campaign::{ApplyError, Campaign, Content, DescentOptions, Mode, Pool, SurfaceContent};
use crate::campaign_tests::{climb_out, freeze, go, no_enemies, p};
use crate::rules::{PartyKind, Rules, STANDARD_RULES};
use crate::settlement::{Bonuses, SettlementError};
use crate::testkit::lane;

/// Enough surface ticks for the full ring on the test map to reach every site (it takes about 100).
pub(crate) const SETTLE: u32 = 150;
/// Enough surface ticks for the ring to shrink to the ember ring (it takes about 60).
pub(crate) const SHRINK: u32 = 90;

/// A map `w` x `h`: a wall round it, a ring of cold vents one tile inside and ground between,
/// with `special` characters overlaid.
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

/// 41 x 21: the furnace at (20, 10), the nearest vent 9 tiles away. The two stokers, the torchmaker
/// and the tender stand 2 tiles from the furnace and the three woodcutters 6. At full fuel the ring
/// reaches all seven sites; the ember ring a shrink leaves has a radius of 2, so the woodcutters'
/// sites go dormant and the other four work, as on the game's own map.
fn test_map() -> String {
    grid(
        41,
        21,
        &[
            (20, 10, 'O'),
            (18, 10, 'S'),
            (22, 10, 'S'),
            (20, 8, 'T'),
            (20, 12, 'N'),
            (14, 10, 'W'),
            (26, 10, 'W'),
            (14, 12, 'W'),
            (34, 15, '>'),
        ],
    )
}

/// The standard rules for the test map: `vent_gap` 9, and each `(from, to)` of `edits`
/// replaced once, in order.
pub(crate) fn rules_for_test_map(edits: &[(&str, &str)]) -> Rules {
    let mut text = STANDARD_RULES.replacen("vent_gap = 18", "vent_gap = 9", 1);
    for (from, to) in edits {
        assert!(text.contains(from), "no `{from}` in the rules");
        text = text.replacen(from, to, 1);
    }
    Rules::parse(&text).expect("rules")
}

pub(crate) struct Fx {
    pub(crate) rules: Rules,
    pub(crate) ruin: Level,
    pub(crate) surface: Surface,
}

impl Fx {
    /// The test map under the standard rules.
    pub(crate) fn new() -> Fx {
        Fx::on(rules_for_test_map(&[]), "@E..F.R....")
    }

    pub(crate) fn on(rules: Rules, lane_text: &str) -> Fx {
        let limits = rules.settlement.surface_limits();
        let surface = parse_surface(&test_map(), None, &limits).expect("the test map parses");
        Fx {
            rules,
            ruin: one_floor(&lane(lane_text)).expect("lane"),
            surface,
        }
    }

    pub(crate) fn content(&self) -> SurfaceContent<'_> {
        Content {
            rules: &self.rules,
            ruin: &self.ruin,
        }
        .with_surface(&self.surface)
    }

    /// A campaign with a settlement; the furnace has just been lit and the ring is cold.
    pub(crate) fn campaign(&self) -> Campaign {
        Campaign::new_settled(&self.content()).expect("a settled campaign")
    }

    /// A campaign whose full ring has settled.
    pub(crate) fn settled(&self) -> Campaign {
        let mut c = self.campaign();
        self.ff(&mut c, SETTLE);
        c
    }

    pub(crate) fn apply(&self, c: &mut Campaign, cmd: SurfaceCommand) -> Vec<SurfaceEvent> {
        c.apply(&self.content(), cmd).expect("a surface command")
    }

    pub(crate) fn ff(&self, c: &mut Campaign, ticks: u32) -> Vec<SurfaceEvent> {
        self.apply(c, SurfaceCommand::FastForward { ticks })
    }

    /// `n` single ticks (a fast-forward at zero fuel runs none).
    pub(crate) fn ticks(&self, c: &mut Campaign, n: u32) {
        for _ in 0..n {
            self.apply(c, SurfaceCommand::Tick);
        }
    }

    /// The fuel set to `milli` through the setter a haul uses.
    pub(crate) fn set_fuel(&self, c: &mut Campaign, milli: u32) {
        c.settlement
            .as_mut()
            .expect("a settlement")
            .set_fuel_milli(&self.rules, milli);
    }

    pub(crate) fn begin(&self, c: &mut Campaign, kind: PartyKind) -> crate::game::Game {
        c.begin_descent(&self.content().content, kind, no_enemies())
            .expect("descends")
    }

    pub(crate) fn finish(&self, c: &mut Campaign, game: crate::game::Game) {
        c.finish_descent(&self.content().content, game)
            .expect("finishes");
    }
}

pub(crate) fn set(c: &Campaign) -> &crate::settlement::Settlement {
    c.settlement.as_ref().expect("a settlement")
}

/// The jobs of the staffed sites, sorted.
pub(crate) fn staffed_jobs(c: &Campaign) -> Vec<Job> {
    let mut jobs: Vec<Job> = set(c)
        .sites
        .iter()
        .filter(|s| s.staffed)
        .map(|s| s.job)
        .collect();
    jobs.sort();
    jobs
}

fn sorted(mut jobs: Vec<Job>) -> Vec<Job> {
    jobs.sort();
    jobs
}

/// The first `n` slots of `order`, sorted: the jobs `n` workers do.
fn first_slots(order: [Job; 7], n: usize) -> Vec<Job> {
    sorted(order[..n].to_vec())
}

pub(crate) fn order_with(first: &[Job]) -> [Job; 7] {
    // The first slots as given, then the jobs that are left, in the order of this list.
    let mut rest = vec![
        Job::Woodcutter,
        Job::Woodcutter,
        Job::Woodcutter,
        Job::Stoker,
        Job::Stoker,
        Job::Torchmaker,
        Job::Tender,
    ];
    for job in first {
        let at = rest.iter().position(|j| j == job).expect("a job left");
        rest.remove(at);
    }
    let all: Vec<Job> = first.iter().copied().chain(rest).collect();
    all.try_into().expect("seven slots")
}

pub(crate) fn at(s: &crate::settlement::SiteState) -> Pos {
    p(s.x, s.y, 0)
}

pub(crate) fn ring_at(c: &Campaign, pos: Pos) -> bool {
    let i = set(c).dims.index(pos).expect("on the map");
    set(c).ring[i]
}

pub(crate) fn temp_at(c: &Campaign, pos: Pos) -> Temp {
    let i = set(c).dims.index(pos).expect("on the map");
    set(c).temps[i]
}

// ---- the campaign carries the settlement -----------------------------------------

#[test]
fn a_settled_campaign_is_standard_and_staffs_every_site() {
    let fx = Fx::new();
    let c = fx.campaign();
    assert_eq!(c.mode, Mode::Standard);
    assert_eq!(c.pool, Pool::new(7));
    assert_eq!(set(&c).staffed_count(), 7);
    // A campaign from `Campaign::new` has no settlement and another hash.
    let plain = Campaign::new(&fx.content().content);
    assert!(plain.settlement.is_none());
    assert_ne!(plain.hash(), c.hash());
}

#[test]
fn a_campaign_without_a_settlement_has_no_surface() {
    let fx = Fx::new();
    let mut c = Campaign::new(&fx.content().content);
    let before = c.clone();
    assert_eq!(
        c.apply(&fx.content(), SurfaceCommand::Tick),
        Err(ApplyError::NoSettlement)
    );
    assert_eq!(c, before);
    assert_eq!(
        c.departure_bonuses(&fx.rules, PartyKind::Villagers),
        Bonuses::NONE
    );
    // A campaign without a settlement can still send a party down.
    let g = fx.begin(&mut c, PartyKind::Villagers);
    assert_eq!(c.pool.out, 3);
    // With a party down it still answers `NoSettlement`, not `DescentOn`: the settlement is
    // looked for first.
    let down = c.clone();
    for cmd in [
        SurfaceCommand::Tick,
        SurfaceCommand::FastForward { ticks: 3 },
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    ] {
        assert_eq!(
            c.apply(&fx.content(), cmd),
            Err(ApplyError::NoSettlement),
            "{cmd:?}"
        );
        assert_eq!(c, down);
    }
    fx.finish(&mut c, g);
}

/// What a campaign with no settlement must hash to, written out by hand with `Fnv1a`: the pool's
/// four `u16`, the byte 0 for no party down, then the ruin's hash.
fn hash_without_settlement(c: &Campaign) -> u64 {
    let mut h = Fnv1a::new();
    for n in [c.pool.start, c.pool.home, c.pool.out, c.pool.frozen] {
        h.write_u16(n);
    }
    assert_eq!(c.descending, None, "this recomputes the idle campaign only");
    h.write_u8(0);
    h.write_u64(c.ruin.hash());
    h.finish()
}

#[test]
fn a_campaign_without_a_settlement_hashes_its_pool_party_and_ruin_alone() {
    let fx = Fx::new();
    let mut c = Campaign::new(&fx.content().content);
    assert_eq!(c.hash(), hash_without_settlement(&c));
    // After a descent that ended, too.
    let mut g = fx.begin(&mut c, PartyKind::Villagers);
    go(&mut g, p(7, 1, 0));
    climb_out(&mut g);
    fx.finish(&mut c, g);
    assert_eq!(c.hash(), hash_without_settlement(&c));
    // And a settlement changes the hash.
    assert_ne!(
        fx.campaign().hash(),
        hash_without_settlement(&fx.campaign())
    );
}

#[test]
fn a_settlement_built_on_other_rules_is_refused_and_nothing_changes() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let before = c.clone();
    let other = Fx::on(
        rules_for_test_map(&[("burn_per_hour = 2500", "burn_per_hour = 2600")]),
        "@E..F.R....",
    );
    for cmd in [
        SurfaceCommand::Tick,
        SurfaceCommand::FastForward { ticks: 5 },
        SurfaceCommand::SetOrder {
            order: set(&c).order,
        },
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    ] {
        assert_eq!(
            c.apply(&other.content(), cmd),
            Err(ApplyError::Settlement(SettlementError::WrongContent)),
            "{cmd:?}"
        );
        assert_eq!(c, before);
    }
}

/// Every surface command, for the refusals that must change nothing.
fn every_command(c: &Campaign) -> [SurfaceCommand; 5] {
    [
        SurfaceCommand::Tick,
        SurfaceCommand::FastForward { ticks: 3 },
        SurfaceCommand::SetOrder {
            order: set(c).order,
        },
        SurfaceCommand::SetOrder {
            order: order_with(&[Job::Tender]),
        },
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    ]
}

#[test]
fn a_campaign_with_stale_staffing_refuses_every_command() {
    let fx = Fx::new();
    let mut c = fx.settled();
    freeze_a_party(&fx, &mut c);
    assert_eq!(c.workers(), 4);
    // The pool says four workers, so seven staffed flags disagree with it.
    for s in &mut c.settlement.as_mut().expect("a settlement").sites {
        s.staffed = true;
    }
    let before = c.clone();
    for cmd in every_command(&c) {
        assert_eq!(
            c.apply(&fx.content(), cmd),
            Err(ApplyError::StaleStaffing),
            "{cmd:?}"
        );
        assert_eq!(c, before, "{cmd:?} changed a refused campaign");
    }
    // The other way: flags that are too few, and flags on the wrong sites of the right number.
    let mut few = fx.settled();
    few.settlement.as_mut().expect("a settlement").staff(2);
    let kept = few.clone();
    assert_eq!(
        few.apply(&fx.content(), SurfaceCommand::Tick),
        Err(ApplyError::StaleStaffing)
    );
    assert_eq!(few, kept);
    let mut wrong = fx.settled();
    freeze_a_party(&fx, &mut wrong);
    for (i, s) in wrong
        .settlement
        .as_mut()
        .expect("a settlement")
        .sites
        .iter_mut()
        .enumerate()
    {
        s.staffed = i >= 3; // four sites, but the wrong four
    }
    assert_eq!(wrong.settlement.as_ref().expect("s").staffed_count(), 4);
    assert_eq!(
        wrong.apply(&fx.content(), SurfaceCommand::Tick),
        Err(ApplyError::StaleStaffing)
    );
}

#[test]
fn a_copied_campaign_runs_as_the_original_does() {
    let fx = Fx::new();
    let mut a = fx.settled();
    freeze_a_party(&fx, &mut a);
    let mut b = a.clone();
    assert_eq!(fx.ff(&mut a, 40), fx.ff(&mut b, 40));
    assert_eq!(a.hash(), b.hash());
}

#[test]
fn sites_out_of_id_order_are_refused() {
    let fx = Fx::new();
    let mut c = fx.settled();
    // Swapping two sites would change which of a job's sites is staffed first, the order of the
    // site events and the hash: refused, whichever pair and whichever command.
    for (i, j) in [(0, 1), (1, 2), (0, 6)] {
        let mut d = c.clone();
        d.settlement
            .as_mut()
            .expect("a settlement")
            .sites
            .swap(i, j);
        let before = d.clone();
        for cmd in every_command(&d) {
            assert_eq!(
                d.apply(&fx.content(), cmd),
                Err(ApplyError::Settlement(SettlementError::WrongContent)),
                "swap {i} {j} {cmd:?}"
            );
            assert_eq!(d, before);
        }
    }
    // A repeated id is not ascending either.
    let sites = &mut c.settlement.as_mut().expect("a settlement").sites;
    sites[1].id = sites[0].id;
    assert_eq!(
        c.apply(&fx.content(), SurfaceCommand::Tick),
        Err(ApplyError::Settlement(SettlementError::WrongContent))
    );
}

#[test]
fn the_surface_waits_while_a_party_is_down() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let game = fx.begin(&mut c, PartyKind::Volunteers);
    let before = c.clone();
    for cmd in [
        SurfaceCommand::Tick,
        SurfaceCommand::FastForward { ticks: 3 },
    ] {
        assert_eq!(c.apply(&fx.content(), cmd), Err(ApplyError::DescentOn));
        assert_eq!(c, before, "a refused tick changes nothing");
    }
    // A new order does not run the clock, so it is allowed.
    let order = order_with(&[Job::Tender]);
    assert_eq!(
        fx.apply(&mut c, SurfaceCommand::SetOrder { order }),
        [SurfaceEvent::OrderSet]
    );
    fx.finish(&mut c, game);
    // Home again: the clock runs.
    assert!(!fx.apply(&mut c, SurfaceCommand::Tick).is_empty());
}

// ---- jobs, staffing, priority --------------------------------------------------------

#[test]
fn seven_workers_fill_seven_sites_in_the_default_order() {
    let fx = Fx::new();
    let c = fx.settled();
    assert_eq!(c.workers(), 7);
    assert_eq!(set(&c).staffed_count(), 7);
    for (job, n) in [
        (Job::Woodcutter, 3),
        (Job::Stoker, 2),
        (Job::Torchmaker, 1),
        (Job::Tender, 1),
    ] {
        assert_eq!(set(&c).staffed(job), n, "{job:?}");
        assert_eq!(
            set(&c).working(job),
            n,
            "{job:?} works: the full ring is up"
        );
    }
    assert_eq!(set(&c).idle_workers(), 0);
    // The default order of the rules: the stoker first, the tender and a second stoker last.
    assert_eq!(
        set(&c).order,
        [
            Job::Stoker,
            Job::Woodcutter,
            Job::Woodcutter,
            Job::Woodcutter,
            Job::Torchmaker,
            Job::Tender,
            Job::Stoker
        ]
    );
}

#[test]
fn a_party_out_leaves_four_working_and_they_are_the_first_four_in_the_order() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let first_four = first_slots(set(&c).order, 4);
    let game = fx.begin(&mut c, PartyKind::Villagers);
    assert_eq!(c.workers(), 4);
    assert_eq!(staffed_jobs(&c), first_four);
    assert_eq!(
        staffed_jobs(&c),
        sorted(vec![
            Job::Stoker,
            Job::Woodcutter,
            Job::Woodcutter,
            Job::Woodcutter
        ])
    );
    assert_eq!(set(&c).working(Job::Torchmaker), 0);
    assert_eq!(set(&c).working(Job::Tender), 0);
    assert_eq!(set(&c).working(Job::Stoker), 1);
    assert_eq!(set(&c).working(Job::Woodcutter), 3);
    // Home again, and every site is staffed at once.
    fx.finish(&mut c, game);
    assert_eq!(set(&c).staffed_count(), 7);
    assert_eq!(set(&c).working(Job::Torchmaker), 1);
}

#[test]
fn giving_a_descent_up_staffs_the_sites_again() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let game = fx.begin(&mut c, PartyKind::Villagers);
    assert_eq!(set(&c).staffed_count(), 4);
    drop(game);
    assert!(c.abandon());
    assert_eq!(set(&c).staffed_count(), 7);
}

#[test]
fn a_volunteer_party_takes_nobody_off_the_jobs() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let before = staffed_jobs(&c);
    let game = fx.begin(&mut c, PartyKind::Volunteers);
    assert_eq!(c.workers(), 7);
    assert_eq!(staffed_jobs(&c), before);
    fx.finish(&mut c, game);
}

/// Villagers go to the far end of the lane and freeze there.
pub(crate) fn freeze_a_party(fx: &Fx, c: &mut Campaign) {
    let mut g = fx.begin(c, PartyKind::Villagers);
    go(&mut g, p(7, 1, 0));
    freeze(&mut g);
    fx.finish(c, g);
}

#[test]
fn a_frozen_party_keeps_them_off_until_rescued() {
    let fx = Fx::new();
    let mut c = fx.settled();
    freeze_a_party(&fx, &mut c);
    assert_eq!((c.pool.home, c.pool.frozen), (4, 3));
    assert_eq!(set(&c).staffed_count(), 4, "three workers are frozen");
    assert_eq!(c.running_cost().workers_frozen, 3);
    // A volunteer rescue: the thaw works, the climb brings the three home.
    let mut r = fx.begin(&mut c, PartyKind::Volunteers);
    go(&mut r, p(7, 1, 0));
    assert!(r.apply(Command::Thaw).len() > 1, "the thaw works");
    assert_eq!(set(&c).staffed_count(), 4, "still frozen until the climb");
    climb_out(&mut r);
    let report = c
        .finish_descent(&fx.content().content, r)
        .expect("finishes");
    assert_eq!(report.recovered, 3);
    assert_eq!(c.workers(), 7);
    assert_eq!(set(&c).staffed_count(), 7, "staffing follows at once");
}

#[test]
fn the_player_can_reorder_and_staffing_follows() {
    let fx = Fx::new();
    let mut c = fx.settled();
    // At home every site is staffed whatever the order.
    let order = order_with(&[Job::Tender, Job::Torchmaker]);
    assert_eq!(
        fx.apply(&mut c, SurfaceCommand::SetOrder { order }),
        [SurfaceEvent::OrderSet]
    );
    assert_eq!(set(&c).order, order);
    assert_eq!(set(&c).staffed_count(), 7);
    // With a party out the four workers are the first four of the player's order.
    let game = fx.begin(&mut c, PartyKind::Villagers);
    assert_eq!(
        staffed_jobs(&c),
        sorted(vec![
            Job::Tender,
            Job::Torchmaker,
            Job::Woodcutter,
            Job::Woodcutter
        ])
    );
    // A new order while they are out re-staffs the four at home.
    let order = order_with(&[Job::Stoker, Job::Stoker, Job::Woodcutter, Job::Tender]);
    assert_eq!(
        fx.apply(&mut c, SurfaceCommand::SetOrder { order }),
        [SurfaceEvent::OrderSet]
    );
    assert_eq!(
        staffed_jobs(&c),
        sorted(vec![Job::Stoker, Job::Stoker, Job::Woodcutter, Job::Tender])
    );
    fx.finish(&mut c, game);
    assert_eq!(set(&c).staffed_count(), 7);
}

#[test]
fn a_bad_order_is_refused_and_free() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let before = c.clone();
    let good = set(&c).order;
    let mut too_many_tenders = good;
    too_many_tenders[0] = Job::Tender;
    let mut too_few_woodcutters = good;
    too_few_woodcutters[1] = Job::Stoker;
    let all_one_job = [Job::Woodcutter; 7];
    for order in [too_many_tenders, too_few_woodcutters, all_one_job] {
        assert!(
            fx.apply(&mut c, SurfaceCommand::SetOrder { order })
                .is_empty(),
            "{order:?}"
        );
        assert_eq!(c, before, "{order:?} changed nothing");
    }
}

#[test]
fn idle_workers_are_the_staffed_dormant_sites() {
    let fx = Fx::new();
    let mut c = fx.campaign();
    // A cold start: the furnace is lit and the ring has not reached any site, so seven
    // villagers stand at seven dormant sites.
    assert_eq!(set(&c).working(Job::Stoker), 0);
    assert_eq!(set(&c).idle_workers(), 7);
    assert_eq!(set(&c).dormant().len(), 7);
    fx.ff(&mut c, SETTLE);
    assert_eq!(set(&c).idle_workers(), 0);
    assert!(set(&c).dormant().is_empty());
    // The ember: the three woodcutter sites are dormant and their villagers idle.
    fx.set_fuel(&mut c, 0);
    fx.ticks(&mut c, SHRINK);
    assert_eq!(set(&c).idle_workers(), 3);
    assert_eq!(set(&c).dormant().len(), 3);
    // A party out takes three off the end of the order: the four at home are the stoker and the
    // three woodcutters, and the woodcutters idle.
    let game = fx.begin(&mut c, PartyKind::Villagers);
    assert_eq!(set(&c).staffed_count(), 4);
    assert_eq!(set(&c).idle_workers(), 3);
    assert_eq!(set(&c).working(Job::Stoker), 1);
    drop(game);
    c.abandon();
}

#[test]
fn effects_use_only_working_sites() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let full = c.departure_bonuses(&fx.rules, PartyKind::Villagers);
    assert_eq!(
        full,
        Bonuses {
            torch_percent: u16::from(fx.rules.settlement.jobs.torchmaker.torch_percent),
            warmth_bonus: fx.rules.settlement.jobs.tender.warmth_bonus,
        }
    );
    assert!(full.torch_percent > 0 && full.warmth_bonus > 0);
    // A dormant torchmaker adds nothing, and neither does an unstaffed tender.
    let s = c.settlement.as_mut().expect("a settlement");
    for site in &mut s.sites {
        match site.job {
            Job::Torchmaker => site.warm = false,
            Job::Tender => site.staffed = false,
            _ => {}
        }
    }
    assert_eq!(
        c.departure_bonuses(&fx.rules, PartyKind::Villagers),
        Bonuses::NONE
    );
}

#[test]
fn departure_bonuses_are_computed_with_the_full_pool() {
    let fx = Fx::new();
    let mut c = fx.settled();
    // Asked before the party leaves, with all seven at home: the torchmaker and the tender work.
    let at_departure = c.departure_bonuses(&fx.rules, PartyKind::Villagers);
    assert_eq!(at_departure.torch_percent, 10);
    assert_eq!(at_departure.warmth_bonus, 1);
    let game = fx.begin(&mut c, PartyKind::Villagers);
    // The party is out and the two sites stand empty, so a bonus asked for now is nothing. The
    // party was built with the one from before it left.
    assert_eq!(
        c.departure_bonuses(&fx.rules, PartyKind::Villagers),
        Bonuses::NONE
    );
    assert_eq!(at_departure.torch(120), 120 * 110 / 100);
    drop(game);
    c.abandon();
    assert_eq!(
        c.departure_bonuses(&fx.rules, PartyKind::Villagers),
        at_departure,
        "home again, the same pool, the same bonus"
    );
}

#[test]
fn volunteers_get_no_bonus() {
    let fx = Fx::new();
    let c = fx.settled();
    assert_ne!(
        c.departure_bonuses(&fx.rules, PartyKind::Villagers),
        Bonuses::NONE
    );
    assert_eq!(
        c.departure_bonuses(&fx.rules, PartyKind::Volunteers),
        Bonuses::NONE
    );
}

#[test]
fn the_sites_stay_staffed_with_no_command_but_tick() {
    let fx = Fx::new();
    let mut c = fx.campaign();
    // 400 ticks and no command but `Tick`: every site a villager could staff is staffed.
    for _ in 0..400 {
        fx.apply(&mut c, SurfaceCommand::Tick);
        assert_eq!(set(&c).staffed_count(), 7);
    }
    // The same with a frozen party: four workers, four sites, from the first tick to the last.
    freeze_a_party(&fx, &mut c);
    for _ in 0..120 {
        fx.apply(&mut c, SurfaceCommand::Tick);
        assert_eq!(set(&c).staffed_count(), usize::from(c.workers()));
        assert_eq!(set(&c).staffed_count(), 4);
    }
}

#[test]
fn without_a_bonus_a_settlement_does_not_change_the_descent() {
    // While no job gives a bonus, a campaign with a settlement makes the same game as one without.
    // The ring has not reached a site yet here, so the torchmaker is dormant and gives nothing.
    // (What he adds when he works: `the_torch_is_built_from_the_jobs_and_the_lantern`.)
    let fx = Fx::new();
    let mut settled = fx.campaign();
    let mut plain = Campaign::new(&fx.content().content);
    let a = settled
        .begin_descent(
            &fx.content().content,
            PartyKind::Villagers,
            DescentOptions::default(),
        )
        .expect("descends");
    let b = plain
        .begin_descent(
            &fx.content().content,
            PartyKind::Villagers,
            DescentOptions::default(),
        )
        .expect("descends");
    assert_eq!(a.state_hash(), b.state_hash());

    // A volunteer party gets no bonus whatever the settlement does, so on a settled campaign whose
    // torchmaker and tender work it still makes the game a plain campaign makes.
    let fx = Fx::new();
    let mut settled = fx.settled();
    let mut plain = Campaign::new(&fx.content().content);
    let a = settled
        .begin_descent(
            &fx.content().content,
            PartyKind::Volunteers,
            DescentOptions::default(),
        )
        .expect("descends");
    let b = plain
        .begin_descent(
            &fx.content().content,
            PartyKind::Volunteers,
            DescentOptions::default(),
        )
        .expect("descends");
    assert_eq!(a.state_hash(), b.state_hash());
}
