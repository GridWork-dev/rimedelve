//! The three quality tiers (full, reduced, low) as plain data. Each setting a pass reads is a field
//! of [`Tier`], so no pass branches on a tier's name.

/// How the cell pass picks a glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphChoice {
    /// Per-material fixed glyph, or the lit-shape fit over the 6-zone vector (full and
    /// reduced; reduced has fewer candidates, see `Tier::fit_levels`).
    Fit,
    /// Fixed glyphs only: a brightness ramp plus edges (low).
    Ramp,
}

/// The settings of a tier. Every field is plain data; nothing here is computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tier {
    /// The tier's name: "full", "reduced" or "low". The shadow settings of the tier are looked up
    /// by it (`ShadowTier::for_name`).
    pub name: &'static str,
    /// G-buffer samples per cell, across and down.
    pub samples: (u32, u32),
    /// How the cell pass picks a glyph.
    pub glyph_choice: GlyphChoice,
    /// How many weight levels either side of the albedo-picked level the glyph fit may use. Full
    /// has 1; reduced has 0, so its fit has fewer candidates; low has 0, which `Ramp` does not use.
    /// Only a fixed-glyph material uses it: a lit-shape material's window is 0 in every tier
    /// (`CandTable::build`).
    pub fit_levels: u32,
    /// Whether the zone vectors are smoothed over time with history. On for full and reduced. Off
    /// for low: low draws a brightness ramp, not a fitted shape, so there is no shape to keep
    /// steady, and the history reads and writes cost bandwidth the weakest adapters lack.
    pub history: bool,
    /// Whether the clarity pass runs (full only). It pushes ink and background further apart where
    /// the picture is dark.
    pub clarity: bool,
}

/// The full tier: 6 x 12 samples a cell, glyphs fitted to the light with the most candidates, and
/// clarity.
pub const FULL: Tier = Tier {
    name: "full",
    samples: (6, 12),
    glyph_choice: GlyphChoice::Fit,
    fit_levels: 1,
    history: true,
    clarity: true,
};

/// The reduced tier: 4 x 6 samples a cell, glyphs fitted with fewer candidates, no clarity.
pub const REDUCED: Tier = Tier {
    name: "reduced",
    samples: (4, 6),
    glyph_choice: GlyphChoice::Fit,
    fit_levels: 0,
    history: true,
    clarity: false,
};

/// The low tier: 4 x 3 samples a cell (two in each of the 2 x 3 zones), fixed glyphs, no history
/// and no clarity.
pub const LOW: Tier = Tier {
    name: "low",
    samples: (4, 3),
    glyph_choice: GlyphChoice::Ramp,
    fit_levels: 0,
    history: false,
    clarity: false,
};

/// Most samples a cell may hold: the gather packs the reference sample's index in 7 bits.
pub const MAX_SAMPLES_PER_CELL: u32 = 128;

/// Zones across a cell (the gather's 2 x 3 zone vector).
const ZONES_ACROSS: u32 = 2;
/// Zones down a cell.
const ZONES_DOWN: u32 = 3;

impl Tier {
    /// Every tier, best first: full, reduced, low.
    pub const ALL: [Tier; 3] = [FULL, REDUCED, LOW];

    /// The tier with this name ("full", "reduced" or "low"), if there is one.
    pub fn by_name(name: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.name == name)
    }

    /// The next tier down (full to reduced to low), or `None` at the bottom or for a tier
    /// whose name is not one of the three. The watchdog only ever moves this way.
    pub fn lower(&self) -> Option<Tier> {
        match self.name {
            "full" => Some(REDUCED),
            "reduced" => Some(LOW),
            _ => None,
        }
    }

    /// Samples in one cell.
    pub fn samples_per_cell(&self) -> u32 {
        self.samples.0 * self.samples.1
    }

    /// Whether the gather can address every sample of a cell, and there are enough samples for
    /// every zone (2 across, 3 down) to hold at least one.
    pub fn is_valid(&self) -> bool {
        self.samples.0 >= ZONES_ACROSS
            && self.samples.1 >= ZONES_DOWN
            && self.samples_per_cell() <= MAX_SAMPLES_PER_CELL
    }

    /// How many of a cell's samples fall in each of the 2 x 3 zones, zone index
    /// `row * 2 + column`. Uses the gather shader's formula, in integer division:
    /// `zi = ((j * 3) / SSY) * 2 + (i * 2) / SSX`. A tier with a sample count of zero in either
    /// direction yields all zeros.
    #[cfg(test)]
    fn zone_samples(&self) -> [u32; 6] {
        let (ssx, ssy) = self.samples;
        let mut counts = [0u32; 6];
        if ssx == 0 || ssy == 0 {
            return counts;
        }
        for j in 0..ssy {
            for i in 0..ssx {
                let zi = ((j * ZONES_DOWN) / ssy) * ZONES_ACROSS + (i * ZONES_ACROSS) / ssx;
                if let Some(slot) = counts.get_mut(zi as usize) {
                    *slot += 1;
                }
            }
        }
        counts
    }

    /// The time budget for one whole frame, in milliseconds of wall time. The watchdog compares
    /// frame times with it. The numbers are rough targets for an Apple M4 Pro, not measurements. A
    /// tier with another name gets the full tier's budget, the loosest.
    pub fn budget_ms_wall(&self) -> f32 {
        match self.name {
            "reduced" => 3.0,
            "low" => 2.0,
            _ => 9.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_tier_is_valid_and_has_72_samples_a_cell() {
        assert!(FULL.is_valid());
        assert_eq!(FULL.samples_per_cell(), 72);
    }

    #[test]
    fn a_cell_the_gather_cannot_address_is_invalid() {
        let big = Tier {
            name: "big",
            samples: (12, 12),
            ..FULL
        };
        assert!(!big.is_valid(), "144 samples need more than 7 bits");
        let thin = Tier {
            name: "thin",
            samples: (1, 12),
            ..FULL
        };
        assert!(!thin.is_valid());
    }

    #[test]
    fn every_tier_is_valid() {
        for tier in Tier::ALL {
            assert!(tier.is_valid(), "{} is invalid", tier.name);
        }
        assert_eq!(REDUCED.samples_per_cell(), 24);
        assert_eq!(LOW.samples_per_cell(), 12);
    }

    #[test]
    fn by_name_round_trips_and_rejects_unknown_names() {
        for tier in Tier::ALL {
            assert_eq!(Tier::by_name(tier.name), Some(tier));
        }
        assert_eq!(Tier::by_name("full"), Some(FULL));
        assert_eq!(Tier::by_name("reduced"), Some(REDUCED));
        assert_eq!(Tier::by_name("low"), Some(LOW));
        assert_eq!(Tier::by_name("Full"), None);
        assert_eq!(Tier::by_name(""), None);
        assert_eq!(Tier::by_name("ultra"), None);
    }

    #[test]
    fn names_are_the_exact_strings_other_modules_look_up() {
        assert_eq!(FULL.name, "full");
        assert_eq!(REDUCED.name, "reduced");
        assert_eq!(LOW.name, "low");
    }

    #[test]
    fn lower_walks_full_reduced_low_then_stops() {
        assert_eq!(FULL.lower(), Some(REDUCED));
        assert_eq!(REDUCED.lower(), Some(LOW));
        assert_eq!(LOW.lower(), None);
    }

    #[test]
    fn all_is_ordered_best_first_with_falling_cost() {
        assert_eq!(Tier::ALL, [FULL, REDUCED, LOW]);
        for pair in Tier::ALL.windows(2) {
            assert!(pair[0].samples_per_cell() > pair[1].samples_per_cell());
            assert!(pair[0].budget_ms_wall() > pair[1].budget_ms_wall());
            assert_eq!(pair[0].lower(), Some(pair[1]));
        }
    }

    #[test]
    fn every_zone_is_non_empty_and_the_counts_sum_to_the_cell() {
        for tier in Tier::ALL {
            let zones = tier.zone_samples();
            for (zi, n) in zones.iter().enumerate() {
                assert!(*n > 0, "{} zone {zi} is empty", tier.name);
            }
            assert_eq!(zones.iter().sum::<u32>(), tier.samples_per_cell());
        }
    }

    #[test]
    fn zone_samples_match_the_shader_formula_by_hand() {
        assert_eq!(FULL.zone_samples(), [12; 6]);
        assert_eq!(REDUCED.zone_samples(), [4; 6]);
        assert_eq!(LOW.zone_samples(), [2; 6]);
    }

    #[test]
    fn a_zero_sample_tier_has_no_zone_samples() {
        let none = Tier {
            samples: (0, 12),
            ..FULL
        };
        assert_eq!(none.zone_samples(), [0; 6]);
        assert!(!none.is_valid());
    }

    #[test]
    fn the_frame_budgets_are_nine_three_and_two_milliseconds() {
        assert_eq!(FULL.budget_ms_wall(), 9.0);
        assert_eq!(REDUCED.budget_ms_wall(), 3.0);
        assert_eq!(LOW.budget_ms_wall(), 2.0);
    }

    #[test]
    fn the_full_tier_has_every_setting_at_its_highest() {
        assert_eq!(FULL.samples, (6, 12));
        assert_eq!(FULL.glyph_choice, GlyphChoice::Fit);
        assert_eq!(FULL.fit_levels, 1);
        let full = FULL;
        assert!(full.history);
        assert!(full.clarity);
    }

    #[test]
    fn the_reduced_tier_keeps_fitting_and_history_but_not_clarity() {
        assert_eq!(REDUCED.samples, (4, 6));
        assert_eq!(REDUCED.glyph_choice, GlyphChoice::Fit);
        assert_eq!(REDUCED.fit_levels, 0);
        let reduced = REDUCED;
        assert!(reduced.history);
        assert!(!reduced.clarity);
    }

    #[test]
    fn the_low_tier_has_fixed_glyphs_and_no_history_or_clarity() {
        assert_eq!(LOW.samples, (4, 3));
        assert_eq!(LOW.glyph_choice, GlyphChoice::Ramp);
        assert_eq!(LOW.fit_levels, 0);
        let low = LOW;
        assert!(!low.history);
        assert!(!low.clarity);
    }
}
