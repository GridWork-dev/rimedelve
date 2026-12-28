//! Settled captures on a real GPU: the same scene on the manual clock, drawn twice on the same
//! adapter, gives identical bytes, and a device kept between frames draws what a fresh one draws.
//! These tests need a real graphics adapter and check nothing by default; the README says how to
//! switch them on.
//!
//! The cell view keeps no history, so the source here fakes a warm-up (`warm` frames before it
//! says it is settled). That lets these tests check on a real device that a capture is refused
//! until its source is settled.

// A failed setup should stop the run with its reason.
#![allow(clippy::expect_used)]

use rimedelve_game::{SCAFFOLD_LEVEL, parse_level, parse_script, replay};
use rimedelve_render::capture::{
    CaptureError, Frame, FrameSource, ManualClock, capture_settled, frame_hash,
};
use rimedelve_render::{
    CellBuffer, CellSize, OffscreenRenderer, compose_world_view, render_to_rgba, view_for,
};

const CELL: CellSize = CellSize { w: 8, h: 16 };

fn scene(script: &str, cols: u16, rows: u16) -> CellBuffer {
    let level = parse_level(SCAFFOLD_LEVEL).expect("scaffold parses");
    let (game, _) = replay(level, &parse_script(script)).expect("replay");
    compose_world_view(&game, &view_for(&game, cols, rows))
}

/// A source with history, drawn on a kept device. The first `warm - 1` frames show `early`, a
/// different picture, as a smoothed renderer's first frames differ from its settled ones; from
/// frame `warm - 1` on it shows `cells`, and it says it is settled once `warm` frames are drawn.
/// A capture that took a stale early frame would therefore be caught by its pixels.
struct Source {
    gpu: OffscreenRenderer,
    early: CellBuffer,
    cells: CellBuffer,
    rendered: u32,
    warm: u32,
}

impl FrameSource for Source {
    fn render(&mut self, _clock: ManualClock) -> Result<Frame, CaptureError> {
        let shown = if self.rendered + 1 >= self.warm {
            &self.cells
        } else {
            &self.early
        };
        let (width, height, rgba) = self
            .gpu
            .render(shown, CELL)
            .map_err(|e| CaptureError::Source(e.to_string()))?;
        self.rendered += 1;
        Ok(Frame {
            width,
            height,
            rgba,
        })
    }

    fn settled(&self) -> bool {
        self.rendered >= self.warm
    }
}

fn source(script: &str, warm: u32) -> Source {
    Source {
        gpu: OffscreenRenderer::new().expect("a GPU adapter"),
        early: scene("", 80, 30),
        cells: scene(script, 80, 30),
        rendered: 0,
        warm,
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_kept_device_draws_what_a_fresh_one_draws_whatever_it_drew_before() {
    let big = scene("wwdwt", 80, 30);
    let small = scene("", 20, 8);
    let (w, h, fresh_big) = render_to_rgba(&big, CELL).expect("fresh big");
    let (_, _, fresh_small) = render_to_rgba(&small, CELL).expect("fresh small");
    let mut gpu = OffscreenRenderer::new().expect("a GPU adapter");
    // Big, small, big, small, big on one device: the grid size changes between frames and
    // the picture of each must not depend on what came before.
    for round in 0..3 {
        let (kw, kh, kept_big) = gpu.render(&big, CELL).expect("kept big");
        assert_eq!((kw, kh), (w, h));
        assert_eq!(
            kept_big, fresh_big,
            "round {round}: big frame differs from a fresh device"
        );
        let (_, _, kept_small) = gpu.render(&small, CELL).expect("kept small");
        assert_eq!(
            kept_small, fresh_small,
            "round {round}: small frame differs from a fresh device"
        );
    }
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn the_same_scene_on_the_manual_clock_twice_is_the_same_bytes() {
    let one = capture_settled(&mut source("wwdwt", 20), 24).expect("settles");
    let two = capture_settled(&mut source("wwdwt", 20), 24).expect("settles");
    assert_eq!(
        one.frame.rgba, two.frame.rgba,
        "0 differing bytes between two runs"
    );
    assert_eq!(frame_hash(&one.frame.rgba), frame_hash(&two.frame.rgba));
    assert_eq!((one.rendered, one.settled_after), (24, 20));
    // The settled picture is the picture a one-shot render of the final scene draws, and not
    // the early picture the source showed while it warmed.
    let (_, _, direct) = render_to_rgba(&scene("wwdwt", 80, 30), CELL).expect("direct");
    let (_, _, early) = render_to_rgba(&scene("", 80, 30), CELL).expect("early");
    assert_ne!(direct, early, "the fixture's early and final pixels differ");
    assert_eq!(one.frame.rgba, direct);
    assert_ne!(one.frame.rgba, early);
    // More frames after settling change nothing.
    let longer = capture_settled(&mut source("wwdwt", 20), 60).expect("settles");
    assert_eq!(longer.frame.rgba, one.frame.rgba);
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_capture_before_the_history_is_warm_fails_on_the_real_device() {
    let err = capture_settled(&mut source("wwdwt", 20), 19).expect_err("19 frames is too few");
    assert_eq!(err, CaptureError::NotSettled { rendered: 19 });
}

#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_source_that_says_settled_while_its_picture_still_changes_is_refused_on_the_real_device() {
    // 20 frames: the flag is up after the 20th, but the last two frames (0-based 18, early, and
    // 19, final) differ, so the capture is refused instead of returning a changing picture.
    let err = capture_settled(&mut source("wwdwt", 20), 20).expect_err("the last two differ");
    assert_eq!(err, CaptureError::Unstable { rendered: 20 });
}
