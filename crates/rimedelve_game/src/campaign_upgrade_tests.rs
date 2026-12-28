//! The deeper lantern and the relic stock on the campaign. The fixture comes from
//! `campaign_surface_tests`.

use rimedelve_proto::{Job, SurfaceCommand, SurfaceEvent, Upgrade};

use crate::campaign_surface_tests::{Fx, rules_for_test_map, set};
use crate::campaign_tests::{climb_out, go, p};
use crate::rules::PartyKind;
use crate::settlement::{Bonuses, Settlement};

// ---- the upgrade ---------------------------------------------------------------------

const LANTERN: SurfaceCommand = SurfaceCommand::BuyUpgrade {
    upgrade: Upgrade::Lantern,
};

#[test]
fn buying_the_lantern_spends_five_relics_once() {
    let fx = Fx::new();
    let mut c = fx.settled();
    assert_eq!(Settlement::price(&fx.rules, Upgrade::Lantern), 5);
    c.settlement.as_mut().expect("a settlement").add_relics(12);
    assert!(!set(&c).owns(Upgrade::Lantern));
    assert_eq!(
        fx.apply(&mut c, LANTERN),
        [SurfaceEvent::UpgradeBought {
            upgrade: Upgrade::Lantern
        }]
    );
    assert_eq!(set(&c).relics, 7);
    assert!(set(&c).owns(Upgrade::Lantern));
    // Once: a second buy is denied and costs nothing.
    let before = c.clone();
    assert!(fx.apply(&mut c, LANTERN).is_empty());
    assert_eq!(c, before);
    assert_eq!(set(&c).relics, 7);
}

#[test]
fn not_enough_relics_is_denied_and_free() {
    let fx = Fx::new();
    let mut c = fx.settled();
    for relics in [0u16, 4] {
        let mut d = c.clone();
        d.settlement.as_mut().expect("a settlement").relics = 0;
        d.settlement
            .as_mut()
            .expect("a settlement")
            .add_relics(relics);
        let before = d.clone();
        assert!(fx.apply(&mut d, LANTERN).is_empty(), "{relics} relics");
        assert_eq!(d, before);
        assert!(!set(&d).owns(Upgrade::Lantern));
    }
    // Exactly five is enough and leaves none.
    c.settlement.as_mut().expect("a settlement").add_relics(5);
    assert_eq!(fx.apply(&mut c, LANTERN).len(), 1);
    assert_eq!(set(&c).relics, 0);
}

#[test]
fn the_lantern_adds_percent_to_every_villager_torch() {
    let fx = Fx::new();
    let mut c = fx.settled();
    let base = fx.rules.torch.start;
    let none = c.departure_bonuses(&fx.rules, PartyKind::Villagers);
    // With the torchmaker working: 10 percent. Bought: 25 more.
    assert_eq!(none.torch_percent, 10);
    c.settlement.as_mut().expect("a settlement").add_relics(5);
    fx.apply(&mut c, LANTERN);
    let with = c.departure_bonuses(&fx.rules, PartyKind::Villagers);
    assert_eq!(with.torch_percent, 35);
    assert_eq!(
        with.torch(base),
        u16::try_from(u32::from(base) * 135 / 100).expect("fits")
    );
    // Every villager torch: with the torchmaker's site empty the lantern still counts.
    for site in &mut c.settlement.as_mut().expect("a settlement").sites {
        if site.job == Job::Torchmaker {
            site.staffed = false;
        }
    }
    let lantern_only = c.departure_bonuses(&fx.rules, PartyKind::Villagers);
    assert_eq!(lantern_only.torch_percent, 25);
    assert_eq!(
        lantern_only.torch(base),
        u16::try_from(u32::from(base) * 125 / 100).expect("fits")
    );
}

#[test]
fn volunteers_do_not_get_the_lantern() {
    let fx = Fx::new();
    let mut c = fx.settled();
    c.settlement.as_mut().expect("a settlement").add_relics(5);
    fx.apply(&mut c, LANTERN);
    let volunteers = c.departure_bonuses(&fx.rules, PartyKind::Volunteers);
    assert_eq!(volunteers, Bonuses::NONE);
    assert_eq!(volunteers.torch(fx.rules.torch.start), fx.rules.torch.start);
}

#[test]
fn torchmaker_and_lantern_add_together() {
    // The percents add: 10 and 25 on a torch of 120 give 120 * 135 / 100 = 162, not
    // 120 * 1.10 * 1.25.
    let bonuses = Bonuses {
        torch_percent: 10 + 25,
        warmth_bonus: 0,
    };
    assert_eq!(bonuses.torch(120), 162);
    let multiplied = 120 * 110 / 100 * 125 / 100;
    assert_eq!(multiplied, 165);
    assert_ne!(bonuses.torch(120), multiplied);
    // The same through the rules: the torchmaker working, the lantern bought.
    let fx = Fx::new();
    let mut c = fx.settled();
    c.settlement.as_mut().expect("a settlement").add_relics(5);
    fx.apply(&mut c, LANTERN);
    assert_eq!(
        c.departure_bonuses(&fx.rules, PartyKind::Villagers)
            .torch(120),
        162
    );
    // No torch ever wraps.
    assert_eq!(
        Bonuses {
            torch_percent: u16::MAX,
            warmth_bonus: 0
        }
        .torch(u16::MAX),
        u16::MAX
    );
}

#[test]
fn relics_found_by_a_party_reach_the_stock_and_pay_for_the_lantern() {
    // Five relics on the lane. `finish_descent` only reports what came home; `return_home` adds
    // the relics to the settlement's stock, and here the test does that step itself.
    let fx = Fx::on(rules_for_test_map(&[]), "@ERRRRR....");
    let mut c = fx.settled();
    let mut g = fx.begin(&mut c, PartyKind::Villagers);
    go(&mut g, p(7, 1, 0));
    climb_out(&mut g);
    let report = c
        .finish_descent(&fx.content().content, g)
        .expect("finishes");
    assert_eq!(report.haul.relics, 5);
    assert_eq!(
        set(&c).relics,
        0,
        "nothing arrives before the return credits it"
    );
    c.settlement
        .as_mut()
        .expect("a settlement")
        .add_relics(report.haul.relics);
    assert_eq!(set(&c).relics, 5);
    assert_eq!(fx.apply(&mut c, LANTERN).len(), 1);
    assert_eq!(set(&c).relics, 0);
    assert!(set(&c).owns(Upgrade::Lantern));
}
