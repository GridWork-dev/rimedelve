//! Repeatable pictures: a manual clock, a frame source and the settled capture.
//!
//! The render clock is separate from the sim. A capture or a clip never reads a wall clock:
//! frame `n` happens at `n / 30` s on the [`ManualClock`], so a capture or a clip is a pure
//! function of the level, the commands played and the frame count.
//!
//! Anything that draws a picture can be a [`FrameSource`]: the flat cell view or the GPU scene.
//! The scene keeps history (smoothed values per cell, previous glyphs), so its first frames differ
//! from the picture it settles to, and it says through [`FrameSource::settled`] when it is there.
//! [`capture_settled`] renders the frames asked for and refuses the capture when the source is
//! not settled after the last one. A cut, a zoom or a reset makes a source unsettled again.
//!
//! This module is pure: no GPU, no wall clock, and the same on every target.

use std::fmt;

/// The frame rate of the manual clock, and of every clip.
pub const CLOCK_HZ: u32 = 30;

/// The most manual-clock frames one capture may draw.
pub const MAX_CAPTURE_FRAMES: u32 = 600;

/// A moment on the manual clock: whole frames from the start, never a wall time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ManualClock {
    pub frame: u32,
}

impl ManualClock {
    /// Nanoseconds from the start, in integers: `frame * 1e9 / 30`, rounded down, so frame
    /// 30 is exactly one second and no step accumulates an error.
    pub fn nanos(self) -> u64 {
        u64::from(self.frame) * 1_000_000_000 / u64::from(CLOCK_HZ)
    }
}

/// One finished picture: `width * height` pixels of RGBA, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Why a capture did not come out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// Zero frames were asked for.
    NoFrames,
    /// The source was not settled after the last frame, so the picture would depend on how
    /// many frames were run. `rendered` frames ran.
    NotSettled { rendered: u32 },
    /// The source said it was settled, but its last two frames differ.
    Unstable { rendered: u32 },
    /// More than [`MAX_CAPTURE_FRAMES`] frames were asked for.
    TooManyFrames { asked: u32 },
    /// The source failed to draw a frame.
    Source(String),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CaptureError::NoFrames => write!(f, "a capture needs at least one frame"),
            CaptureError::NotSettled { rendered } => write!(
                f,
                "not settled after {rendered} frame(s): history has not warmed, or a turn, glide or reset is still running; raise the frame count"
            ),
            CaptureError::Unstable { rendered } => write!(
                f,
                "the source says it is settled after {rendered} frame(s), but its last two frames differ"
            ),
            CaptureError::TooManyFrames { asked } => write!(
                f,
                "{asked} frames asked for; a capture takes at most {MAX_CAPTURE_FRAMES}"
            ),
            CaptureError::Source(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Anything that draws a frame for a moment on the manual clock.
pub trait FrameSource {
    /// Draws the frame at `clock`. Frames are asked for in order, from 0, one step apart.
    fn render(&mut self, clock: ManualClock) -> Result<Frame, CaptureError>;

    /// True when a picture drawn now is the picture the scene settles to: history warm and
    /// no turn, glide or reset in progress. Asked after a frame is drawn.
    fn settled(&self) -> bool;
}

/// A settled capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    /// The last frame drawn.
    pub frame: Frame,
    /// How many frames were drawn, the last one included.
    pub rendered: u32,
    /// The clock at the last frame.
    pub clock: ManualClock,
    /// The first count of drawn frames after which the source said it was settled.
    pub settled_after: u32,
}

/// Draws `frames` frames, 0 to `frames - 1`, and returns the last, when the source says it is
/// settled after it. A source that is not settled fails the capture; it is never returned.
pub fn capture_settled<S: FrameSource>(
    source: &mut S,
    frames: u32,
) -> Result<Captured, CaptureError> {
    if frames == 0 {
        return Err(CaptureError::NoFrames);
    }
    if frames > MAX_CAPTURE_FRAMES {
        return Err(CaptureError::TooManyFrames { asked: frames });
    }
    let mut last: Option<(Frame, ManualClock)> = None;
    let mut previous: Option<Frame> = None;
    let mut settled_after = None;
    for frame in 0..frames {
        let clock = ManualClock { frame };
        let drawn = source.render(clock)?;
        if settled_after.is_none() && source.settled() {
            settled_after = Some(frame + 1);
        }
        // Settled once is not settled for good: a source may reset, so only the last
        // frame's flag counts.
        previous = last.take().map(|(f, _)| f);
        last = Some((drawn, clock));
    }
    let (frame, clock) = last.ok_or(CaptureError::NoFrames)?;
    if !source.settled() {
        return Err(CaptureError::NotSettled { rendered: frames });
    }
    // A settled flag is a claim; the pixels are the evidence. A settled picture does not change
    // from one frame to the next, so a source that says it is settled while its last two frames
    // differ is refused. (With one frame there is nothing to compare.)
    if previous.is_some_and(|before| before != frame) {
        return Err(CaptureError::Unstable { rendered: frames });
    }
    Ok(Captured {
        frame,
        rendered: frames,
        clock,
        settled_after: settled_after.unwrap_or(frames),
    })
}

/// A 64-bit FNV-1a hash of a picture's bytes, as 16 lowercase hex digits: a short way to tell
/// whether two frames of a clip are the same picture.
pub fn frame_hash(rgba: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in rgba {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source with history: unsettled until `warm` frames after the last reset.
    struct Warming {
        warm: u32,
        since_reset: u32,
        drawn: Vec<ManualClock>,
        reset_at: Option<u32>,
    }

    impl Warming {
        fn new(warm: u32) -> Warming {
            Warming {
                warm,
                since_reset: 0,
                drawn: Vec::new(),
                reset_at: None,
            }
        }
    }

    impl FrameSource for Warming {
        fn render(&mut self, clock: ManualClock) -> Result<Frame, CaptureError> {
            if Some(clock.frame) == self.reset_at {
                self.since_reset = 0;
            }
            self.since_reset += 1;
            self.drawn.push(clock);
            // The picture is a function of the clock and the history, as a smoothed
            // renderer's is: it stops changing once warm (the frame that makes it warm already
            // shows the settled picture).
            let shade =
                u8::try_from(self.since_reset.min(self.warm.saturating_sub(1))).unwrap_or(u8::MAX);
            Ok(Frame {
                width: 1,
                height: 1,
                rgba: vec![shade, 0, 0, 255],
            })
        }

        fn settled(&self) -> bool {
            self.since_reset >= self.warm
        }
    }

    #[test]
    fn the_clock_is_integer_exact_at_30_frames_a_second() {
        assert_eq!(ManualClock { frame: 0 }.nanos(), 0);
        assert_eq!(ManualClock { frame: 1 }.nanos(), 33_333_333);
        assert_eq!(ManualClock { frame: 30 }.nanos(), 1_000_000_000);
        assert_eq!(ManualClock { frame: 3000 }.nanos(), 100_000_000_000);
        assert!(ManualClock { frame: 2 } > ManualClock { frame: 1 });
    }

    #[test]
    fn frames_are_drawn_in_order_from_zero_and_the_last_is_returned() {
        let mut source = Warming::new(1);
        let captured = capture_settled(&mut source, 5).expect("settles");
        assert_eq!(
            source.drawn,
            (0..5)
                .map(|frame| ManualClock { frame })
                .collect::<Vec<_>>()
        );
        assert_eq!(captured.rendered, 5);
        assert_eq!(captured.clock, ManualClock { frame: 4 });
        assert_eq!(captured.settled_after, 1);
    }

    #[test]
    fn a_capture_before_history_is_warm_fails() {
        let mut source = Warming::new(20);
        let err = capture_settled(&mut source, 19).expect_err("19 frames is too few");
        assert_eq!(err, CaptureError::NotSettled { rendered: 19 });
        assert!(err.to_string().contains("not settled after 19 frame(s)"));
        // Exactly the warm-up passes, and so does more.
        let mut source = Warming::new(20);
        let captured = capture_settled(&mut source, 20).expect("20 frames settle");
        assert_eq!(captured.settled_after, 20);
        let mut source = Warming::new(20);
        assert!(capture_settled(&mut source, 40).is_ok());
    }

    #[test]
    fn a_settled_capture_is_the_same_whatever_the_extra_frames() {
        let mut a = Warming::new(20);
        let mut b = Warming::new(20);
        let a = capture_settled(&mut a, 20).expect("settles").frame;
        let b = capture_settled(&mut b, 60).expect("settles").frame;
        assert_eq!(a, b, "a settled frame does not depend on how long it ran");
    }

    #[test]
    fn two_runs_of_the_same_scene_give_identical_bytes() {
        let run = || {
            let mut source = Warming::new(8);
            capture_settled(&mut source, 12).expect("settles").frame
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn a_reset_late_in_the_run_makes_the_capture_fail() {
        let mut source = Warming::new(10);
        source.reset_at = Some(15);
        // Settled by frame 10, reset at 15, only 5 frames warm at the end.
        let err = capture_settled(&mut source, 20).expect_err("reset near the end");
        assert_eq!(err, CaptureError::NotSettled { rendered: 20 });
        // With enough frames after the reset it settles again; settled_after is the first time.
        let mut source = Warming::new(10);
        source.reset_at = Some(15);
        let captured = capture_settled(&mut source, 30).expect("warm again");
        assert_eq!(captured.settled_after, 10);
    }

    #[test]
    fn zero_frames_is_an_error_and_a_source_error_passes_through() {
        let mut source = Warming::new(1);
        assert_eq!(capture_settled(&mut source, 0), Err(CaptureError::NoFrames));
        struct Broken;
        impl FrameSource for Broken {
            fn render(&mut self, _clock: ManualClock) -> Result<Frame, CaptureError> {
                Err(CaptureError::Source("no adapter".to_string()))
            }
            fn settled(&self) -> bool {
                true
            }
        }
        assert_eq!(
            capture_settled(&mut Broken, 3),
            Err(CaptureError::Source("no adapter".to_string()))
        );
    }

    #[test]
    fn a_source_that_says_settled_while_its_picture_still_changes_is_refused() {
        /// Always says settled, and draws a different picture every frame.
        struct Liar(u8);
        impl FrameSource for Liar {
            fn render(&mut self, _clock: ManualClock) -> Result<Frame, CaptureError> {
                self.0 = self.0.wrapping_add(1);
                Ok(Frame {
                    width: 1,
                    height: 1,
                    rgba: vec![self.0, 0, 0, 255],
                })
            }
            fn settled(&self) -> bool {
                true
            }
        }
        let err = capture_settled(&mut Liar(0), 5).expect_err("the last two frames differ");
        assert_eq!(err, CaptureError::Unstable { rendered: 5 });
        assert!(err.to_string().contains("last two frames differ"));
        // One frame has nothing to compare with, so it is judged by the flag alone.
        assert!(capture_settled(&mut Liar(0), 1).is_ok());
        // A source that stops changing before the end passes.
        let mut warming = Warming::new(3);
        assert!(capture_settled(&mut warming, 6).is_ok());
    }

    #[test]
    fn more_frames_than_the_cap_are_refused_before_any_is_drawn() {
        let mut source = Warming::new(1);
        let err = capture_settled(&mut source, MAX_CAPTURE_FRAMES + 1).expect_err("over the cap");
        assert_eq!(
            err,
            CaptureError::TooManyFrames {
                asked: MAX_CAPTURE_FRAMES + 1
            }
        );
        assert!(source.drawn.is_empty());
        assert!(err.to_string().contains("at most 600"));
        assert!(capture_settled(&mut Warming::new(1), MAX_CAPTURE_FRAMES).is_ok());
    }

    #[test]
    fn the_frame_hash_tells_pictures_apart() {
        assert_eq!(frame_hash(&[]), "cbf29ce484222325");
        assert_eq!(frame_hash(b"a"), "af63dc4c8601ec8c");
        assert_eq!(frame_hash(&[1, 2, 3, 4]), frame_hash(&[1, 2, 3, 4]));
        assert_ne!(frame_hash(&[1, 2, 3, 4]), frame_hash(&[1, 2, 3, 5]));
        assert_eq!(frame_hash(&[0; 64]).len(), 16);
    }
}
