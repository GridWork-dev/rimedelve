//! The scene window's turn clock: one `Turn`, stepped by the seconds between frames, with the
//! rules the window needs and a test can run without a window.
//!
//! - The driver wants frames while a turn runs **and while another is queued behind it**: the
//!   redraw loop asks for the next frame on [`TurnDriver::wants_frame`], so two presses make two
//!   quarter turns with no other event.
//! - The step is at most a tenth of a second, so a stall cannot skip a turn. A turn that starts
//!   from rest counts from its key press, and the first frame of a queued turn takes no time, so
//!   neither opens with a jump of however long the window sat idle.
//! - The frame at the end of a turn, exactly at a resting orientation, is the locked frame. With
//!   another turn queued behind it, it is drawn once and the next frame starts that turn; with
//!   nothing queued it settles as any resting frame does.

use rimedelve_render::scene::follow::Orientation;
use rimedelve_render::scene::turn::{TURN_DURATION_S, Turn, TurnDir, Yaw};

/// The longest step a frame takes of a turn, in seconds.
pub const MAX_STEP_S: f32 = 0.1;

/// How the window draws the frame it was handed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Draw {
    /// A resting frame with nothing queued: drawn again until the picture no longer changes, as
    /// after any event.
    Settled,
    /// One frame, blending by `dt` seconds: a turn frame, or a locked frame with a turn queued.
    Single {
        /// The render clock's step for the zone smoothing, in seconds.
        dt: f32,
    },
}

/// One frame of the window's camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnFrame {
    /// The yaw to draw at.
    pub yaw: Yaw,
    /// How to draw it.
    pub draw: Draw,
}

/// The turn and its clock.
#[derive(Debug, Clone, Copy)]
pub struct TurnDriver {
    turn: Turn,
    last_s: Option<f64>,
}

impl Default for TurnDriver {
    fn default() -> TurnDriver {
        TurnDriver::new()
    }
}

impl TurnDriver {
    /// A driver at rest at `Deg0`.
    pub fn new() -> TurnDriver {
        TurnDriver {
            turn: Turn::new(Orientation::Deg0, TURN_DURATION_S),
            last_s: None,
        }
    }

    /// Asks for a quarter turn at `now_s` (seconds on any steady clock). A turn that starts now
    /// counts from now, not from the last frame drawn before the key.
    pub fn request(&mut self, dir: TurnDir, now_s: f64) {
        if !self.turn.active() {
            self.last_s = Some(now_s);
        }
        self.turn.request(dir);
    }

    /// Whether the window should draw another frame: a turn is running or one is queued.
    pub fn wants_frame(&self) -> bool {
        self.turn.active() || self.turn.queued().is_some()
    }

    /// The yaw now.
    pub fn yaw(&self) -> Yaw {
        self.turn.yaw()
    }

    /// The orientation the movement keys are read at: the resting one nearest to the yaw.
    pub fn key_orientation(&self) -> Orientation {
        self.turn.yaw().nearest()
    }

    /// The frame at `now_s`: steps the turn by the time since the last frame.
    pub fn frame(&mut self, now_s: f64) -> TurnFrame {
        let was_idle = !self.turn.active();
        // a queued turn begins in this step: it takes no time, so it opens on its resting camera
        let dt = if was_idle && self.turn.queued().is_some() {
            0.0
        } else {
            self.last_s
                .map_or(0.0, |t| ((now_s - t) as f32).clamp(0.0, MAX_STEP_S))
        };
        self.last_s = Some(now_s);
        let yaw = self.turn.step(dt);
        let draw = if self.turn.active() || self.turn.queued().is_some() {
            Draw::Single {
                dt: dt.max(1.0 / 240.0),
            }
        } else {
            Draw::Settled
        };
        TurnFrame { yaw, draw }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_render::scene::turn::QUARTER;

    /// Frames at 60 Hz from `t0` until the driver wants no more; returns every frame.
    fn run(d: &mut TurnDriver, t0: f64) -> Vec<TurnFrame> {
        let mut out = Vec::new();
        let mut t = t0;
        while d.wants_frame() {
            t += 1.0 / 60.0;
            out.push(d.frame(t));
            assert!(out.len() < 500, "the turns never ended");
        }
        out
    }

    #[test]
    fn two_presses_make_two_quarter_turns_with_no_other_event() {
        let mut d = TurnDriver::new();
        d.request(TurnDir::Right, 10.0);
        d.request(TurnDir::Right, 10.0);
        assert!(d.wants_frame());
        let frames = run(&mut d, 10.0);
        // the window asked for frames until both turns were done, and ended at Deg180
        assert_eq!(d.yaw(), Yaw::of(Orientation::Deg180));
        assert!(!d.wants_frame());
        // the frames at Deg90 between them (the locked frame and the opening of the second turn)
        // are each drawn as a single frame
        let locked: Vec<usize> = frames
            .iter()
            .enumerate()
            .filter(|(_, f)| f.yaw == Yaw::of(Orientation::Deg90))
            .map(|(i, _)| i)
            .collect();
        assert!(!locked.is_empty());
        for i in &locked {
            assert!(matches!(frames[*i].draw, Draw::Single { .. }), "frame {i}");
        }
        // the yaw never goes backwards and the second turn really turned
        let units: Vec<u32> = frames.iter().map(|f| u32::from(f.yaw.units())).collect();
        assert!(units.windows(2).all(|w| w[1] >= w[0]), "{units:?}");
        assert!(units.iter().any(|u| *u > u32::from(QUARTER) + 100));
        // and the last frame is the endpoint, settled
        assert_eq!(frames.last().map(|f| f.draw), Some(Draw::Settled));
    }

    #[test]
    fn a_queued_turn_opens_with_no_jump_after_an_idle_stretch() {
        let mut d = TurnDriver::new();
        // a press after a long idle stretch opens on its resting camera: the clock restarts at
        // the press
        d.request(TurnDir::Right, 1000.0);
        let first = d.frame(1000.0 + 1.0 / 60.0);
        assert!(first.yaw.units() < 40, "{:?}", first.yaw);
        // a second turn queued behind it opens the same way, after the locked frame
        d.request(TurnDir::Left, 1000.0 + 1.0 / 60.0);
        let mut t = 1000.0 + 1.0 / 60.0;
        let mut seen = Vec::new();
        while d.wants_frame() {
            t += 1.0 / 60.0;
            seen.push(d.frame(t).yaw.units());
        }
        // the queued Left turn from Deg90 returns to Deg0 (units fall from 1024 to 0, wrapping
        // is not needed), starting at the rest it began from
        assert_eq!(d.yaw(), Yaw::of(Orientation::Deg0));
        let after_lock = seen
            .iter()
            .position(|u| *u == QUARTER)
            .expect("the locked frame");
        let next = seen[after_lock + 1..]
            .iter()
            .find(|u| **u != QUARTER)
            .expect("a turn frame");
        assert!(
            *next > QUARTER - 40,
            "the queued turn opens near its rest: {next}"
        );
    }

    #[test]
    fn a_stall_cannot_skip_a_turn() {
        let mut d = TurnDriver::new();
        d.request(TurnDir::Right, 0.0);
        // a frame a minute later takes at most a tenth of a second of the turn
        let f = d.frame(60.0);
        assert!(d.wants_frame(), "{f:?}");
        assert!(f.yaw.units() < QUARTER / 2);
        assert!(matches!(f.draw, Draw::Single { dt } if dt <= MAX_STEP_S + 1e-6));
    }

    #[test]
    fn a_resting_driver_draws_settled_and_asks_for_nothing() {
        let mut d = TurnDriver::new();
        assert!(!d.wants_frame());
        let f = d.frame(1.0);
        assert_eq!(f.yaw, Yaw::default());
        assert_eq!(f.draw, Draw::Settled);
        assert_eq!(d.key_orientation(), Orientation::Deg0);
    }
}
