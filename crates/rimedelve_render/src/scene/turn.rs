//! Quarter-turn animation and the exact basis of its four resting orientations.
//!
//! Pure CPU code with no GPU types and no clocks: a turn is stepped by the seconds the caller
//! passes, so a test gives the same result on every run.
//!
//! **Yaw** is an integer, in 1/4096 of a full circle ([`Yaw`]); a quarter turn is
//! [`QUARTER`] units. Every resting orientation is an exact multiple, so the basis at rest comes
//! from an integer table (`0` and `+-1` entries, no trigonometry) and a camera at rest is a pure
//! function of its focus and its orientation: four turns return to the same camera, bit for bit.
//! Only a yaw between two quarters takes sines and cosines.
//!
//! **Axes.** World axes are those of [`super::camera`]: `x` east, `y` up, `z` north. At
//! `Deg0` the camera looks north from the south (screen right is east, screen up is north). Each
//! step on is a quarter turn clockwise seen from above, so at `Deg90` the camera looks east from
//! the west: screen up is east and screen right is south. That is the direction of
//! [`TurnDir::Right`].

use super::camera::pitch;
use super::follow::Orientation;
use super::math::V3;

/// Yaw units in a full circle.
pub const FULL_TURN: u16 = 4096;
/// Yaw units in a quarter turn (90 degrees).
pub const QUARTER: u16 = 1024;

/// The yaw of the camera: whole units of 1/4096 of a circle, `0` being [`Orientation::Deg0`],
/// growing clockwise seen from above (the direction of [`TurnDir::Right`]). Always below
/// [`FULL_TURN`]: a larger value wraps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Yaw(u16);

impl Yaw {
    /// The yaw of a resting orientation.
    pub const fn of(orientation: Orientation) -> Yaw {
        Yaw(orientation.index() as u16 * QUARTER)
    }

    /// A yaw of `units` (wrapped into one circle).
    pub const fn from_units(units: u32) -> Yaw {
        Yaw((units % FULL_TURN as u32) as u16)
    }

    /// The yaw in units, `0` to `FULL_TURN - 1`.
    pub const fn units(self) -> u16 {
        self.0
    }

    /// The orientation this yaw is exactly at, or `None` between two.
    pub const fn orientation(self) -> Option<Orientation> {
        if self.0.is_multiple_of(QUARTER) {
            Some(Orientation::from_index((self.0 / QUARTER) as u8))
        } else {
            None
        }
    }

    /// Whether the yaw is a resting orientation.
    pub const fn is_rest(self) -> bool {
        self.0.is_multiple_of(QUARTER)
    }

    /// The nearest resting orientation; a yaw exactly half way takes the one ahead (clockwise),
    /// so the choice is the same on every run.
    pub const fn nearest(self) -> Orientation {
        let q = (self.0 as u32 + QUARTER as u32 / 2) / QUARTER as u32;
        Orientation::from_index((q % 4) as u8)
    }

    /// The yaw in degrees, for printing.
    pub fn degrees(self) -> f32 {
        f32::from(self.0) * 360.0 / f32::from(FULL_TURN)
    }

    /// This yaw `delta` units clockwise (negative: counter-clockwise), wrapped.
    pub fn turned(self, delta: i32) -> Yaw {
        Yaw(i64::from(self.0)
            .wrapping_add(i64::from(delta))
            .rem_euclid(i64::from(FULL_TURN)) as u16)
    }
}

/// The horizontal axes of a resting orientation, as integer `(x, z)` pairs: screen right and
/// screen up. They are exactly what the `cos` and `sin` of a quarter turn are.
pub const fn quarter_axes(o: Orientation) -> ([i8; 2], [i8; 2]) {
    match o {
        Orientation::Deg0 => ([1, 0], [0, 1]),
        Orientation::Deg90 => ([0, -1], [1, 0]),
        Orientation::Deg180 => ([-1, 0], [0, -1]),
        Orientation::Deg270 => ([0, 1], [-1, 0]),
    }
}

/// The horizontal axes of a yaw: screen right and the horizontal direction of screen up, each as
/// an `(x, z)` pair. Exact (from the integer table) at a resting yaw; trigonometric between.
pub fn axes_of(yaw: Yaw) -> ([f32; 2], [f32; 2]) {
    if let Some(o) = yaw.orientation() {
        let (r, u) = quarter_axes(o);
        return (
            [f32::from(r[0]), f32::from(r[1])],
            [f32::from(u[0]), f32::from(u[1])],
        );
    }
    // f64 for the angle, narrowed once: a tiny difference between two platforms' sines then
    // almost never reaches the f32
    let a = f64::from(yaw.0) * std::f64::consts::TAU / f64::from(FULL_TURN);
    let (s, c) = a.sin_cos();
    ([c as f32, -s as f32], [s as f32, c as f32])
}

/// The camera basis at `yaw`: right, up the screen and forward (into the screen and down), at the
/// camera's pitch. At [`Yaw::of`]`(Deg0)` it is bit for bit [`super::camera::basis`].
pub fn basis_of(yaw: Yaw) -> [V3; 3] {
    let p = pitch();
    let (s, c) = (p.sin(), p.cos());
    let (r, uh) = axes_of(yaw);
    [
        [r[0], 0.0, r[1]],
        [s * uh[0], c, s * uh[1]],
        [c * uh[0], -s, c * uh[1]],
    ]
}

/// Which way a turn goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnDir {
    /// A quarter turn clockwise seen from above: `Deg0` to `Deg90`.
    Right,
    /// A quarter turn counter-clockwise: `Deg0` to `Deg270`.
    Left,
}

impl TurnDir {
    /// The orientation one quarter turn from `from` this way.
    pub fn apply(self, from: Orientation) -> Orientation {
        match self {
            TurnDir::Right => from.next(),
            TurnDir::Left => from.prev(),
        }
    }

    fn sign(self) -> i32 {
        match self {
            TurnDir::Right => 1,
            TurnDir::Left => -1,
        }
    }
}

/// How long a quarter turn takes, in seconds.
pub const TURN_DURATION_S: f32 = 0.5;

/// The turn animation: a quarter turn eased over [`Turn::duration_s`] seconds, with at most one
/// more turn queued behind it. The yaw depends only on the steps it is given. It never goes
/// backwards, advances at least one unit every step and arrives at the target exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    /// The orientation the turn started from (the resting one when idle).
    from: Orientation,
    dir: TurnDir,
    active: bool,
    elapsed_s: f64,
    duration_s: f64,
    /// Units already turned in this turn, 0 to [`QUARTER`].
    done: u16,
    queued: Option<TurnDir>,
}

impl Turn {
    /// An idle turn at `orientation`, taking `duration_s` seconds a quarter turn (a value that is
    /// not a positive finite number counts as [`TURN_DURATION_S`]).
    pub fn new(orientation: Orientation, duration_s: f32) -> Turn {
        let duration_s = if duration_s.is_finite() && duration_s > 0.0 {
            duration_s
        } else {
            TURN_DURATION_S
        };
        Turn {
            from: orientation,
            dir: TurnDir::Right,
            active: false,
            elapsed_s: 0.0,
            duration_s: f64::from(duration_s),
            done: 0,
            queued: None,
        }
    }

    /// Asks for a turn. Idle: it starts at once and this returns `true`. Turning: it is queued
    /// behind the one running (a second request replaces the queued one) and this returns
    /// `false`.
    pub fn request(&mut self, dir: TurnDir) -> bool {
        if self.active {
            self.queued = Some(dir);
            false
        } else {
            self.begin(dir);
            true
        }
    }

    fn begin(&mut self, dir: TurnDir) {
        self.dir = dir;
        self.active = true;
        self.elapsed_s = 0.0;
        self.done = 0;
    }

    /// Whether a turn is running.
    pub fn active(&self) -> bool {
        self.active
    }

    /// The turn queued behind the running one.
    pub fn queued(&self) -> Option<TurnDir> {
        self.queued
    }

    /// The orientation the camera rests at, or, while turning, the one it started from.
    pub fn from(&self) -> Orientation {
        self.from
    }

    /// The orientation the camera is turning to, or the resting one when idle.
    pub fn target(&self) -> Orientation {
        if self.active {
            self.dir.apply(self.from)
        } else {
            self.from
        }
    }

    /// The orientation after the running turn and the one queued behind it, if any.
    pub fn final_target(&self) -> Orientation {
        match (self.active, self.queued) {
            (true, Some(q)) => q.apply(self.target()),
            _ => self.target(),
        }
    }

    /// The yaw now.
    pub fn yaw(&self) -> Yaw {
        Yaw::of(self.from).turned(self.dir.sign() * i32::from(self.done) * i32::from(self.active))
    }

    /// Seconds one quarter turn takes.
    pub fn duration_s(&self) -> f32 {
        self.duration_s as f32
    }

    /// Advances by `dt_s` seconds (a step that is not a positive finite number moves nothing). A
    /// finished turn starts the queued one on the next step. Returns the yaw after the step.
    pub fn step(&mut self, dt_s: f32) -> Yaw {
        if !self.active {
            if let Some(q) = self.queued.take() {
                self.begin(q);
            } else {
                return self.yaw();
            }
        }
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return self.yaw();
        }
        self.elapsed_s += f64::from(dt_s.min(10.0));
        let t = (self.elapsed_s / self.duration_s + 1e-9).min(1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        let want = (eased * f64::from(QUARTER)).round() as u16;
        // never backwards, at least one unit a step until the end
        let next = want.max(self.done.saturating_add(1)).min(QUARTER);
        self.done = if t >= 1.0 { QUARTER } else { next };
        if self.done >= QUARTER {
            let to = self.dir.apply(self.from);
            let yaw = Yaw::of(to);
            self.from = to;
            self.active = false;
            self.done = 0;
            self.elapsed_s = 0.0;
            return yaw;
        }
        self.yaw()
    }

    /// Cuts to `orientation` with no animation.
    pub fn cut(&mut self, orientation: Orientation) {
        self.from = orientation;
        self.active = false;
        self.done = 0;
        self.elapsed_s = 0.0;
        self.queued = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::camera::basis;

    #[test]
    fn the_resting_basis_is_exact_and_deg0_gives_the_camera_basis() {
        assert_eq!(basis_of(Yaw::of(Orientation::Deg0)), basis());
        for k in 0..4u8 {
            let [r, u, f] = basis_of(Yaw::of(Orientation::from_index(k)));
            // entries of the right vector are exactly 0, 1 or -1
            for c in r {
                assert!(c == 0.0 || c == 1.0 || c == -1.0, "{r:?}");
            }
            assert_eq!(r[1], 0.0);
            // orthonormal to rounding
            let d = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            assert!((d(r, u)).abs() < 1e-6 && (d(r, f)).abs() < 1e-6 && (d(u, f)).abs() < 1e-6);
            assert!((d(u, u) - 1.0).abs() < 1e-6 && (d(f, f) - 1.0).abs() < 1e-6);
            // the right vector and the up vector are the horizontal axes of the table
            let (ra, ua) = quarter_axes(Orientation::from_index(k));
            assert_eq!([r[0], r[2]], [f32::from(ra[0]), f32::from(ra[1])]);
            assert_eq!(f32::signum(u[0]) as i8 * (u[0] != 0.0) as i8, ua[0]);
            assert_eq!(f32::signum(u[2]) as i8 * (u[2] != 0.0) as i8, ua[1]);
        }
    }

    #[test]
    fn a_quarter_turn_moves_screen_up_clockwise_from_above() {
        // Deg90: the camera looks east, screen up is east, screen right is south (-z)
        let (r, u) = quarter_axes(Orientation::Deg90);
        assert_eq!(u, [1, 0]);
        assert_eq!(r, [0, -1]);
        // the exact table is the limit of the trigonometric axes
        for k in 0..4u16 {
            let a = axes_of(Yaw::from_units(u32::from(k * QUARTER)));
            let (r, u) = quarter_axes(Orientation::from_index(k as u8));
            assert_eq!(a.0, [f32::from(r[0]), f32::from(r[1])]);
            assert_eq!(a.1, [f32::from(u[0]), f32::from(u[1])]);
            // one unit before a quarter is within a hair of it
            let near = axes_of(Yaw::from_units(
                u32::from(k * QUARTER) + u32::from(FULL_TURN) - 1,
            ));
            assert!((near.0[0] - a.0[0]).abs() < 2e-3 && (near.1[1] - a.1[1]).abs() < 2e-3);
        }
    }

    #[test]
    fn yaw_wraps_rounds_to_the_nearest_quarter_and_names_rests() {
        assert_eq!(Yaw::from_units(4096), Yaw::default());
        assert_eq!(Yaw::default().turned(-1).units(), 4095);
        assert_eq!(Yaw::of(Orientation::Deg270).turned(1024), Yaw::default());
        assert_eq!(Yaw::default().nearest(), Orientation::Deg0);
        assert_eq!(Yaw::from_units(511).nearest(), Orientation::Deg0);
        assert_eq!(
            Yaw::from_units(512).nearest(),
            Orientation::Deg90,
            "half way goes ahead"
        );
        assert_eq!(Yaw::from_units(1535).nearest(), Orientation::Deg90);
        assert_eq!(Yaw::from_units(1536).nearest(), Orientation::Deg180);
        assert_eq!(Yaw::from_units(4095).nearest(), Orientation::Deg0, "wraps");
        assert!(Yaw::of(Orientation::Deg180).is_rest());
        assert!(!Yaw::from_units(1).is_rest());
        assert_eq!(
            Yaw::from_units(2048).orientation(),
            Some(Orientation::Deg180)
        );
        assert_eq!(Yaw::from_units(2049).orientation(), None);
        assert_eq!(Yaw::of(Orientation::Deg90).degrees(), 90.0);
    }

    /// Steps a turn `steps` times by `dt` seconds; returns every yaw, the first being the start.
    fn run(turn: &mut Turn, steps: u32, dt: f32) -> Vec<u16> {
        let mut v = vec![turn.yaw().units()];
        for _ in 0..steps {
            v.push(turn.step(dt).units());
        }
        v
    }

    #[test]
    fn a_turn_makes_progress_every_frame_and_arrives_exactly() {
        for dir in [TurnDir::Right, TurnDir::Left] {
            let mut t = Turn::new(Orientation::Deg0, 0.5);
            assert!(t.request(dir));
            assert!(t.active());
            let yaws = run(&mut t, 30, 1.0 / 60.0);
            let want = Yaw::of(dir.apply(Orientation::Deg0)).units();
            assert_eq!(
                *yaws.last().expect("frames"),
                want,
                "{dir:?}: exact arrival"
            );
            assert!(!t.active());
            assert_eq!(t.from(), dir.apply(Orientation::Deg0));
            // every step moves at least one unit, all the right way
            for w in yaws.windows(2) {
                let step = (i32::from(w[1]) - i32::from(w[0]) + i32::from(FULL_TURN / 2))
                    .rem_euclid(i32::from(FULL_TURN))
                    - i32::from(FULL_TURN / 2);
                assert_eq!(step.signum(), dir.sign(), "{dir:?} {yaws:?}");
                assert!(
                    step.unsigned_abs() >= 1,
                    "no frame without progress: {yaws:?}"
                );
            }
            // eased: slow start and end, fast in the middle
            let steps: Vec<i32> = yaws
                .windows(2)
                .map(|w| {
                    ((i32::from(w[1]) - i32::from(w[0]) + i32::from(FULL_TURN / 2))
                        .rem_euclid(i32::from(FULL_TURN))
                        - i32::from(FULL_TURN / 2))
                    .abs()
                })
                .collect();
            assert!(
                steps[0] < steps[steps.len() / 2]
                    && steps[steps.len() - 1] < steps[steps.len() / 2]
            );
        }
    }

    #[test]
    fn a_turn_takes_the_same_time_at_any_frame_rate() {
        for (frames, dt) in [
            (30_u32, 1.0_f32 / 60.0),
            (15, 1.0 / 30.0),
            (60, 1.0 / 120.0),
        ] {
            let mut t = Turn::new(Orientation::Deg90, 0.5);
            t.request(TurnDir::Right);
            let yaws = run(&mut t, frames, dt);
            assert!(!t.active(), "{frames} frames at {dt}");
            assert_eq!(
                *yaws.last().expect("frames"),
                Yaw::of(Orientation::Deg180).units()
            );
            let before = &yaws[..yaws.len() - 1];
            assert!(
                before
                    .iter()
                    .all(|y| *y != Yaw::of(Orientation::Deg180).units()),
                "arrives on the last frame and not before"
            );
        }
    }

    #[test]
    fn a_second_request_queues_one_turn_and_four_turns_come_home() {
        let mut t = Turn::new(Orientation::Deg0, 0.5);
        assert!(t.request(TurnDir::Right));
        assert!(!t.request(TurnDir::Right), "queued behind the running turn");
        assert!(
            !t.request(TurnDir::Left),
            "a later request replaces the queued one"
        );
        assert_eq!(t.queued(), Some(TurnDir::Left));
        assert_eq!(t.final_target(), Orientation::Deg0);
        assert_eq!(t.target(), Orientation::Deg90);
        run(&mut t, 30, 1.0 / 60.0);
        assert_eq!(t.from(), Orientation::Deg90);
        // the queued turn starts on the next step
        t.step(1.0 / 60.0);
        assert!(t.active());
        run(&mut t, 31, 1.0 / 60.0);
        assert!(!t.active());
        assert_eq!(t.from(), Orientation::Deg0);
        assert_eq!(t.yaw(), Yaw::default());
        for _ in 0..4 {
            assert!(t.request(TurnDir::Right));
            run(&mut t, 30, 1.0 / 60.0);
        }
        assert_eq!(t.yaw(), Yaw::default(), "four turns return");
    }

    #[test]
    fn a_bad_step_moves_nothing_and_a_bad_duration_is_the_default() {
        let mut t = Turn::new(Orientation::Deg0, f32::NAN);
        assert_eq!(t.duration_s(), TURN_DURATION_S);
        t.request(TurnDir::Right);
        for dt in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(t.step(dt).units(), 0, "{dt}");
        }
        assert!(t.active());
        // a pause counts as at most ten seconds, long enough to finish
        t.step(1.0e9);
        assert!(!t.active());
        assert_eq!(t.yaw(), Yaw::of(Orientation::Deg90));
        t.cut(Orientation::Deg270);
        assert_eq!(t.yaw(), Yaw::of(Orientation::Deg270));
    }
}
