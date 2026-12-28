//! Recovery after a lost graphics device.
//!
//! All GPU state of the scene renderer is derived: the pipelines, the targets, the atlas, the font
//! table, the tile texture and the cube maps are built from the game's snapshot and the shipped
//! assets, so a lost device loses nothing the game needs. The way back is to ask for a new adapter
//! and device, build a new renderer on it, warm it and draw. Within five seconds of the loss the
//! game either draws again or says that graphics are unavailable.
//!
//! This module holds what every surface shares: the flag the device's lost callback sets
//! ([`LossWatch`]), whether a loss is worth rebuilding after ([`worth_recovering`]), and the retry
//! schedule inside the five seconds ([`Schedule`]). The window and the page each rebuild their own
//! surface and renderer; the offscreen session rebuilds itself
//! ([`SceneSession::recover`](super::SceneSession::recover)).

use std::sync::{Arc, Mutex};

/// How long after a loss the surface has to recover or to say it is unavailable, in milliseconds.
pub const BUDGET_MS: u64 = 5_000;

/// Why the device was lost, as `wgpu::DeviceLostReason` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossReason {
    /// The device's `destroy` was called: somebody meant it.
    Destroyed,
    /// Anything else: a driver reset, a GPU process crash, a sleep, a tab discard.
    Unknown,
}

/// A loss the device reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    /// Why.
    pub reason: LossReason,
    /// What the backend said.
    pub message: String,
}

/// The flag a device's lost callback sets, shared by every clone. The callback may run on
/// another thread (native), so the flag is behind a lock.
#[derive(Debug, Clone, Default)]
pub struct LossWatch(Arc<Mutex<Option<Loss>>>);

impl LossWatch {
    /// A watch that has seen nothing.
    pub fn new() -> LossWatch {
        LossWatch::default()
    }

    /// Sets the device's lost callback to record into this watch. A device has one callback, so
    /// this replaces any that was set.
    pub fn arm(&self, device: &wgpu::Device) {
        let watch = self.clone();
        device.set_device_lost_callback(move |reason, message| {
            watch.record(Loss {
                reason: match reason {
                    wgpu::DeviceLostReason::Destroyed => LossReason::Destroyed,
                    _ => LossReason::Unknown,
                },
                message,
            });
        });
    }

    /// Records a loss (the callback's job; a test may call it). The first loss stays: a lost
    /// device reports once, and a later record is the same loss told again.
    pub fn record(&self, loss: Loss) {
        if let Ok(mut slot) = self.0.lock()
            && slot.is_none()
        {
            *slot = Some(loss);
        }
    }

    /// The loss, if the device was lost.
    pub fn lost(&self) -> Option<Loss> {
        self.0.lock().ok().and_then(|slot| slot.clone())
    }
}

/// Whether to rebuild after `loss`. Anything but a deliberate `destroy` is worth it. A destroyed
/// device was destroyed by somebody who meant it (an embedder, a test harness, the browser tearing
/// the page down), so the surface does not bring it back and says it is unavailable. Tests
/// pass `forced` to treat a deliberate loss as an unknown loss and exercise recovery.
pub fn worth_recovering(loss: &Loss, forced: bool) -> bool {
    forced || loss.reason == LossReason::Unknown
}

/// What a surface does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Ask for a device and build the renderer now.
    Attempt,
    /// Wait this many milliseconds, then ask again.
    Wait {
        /// Milliseconds to wait.
        ms: u64,
    },
    /// The budget is spent: say unavailable.
    GiveUp,
}

/// The longest wait between two attempts, milliseconds.
const MAX_WAIT_MS: u64 = 1_000;
/// The first wait after a failed attempt, milliseconds; each failure doubles it.
const FIRST_WAIT_MS: u64 = 100;

/// The retry schedule inside the budget. Pure: it holds no clock, the caller gives it the time
/// in milliseconds from any fixed point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    lost_at_ms: u64,
    budget_ms: u64,
    failures: u32,
    last_failure_ms: u64,
}

impl Schedule {
    /// A schedule for a loss at `lost_at_ms` with the standard [`BUDGET_MS`].
    pub fn new(lost_at_ms: u64) -> Schedule {
        Schedule::with_budget(lost_at_ms, BUDGET_MS)
    }

    /// A schedule with another budget (tests).
    pub fn with_budget(lost_at_ms: u64, budget_ms: u64) -> Schedule {
        Schedule {
            lost_at_ms,
            budget_ms,
            failures: 0,
            last_failure_ms: lost_at_ms,
        }
    }

    /// When the budget ends, milliseconds.
    pub fn deadline_ms(&self) -> u64 {
        self.lost_at_ms.saturating_add(self.budget_ms)
    }

    /// Failed attempts so far.
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// An attempt failed at `now_ms`.
    pub fn failed(&mut self, now_ms: u64) {
        self.failures = self.failures.saturating_add(1);
        self.last_failure_ms = now_ms;
    }

    /// What to do at `now_ms`: give up at the deadline; try at once the first time; after a
    /// failure wait 100 ms, then 200, 400, 800 and 1000 at most, never past the deadline.
    pub fn next(&self, now_ms: u64) -> Step {
        let deadline = self.deadline_ms();
        if now_ms >= deadline {
            return Step::GiveUp;
        }
        if self.failures == 0 {
            return Step::Attempt;
        }
        let shift = (self.failures - 1).min(4);
        let wait = (FIRST_WAIT_MS << shift).min(MAX_WAIT_MS);
        let ready_at = self.last_failure_ms.saturating_add(wait);
        if now_ms >= ready_at {
            Step::Attempt
        } else {
            Step::Wait {
                ms: ready_at.min(deadline) - now_ms,
            }
        }
    }
}

/// For this many milliseconds after a successful recovery a second loss is final: the surface says
/// unavailable and does not recover again. wgpu 30.0.2 reports an out-of-memory in its backend as
/// `Unknown`, so a frame that loses the device every time it draws would otherwise be rebuilt for
/// ever.
pub const REPEAT_LOSS_WINDOW_MS: u64 = 10_000;

/// Whether a loss `since_recovery_ms` after the last successful recovery (`None` when there
/// was none) is a repeat: inside [`REPEAT_LOSS_WINDOW_MS`], the surface says unavailable.
pub fn is_repeat_loss(since_recovery_ms: Option<u64>) -> bool {
    since_recovery_ms.is_some_and(|ms| ms < REPEAT_LOSS_WINDOW_MS)
}

/// The end of a recovery's budget, for a caller that does its steps itself: native only (it holds
/// a monotonic clock).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
pub struct Deadline {
    start: std::time::Instant,
    budget_ms: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl Deadline {
    /// A deadline `budget_ms` from now.
    pub fn new(budget_ms: u64) -> Deadline {
        Deadline {
            start: std::time::Instant::now(),
            budget_ms,
        }
    }

    /// Milliseconds since the deadline was set.
    pub fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Time left, zero once the budget is spent.
    pub fn remaining(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.budget_ms.saturating_sub(self.elapsed_ms()))
    }

    /// Whether the budget is spent.
    pub fn passed(&self) -> bool {
        self.elapsed_ms() >= self.budget_ms
    }

    /// `Ok` while time is left, else an error naming the step that finished too late. A step that
    /// succeeded after the deadline is not accepted: the budget is for the whole recovery.
    pub fn check(&self, step: &str) -> Result<(), String> {
        if self.passed() {
            Err(format!(
                "{step} finished after the {} ms budget ({} ms in)",
                self.budget_ms,
                self.elapsed_ms()
            ))
        } else {
            Ok(())
        }
    }
}

/// Runs `attempt` until it succeeds or `budget_ms` has passed since the call, waiting between
/// failures as [`Schedule`] says. The attempt is given the [`Deadline`] and is to build and
/// warm everything it returns inside it, checking after each step (`Deadline::check`); a value
/// that arrives after the deadline is dropped and counts as a failure, so the budget is for the
/// whole recovery. Returns the value and the number of attempts it took, or the last failure's
/// text. Blocks the thread, so it is native only.
#[cfg(not(target_arch = "wasm32"))]
pub fn recover_blocking<T>(
    budget_ms: u64,
    mut attempt: impl FnMut(&Deadline) -> Result<T, String>,
) -> Result<(T, u32), String> {
    let deadline = Deadline::new(budget_ms);
    let mut schedule = Schedule::with_budget(0, budget_ms);
    let mut last = String::from("no attempt was made");
    loop {
        match schedule.next(deadline.elapsed_ms()) {
            Step::GiveUp => {
                return Err(format!(
                    "no device within {budget_ms} ms and {} attempts: {last}",
                    schedule.failures()
                ));
            }
            Step::Wait { ms } => std::thread::sleep(std::time::Duration::from_millis(ms)),
            Step::Attempt => match attempt(&deadline).and_then(|value| {
                deadline.check("the attempt")?;
                Ok(value)
            }) {
                Ok(value) => return Ok((value, schedule.failures() + 1)),
                Err(message) => {
                    last = message;
                    schedule.failed(deadline.elapsed_ms());
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loss(reason: LossReason) -> Loss {
        Loss {
            reason,
            message: "gone".into(),
        }
    }

    #[test]
    fn the_watch_keeps_the_first_loss_and_every_clone_sees_it() {
        let watch = LossWatch::new();
        let clone = watch.clone();
        assert_eq!(watch.lost(), None);
        clone.record(loss(LossReason::Unknown));
        watch.record(loss(LossReason::Destroyed));
        assert_eq!(watch.lost(), Some(loss(LossReason::Unknown)));
        assert_eq!(clone.lost(), Some(loss(LossReason::Unknown)));
    }

    #[test]
    fn only_a_deliberate_destroy_is_not_recovered_unless_forced() {
        assert!(worth_recovering(&loss(LossReason::Unknown), false));
        assert!(!worth_recovering(&loss(LossReason::Destroyed), false));
        assert!(worth_recovering(&loss(LossReason::Destroyed), true));
        assert!(worth_recovering(&loss(LossReason::Unknown), true));
    }

    #[test]
    fn the_first_attempt_is_at_once() {
        let s = Schedule::new(10_000);
        assert_eq!(s.next(10_000), Step::Attempt);
        assert_eq!(s.deadline_ms(), 15_000);
    }

    #[test]
    fn waits_double_from_100_to_1000_after_failures() {
        let mut s = Schedule::new(0);
        let mut now = 0;
        let mut waits = Vec::new();
        for _ in 0..7 {
            assert_eq!(s.next(now), Step::Attempt);
            s.failed(now);
            match s.next(now) {
                Step::Wait { ms } => {
                    waits.push(ms);
                    now += ms;
                }
                other => panic!("expected a wait, got {other:?}"),
            }
        }
        assert_eq!(waits, vec![100, 200, 400, 800, 1000, 1000, 1000]);
    }

    #[test]
    fn a_slow_attempt_waits_from_when_it_failed_not_from_when_it_began() {
        let mut s = Schedule::new(0);
        assert_eq!(s.next(0), Step::Attempt);
        // the attempt took 700 ms and failed at 700
        s.failed(700);
        assert_eq!(s.next(700), Step::Wait { ms: 100 });
        assert_eq!(s.next(800), Step::Attempt);
    }

    #[test]
    fn the_schedule_gives_up_at_the_deadline_and_never_waits_past_it() {
        let mut s = Schedule::with_budget(0, 1_000);
        s.failed(950);
        // the wait would end at 1050, past the deadline: it ends at the deadline
        assert_eq!(s.next(950), Step::Wait { ms: 50 });
        assert_eq!(s.next(1_000), Step::GiveUp);
        assert_eq!(s.next(60_000), Step::GiveUp);
        let always = Schedule::with_budget(0, 0);
        assert_eq!(always.next(0), Step::GiveUp, "no budget, no attempt");
    }

    #[test]
    fn the_budget_is_five_seconds() {
        assert_eq!(BUDGET_MS, 5_000);
        assert_eq!(Schedule::new(7).deadline_ms(), 5_007);
        assert_eq!(
            Schedule::new(u64::MAX).deadline_ms(),
            u64::MAX,
            "no overflow"
        );
    }

    #[test]
    fn blocking_recovery_returns_the_value_and_the_attempts_it_took() {
        let mut calls = 0;
        let got = recover_blocking(5_000, |_| {
            calls += 1;
            if calls < 3 {
                Err(format!("try {calls}"))
            } else {
                Ok("device")
            }
        });
        assert_eq!(got, Ok(("device", 3)));
    }

    #[test]
    fn blocking_recovery_gives_up_inside_its_budget_with_the_last_failure() {
        let start = std::time::Instant::now();
        let got: Result<((), u32), String> = recover_blocking(300, |_| Err("no adapter".into()));
        let message = got.expect_err("never succeeds");
        assert!(message.contains("no adapter"), "{message}");
        assert!(message.contains("300 ms"), "{message}");
        assert!(
            start.elapsed() < std::time::Duration::from_millis(1_500),
            "it must stop near its budget, took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_value_that_arrives_after_the_deadline_is_not_accepted() {
        // the attempt succeeds, but only after 120 ms of a 60 ms budget: end to end means late is
        // a failure, and the schedule then has no time left to try again
        let mut built = 0;
        let got = recover_blocking(60, |_| {
            built += 1;
            std::thread::sleep(std::time::Duration::from_millis(120));
            Ok("late device")
        });
        let message = got.expect_err("a late success is dropped");
        assert!(
            message.contains("finished after the 60 ms budget"),
            "{message}"
        );
        assert_eq!(built, 1, "no second attempt past the deadline");
    }

    #[test]
    fn an_attempt_can_check_the_deadline_between_its_steps() {
        let got: Result<((), u32), String> = recover_blocking(40, |deadline| {
            std::thread::sleep(std::time::Duration::from_millis(80));
            deadline.check("the warm-up")?;
            Ok(())
        });
        let message = got.expect_err("the warm-up was too late");
        assert!(message.contains("the warm-up finished after"), "{message}");
        let deadline = Deadline::new(10_000);
        assert!(deadline.check("x").is_ok());
        assert!(!deadline.passed());
        assert!(deadline.remaining() > std::time::Duration::from_secs(9));
        let spent = Deadline::new(0);
        assert!(spent.passed());
        assert_eq!(spent.remaining(), std::time::Duration::ZERO);
    }

    #[test]
    fn a_second_loss_inside_ten_seconds_of_a_recovery_is_a_repeat() {
        assert!(!is_repeat_loss(None), "no recovery yet");
        assert!(is_repeat_loss(Some(0)));
        assert!(is_repeat_loss(Some(9_999)));
        assert!(!is_repeat_loss(Some(10_000)));
        assert_eq!(REPEAT_LOSS_WINDOW_MS, 10_000);
    }
}
