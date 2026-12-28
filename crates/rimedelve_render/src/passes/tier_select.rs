//! Which tier a session starts on, and the watchdog that moves it down.
//!
//! The adapter's kind and vendor pick the starting tier: full for Apple Silicon and discrete GPUs,
//! reduced for integrated and software adapters, low for handhelds and the weakest adapters. The
//! frame-time watchdog then drops a tier after two seconds of frames over budget, and never raises
//! one. The player can fix the tier with `--tier` or, in the browser, with `?tier=`; that choice
//! holds for the session and is not saved. The tiers for weak hardware are guesses, not the result
//! of measurements.
//!
//! [`select`] is pure: it reads plain facts about the adapter ([`AdapterFacts`]), so the tests can
//! check every line of the mapping on any machine. [`TierGovernor`] holds the choice for a session:
//! the tier now in force, the watchdog, and the player's override.

use super::tier::{FULL, LOW, REDUCED, Tier};
use super::watchdog::Watchdog;

/// The kind of adapter, from `wgpu::DeviceType` or, in a browser, from what WebGPU exposes. A
/// browser says only whether the adapter is a software one, so the page passes
/// [`AdapterKind::Software`] or [`AdapterKind::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterKind {
    /// A discrete GPU.
    Discrete,
    /// An integrated GPU (Apple Silicon reports this too; see [`select`]).
    Integrated,
    /// A software rasteriser (SwiftShader, llvmpipe, the CPU adapter).
    Software,
    /// The adapter says nothing about its kind (a browser, a virtual GPU, `Other`).
    Unknown,
}

impl AdapterKind {
    /// The kind of a native adapter.
    pub fn from_device_type(device_type: wgpu::DeviceType) -> AdapterKind {
        match device_type {
            wgpu::DeviceType::DiscreteGpu => AdapterKind::Discrete,
            wgpu::DeviceType::IntegratedGpu => AdapterKind::Integrated,
            wgpu::DeviceType::Cpu => AdapterKind::Software,
            wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => AdapterKind::Unknown,
        }
    }
}

/// What the choice reads of an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterFacts<'a> {
    /// The kind.
    pub kind: AdapterKind,
    /// The PCI vendor id, 0 when unknown (a browser gives a name, not an id).
    pub vendor: u32,
    /// The adapter's name or description, any case.
    pub name: &'a str,
}

impl<'a> AdapterFacts<'a> {
    /// The facts of a native adapter's `get_info`.
    pub fn of(info: &'a wgpu::AdapterInfo) -> AdapterFacts<'a> {
        AdapterFacts {
            kind: AdapterKind::from_device_type(info.device_type),
            vendor: info.vendor,
            name: &info.name,
        }
    }
}

/// PCI vendor id of Apple.
pub const VENDOR_APPLE: u32 = 0x106B;
/// PCI vendor id of NVIDIA.
pub const VENDOR_NVIDIA: u32 = 0x10DE;

fn has(name: &str, needles: &[&str]) -> bool {
    let lower = name.to_ascii_lowercase();
    needles.iter().any(|n| lower.contains(n))
}

/// Handhelds and the weakest adapters: the Steam Deck's APU (Van Gogh, "AMD Custom GPU 0405", the
/// OLED model's 0932) and the mobile and single-board GPUs. The list is a guess, not the result of
/// measurements. A name it misses lands on the tier its kind picks (reduced for integrated), and
/// the watchdog still walks down from there.
const WEAKEST: [&str; 8] = [
    "van gogh",
    "custom gpu 0405",
    "custom gpu 0932",
    "steam deck",
    "mali",
    "adreno",
    "powervr",
    "videocore",
];

/// The software adapters' names, for a browser that says only a name.
const SOFTWARE: [&str; 4] = ["swiftshader", "llvmpipe", "software", "lavapipe"];

/// The tier a session starts on. The first line that fits decides:
///
/// 1. a handheld or one of the weakest adapters: low;
/// 2. a software adapter: reduced (the window and the web page never build the scene on one but
///    draw the CPU view);
/// 3. Apple Silicon (vendor 0x106B or a name starting `Apple`): full, although it reports itself as
///    an integrated GPU;
/// 4. a discrete GPU: full;
/// 5. an integrated GPU: reduced;
/// 6. an adapter that says nothing about its kind (a browser): full for NVIDIA, which is
///    discrete in practice, and reduced for everything else. The browser defaults to reduced
///    because it cannot tell an integrated Radeon from a discrete one.
pub fn select(facts: &AdapterFacts<'_>) -> Tier {
    if has(facts.name, &WEAKEST) {
        return LOW;
    }
    if facts.kind == AdapterKind::Software || has(facts.name, &SOFTWARE) {
        return REDUCED;
    }
    let apple = facts.vendor == VENDOR_APPLE
        || facts
            .name
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("apple");
    if apple {
        return FULL;
    }
    match facts.kind {
        AdapterKind::Discrete => FULL,
        AdapterKind::Integrated => REDUCED,
        AdapterKind::Unknown if facts.vendor == VENDOR_NVIDIA => FULL,
        AdapterKind::Unknown | AdapterKind::Software => REDUCED,
    }
}

/// The tier in force for a session: starts on [`select`]'s pick, the watchdog drops it, the
/// player's override holds it. Pure: a front end gives it each frame's time and the time since
/// the last one, and it says when to rebuild the renderer for another tier.
///
/// The window and the web page draw when something changed, not in a steady loop, so the time
/// between two pictures is not a frame time. They time the burst of frames drawn for one change
/// instead and hand it to [`TierGovernor::observe_burst`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TierGovernor {
    watchdog: Watchdog,
    /// What the adapter picked, whatever the tier is now.
    picked: Tier,
}

impl TierGovernor {
    /// A session on `facts`' adapter, or on the player's choice when there is one.
    pub fn new(facts: &AdapterFacts<'_>, player_choice: Option<Tier>) -> TierGovernor {
        let picked = select(facts);
        let mut watchdog = Watchdog::new(picked);
        if let Some(tier) = player_choice {
            watchdog.override_tier(tier);
        }
        TierGovernor { watchdog, picked }
    }

    /// The tier now in force.
    pub fn tier(&self) -> Tier {
        self.watchdog.tier()
    }

    /// The tier the adapter picked at the start.
    pub fn picked(&self) -> Tier {
        self.picked
    }

    /// Whether the player's choice holds the tier.
    pub fn is_pinned(&self) -> bool {
        self.watchdog.is_pinned()
    }

    /// One frame's time (see [`Watchdog::observe`]). `Some(tier)`: the tier dropped and the
    /// renderer is to be rebuilt for it.
    pub fn observe(&mut self, frame_ms: f32, dt_s: f32) -> Option<Tier> {
        self.watchdog.observe(frame_ms, dt_s)
    }

    /// A burst of `frames` frames drawn together that took `elapsed_ms` of wall time, until the GPU
    /// had finished them. (The clients redraw a changed picture until it settles, up to 40 frames,
    /// and time the whole burst.) Every frame counts as an equal share of the time, as its frame
    /// time and as the time since the frame before. `Some(tier)` at the first frame that makes the
    /// watchdog drop; the rest of the burst is then not counted, as the renderer is about to be
    /// rebuilt. A burst of no frames, or of a time that is negative or not finite, counts for
    /// nothing.
    pub fn observe_burst(&mut self, frames: u32, elapsed_ms: f32) -> Option<Tier> {
        if frames == 0 || !elapsed_ms.is_finite() || elapsed_ms < 0.0 {
            return None;
        }
        let each = elapsed_ms / frames as f32;
        for _ in 0..frames {
            if let Some(tier) = self.observe(each, each / 1000.0) {
                return Some(tier);
            }
        }
        None
    }

    /// The player picks a tier: it is held until [`TierGovernor::release`].
    pub fn choose(&mut self, tier: Tier) {
        self.watchdog.override_tier(tier);
    }

    /// The player hands the tier back to the watchdog.
    pub fn release(&mut self) {
        self.watchdog.unpin();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(kind: AdapterKind, vendor: u32, name: &str) -> AdapterFacts<'_> {
        AdapterFacts { kind, vendor, name }
    }

    #[test]
    fn apple_silicon_is_full_though_it_reports_an_integrated_gpu() {
        let m4 = facts(AdapterKind::Integrated, VENDOR_APPLE, "Apple M4 Pro");
        assert_eq!(select(&m4), FULL);
        // a browser says the name only
        let web = facts(AdapterKind::Unknown, 0, "Apple M2");
        assert_eq!(select(&web), FULL);
        let by_name = facts(AdapterKind::Integrated, 0, "  apple m1");
        assert_eq!(select(&by_name), FULL);
    }

    #[test]
    fn a_discrete_gpu_is_full_and_an_integrated_one_reduced() {
        let rtx = facts(
            AdapterKind::Discrete,
            VENDOR_NVIDIA,
            "NVIDIA GeForce RTX 4070",
        );
        assert_eq!(select(&rtx), FULL);
        let radeon = facts(AdapterKind::Discrete, 0x1002, "AMD Radeon RX 7800 XT");
        assert_eq!(select(&radeon), FULL);
        let uhd = facts(AdapterKind::Integrated, 0x8086, "Intel(R) UHD Graphics 630");
        assert_eq!(select(&uhd), REDUCED);
        let iris = facts(
            AdapterKind::Integrated,
            0x8086,
            "Intel(R) Iris(R) Xe Graphics",
        );
        assert_eq!(select(&iris), REDUCED);
        let vega = facts(AdapterKind::Integrated, 0x1002, "AMD Radeon Graphics");
        assert_eq!(select(&vega), REDUCED);
    }

    #[test]
    fn the_steam_deck_and_the_weakest_adapters_are_low() {
        for name in [
            "AMD Custom GPU 0405 (RADV VANGOGH)",
            "AMD Custom GPU 0932",
            "AMD Radeon Graphics (Van Gogh)",
            "Valve Steam Deck",
            "Mali-G610",
            "Adreno (TM) 740",
            "PowerVR Rogue",
            "V3D 7.1 (VideoCore)",
        ] {
            let f = facts(AdapterKind::Integrated, 0x1002, name);
            assert_eq!(select(&f), LOW, "{name}");
        }
    }

    #[test]
    fn a_weak_name_beats_the_apple_and_discrete_rules() {
        let f = facts(AdapterKind::Discrete, VENDOR_APPLE, "Apple Mali-ish");
        assert_eq!(select(&f), LOW);
    }

    #[test]
    fn a_software_adapter_is_reduced_by_kind_or_by_name() {
        assert_eq!(
            select(&facts(AdapterKind::Software, 0, "llvmpipe")),
            REDUCED
        );
        assert_eq!(
            select(&facts(AdapterKind::Unknown, 0, "Google SwiftShader Device")),
            REDUCED
        );
        // a software adapter with an Apple-like name still is software
        assert_eq!(
            select(&facts(
                AdapterKind::Software,
                VENDOR_APPLE,
                "Apple Software Renderer"
            )),
            REDUCED
        );
    }

    #[test]
    fn a_browser_that_gives_no_kind_is_reduced_unless_apple_or_nvidia() {
        let intel = facts(AdapterKind::Unknown, 0, "Intel Mesa Graphics");
        assert_eq!(select(&intel), REDUCED);
        let amd = facts(AdapterKind::Unknown, 0x1002, "AMD Radeon");
        assert_eq!(select(&amd), REDUCED);
        let nv = facts(AdapterKind::Unknown, VENDOR_NVIDIA, "NVIDIA");
        assert_eq!(select(&nv), FULL);
        let nothing = facts(AdapterKind::Unknown, 0, "");
        assert_eq!(select(&nothing), REDUCED);
    }

    #[test]
    fn every_device_type_has_a_kind() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other, VirtualGpu};
        assert_eq!(
            AdapterKind::from_device_type(DiscreteGpu),
            AdapterKind::Discrete
        );
        assert_eq!(
            AdapterKind::from_device_type(IntegratedGpu),
            AdapterKind::Integrated
        );
        assert_eq!(AdapterKind::from_device_type(Cpu), AdapterKind::Software);
        assert_eq!(
            AdapterKind::from_device_type(VirtualGpu),
            AdapterKind::Unknown
        );
        assert_eq!(AdapterKind::from_device_type(Other), AdapterKind::Unknown);
    }

    #[test]
    fn the_selection_never_picks_a_tier_outside_the_three() {
        for kind in [
            AdapterKind::Discrete,
            AdapterKind::Integrated,
            AdapterKind::Software,
            AdapterKind::Unknown,
        ] {
            for vendor in [0, VENDOR_APPLE, VENDOR_NVIDIA, 0x1002, 0x8086] {
                for name in ["", "x", "Apple", "Mali", "swiftshader"] {
                    let t = select(&facts(kind, vendor, name));
                    assert!(Tier::ALL.contains(&t), "{kind:?} {vendor:#x} {name}");
                }
            }
        }
    }

    #[test]
    fn the_governor_starts_on_the_pick_and_drops_one_tier_at_a_time() {
        let m4 = facts(AdapterKind::Integrated, VENDOR_APPLE, "Apple M4 Pro");
        let mut g = TierGovernor::new(&m4, None);
        assert_eq!(g.tier(), FULL);
        assert_eq!(g.picked(), FULL);
        assert!(!g.is_pinned());
        let mut drops = Vec::new();
        for _ in 0..40 {
            if let Some(t) = g.observe(100.0, 0.25) {
                drops.push(t);
            }
        }
        assert_eq!(drops, vec![REDUCED, LOW], "walks down and stops at low");
        assert_eq!(g.tier(), LOW);
        assert_eq!(g.picked(), FULL, "the pick stays what the adapter chose");
    }

    #[test]
    fn slow_bursts_downgrade_after_two_seconds_and_never_past_a_pinned_choice() {
        let m4 = facts(AdapterKind::Integrated, VENDOR_APPLE, "Apple M4 Pro");
        // frames of 300 ms each: eight of them, each counted as at most 250 ms, make two seconds
        let mut g = TierGovernor::new(&m4, None);
        assert_eq!(g.observe_burst(7, 2100.0), None, "seven frames are 1.75 s");
        assert_eq!(g.tier(), FULL);
        assert_eq!(
            g.observe_burst(1, 300.0),
            Some(REDUCED),
            "the eighth makes two seconds"
        );
        assert_eq!(g.tier(), REDUCED);
        // the count restarted: a short burst does not drop again
        assert_eq!(g.observe_burst(2, 600.0), None);
        // one long burst walks one tier, then the next burst walks the next
        assert_eq!(g.observe_burst(20, 6000.0), Some(LOW));
        assert_eq!(g.observe_burst(40, 40_000.0), None, "low is the bottom");
        assert_eq!(g.tier(), LOW);

        // the player's explicit choice is pinned: no burst moves it
        let mut pinned = TierGovernor::new(&m4, Some(FULL));
        for _ in 0..10 {
            assert_eq!(pinned.observe_burst(40, 40_000.0), None);
        }
        assert_eq!(pinned.tier(), FULL);
        assert!(pinned.is_pinned());
    }

    #[test]
    fn fast_bursts_and_nonsense_bursts_drop_nothing() {
        let m4 = facts(AdapterKind::Integrated, VENDOR_APPLE, "Apple M4 Pro");
        let mut g = TierGovernor::new(&m4, None);
        for _ in 0..1000 {
            assert_eq!(
                g.observe_burst(20, 40.0),
                None,
                "2 ms a frame is inside the 9 ms budget"
            );
        }
        assert_eq!(g.observe_burst(0, 1.0e9), None);
        assert_eq!(g.observe_burst(5, f32::NAN), None);
        assert_eq!(g.observe_burst(5, f32::INFINITY), None);
        assert_eq!(g.observe_burst(5, -1.0), None);
        assert_eq!(g.tier(), FULL);
        // a good burst between two slow ones clears the count
        assert_eq!(g.observe_burst(7, 7000.0), None);
        assert_eq!(g.observe_burst(1, 1.0), None);
        assert_eq!(g.observe_burst(7, 7000.0), None);
        assert_eq!(g.tier(), FULL);
    }

    #[test]
    fn the_players_choice_holds_and_release_hands_the_tier_back() {
        let uhd = facts(AdapterKind::Integrated, 0x8086, "Intel UHD");
        let mut g = TierGovernor::new(&uhd, Some(FULL));
        assert_eq!(g.picked(), REDUCED);
        assert_eq!(g.tier(), FULL, "the player's choice beats the pick");
        assert!(g.is_pinned());
        for _ in 0..100 {
            assert_eq!(g.observe(1000.0, 1.0), None, "a held tier never drops");
        }
        g.release();
        assert!(!g.is_pinned());
        let mut dropped = None;
        for _ in 0..20 {
            dropped = dropped.or(g.observe(1000.0, 0.25));
        }
        assert_eq!(dropped, Some(REDUCED));
        g.choose(LOW);
        assert_eq!(g.tier(), LOW);
        assert!(g.is_pinned());
    }
}
