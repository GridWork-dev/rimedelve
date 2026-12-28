//! The party as one unit of three members: their warmth, who takes a blow,
//! and what the party can do given who still stands. The combination rule
//! (how three members act as one) is [`profile`], in one place.

use rimedelve_proto::{Outcome, Role};

use crate::rules::{PartyKind, PartyRules, Rules, Strikes, TorchRules};

/// One member's warmth. At 0 the member is down and adds nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    pub warmth: u8,
    pub max: u8,
}

/// The three members, front to back: Guard, Scout, Torchbearer. A component
/// on the party entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Members(pub [Member; 3]);

impl Members {
    /// Members at full warmth, in front-to-back order.
    pub fn new(warmth: [u8; 3]) -> Members {
        Members(warmth.map(|w| Member { warmth: w, max: w }))
    }

    pub fn standing(&self, role: Role) -> bool {
        self.0[role.index()].warmth > 0
    }

    pub fn all_down(&self) -> bool {
        self.0.iter().all(|m| m.warmth == 0)
    }

    /// Who takes a blow: the first standing member front to back, or the last
    /// standing one. `None` when all are down.
    pub fn target(&self, strikes: Strikes) -> Option<Role> {
        let mut standing = Role::ALL.iter().copied().filter(|&r| self.standing(r));
        match strikes {
            Strikes::Front => standing.next(),
            Strikes::Back => standing.next_back(),
        }
    }

    /// Takes `damage` from a member, never below 0; returns the warmth left.
    pub fn wound(&mut self, role: Role, damage: u8) -> u8 {
        let member = &mut self.0[role.index()];
        member.warmth = member.warmth.saturating_sub(damage);
        member.warmth
    }
}

/// What the party can do right now, from who stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    /// Damage of a blow.
    pub strike: u8,
    /// Whether thermal sight works.
    pub thermal: bool,
    /// Whether the party can tell which enemies have noticed it.
    pub awareness: bool,
    /// Light level at the party's cell while the torch burns, however little
    /// fuel is left.
    pub light: u8,
}

/// The combination rule. The Guard lands the blow, the Scout makes thermal
/// sight and awareness work, the Torchbearer lights the torch to full
/// strength. A member who is down adds nothing.
pub fn profile(members: &Members, party: &PartyRules, torch: &TorchRules) -> Profile {
    Profile {
        strike: if members.standing(Role::Guard) {
            party.strike
        } else {
            party.bare_strike
        },
        thermal: members.standing(Role::Scout),
        awareness: members.standing(Role::Scout),
        light: if members.standing(Role::Torchbearer) {
            torch.light
        } else {
            torch.light_dim
        },
    }
}

/// Villagers at work in the settlement, for a game with no campaign. The three
/// members of a villager party are away while the descent goes on and lost if it
/// freezes; they are home once they have climbed out. Volunteers never count.
pub fn workers_home(rules: &Rules, kind: PartyKind, outcome: Outcome) -> u16 {
    let start = rules.villagers.start;
    match (kind, outcome) {
        (PartyKind::Volunteers, _) | (PartyKind::Villagers, Outcome::Extracted) => start,
        (PartyKind::Villagers, Outcome::Ongoing | Outcome::Frozen) => start.saturating_sub(3),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standard() -> Rules {
        Rules::standard().expect("standard rules")
    }

    fn members(warmth: [u8; 3]) -> Members {
        Members::new(warmth)
    }

    #[test]
    fn members_start_from_the_party_rules() {
        let rules = standard();
        let villagers = Members::new(rules.party(PartyKind::Villagers).warmth);
        let warmth: Vec<u8> = villagers.0.iter().map(|m| m.warmth).collect();
        assert_eq!(warmth, [6, 4, 4]);
        assert_eq!(villagers.0.map(|m| m.max), [6, 4, 4]);
        let volunteers = Members::new(rules.party(PartyKind::Volunteers).warmth);
        assert_eq!(volunteers.0.map(|m| m.warmth), [3, 3, 3]);
    }

    #[test]
    fn target_is_front_first_or_back_first() {
        let all = members([6, 4, 4]);
        assert_eq!(all.target(Strikes::Front), Some(Role::Guard));
        assert_eq!(all.target(Strikes::Back), Some(Role::Torchbearer));
        let guard_down = members([0, 4, 4]);
        assert_eq!(guard_down.target(Strikes::Front), Some(Role::Scout));
        assert_eq!(guard_down.target(Strikes::Back), Some(Role::Torchbearer));
        let only_guard = members([6, 0, 0]);
        assert_eq!(only_guard.target(Strikes::Back), Some(Role::Guard));
        assert_eq!(only_guard.target(Strikes::Front), Some(Role::Guard));
        let none = members([0, 0, 0]);
        assert_eq!(none.target(Strikes::Front), None);
        assert_eq!(none.target(Strikes::Back), None);
        assert!(none.all_down());
        assert!(!only_guard.all_down());
    }

    #[test]
    fn wound_saturates_at_zero() {
        let mut m = members([6, 4, 4]);
        assert_eq!(m.wound(Role::Guard, 2), 4);
        assert_eq!(m.wound(Role::Guard, 9), 0);
        assert_eq!(m.wound(Role::Guard, 1), 0);
        assert!(!m.standing(Role::Guard));
        assert!(m.standing(Role::Scout));
        assert_eq!(m.0[Role::Guard.index()].max, 6, "max does not move");
        assert_eq!(m.wound(Role::Scout, u8::MAX), 0);
    }

    #[test]
    fn profile_follows_who_stands() {
        let rules = standard();
        let villagers = rules.party(PartyKind::Villagers);
        let p = profile(&members([6, 4, 4]), villagers, &rules.torch);
        assert_eq!(
            p,
            Profile {
                strike: 3,
                thermal: true,
                awareness: true,
                light: 6
            }
        );
        let p = profile(&members([0, 4, 4]), villagers, &rules.torch);
        assert_eq!(p.strike, 1, "the Guard is down");
        assert!(p.thermal && p.awareness && p.light == 6);
        let p = profile(&members([6, 0, 4]), villagers, &rules.torch);
        assert!(!p.thermal && !p.awareness, "the Scout is down");
        assert_eq!((p.strike, p.light), (3, 6));
        let p = profile(&members([6, 4, 0]), villagers, &rules.torch);
        assert_eq!(p.light, 3, "the Torchbearer is down");
        assert!(p.thermal);
        let volunteers = rules.party(PartyKind::Volunteers);
        let p = profile(&members([3, 3, 3]), volunteers, &rules.torch);
        assert_eq!(p.strike, 2);
    }

    #[test]
    fn workers_home_never_reaches_zero() {
        let rules = standard();
        for kind in [PartyKind::Villagers, PartyKind::Volunteers] {
            for outcome in [Outcome::Ongoing, Outcome::Extracted, Outcome::Frozen] {
                assert!(
                    workers_home(&rules, kind, outcome) >= 4,
                    "{kind:?} {outcome:?}"
                );
            }
        }
        let v = PartyKind::Villagers;
        assert_eq!(workers_home(&rules, v, Outcome::Ongoing), 4);
        assert_eq!(workers_home(&rules, v, Outcome::Frozen), 4);
        assert_eq!(workers_home(&rules, v, Outcome::Extracted), 7);
        for outcome in [Outcome::Ongoing, Outcome::Extracted, Outcome::Frozen] {
            assert_eq!(workers_home(&rules, PartyKind::Volunteers, outcome), 7);
        }
    }
}
