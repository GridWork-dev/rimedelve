//! The keep-home floor with a settlement attached: a frozen party of three never leaves fewer
//! workers than the floor, and every worker at home is on a site while any site is open, through
//! every begin, freeze, finish and abandon. `frozen_tests` runs such sequences without a
//! settlement; this test runs them with one, over 4, 7, 9 and 12 starting villagers and a floor of
//! 1 to 3.

use rimedelve_proto::{Command, SurfaceCommand};

use crate::campaign::{Campaign, DescentError, SendError};
use crate::campaign_surface_tests::{Fx, rules_for_test_map, set};
use crate::campaign_tests::{SplitMix64, climb_out, freeze, go, no_enemies, p};
use crate::rules::PartyKind;

/// The staffing is what the pool gives, the pool adds up and the floor holds.
fn holds(c: &Campaign, keep: u16) {
    let s = set(c);
    let workers = c.workers();
    assert_eq!(
        s.staffed_count(),
        usize::from(workers).min(7),
        "{:?}",
        c.pool
    );
    let flags: Vec<bool> = s.sites.iter().map(|site| site.staffed).collect();
    assert_eq!(s.staffing_for(workers), flags, "{:?}", c.pool);
    assert_eq!(
        c.pool.home + c.pool.out + c.pool.frozen,
        c.pool.start,
        "{:?}",
        c.pool
    );
    // A frozen party never leaves fewer workers than the floor.
    assert!(workers >= keep, "{:?} under a floor of {keep}", c.pool);
}

#[test]
fn staffing_follows_the_pool_through_every_start_and_floor() {
    let mut sent = 0;
    let mut refused = 0;
    let mut frozen = 0;
    let mut recovered = 0;
    for start in [4_u16, 7, 9, 12] {
        for keep in 1_u16..=3 {
            let rules = rules_for_test_map(&[
                ("start = 7", &format!("start = {start}")),
                ("keep_home = 2", &format!("keep_home = {keep}")),
            ]);
            let fx = Fx::on(rules, "@E..F.R....");
            let content = fx.content().content;
            let mut c = fx.campaign();
            assert_eq!(c.workers(), start);
            assert_eq!(set(&c).staffed_count(), usize::from(start).min(7));
            holds(&c, keep);
            let mut rng = SplitMix64(u64::from(start) * 10 + u64::from(keep));
            for round in 0..30 {
                if round % 6 == 5 {
                    fx.apply(&mut c, SurfaceCommand::Tick);
                    holds(&c, keep);
                }
                let before = c.clone();
                let kind = match rng.below(6) {
                    0..=3 => PartyKind::Villagers,
                    _ => PartyKind::Volunteers,
                };
                let begun = c.begin_descent(&content, kind, no_enemies());
                let mut game = match begun {
                    Ok(game) => game,
                    Err(e) => {
                        // A refused send changes nothing, the staffing included.
                        assert_eq!(
                            e,
                            DescentError::Send(SendError::KeepHome {
                                home: before.pool.home,
                                floor: keep
                            })
                        );
                        assert_eq!(c, before);
                        refused += 1;
                        continue;
                    }
                };
                sent += 1;
                holds(&c, keep);
                match (kind, rng.below(4)) {
                    (PartyKind::Villagers, 0) => {
                        go(&mut game, p(7, 1, 0));
                        climb_out(&mut game);
                    }
                    (PartyKind::Villagers, 1) => {
                        go(&mut game, p(7, 1, 0));
                        freeze(&mut game);
                        frozen += 1;
                    }
                    (_, 2) => {
                        // Dropped: the party is home and nothing is recorded.
                        drop(game);
                        assert!(c.abandon());
                        holds(&c, keep);
                        // Giving a game up is a new descent attempt, so the settlement's attempt
                        // moves by exactly one and nothing else does.
                        let mut undone = before.clone();
                        undone.settlement.as_mut().expect("a settlement").attempt += 1;
                        assert_eq!(c, undone, "start {start} floor {keep}");
                        continue;
                    }
                    (_, 3) => {
                        // Finished while still ongoing: void as well.
                        go(&mut game, p(5, 1, 0));
                        c.finish_descent(&content, game).expect("finishes");
                        holds(&c, keep);
                        assert_eq!(c, before, "start {start} floor {keep}");
                        continue;
                    }
                    _ => {
                        // Volunteers: a rescue when a villager party lies frozen, else a climb.
                        go(&mut game, p(7, 1, 0));
                        if c.pool.frozen > 0 {
                            assert!(game.apply(Command::Thaw).len() > 1, "the thaw works");
                        }
                        climb_out(&mut game);
                    }
                }
                let report = c.finish_descent(&content, game).expect("finishes");
                recovered += usize::from(report.recovered);
                holds(&c, keep);
            }
        }
    }
    // The runs sent, refused, froze and rescued at least one party.
    assert!(sent > 0 && refused > 0 && frozen > 0 && recovered > 0);
}
