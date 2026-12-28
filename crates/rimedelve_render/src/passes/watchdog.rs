//! The frame-time watchdog: it lowers the picture quality when the graphics device is too slow.
//!
//! The scene is drawn at one of three quality tiers (full, reduced, low), and each tier has a time
//! budget for one frame. The caller reports every frame to [`Watchdog::observe`]. Once frames have
//! stayed over budget for two seconds, `observe` returns the next tier down, and the caller builds
//! its renderer again for that tier.
//!
//! - A frame counts as slow only when it is clearly over the budget ([`OVER_FACTOR`]). A single
//!   frame that is not slow clears the count, so only an unbroken run of slow frames drops a tier.
//! - On its own the watchdog only moves down. It never returns to a higher tier.
//! - A tier the player chose is pinned, and the watchdog leaves it alone.
//!
//! The watchdog has no clock and no access to the graphics device. The caller passes in every time,
//! so the tests at the end of this file need neither.
//!
//! The clients use it through [`TierGovernor`](super::tier_select::TierGovernor), which also picks
//! the tier a session starts on.

use super::tier::Tier;

/// How long frames must stay over budget before the watchdog drops a tier, in seconds.
pub const DROP_AFTER_S: f32 = 2.0;

/// The most one frame can add to the over-budget time, in seconds. After a hitch (a tab in the
/// background, a stalled swap chain, a debugger) the time since the last frame can be many seconds,
/// but that is one bad frame and not a long run of slow ones. With 0.25 s, it takes at least eight
/// slow frames in a row to drop a tier.
pub const MAX_OBSERVED_DT_S: f32 = 0.25;

/// A frame counts as over budget only when it takes longer than the tier's budget times this
/// factor. The budgets are meant for the average frame. A tier that runs close to its budget has
/// many single frames a little above it, and those must not drop the tier. The factor was chosen by
/// hand.
pub const OVER_FACTOR: f32 = 1.25;

/// Watches frame times and says when to drop to the next tier down. On its own it never raises a
/// tier, and it never goes below low.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Watchdog {
    /// The tier now in force.
    tier: Tier,
    /// Seconds of consecutive over-budget frames so far.
    over_s: f32,
    /// Whether the player chose the tier; a pinned watchdog never drops it.
    pinned: bool,
}

impl Watchdog {
    /// A watchdog for a session that starts on `tier`, not pinned.
    pub fn new(tier: Tier) -> Watchdog {
        Watchdog {
            tier,
            over_s: 0.0,
            pinned: false,
        }
    }

    /// The tier now in force.
    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// Whether the player's choice holds the tier.
    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// Reports one frame. `frame_ms` is the wall time it took in milliseconds, and `dt_s` is the
    /// time since the previous frame in seconds, of which at most [`MAX_OBSERVED_DT_S`] counts.
    ///
    /// A frame is slow when it takes longer than the tier's budget ([`Tier::budget_ms_wall`]) times
    /// [`OVER_FACTOR`]. When the slow frames in a row add up to [`DROP_AFTER_S`], the watchdog
    /// moves to the next tier down, clears the count and returns that tier. In every other case it
    /// returns `None`. It never drops a pinned tier or the lowest one.
    ///
    /// A frame that is not slow clears the count. A time that is negative or not finite is ignored:
    /// it neither counts nor clears.
    pub fn observe(&mut self, frame_ms: f32, dt_s: f32) -> Option<Tier> {
        if !frame_ms.is_finite() || frame_ms < 0.0 || !dt_s.is_finite() || dt_s < 0.0 {
            return None;
        }
        if self.pinned {
            return None;
        }
        if frame_ms <= self.tier.budget_ms_wall() * OVER_FACTOR {
            self.over_s = 0.0;
            return None;
        }
        self.over_s += dt_s.min(MAX_OBSERVED_DT_S);
        if self.over_s < DROP_AFTER_S {
            return None;
        }
        self.over_s = 0.0;
        let lower = self.tier.lower()?;
        self.tier = lower;
        Some(lower)
    }

    /// The player's choice: switches to `tier` and pins it. `observe` then returns `None` until
    /// [`Watchdog::unpin`] is called.
    pub fn override_tier(&mut self, tier: Tier) {
        self.tier = tier;
        self.pinned = true;
        self.over_s = 0.0;
    }

    /// Hands the tier back to the watchdog, with the count cleared.
    pub fn unpin(&mut self) {
        self.pinned = false;
        self.over_s = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passes::tier::{FULL, LOW, REDUCED};

    /// A frame time clearly over the full tier's threshold (9.0 * 1.25 = 11.25 ms).
    const SLOW_FULL_MS: f32 = 12.0;

    #[test]
    fn no_drop_before_two_seconds() {
        let mut w = Watchdog::new(FULL);
        for _ in 0..7 {
            assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
        }
        assert_eq!(w.tier(), FULL);
    }

    #[test]
    fn drops_to_the_next_tier_at_two_seconds_exactly_once() {
        let mut w = Watchdog::new(FULL);
        for _ in 0..7 {
            assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
        }
        assert_eq!(w.observe(SLOW_FULL_MS, 0.25), Some(REDUCED));
        assert_eq!(w.tier(), REDUCED);
        // The count restarted: the very next slow frame does not drop again.
        assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
    }

    /// Feeds slow frames of `ms` a quarter second apart for `seconds`, and returns the first
    /// drop, if any.
    fn slow_for(w: &mut Watchdog, ms: f32, seconds: f32) -> Option<Tier> {
        (0..(seconds / 0.25).round() as u32).find_map(|_| w.observe(ms, 0.25))
    }

    #[test]
    fn one_long_frame_is_a_hitch_and_never_drops_a_tier() {
        // one 2 s hitch (a tab in the background, a stalled swap chain) is one bad frame
        let mut w = Watchdog::new(FULL);
        assert_eq!(w.observe(SLOW_FULL_MS, 2.0), None);
        assert_eq!(w.observe(SLOW_FULL_MS, 2.5), None);
        assert_eq!(w.observe(SLOW_FULL_MS, 1.0e9), None);
        assert_eq!(w.tier(), FULL);
        // each counts as one capped step of a quarter second: eight of them make two seconds
        let mut w = Watchdog::new(FULL);
        for _ in 0..7 {
            assert_eq!(w.observe(SLOW_FULL_MS, 60.0), None);
        }
        assert_eq!(
            w.observe(SLOW_FULL_MS, 60.0),
            Some(REDUCED),
            "eight capped steps"
        );
    }

    #[test]
    fn a_good_frame_resets_the_count() {
        let mut w = Watchdog::new(FULL);
        for _ in 0..7 {
            assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
        }
        assert_eq!(w.observe(5.0, 0.25), None);
        for _ in 0..7 {
            assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
        }
        assert_eq!(w.tier(), FULL);
        assert_eq!(w.observe(SLOW_FULL_MS, 0.25), Some(REDUCED));
    }

    #[test]
    fn a_frame_over_budget_but_inside_the_margin_does_not_count() {
        let mut w = Watchdog::new(FULL);
        // 10 ms is over the 9.0 budget but under 11.25.
        for _ in 0..100 {
            assert_eq!(w.observe(10.0, 0.25), None);
        }
        assert_eq!(w.tier(), FULL);
    }

    #[test]
    fn a_frame_at_the_threshold_is_not_slow_and_one_just_over_it_is() {
        let mut w = Watchdog::new(REDUCED);
        let at = REDUCED.budget_ms_wall() * OVER_FACTOR;
        assert_eq!(
            slow_for(&mut w, at, 5.0),
            None,
            "at the threshold is not over"
        );
        assert_eq!(slow_for(&mut w, at + 0.01, 5.0), Some(LOW));
    }

    #[test]
    fn walks_down_one_tier_at_a_time_using_each_tiers_own_budget() {
        let mut w = Watchdog::new(FULL);
        assert_eq!(slow_for(&mut w, 12.0, 2.0), Some(REDUCED));
        // 12 ms is far over reduced's 3.0 ms too.
        assert_eq!(slow_for(&mut w, 12.0, 2.0), Some(LOW));
        assert_eq!(w.tier(), LOW);
    }

    #[test]
    fn never_raises_a_tier() {
        let mut w = Watchdog::new(LOW);
        for _ in 0..100 {
            assert_eq!(w.observe(0.1, 1.0), None);
        }
        assert_eq!(w.tier(), LOW);
        let mut w = Watchdog::new(REDUCED);
        for _ in 0..100 {
            assert_eq!(w.observe(0.1, 1.0), None);
        }
        assert_eq!(w.tier(), REDUCED);
    }

    #[test]
    fn the_bottom_tier_stays() {
        let mut w = Watchdog::new(LOW);
        for _ in 0..20 {
            assert_eq!(w.observe(100.0, 1.0), None);
        }
        assert_eq!(w.tier(), LOW);
    }

    #[test]
    fn a_pinned_watchdog_never_drops() {
        let mut w = Watchdog::new(FULL);
        w.override_tier(REDUCED);
        assert!(w.is_pinned());
        assert_eq!(w.tier(), REDUCED);
        for _ in 0..100 {
            assert_eq!(w.observe(100.0, 1.0), None);
        }
        assert_eq!(w.tier(), REDUCED);
    }

    #[test]
    fn override_can_pick_a_higher_tier_and_unpin_resumes_watching() {
        let mut w = Watchdog::new(LOW);
        w.override_tier(FULL);
        assert_eq!(w.tier(), FULL);
        assert_eq!(slow_for(&mut w, 100.0, 5.0), None);
        w.unpin();
        assert!(!w.is_pinned());
        assert_eq!(slow_for(&mut w, 100.0, 5.0), Some(REDUCED));
    }

    #[test]
    fn override_and_unpin_clear_the_count() {
        let mut w = Watchdog::new(FULL);
        for _ in 0..7 {
            assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
        }
        w.override_tier(FULL);
        w.unpin();
        assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
    }

    #[test]
    fn bad_input_is_ignored() {
        let mut w = Watchdog::new(FULL);
        for _ in 0..7 {
            assert_eq!(w.observe(SLOW_FULL_MS, 0.25), None);
        }
        // None of these counts, clears or drops.
        assert_eq!(w.observe(f32::NAN, 10.0), None);
        assert_eq!(w.observe(f32::INFINITY, 10.0), None);
        assert_eq!(w.observe(f32::NEG_INFINITY, 10.0), None);
        assert_eq!(w.observe(-1.0, 10.0), None);
        assert_eq!(w.observe(SLOW_FULL_MS, f32::NAN), None);
        assert_eq!(w.observe(SLOW_FULL_MS, f32::INFINITY), None);
        assert_eq!(w.observe(SLOW_FULL_MS, -1.0), None);
        assert_eq!(w.tier(), FULL);
        // The count from before survives: one more slow quarter second drops.
        assert_eq!(w.observe(SLOW_FULL_MS, 0.25), Some(REDUCED));
    }
}
