//! Settled screenshots on a manual clock (native only). A capture draws from the flat view
//! or from the GPU scene selected by `--scene`.
//!
//! `capture_settled` refuses a source that is not settled after the last frame. The cell view keeps
//! no history, so it is settled after its first frame. The scene smooths its zones over time, so it
//! is settled when its history has warmed up (20 frames) and the world has not changed for 20
//! frames. The render clock moves the lights in neither.

use crate::cli::Tier;
use crate::native::write_rgba_png;
#[cfg(test)]
use crate::play_script;
use crate::ui_host::{UiHost, render_docked};
use rimedelve_game::Game;
use rimedelve_render::capture::{
    CaptureError, Frame, FrameSource, MAX_CAPTURE_FRAMES, ManualClock, capture_settled, frame_hash,
};
use rimedelve_render::passes::{SceneSession, tier::FULL};
use rimedelve_render::{CellSize, OffscreenRenderer};

/// The cell view as a frame source: one game state, one view, one camera.
pub struct CellViewSource {
    game: Game,
    view: (u16, u16),
    cell: CellSize,
    camera: Option<(i32, i32)>,
    gpu: OffscreenRenderer,
    /// The UI's strings and atlas (English): the HUD is drawn over the world.
    host: UiHost,
    rendered: u32,
}

impl CellViewSource {
    /// Opens the GPU and holds `game` to draw at `view` cells of size `cell`.
    pub fn new(
        game: Game,
        view: (u16, u16),
        cell: CellSize,
        camera: Option<(i32, i32)>,
    ) -> Result<CellViewSource, String> {
        Ok(CellViewSource {
            game,
            view,
            cell,
            camera,
            gpu: OffscreenRenderer::new().map_err(|e| e.to_string())?,
            host: UiHost::english(),
            rendered: 0,
        })
    }
}

impl FrameSource for CellViewSource {
    /// The cell view is a pure function of the game state, the view and the camera: the
    /// clock is accepted and does not enter the picture.
    fn render(&mut self, _clock: ManualClock) -> Result<Frame, CaptureError> {
        // The docked frame: the window is `view` cells of `cell`, the world above the HUD and the
        // UI layer over the rest.
        let window = (
            u32::from(self.view.0) * self.cell.w,
            u32::from(self.view.1) * self.cell.h,
        );
        let (width, height, rgba) = render_docked(
            &mut self.gpu,
            &self.host,
            &self.game,
            window,
            self.cell,
            self.camera,
        )
        .map_err(CaptureError::Source)?;
        self.rendered += 1;
        Ok(Frame {
            width,
            height,
            rgba,
        })
    }

    /// No history: settled once a frame has been drawn.
    fn settled(&self) -> bool {
        self.rendered >= 1
    }
}

/// The GPU scene as a frame source: the same game and view as [`CellViewSource`], drawn by the
/// scene's render passes on its own device.
pub struct SceneSource {
    session: SceneSession,
    game: Game,
    camera: Option<(i32, i32)>,
}

impl SceneSource {
    /// Opens the GPU and holds `game` to draw at `view` cells of size `cell`. `camera` pins
    /// the lattice cell at the top-left of the world area (`--camera X,Y`, whole cells); none
    /// follows the party.
    pub fn new(
        game: Game,
        view: (u16, u16),
        cell: CellSize,
        camera: Option<(i32, i32)>,
    ) -> Result<SceneSource, String> {
        Ok(SceneSource {
            session: SceneSession::new(&game, FULL, view.0, view.1, cell)?,
            game,
            camera,
        })
    }
}

impl FrameSource for SceneSource {
    /// The clock is accepted and does not enter the picture: the lights stand still, and the zone
    /// smoothing takes the same fixed step for every frame drawn.
    fn render(&mut self, _clock: ManualClock) -> Result<Frame, CaptureError> {
        let mut camera = self.session.camera_for(&self.game);
        if let Some((x, y)) = self.camera {
            camera.x0 = x;
            camera.y0 = y;
        }
        self.session
            .draw(&self.game, &camera)
            .map_err(CaptureError::Source)?;
        let rgba = self.session.read_pixels().map_err(CaptureError::Source)?;
        let (width, height) = self.session.size();
        Ok(Frame {
            width,
            height,
            rgba,
        })
    }

    /// Settled as the renderer says: the zone history has warmed up since the last reset and the
    /// world has not changed for 20 frames.
    fn settled(&self) -> bool {
        self.session.renderer.settled()
    }
}

/// The source a capture draws with: the cell view, or the GPU scene (`--scene`).
pub enum ViewSource {
    /// The CPU cell view (boxed: each holds a device).
    Cells(Box<CellViewSource>),
    /// The GPU scene (boxed: it holds a device, a renderer and its targets).
    Scene(Box<SceneSource>),
}

impl ViewSource {
    /// Opens the GPU for `game`: the scene when `scene` is set, else the cell view.
    pub fn new(
        scene: bool,
        game: Game,
        view: (u16, u16),
        cell: CellSize,
        camera: Option<(i32, i32)>,
    ) -> Result<ViewSource, String> {
        if scene {
            SceneSource::new(game, view, cell, camera).map(|s| ViewSource::Scene(Box::new(s)))
        } else {
            CellViewSource::new(game, view, cell, camera).map(|s| ViewSource::Cells(Box::new(s)))
        }
    }
}

impl FrameSource for ViewSource {
    fn render(&mut self, clock: ManualClock) -> Result<Frame, CaptureError> {
        match self {
            ViewSource::Cells(s) => s.render(clock),
            ViewSource::Scene(s) => s.render(clock),
        }
    }

    fn settled(&self) -> bool {
        match self {
            ViewSource::Cells(s) => s.settled(),
            ViewSource::Scene(s) => s.settled(),
        }
    }
}

/// Refuses a tier other than `full`, the only one the cell view and the offscreen pictures have, so
/// nobody takes a picture for one of another tier.
pub fn check_supported(tier: Option<Tier>) -> Result<(), String> {
    match tier {
        None | Some(Tier::Full) => Ok(()),
        Some(Tier::Reduced) => {
            Err("tier reduced: only the full tier is available outside a 3D window".to_string())
        }
        Some(Tier::Low) => {
            Err("tier low: only the full tier is available outside a 3D window".to_string())
        }
    }
}

/// What a settled capture came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureReport {
    pub width: u32,
    pub height: u32,
    pub rendered: u32,
    pub settled_after: u32,
    pub clock_ns: u64,
    pub hash: String,
}

impl CaptureReport {
    /// The `CAPTURE` line that `--screenshot` prints, for a script to read.
    pub fn line(&self) -> String {
        format!(
            "CAPTURE frames={} settled_after={} clock_ns={} size={}x{} hash={}",
            self.rendered, self.settled_after, self.clock_ns, self.width, self.height, self.hash
        )
    }
}

/// Draws `frames` manual-clock frames of `game` and writes the settled last one to `path`.
pub fn capture_screenshot(
    game: Game,
    path: &str,
    view: (u16, u16),
    cell: CellSize,
    camera: Option<(i32, i32)>,
    frames: u32,
    scene: bool,
) -> Result<CaptureReport, String> {
    // Refused before the GPU is opened, with the words capture_settled uses.
    if frames == 0 {
        return Err(CaptureError::NoFrames.to_string());
    }
    if frames > MAX_CAPTURE_FRAMES {
        return Err(CaptureError::TooManyFrames { asked: frames }.to_string());
    }
    let mut source = ViewSource::new(scene, game, view, cell, camera)?;
    let captured = capture_settled(&mut source, frames).map_err(|e| e.to_string())?;
    write_rgba_png(
        path,
        captured.frame.width,
        captured.frame.height,
        &captured.frame.rgba,
    )?;
    Ok(CaptureReport {
        width: captured.frame.width,
        height: captured.frame.height,
        rendered: captured.rendered,
        settled_after: captured.settled_after,
        clock_ns: captured.clock.nanos(),
        hash: frame_hash(&captured.frame.rgba),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_game::{Level, SCAFFOLD_LEVEL, parse_level};
    use std::path::Path;

    fn scaffold_level() -> Level {
        parse_level(SCAFFOLD_LEVEL).expect("scaffold parses")
    }

    #[test]
    fn only_the_full_tier_is_available_outside_a_3d_window() {
        assert!(check_supported(None).is_ok());
        assert!(check_supported(Some(Tier::Full)).is_ok());
        assert!(
            check_supported(Some(Tier::Reduced))
                .expect_err("no")
                .contains("only the full tier")
        );
        assert!(check_supported(Some(Tier::Low)).is_err());
    }

    #[test]
    fn a_capture_of_no_frames_or_too_many_is_refused_before_the_gpu_is_opened() {
        let cell = CellSize { w: 8, h: 16 };
        let game = || play_script(scaffold_level(), "w").expect("plays");
        let err = capture_screenshot(game(), "/nonexistent/x.png", (80, 30), cell, None, 0, false)
            .expect_err("0 frames");
        assert!(err.contains("at least one frame"), "{err}");
        let err = capture_screenshot(
            game(),
            "/nonexistent/x.png",
            (80, 30),
            cell,
            None,
            601,
            false,
        )
        .expect_err("601 frames");
        assert!(err.contains("601 frames asked for"), "{err}");
        assert!(err.contains("at most 600"), "{err}");
    }

    // The tests below draw on the GPU and check nothing by default; see the README.

    /// The docked picture of the scaffold game in a window of `view` cells of `cell`.
    fn docked_picture(view: (u16, u16), cell: CellSize) -> Result<(u32, u32, Vec<u8>), String> {
        let game = play_script(scaffold_level(), "wwdwt").expect("plays");
        let mut gpu = OffscreenRenderer::new().map_err(|e| e.to_string())?;
        let window = (u32::from(view.0) * cell.w, u32::from(view.1) * cell.h);
        render_docked(&mut gpu, &UiHost::english(), &game, window, cell, None)
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn a_frame_whose_world_draws_nothing_is_still_a_whole_opaque_picture() {
        // 80 by 3 cells of 8 by 16: a 640 by 48 window whose four UI rows are all HUD, so the
        // world has no rows. 1 by 3 cells of 4 by 12: a 4 by 36 window with a UI grid of no
        // columns, so there is no HUD and the world has the room (one column, three rows).
        for (view, cell, size) in [
            ((80u16, 3u16), CellSize { w: 8, h: 16 }, (640u32, 48u32)),
            ((1, 3), CellSize { w: 4, h: 12 }, (4, 36)),
        ] {
            let (w, h, rgba) = docked_picture(view, cell).expect("the frame draws");
            assert_eq!((w, h), size, "{view:?}");
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            assert!(
                rgba.chunks_exact(4).all(|px| px[3] == 255),
                "{view:?}: no pixel is transparent"
            );
        }
        // With no HUD to reserve, the one-column window keeps its three world rows.
        let window = (4, 36);
        assert_eq!(
            crate::ui_host::world_cells(window, CellSize { w: 4, h: 12 }),
            (1, 3)
        );
        // The first has none, and its picture is the HUD on the palette background.
        assert_eq!(
            crate::ui_host::world_cells((640, 48), CellSize { w: 8, h: 16 }).1,
            0
        );
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn a_capture_too_large_for_the_device_is_refused_before_any_grid_is_built() {
        // Valid on the command line (at most 4096 cells a side) and 131,072 pixels a side.
        let started = std::time::Instant::now();
        let err = docked_picture((2048, 2048), CellSize { w: 64, h: 64 }).expect_err("too large");
        assert!(err.contains("more than the GPU can draw"), "{err}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "refused without building millions of cells: {:?}",
            started.elapsed()
        );
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn a_multi_frame_capture_is_the_one_shot_picture_and_repeats_exactly() {
        let cell = CellSize { w: 8, h: 16 };
        let play = || play_script(scaffold_level(), "wwdwt").expect("plays");
        let dir =
            std::env::temp_dir().join(format!("rimedelve_client_capture_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let one_shot = dir.join("one.png");
        let multi = dir.join("multi.png");
        let again = dir.join("again.png");
        let text = |p: &Path| p.to_str().expect("text path").to_string();
        crate::native::screenshot(&play(), &text(&one_shot), (80, 30), cell).expect("one shot");
        let a = capture_screenshot(play(), &text(&multi), (80, 30), cell, None, 24, false)
            .expect("24 frames");
        let b = capture_screenshot(play(), &text(&again), (80, 30), cell, None, 24, false)
            .expect("24 frames");
        assert_eq!(a, b, "two runs report the same frame, clock and hash");
        assert_eq!((a.rendered, a.settled_after), (24, 1));
        assert_eq!(a.clock_ns, ManualClock { frame: 23 }.nanos());
        let bytes = |p: &Path| std::fs::read(p).expect("reads");
        assert_eq!(bytes(&multi), bytes(&again), "two runs, identical bytes");
        assert_eq!(
            bytes(&multi),
            bytes(&one_shot),
            "the cell view has no history, so 24 frames settle to the one-shot picture"
        );
        for file in [&one_shot, &multi, &again] {
            std::fs::remove_file(file).expect("removes its own file");
        }
        std::fs::remove_dir(&dir).expect("removes its own folder");
    }

    #[test]
    #[cfg_attr(
        not(feature = "gpu-tests"),
        ignore = "requires a graphics adapter; enable gpu-tests"
    )]
    fn a_scene_capture_repeats_exactly_and_is_settled_after_twenty_frames() {
        let cell = CellSize { w: 8, h: 16 };
        let play = || play_script(scaffold_level(), "wwdw").expect("plays");
        let dir =
            std::env::temp_dir().join(format!("rimedelve_client_scene_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = |name: &str| dir.join(name).to_str().expect("text path").to_string();
        // The scene is settled after its 20 warm-up frames, so the capture draws 24.
        let a = capture_screenshot(play(), &path("a.png"), (80, 30), cell, None, 24, true)
            .expect("24 scene frames");
        let b = capture_screenshot(play(), &path("b.png"), (80, 30), cell, None, 24, true)
            .expect("24 scene frames");
        assert_eq!(a, b, "two runs report the same frame, clock and hash");
        assert_eq!((a.rendered, a.settled_after), (24, 20));
        // A capture that stops before the warm-up ends is refused.
        let early = capture_screenshot(play(), &path("e.png"), (80, 30), cell, None, 12, true);
        assert!(early.is_err(), "12 frames are not settled: {early:?}");
        assert_eq!(
            std::fs::read(path("a.png")).expect("reads"),
            std::fs::read(path("b.png")).expect("reads"),
            "two runs, identical bytes"
        );
        // The picture is the scene's, not the cell view's.
        let cells = capture_screenshot(play(), &path("c.png"), (80, 30), cell, None, 1, false)
            .expect("cell view");
        assert_ne!(a.hash, cells.hash);
        assert_eq!((a.width, a.height), (cells.width, cells.height));
        for name in ["a.png", "b.png", "c.png"] {
            std::fs::remove_file(dir.join(name)).expect("removes its own file");
        }
        std::fs::remove_dir(&dir).expect("removes its own folder");
    }
}
