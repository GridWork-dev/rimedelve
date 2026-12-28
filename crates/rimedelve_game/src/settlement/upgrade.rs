//! The one upgrade, the deeper lantern: under the standard rules it costs 5 relics, once, and adds
//! 25 percent to a villager party's torch.
//!
//! The settlement keeps the stock of relics. A party that comes home adds what it found
//! ([`Settlement::add_relics`]), and `BuyUpgrade` spends from it, so the lantern can be bought only
//! when the stock holds its price. [`Settlement::departure_bonuses`] adds the lantern's percent to
//! the torchmakers'; it never raises a price.

use rimedelve_proto::Upgrade;
use rimedelve_world::Surface;

use super::{Settlement, SettlementError};
use crate::rules::Rules;

impl Settlement {
    /// Relics a party brought home join the stock. A count never wraps.
    pub fn add_relics(&mut self, found: u16) {
        self.relics = self.relics.saturating_add(u32::from(found));
    }

    /// Whether the player owns `upgrade`.
    pub fn owns(&self, upgrade: Upgrade) -> bool {
        match upgrade {
            Upgrade::Lantern => self.lantern,
        }
    }

    /// What `upgrade` costs, in relics.
    pub fn price(rules: &Rules, upgrade: Upgrade) -> u32 {
        match upgrade {
            Upgrade::Lantern => u32::from(rules.settlement.lantern.relics),
        }
    }

    /// Spends the relics and takes the upgrade, once. Returns whether it was bought: without
    /// enough relics, or when it is owned already, nothing is spent and nothing changes. A
    /// settlement used with other rules or another map is `WrongContent` and changes nothing.
    pub fn buy_upgrade(
        &mut self,
        rules: &Rules,
        surface: &Surface,
        upgrade: Upgrade,
    ) -> Result<bool, SettlementError> {
        self.check(rules, surface)?;
        let price = Settlement::price(rules, upgrade);
        if self.owns(upgrade) || self.relics < price {
            return Ok(false);
        }
        self.relics -= price;
        match upgrade {
            Upgrade::Lantern => self.lantern = true,
        }
        Ok(true)
    }
}
