//! The scene for one game: the dressing of its level (the boxes that stand for walls and floors),
//! the camera that follows the party, and the call that draws a frame of it with the renderer.
//! Shared by the offscreen session, the native window and the web page, so every surface draws the
//! same frame.

use super::cell::WARMUP_FRAMES;
use super::scene_renderer::{SceneError, SceneFrame, SceneRenderer};
use super::uniforms::TEXT_STRENGTH;
use crate::cells::{BLANK_GLYPH, Cell, CellBuffer, palette};
use crate::panel::panel_lines_fit;
use crate::scene::snapshot::tile_centre;
use crate::scene::{Dressing, FrameSnapshot, GridCamera, LightFeed};
use crate::view::CellSize;
use crate::world_view::{PANEL_BG, PANEL_ROWS};
use rimedelve_game::{Event, Game, ThawTarget};

/// The panel rows of the CPU view, `cols` wide: [`PANEL_ROWS`] rows of the panel's text on the
/// panel background, cut to `cols`. They are exactly the last rows of
/// `compose_world_view`, without composing the world rows the scene replaces.
pub fn panel_buffer(game: &Game, cols: u16) -> CellBuffer {
    let mut buf = CellBuffer::new(cols, PANEL_ROWS);
    for (row, text) in (0..PANEL_ROWS).zip(panel_lines_fit(game, usize::from(cols)).iter()) {
        for col in 0..cols {
            buf.put(
                col,
                row,
                Cell {
                    glyph: BLANK_GLYPH,
                    fg: palette::INK,
                    bg: PANEL_BG,
                },
            );
        }
        buf.put_str(0, row, text, palette::INK);
    }
    buf
}

/// The most frames [`SceneView::render_settled`] draws for one presentation: the settling takes
/// [`WARMUP_FRAMES`], so reaching the cap means something kept changing under the draw.
pub const SETTLE_CAP: u32 = 2 * WARMUP_FRAMES;

/// What [`SceneView::render_settled`] drew.
#[derive(Debug)]
pub struct SettledDraw {
    /// The last frame's submission.
    pub submission: wgpu::SubmissionIndex,
    /// How many frames were drawn (1 for a repeat, [`WARMUP_FRAMES`] for an event).
    pub frames: u32,
}

/// The dressing of one level and the settings of its view.
pub struct SceneView {
    dressing: Dressing,
    /// Text strength: how far ink and background split around the lit colour.
    pub text_strength: f32,
    /// The render clock in seconds: the torch and the fires flicker with it. A caller that
    /// freezes it freezes the lights (the pan tests do).
    pub clock: f32,
    /// The compass marker at the right end of the panel's first row: which world direction is up
    /// the screen. `None` draws none.
    pub compass: Option<&'static str>,
}

impl SceneView {
    /// Dresses the level of `game`.
    pub fn new(game: &Game) -> SceneView {
        SceneView {
            dressing: Dressing::from_game(game),
            text_strength: TEXT_STRENGTH,
            clock: 0.0,
            compass: None,
        }
    }

    /// The lights of `game` at this view's clock, read only.
    pub fn light_feed(&self, game: &Game) -> LightFeed {
        LightFeed::from_game(game, self.clock)
    }

    /// Dresses the level of `game` again (after a level change).
    pub fn redress(&mut self, game: &Game) {
        self.dressing = Dressing::from_game(game);
    }

    /// Updates the wall and floor geometry after a command changes what the scene shows.
    pub fn note_command(&mut self, game: &Game, events: &[Event]) {
        let floor = game.party().0.z;
        if events.iter().any(|event| match event {
            Event::StairsTaken { .. } => true,
            Event::DoorSealed { z, .. }
            | Event::DoorMelted { z, .. }
            | Event::Thawed {
                target: ThawTarget::IceBlock { z, .. },
            } => *z == floor,
            _ => false,
        }) {
            self.redress(game);
        }
    }

    /// Dresses the level of `game` with `plan`'s materials (the GPU tests draw the courtyard
    /// materials this way).
    pub fn set_material_plan(&mut self, game: &Game, plan: crate::scene::snapshot::MaterialPlan) {
        self.dressing = Dressing::with_plan(game, plan);
    }

    /// The camera centred on the party, for a frame of `cols x rows` cells (the last
    /// [`PANEL_ROWS`] the panel). `None` when there is no room for a world row.
    pub fn camera_for(
        &self,
        game: &Game,
        cell: CellSize,
        cols: u16,
        rows: u16,
    ) -> Option<GridCamera> {
        let world_rows = rows.checked_sub(PANEL_ROWS).filter(|r| *r > 0)?;
        if cols == 0 {
            return None;
        }
        // The focus is the party's tile centre on the ground, as the snapshot gives it, read
        // without building a snapshot.
        let party = game.party().0;
        Some(GridCamera::centred_on(
            cell,
            cols,
            world_rows,
            tile_centre(party.x, party.y, 0.0),
        ))
    }

    /// The party's tile centre on the ground: the pivot a camera turns about.
    pub fn pivot_of(game: &Game) -> crate::scene::math::V3 {
        let party = game.party().0;
        tile_centre(party.x, party.y, 0.0)
    }

    /// The cell-snapped camera about the party at `yaw` (a resting orientation or a turn in
    /// progress), for a frame of `cols x rows` cells (the last [`PANEL_ROWS`] the panel). At
    /// `Deg0` it is [`SceneView::camera_for`], equal bit for bit.
    pub fn camera_at_yaw(
        &self,
        game: &Game,
        cell: CellSize,
        cols: u16,
        rows: u16,
        yaw: crate::scene::turn::Yaw,
    ) -> Option<GridCamera> {
        let world_rows = rows.checked_sub(PANEL_ROWS).filter(|r| *r > 0)?;
        if cols == 0 {
            return None;
        }
        Some(crate::scene::follow::camera_snapped_at_yaw(
            Self::pivot_of(game),
            cell,
            cols,
            world_rows,
            yaw,
        ))
    }

    /// Draws one frame of `game` seen through `camera` into `target`, which must be at least
    /// `camera.cols * cell.w` wide and `(camera.rows + PANEL_ROWS) * cell.h` high. The panel
    /// rows come from the CPU view.
    pub fn render(
        &self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        game: &Game,
        camera: &GridCamera,
        target: &wgpu::TextureView,
    ) -> Result<wgpu::SubmissionIndex, SceneError> {
        self.render_with(renderer, device, queue, game, camera, target, &|_| {})
    }

    /// Draws one frame of `game` seen through `camera` into a scratch target and then forgets the
    /// frame. So everything the first frame would have built is built in advance (the render
    /// targets, the atlas, the font table, the tile texture, the cube maps and the driver's own
    /// pipeline compilation), and the first frame the player sees still looks like a fresh
    /// renderer's first. Call it with the camera of the first frame: targets are made for a size.
    /// Returns the submission, for a caller that waits on it.
    pub fn warm(
        &self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        game: &Game,
        camera: &GridCamera,
    ) -> Result<wgpu::SubmissionIndex, SceneError> {
        let size = (
            u32::from(camera.cols) * camera.cell.w,
            (u32::from(camera.rows) + u32::from(PANEL_ROWS)) * camera.cell.h,
        );
        let scratch = super::resources::make_tex(
            device,
            "warm-up target",
            size,
            renderer.out_format(),
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let submission = self.render(renderer, device, queue, game, camera, &scratch.view)?;
        renderer.forget_frames();
        Ok(submission)
    }

    /// Draws the frame the way a window or a page presents an event: until the picture is settled.
    /// The clients draw when something changed, not in a steady loop. So the frame of an event (a
    /// step, a toggle, a zoom) is drawn again until [`SceneRenderer::settled`], and the last one is
    /// the one presented. A redraw with nothing changed draws one frame that blends nothing and so
    /// shows the glyphs the last one showed. At most [`SETTLE_CAP`] frames are drawn; reaching the
    /// cap means the world kept changing under the draw (a GPU test holds that a walk never does).
    pub fn render_settled(
        &self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        game: &Game,
        camera: &GridCamera,
        target: &wgpu::TextureView,
    ) -> Result<SettledDraw, SceneError> {
        let mut submission = self.render(renderer, device, queue, game, camera, target)?;
        let mut frames = 1;
        while !renderer.settled() && frames < SETTLE_CAP {
            submission = self.render(renderer, device, queue, game, camera, target)?;
            frames += 1;
        }
        Ok(SettledDraw { submission, frames })
    }

    /// [`SceneView::render`] with `edit` applied to the snapshot first. For tests that vary
    /// what the snapshot holds (extra geometry, say) and compare the pictures.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with(
        &self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        game: &Game,
        camera: &GridCamera,
        target: &wgpu::TextureView,
        edit: &dyn Fn(&mut FrameSnapshot),
    ) -> Result<wgpu::SubmissionIndex, SceneError> {
        self.render_edited(renderer, device, queue, game, camera, target, edit, &|_| {})
    }

    /// [`SceneView::render_with`] with `edit_lights` applied to the light list too (a test that
    /// isolates one light, say).
    #[allow(clippy::too_many_arguments)]
    pub fn render_edited(
        &self,
        renderer: &mut SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        game: &Game,
        camera: &GridCamera,
        target: &wgpu::TextureView,
        edit: &dyn Fn(&mut FrameSnapshot),
        edit_lights: &dyn Fn(&mut LightFeed),
    ) -> Result<wgpu::SubmissionIndex, SceneError> {
        let mut snapshot = FrameSnapshot::build(game, &self.dressing);
        edit(&mut snapshot);
        let mut cpu = panel_buffer(game, camera.cols);
        // The compass marker, at the right end of the panel's first row
        if let Some(marker) = self.compass
            && usize::from(camera.cols) > marker.len() + 1
        {
            let col = camera.cols - u16::try_from(marker.len() + 1).unwrap_or(0);
            cpu.put_str(col, 0, marker, palette::INK);
        }
        let mut lights = self.light_feed(game);
        edit_lights(&mut lights);
        let frame = SceneFrame {
            snapshot: &snapshot,
            camera: *camera,
            panel: &cpu,
            text_strength: self.text_strength,
            lights: &lights,
        };
        renderer.render(device, queue, &frame, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_view::{compose_world_view, view_for};
    use rimedelve_game::fixtures::{BLOCKROOM, DOORROOM, TWOFLOOR, one_floor, ruin_of};
    use rimedelve_game::{PROVING_LEVEL, parse_level, parse_script, replay};

    #[test]
    fn taking_stairs_rebuilds_the_scene_for_the_landing_floor() {
        let lower = "#######\n#.#...#\n#..<..#\n#.....#\n#######\n";
        let level = ruin_of(&[TWOFLOOR[0], lower]).expect("ruin parses");
        let mut game = Game::new(level).expect("game starts");
        let mut view = SceneView::new(&game);
        let upper = view.dressing.key;
        for cmd in parse_script("dds") {
            let events = game.apply(cmd);
            view.note_command(&game, &events);
        }
        assert_eq!(game.party().0.z, 2, "the party reached the landing");
        assert_ne!(view.dressing.key, upper);
        assert_eq!(view.dressing.key, Dressing::from_game(&game).key);
    }

    #[test]
    fn thawing_a_door_or_an_ice_block_replaces_its_wall_with_floor() {
        for (layout, approach) in [(DOORROOM, "cddd"), (BLOCKROOM, "ddd")] {
            let mut game = Game::ruin_descent(
                one_floor(layout).expect("ruin parses"),
                rimedelve_game::Rules::standard().expect("rules parse"),
                rimedelve_game::PartyKind::Villagers,
                &rimedelve_game::Opened::default(),
            )
            .expect("game starts");
            let mut view = SceneView::new(&game);
            for cmd in parse_script(approach) {
                let events = game.apply(cmd);
                view.note_command(&game, &events);
            }
            let before = view.dressing.key;
            let events = game.apply(rimedelve_game::Command::Thaw);
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, Event::Thawed { .. }))
            );
            view.note_command(&game, &events);
            assert_ne!(view.dressing.key, before);
            assert_eq!(view.dressing.key, Dressing::from_game(&game).key);
        }
    }

    #[test]
    fn the_panel_buffer_is_the_cpu_views_last_rows() {
        let level = parse_level(PROVING_LEVEL).expect("level parses");
        let game = replay(level, &parse_script("sdd")).expect("replay").0;
        for cols in [20_u16, 60, 106] {
            let rows = 20;
            let full = compose_world_view(&game, &view_for(&game, cols, rows));
            let panel = panel_buffer(&game, cols);
            let first = usize::from(rows - PANEL_ROWS) * usize::from(cols);
            assert_eq!(panel.cells, full.cells[first..], "at {cols} columns");
        }
    }

    #[test]
    fn there_is_no_camera_without_a_world_row() {
        let level = parse_level(PROVING_LEVEL).expect("level parses");
        let game = replay(level, &[]).expect("replay").0;
        let v = SceneView::new(&game);
        let cell = crate::view::DEFAULT_CELL_SIZE;
        assert!(v.camera_for(&game, cell, 80, PANEL_ROWS).is_none());
        assert!(v.camera_for(&game, cell, 0, 20).is_none());
        assert!(v.camera_for(&game, cell, 80, PANEL_ROWS + 1).is_some());
    }

    #[test]
    fn the_windows_resting_camera_is_the_screenshots_at_deg0() {
        // At rest and not turned, the window draws through the same camera as the screenshot, at
        // every zoom and for several positions of the party
        use crate::scene::turn::Yaw;
        for script in ["", "sdd", "dddd", "sdsdd"] {
            let level = parse_level(PROVING_LEVEL).expect("level parses");
            let game = replay(level, &parse_script(script)).expect("replay").0;
            let v = SceneView::new(&game);
            for cell in crate::view::CELL_SIZES {
                for (cols, rows) in [(150, 53), (101, 30), (40, 20)] {
                    let window = v
                        .camera_at_yaw(&game, cell, cols, rows, Yaw::default())
                        .expect("a camera");
                    let shot = v.camera_for(&game, cell, cols, rows).expect("a camera");
                    assert_eq!(window, shot, "{script:?} {cell:?} {cols}x{rows}");
                    assert_eq!(window.residual, (0, 0));
                    assert_eq!(window.phase, (0, 0));
                }
            }
        }
    }

    #[test]
    fn a_turn_starts_and_ends_on_the_snapped_cameras_and_glides_between() {
        use crate::scene::follow::Orientation;
        use crate::scene::turn::{QUARTER, Yaw};
        let level = parse_level(PROVING_LEVEL).expect("level parses");
        let game = replay(level, &parse_script("sdd")).expect("replay").0;
        let v = SceneView::new(&game);
        let cell = crate::view::DEFAULT_CELL_SIZE;
        let pivot = SceneView::pivot_of(&game);
        let cam = |u: u32| {
            v.camera_at_yaw(&game, cell, 150, 53, Yaw::from_units(u))
                .expect("a camera")
        };
        // the ends are the resting cameras of the two orientations
        let (a, b) = (cam(0), cam(u32::from(QUARTER)));
        assert_eq!(a.yaw, Yaw::of(Orientation::Deg0));
        assert_eq!(b.yaw, Yaw::of(Orientation::Deg90));
        assert_eq!((a.phase, b.phase), ((0, 0), (0, 0)));
        assert_eq!((a.residual, b.residual), ((0, 0), (0, 0)));
        // where the pivot sits in the window, in device pixels from its left edge: the centre
        // column plus its place in its cell, which the turn moves smoothly from `a`'s to `b`'s
        let at = |c: &GridCamera| {
            let (sx, _) = c.screen_of(pivot);
            let (phx, _) = c.phase_cells();
            (f64::from(sx) - f64::from(phx) - f64::from(c.x0)) * f64::from(cell.w)
        };
        let (start, end) = (at(&a), at(&b));
        let mut last = start;
        for u in (1..u32::from(QUARTER)).step_by(16) {
            let now = at(&cam(u));
            // it never jumps half a cell between two steps, and it stays between the two ends
            assert!(
                (now - last).abs() < f64::from(cell.w) * 0.5,
                "{u}: {now} after {last}"
            );
            assert!(
                now >= start.min(end) - 1.0 && now <= start.max(end) + f64::from(cell.w),
                "{u}"
            );
            last = now;
        }
        // the first step is within 1.5 pixels of the camera the turn leaves, and the last step of
        // the one it reaches
        assert!((at(&cam(1)) - start).abs() < 1.5, "{} {start}", at(&cam(1)));
        assert!((at(&cam(u32::from(QUARTER) - 1)) - end).abs() < 1.5);
    }
}
