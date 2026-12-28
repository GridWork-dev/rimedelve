//! A turn blends the glyphs of two resting orientations and reads history at the same screen
//! cell. The first resting frame starts fresh.

use super::cell::{History, HistoryKey, HistoryRead};
use crate::scene::camera::GridCamera;
use crate::scene::turn::{QUARTER, Yaw, quarter_axes};

/// The turn's slots of the globals block ([`super::uniforms::U_TURN`], four `vec4`):
/// the horizontal axes of two resting orientations, `A` and `B` (each right `x z`, up `x z`),
/// `(turning, blend, lit as fixed, world keys)` and
/// `(smooth the level, lattice phase x, lattice phase y, unused)`.
///
///
/// `A` and `B` are the quarter below and the quarter above the yaw, whichever way the camera is
/// turning, and `blend` is how far from `A` to `B` the yaw is (through the dissolve window). So
/// they depend on the yaw and not on the direction of the turn. A camera at rest has `turning` 0
/// and `blend` 0.
pub fn turn_slots(camera: &GridCamera) -> [[f32; 4]; 4] {
    let yaw = camera.yaw;
    let (phase_x, phase_y) = camera.phase_cells();
    let units = yaw.units();
    let below = Yaw::from_units(u32::from(units / QUARTER) * u32::from(QUARTER));
    let a = below.nearest();
    let b = a.next();
    let axes = |o| {
        let (r, u) = quarter_axes(o);
        [
            f32::from(r[0]),
            f32::from(r[1]),
            f32::from(u[0]),
            f32::from(u[1]),
        ]
    };
    let turning = !yaw.is_rest();
    let t = f32::from(units % QUARTER) / f32::from(QUARTER);
    let blend = if turning {
        let x = ((t - 0.25) / 0.5).clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    } else {
        0.0
    };
    let on = if turning { 1.0 } else { 0.0 };
    [
        axes(a),
        axes(b),
        [on, blend, on, on],
        [on, phase_x, phase_y, 0.0],
    ]
}

/// Tracks the yaw between frames and decides what the history does at a turn and at its re-lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TurnTracker {
    yaw: Option<Yaw>,
}

/// What a frame reads of its history and how hard it smooths.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnFrame {
    /// The history read for the frame.
    pub read: HistoryRead,
    /// Whether this frame is the re-lock: the first resting frame after a turn or after a cut to
    /// another orientation, drawn with no history.
    pub relock: bool,
}

impl TurnTracker {
    /// Whether a frame at `yaw` is a moving one: the yaw is between two orientations, or it is not
    /// the last frame's (the first turn frame, a cut). A frame with no earlier one is not.
    pub fn moves(&self, yaw: Yaw) -> bool {
        !yaw.is_rest() || self.yaw.is_some_and(|w| w != yaw)
    }

    /// Advances the history for a frame at `yaw`. `origin` is the grid's lattice origin (only a
    /// resting frame reads it), `enabled` the tier's history switch.
    pub fn advance(
        &mut self,
        history: &mut History,
        key: HistoryKey,
        origin: Option<(i32, i32)>,
        enabled: bool,
        yaw: Yaw,
    ) -> TurnFrame {
        let was = self.yaw.replace(yaw);
        let resting = yaw.is_rest();
        // the first frame at rest after a turn (or at another orientation than the last frame:
        // a cut): the canonical picture, with no history to read
        let relock = resting && was.is_some_and(|w| w != yaw);
        if relock {
            history.reset();
        }
        if resting {
            return TurnFrame {
                read: history.advance_checked(key, origin, enabled),
                relock,
            };
        }
        // a turn frame: the picture changes every frame, so it is never settled
        history.note_change();
        TurnFrame {
            read: history.advance_in_place(key, enabled),
            relock: false,
        }
    }

    /// Forgets the last yaw (a cut with the history reset).
    pub fn reset(&mut self) {
        self.yaw = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passes::resources::TargetKey;
    use crate::scene::follow::Orientation;
    use crate::view::CellSize;

    fn key() -> HistoryKey {
        HistoryKey {
            targets: TargetKey {
                grid: (10, 8),
                samples: (6, 12),
            },
            cell: CellSize { w: 8, h: 16 },
        }
    }

    fn rest(o: Orientation) -> Yaw {
        Yaw::of(o)
    }

    /// A camera about an arbitrary pivot at `yaw`.
    fn cam(yaw: Yaw) -> GridCamera {
        crate::scene::follow::camera_snapped_at_yaw(
            [5.3, 0.0, -2.9],
            CellSize { w: 8, h: 16 },
            40,
            20,
            yaw,
        )
    }

    #[test]
    fn a_resting_camera_reads_the_history_of_the_same_lattice_cell() {
        let mut t = TurnTracker::default();
        let mut h = History::default();
        let f = t.advance(&mut h, key(), Some((10, 5)), true, rest(Orientation::Deg0));
        assert!(!f.read.valid && !f.relock);
        let f = t.advance(&mut h, key(), Some((11, 7)), true, rest(Orientation::Deg0));
        assert_eq!(
            f.read,
            HistoryRead {
                valid: true,
                dx: 1,
                dy: -2
            }
        );
        assert!(!f.relock);
    }

    #[test]
    fn a_turn_reads_the_same_screen_cell_and_never_settles_and_the_end_is_a_relock() {
        let mut t = TurnTracker::default();
        let mut h = History::default();
        // twenty resting frames: settled
        for _ in 0..20 {
            t.advance(&mut h, key(), Some((10, 5)), true, rest(Orientation::Deg0));
        }
        assert!(h.settled());
        // the turn frames read in place whatever the lattice origin does
        for (i, u) in [3_u32, 9, 20, 400, 900].iter().enumerate() {
            let f = t.advance(
                &mut h,
                key(),
                Some((900 + 37 * i as i32, -400)),
                true,
                Yaw::from_units(*u),
            );
            assert_eq!(
                f.read,
                HistoryRead {
                    valid: true,
                    dx: 0,
                    dy: 0
                },
                "frame {i}"
            );
            assert!(!h.settled(), "a turning picture is never settled");
            assert!(!f.relock);
        }
        // the frame at the target is the re-lock: no history, and the count starts again
        let f = t.advance(&mut h, key(), Some((55, 8)), true, rest(Orientation::Deg90));
        assert!(f.relock);
        assert!(!f.read.valid, "the re-lock frame reads no history");
        assert_eq!(h.frames(), 1);
        // and the next resting frame reads the lattice as usual
        let f = t.advance(&mut h, key(), Some((56, 8)), true, rest(Orientation::Deg90));
        assert!(!f.relock);
        assert_eq!(
            f.read,
            HistoryRead {
                valid: true,
                dx: 1,
                dy: 0
            }
        );
    }

    #[test]
    fn a_cut_to_another_orientation_is_a_relock_too() {
        let mut t = TurnTracker::default();
        let mut h = History::default();
        t.advance(&mut h, key(), Some((0, 0)), true, rest(Orientation::Deg0));
        t.advance(&mut h, key(), Some((0, 0)), true, rest(Orientation::Deg0));
        let f = t.advance(&mut h, key(), Some((0, 0)), true, rest(Orientation::Deg180));
        assert!(f.relock && !f.read.valid);
        t.reset();
        let f = t.advance(&mut h, key(), Some((0, 0)), true, rest(Orientation::Deg270));
        assert!(!f.relock, "after a reset there is no frame to compare with");
    }

    #[test]
    fn a_frame_whose_yaw_moves_is_never_held_still() {
        let t = |last: u16| TurnTracker {
            yaw: Some(Yaw::from_units(u32::from(last))),
        };
        assert!(t(0).moves(Yaw::from_units(3)), "the first turn frame");
        assert!(t(3).moves(Yaw::from_units(9)), "a turn frame");
        assert!(
            t(1021).moves(rest(Orientation::Deg90)),
            "the locked frame after a turn"
        );
        assert!(t(0).moves(rest(Orientation::Deg90)), "a cut");
        assert!(!t(0).moves(rest(Orientation::Deg0)), "a repeat at rest");
        assert!(
            !TurnTracker::default().moves(rest(Orientation::Deg0)),
            "the first frame"
        );
    }

    #[test]
    fn a_reset_in_mid_turn_resumes_history_on_the_next_frame() {
        // a zoom or a resize that resets the history during a turn leaves no origin, and the
        // turn's frames must still read the same screen cell afterwards
        let mut t = TurnTracker::default();
        let mut h = History::default();
        t.advance(&mut h, key(), Some((10, 5)), true, rest(Orientation::Deg0));
        t.advance(&mut h, key(), Some((10, 5)), true, Yaw::from_units(100));
        h.reset();
        let first = t.advance(&mut h, key(), Some((10, 5)), true, Yaw::from_units(140));
        assert!(!first.read.valid, "the reset frame has nothing to read");
        let next = t.advance(&mut h, key(), Some((10, 5)), true, Yaw::from_units(180));
        assert_eq!(
            next.read,
            HistoryRead {
                valid: true,
                dx: 0,
                dy: 0
            }
        );
    }

    #[test]
    fn the_slots_are_a_pure_function_of_the_yaw() {
        // at rest: not turning, no blend, no flags
        for k in 0..4u8 {
            let s = turn_slots(&cam(rest(Orientation::from_index(k))));
            assert_eq!(s[2], [0.0, 0.0, 0.0, 0.0]);
            // the A axes are the resting orientation's own
            let (r, u) = quarter_axes(Orientation::from_index(k));
            assert_eq!(
                s[0],
                [
                    f32::from(r[0]),
                    f32::from(r[1]),
                    f32::from(u[0]),
                    f32::from(u[1])
                ]
            );
        }
        // between Deg90 and Deg180: A is Deg90, B is Deg180, the flags are on and the blend runs
        // from 0 to 1
        let mut last = -1.0_f32;
        for u in (QUARTER + 1)..(2 * QUARTER) {
            let s = turn_slots(&cam(Yaw::from_units(u32::from(u))));
            let (ra, ua) = quarter_axes(Orientation::Deg90);
            let (rb, ub) = quarter_axes(Orientation::Deg180);
            assert_eq!(s[0][0], f32::from(ra[0]));
            assert_eq!(s[0][3], f32::from(ua[1]));
            assert_eq!(s[1][0], f32::from(rb[0]));
            assert_eq!(s[1][3], f32::from(ub[1]));
            assert_eq!(s[2][0], 1.0);
            assert_eq!(s[2][2], 1.0, "lit as fixed");
            assert_eq!(s[2][3], 1.0, "world keys");
            assert!(s[2][1] >= last && (0.0..=1.0).contains(&s[2][1]), "{u}");
            last = s[2][1];
        }
        assert_eq!(last, 1.0);
        // the blend is 0 before the window and 1 after it
        let before = turn_slots(&cam(Yaw::from_units(u32::from(QUARTER / 8))))[2][1];
        let after = turn_slots(&cam(Yaw::from_units(u32::from(QUARTER * 7 / 8))))[2][1];
        assert_eq!((before, after), (0.0, 1.0));
    }
}
