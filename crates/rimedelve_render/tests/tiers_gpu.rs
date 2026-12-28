//! GPU tests of the scene renderer's warm-up frame, in each of the three quality tiers, and of its
//! recovery from a lost graphics device. They need a real graphics adapter and check
//! nothing by default; the README says how to switch them on. Only the test in which no device is
//! ever found always runs, because it opens none.
//!
//! Printed lines are `WARM ...`, `LOSS ...` and `RECOVERY ...`, one fact each.

#![cfg(not(target_arch = "wasm32"))]
// Helpers in an integration-test file are not `#[test]` functions, so the test allowance in
// clippy.toml does not reach them.
#![allow(clippy::expect_used)]

use rimedelve_game::{Game, PROVING_LEVEL, parse_level, parse_script, replay};
use rimedelve_render::DEFAULT_CELL_SIZE;
use rimedelve_render::passes::recovery::{BUDGET_MS, LossReason, worth_recovering};
use rimedelve_render::passes::tier::Tier;
use rimedelve_render::passes::{RecoverStep, SceneSession};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

fn game(level: &str, script: &str) -> Game {
    let level = parse_level(level).expect("level parses");
    replay(level, &parse_script(script)).expect("replay").0
}

fn session(game: &Game, tier: Tier) -> SceneSession {
    SceneSession::new(game, tier, 80, 30, DEFAULT_CELL_SIZE).expect("a scene session")
}

/// The warm-up frame builds everything the first frame would have built and then forgets the
/// frame (`SceneRenderer::forget_frames`): the first frame drawn after it is byte for byte the
/// first frame of a renderer that was never warmed, in every tier.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_warm_up_frame_changes_no_byte_of_the_first_frame_in_any_tier() {
    for tier in Tier::ALL {
        let g = game(PROVING_LEVEL, "sdd");
        let mut cold = session(&g, tier);
        let (_, _, unwarmed) = cold.capture(&g).expect("the unwarmed first frame");

        let mut warm = session(&g, tier);
        warm.warm(&g).expect("the warm-up frame");
        assert!(
            !warm.renderer.settled(),
            "{}: a warm-up must not leave the picture settled",
            tier.name
        );
        let (_, _, warmed) = warm.capture(&g).expect("the first frame after the warm-up");

        let differing = unwarmed.iter().zip(&warmed).filter(|(a, b)| a != b).count();
        println!(
            "WARM {}: {differing} differing bytes of {} between the first frame of a warmed and an unwarmed renderer",
            tier.name,
            unwarmed.len()
        );
        assert_eq!(unwarmed.len(), warmed.len());
        assert_eq!(differing, 0, "{}", tier.name);
    }
}

/// A warm-up leaves the history as a fresh renderer's: a second warm-up still leaves the same
/// first frame (the warm-up is not a hidden extra frame of history).
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn warming_twice_is_the_same_as_warming_once() {
    let tier = rimedelve_render::passes::tier::REDUCED;
    let g = game(PROVING_LEVEL, "sdd");
    let mut once = session(&g, tier);
    once.warm(&g).expect("warm");
    let (_, _, a) = once.capture(&g).expect("frame");
    let mut twice = session(&g, tier);
    twice.warm(&g).expect("warm");
    twice.warm(&g).expect("warm again");
    let (_, _, b) = twice.capture(&g).expect("frame");
    let differing = a.iter().zip(&b).filter(|(x, y)| x != y).count();
    println!("WARM reduced: warming twice differs from warming once in {differing} bytes");
    assert_eq!(differing, 0);
}

/// Counts the errors a device raises that no scope caught.
fn count_uncaptured(device: &wgpu::Device) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
        eprintln!("uncaptured GPU error: {error}");
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    count
}

/// A forced device loss is recovered within 5 s ([`BUDGET_MS`]), with no uncaptured error on the
/// old device or the new one. The loss is `Device::destroy`, which the lost callback reports; the
/// session is rebuilt on a new device (a new context, renderer and target, warmed), and the first
/// frame after it is byte for byte the frame drawn before the loss, because nothing the picture
/// needs lives only on the device.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_forced_device_loss_is_recovered_within_five_seconds_and_draws_the_same_frame() {
    for tier in Tier::ALL {
        let g = game(PROVING_LEVEL, "sdd");
        let mut s = session(&g, tier);
        let before_errors = count_uncaptured(&s.ctx.device);
        let (_, _, before) = s.capture(&g).expect("the frame before the loss");
        assert_eq!(
            s.ctx.lost.lost(),
            None,
            "{}: nothing is lost yet",
            tier.name
        );

        s.ctx.device.destroy();
        let _ = s.ctx.device.poll(wgpu::PollType::Poll);
        let loss = s.ctx.lost.lost().expect("the lost callback ran");
        println!("LOSS {}: {:?}: {}", tier.name, loss.reason, loss.message);
        assert_eq!(loss.reason, LossReason::Destroyed);
        assert!(
            !worth_recovering(&loss, false),
            "a device destroyed on purpose is not recovered unless forced"
        );
        assert!(worth_recovering(&loss, true));

        let started = Instant::now();
        let attempts = s.recover(&g, BUDGET_MS).expect("the session recovers");
        let took = started.elapsed();
        println!(
            "RECOVERY {}: {attempts} attempt(s) in {} ms, budget {BUDGET_MS} ms",
            tier.name,
            took.as_millis()
        );
        assert!(
            took.as_millis() < u128::from(BUDGET_MS),
            "{}: {took:?}",
            tier.name
        );

        assert_eq!(
            s.ctx.lost.lost(),
            None,
            "{}: the new device is not lost",
            tier.name
        );
        let after_errors = count_uncaptured(&s.ctx.device);
        let (_, _, after) = s.capture(&g).expect("the frame after the recovery");
        let differing = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        println!(
            "RECOVERY {}: {differing} bytes differ between the frame before the loss and the one after, uncaptured errors {} on the old device and {} on the new",
            tier.name,
            before_errors.load(Ordering::SeqCst),
            after_errors.load(Ordering::SeqCst)
        );
        assert_eq!(before.len(), after.len());
        assert_eq!(differing, 0, "{}", tier.name);
        assert_eq!(
            before_errors.load(Ordering::SeqCst),
            0,
            "{}: old device",
            tier.name
        );
        assert_eq!(
            after_errors.load(Ordering::SeqCst),
            0,
            "{}: new device",
            tier.name
        );
    }
}

/// A recovery that never gets a device ends in an error once its budget (400 ms here) is spent,
/// instead of trying for ever.
#[test]
fn a_recovery_that_finds_no_device_fails_inside_its_budget() {
    let started = Instant::now();
    let got: Result<((), u32), String> = rimedelve_render::passes::recovery::recover_blocking(
        400,
        |_| Err("no adapter".to_string()),
    );
    assert!(got.is_err());
    assert!(
        started.elapsed().as_millis() < 2_000,
        "{:?}",
        started.elapsed()
    );
}

/// A recovery that fails at the device step leaves the session as it was. A budget of 0 fails
/// before any attempt; a budget of 1 ms lets the new device be made (it takes far longer than that)
/// and then refuses it as late, with the renderer and the warm-up never built; the session's own
/// device, target and renderer are untouched and draw the same frame. The next test covers the
/// later steps.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_failed_recovery_leaves_the_session_as_it_was() {
    let tier = rimedelve_render::passes::tier::REDUCED;
    let g = game(PROVING_LEVEL, "sdd");
    let mut s = session(&g, tier);
    let (_, _, before) = s.capture(&g).expect("the frame before");
    for budget in [0_u64, 1] {
        let started = Instant::now();
        let err = s
            .recover(&g, budget)
            .expect_err("a budget this short cannot recover");
        println!(
            "RECOVERY failed as it should with a budget of {budget} ms after {} ms: {err}",
            started.elapsed().as_millis()
        );
        assert_eq!(
            s.ctx.lost.lost(),
            None,
            "the session's own device is not lost"
        );
        let (_, _, after) = s.capture(&g).expect("the session still draws");
        let differing = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        assert_eq!(
            differing, 0,
            "budget {budget}: the frame after a failed recovery"
        );
    }
}

/// A recovery that fails after the new device and renderer were built, and one that fails after
/// the warm-up frame was drawn and waited on, both leave the session as it was: the session's own
/// device is not lost, it is not replaced, and it draws the same frame. `recover_with` makes every
/// attempt fail at the chosen step, so the call ends with an error once the budget is spent.
#[test]
#[cfg_attr(
    not(feature = "gpu-tests"),
    ignore = "requires a graphics adapter; enable gpu-tests"
)]
fn a_recovery_that_fails_at_the_renderer_or_the_warm_up_leaves_the_session_as_it_was() {
    let tier = rimedelve_render::passes::tier::REDUCED;
    let g = game(PROVING_LEVEL, "sdd");
    let mut s = session(&g, tier);
    let (_, _, before) = s.capture(&g).expect("the frame before");
    let device_before = format!("{:?}", s.ctx.device);
    for step in [RecoverStep::AfterRenderer, RecoverStep::AfterWarm] {
        let err = s
            .recover_with(&g, 2_000, Some(step))
            .expect_err("a recovery forced to fail cannot succeed");
        println!("RECOVERY forced to fail {step:?}: {err}");
        assert!(
            err.contains("forced failure") || err.contains("deadline") || err.contains("budget"),
            "{step:?}: {err}"
        );
        assert_eq!(
            s.ctx.lost.lost(),
            None,
            "{step:?}: the session's own device is not lost"
        );
        assert_eq!(
            format!("{:?}", s.ctx.device),
            device_before,
            "{step:?}: the session still holds its own device"
        );
        let (_, _, after) = s.capture(&g).expect("the session still draws");
        let differing = before.iter().zip(&after).filter(|(a, b)| a != b).count();
        assert_eq!(differing, 0, "{step:?}: the frame after a failed recovery");
    }
}
