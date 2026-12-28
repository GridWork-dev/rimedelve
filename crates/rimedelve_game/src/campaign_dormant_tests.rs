//! What running out of fuel does to a campaign: the ring shrinks, the outer sites go dormant, a
//! descent is still allowed and nothing is lost. The fixture comes from `campaign_surface_tests`.

use rimedelve_proto::{Job, SurfaceCommand, Upgrade};

use crate::campaign::{Campaign, Pool};
use crate::campaign_surface_tests::{
    Fx, SETTLE, SHRINK, at, freeze_a_party, order_with, ring_at, set, staffed_jobs,
};
use crate::campaign_tests::{climb_out, no_enemies};
use crate::rules::PartyKind;

/// A campaign with the full ring settled, then the fuel set to 0 and the ring shrunk to the ember.
fn zero(fx: &Fx) -> Campaign {
    let mut c = fx.settled();
    fx.set_fuel(&mut c, 0);
    fx.ticks(&mut c, SHRINK);
    assert_eq!(set(&c).fuel_milli, 0);
    c
}

#[test]
fn zero_fuel_shrinks_the_ring_and_idles_the_outer_sites() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let full = set(&c).ring_radius();
    assert!(set(&c).dormant().is_empty());
    fx.set_fuel(&mut c, 0);
    fx.ticks(&mut c, SHRINK);
    assert!(set(&c).ring_radius() < full, "the ring shrank");
    // The dormant set is exactly the sites outside the ring, and they are the woodcutters.
    let outside: Vec<_> = set(&c)
        .sites
        .iter()
        .filter(|s| !ring_at(&c, at(s)))
        .map(|s| s.id)
        .collect();
    assert_eq!(set(&c).dormant(), outside);
    assert!(!outside.is_empty());
    for s in &set(&c).sites {
        assert_eq!(s.warm, s.job != Job::Woodcutter, "{s:?}");
    }
    // Their villagers idle; the rest work; and nothing makes fuel, so the stock stays 0.
    assert_eq!(set(&c).idle_workers(), 3);
    assert_eq!(set(&c).working(Job::Stoker), 2);
    assert_eq!(set(&c).working(Job::Torchmaker), 1);
    assert_eq!(set(&c).working(Job::Tender), 1);
    assert_eq!(set(&c).working(Job::Woodcutter), 0);
    assert_eq!(set(&c).fuel_milli, 0);
}

#[test]
fn running_out_of_fuel_deletes_nothing() {
    let fx = Fx::new();
    let mut c = fx.settled();
    // Give the state some weight first: relics in the stock, the lantern bought, a party frozen.
    c.settlement.as_mut().expect("a settlement").add_relics(9);
    fx.apply(
        &mut c,
        SurfaceCommand::BuyUpgrade {
            upgrade: Upgrade::Lantern,
        },
    );
    fx.apply(
        &mut c,
        SurfaceCommand::SetOrder {
            order: order_with(&[Job::Tender]),
        },
    );
    freeze_a_party(&fx, &mut c);
    let sites: Vec<_> = set(&c)
        .sites
        .iter()
        .map(|s| (s.id, s.job, s.x, s.y))
        .collect();
    let (order, relics, lantern) = (set(&c).order, set(&c).relics, set(&c).lantern);
    let (pool, ruin, ruin_hash) = (c.pool, c.ruin.clone(), c.ruin.hash());
    let (staffed, tick, fuel) = (staffed_jobs(&c), set(&c).tick, set(&c).fuel_milli);
    // A whole zero-fuel cycle: out, a long dark, and a refuel that lights it again.
    fx.set_fuel(&mut c, 0);
    fx.ticks(&mut c, SHRINK);
    assert_eq!(set(&c).idle_workers(), 3, "the shrink happened");
    fx.set_fuel(&mut c, 100_000);
    fx.ticks(&mut c, SETTLE);
    assert!(set(&c).fuel_milli > 0);
    // Everything but the tick, the fuel and the heat is as it was.
    let after: Vec<_> = set(&c)
        .sites
        .iter()
        .map(|s| (s.id, s.job, s.x, s.y))
        .collect();
    assert_eq!(after, sites);
    assert_eq!(set(&c).order, order);
    assert_eq!(set(&c).relics, relics);
    assert_eq!(set(&c).lantern, lantern);
    assert_eq!(c.pool, pool);
    assert_eq!(c.ruin, ruin);
    assert_eq!(c.ruin.hash(), ruin_hash);
    assert_eq!(staffed_jobs(&c), staffed);
    assert!(set(&c).tick > tick);
    assert_ne!(set(&c).fuel_milli, fuel);
}

#[test]
fn a_descent_is_allowed_at_zero_fuel() {
    let fx = Fx::new();
    let mut c = zero(&fx);
    let game = c
        .begin_descent(&fx.content().content, PartyKind::Villagers, no_enemies())
        .expect("a descent begins at a dead hearth");
    // The torchmaker works inside the ember ring, so a full torch is the base plus his percent.
    let percent = u32::from(fx.rules.settlement.jobs.torchmaker.torch_percent);
    let expected = u32::from(fx.rules.torch.start) * (100 + percent) / 100;
    assert_eq!(u32::from(game.torch()), expected, "the torch is full");
    assert_eq!(set(&c).fuel_milli, 0, "and it cost the furnace nothing");
    assert_eq!(c.pool.out, 3);
    // The party climbs home, with nothing.
    let mut game = game;
    climb_out(&mut game);
    fx.finish(&mut c, game);
    assert_eq!(c.pool, Pool::new(7));
    assert_eq!(set(&c).fuel_milli, 0, "`finish_descent` moves no fuel");
}
