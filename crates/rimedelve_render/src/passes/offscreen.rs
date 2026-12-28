//! An offscreen scene session: a device, the scene renderer and a target texture, for the `--scene`
//! screenshot and the GPU tests. Native only: reading the pixels back blocks.

use super::binds::OUT_FORMAT;
use super::ctx::GpuContext;
use super::readback::read_texture;
use super::resources::{Tex, make_tex};
use super::scene_renderer::SceneRenderer;
use super::scene_view::SceneView;
use super::tier::Tier;
use super::uniforms::TEXT_STRENGTH;
use crate::scene::{FrameSnapshot, GridCamera, LightFeed};
use crate::view::CellSize;
use crate::world_view::PANEL_ROWS;
use rimedelve_game::Game;

/// The step after which [`SceneSession::recover_with`] fails on purpose (tests only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoverStep {
    /// After the new device and the new renderer are built, before the warm-up frame.
    AfterRenderer,
    /// After the warm-up frame was drawn and waited on, before the session is replaced.
    AfterWarm,
}

/// A scene renderer drawing into its own `cols x rows` cell target (the last
/// [`PANEL_ROWS`] rows the panel).
pub struct SceneSession {
    /// The device and the adapter report.
    pub ctx: GpuContext,
    /// The renderer.
    pub renderer: SceneRenderer,
    /// The frame size in cells, panel included.
    pub grid: (u16, u16),
    /// The cell size in pixels.
    pub cell: CellSize,
    /// Text strength for the next frames.
    pub text_strength: f32,
    view: SceneView,
    target: Tex,
}

impl SceneSession {
    /// A session for `game` at `tier`, drawing `cols x rows` cells of `cell` pixels.
    pub fn new(
        game: &Game,
        tier: Tier,
        cols: u16,
        rows: u16,
        cell: CellSize,
    ) -> Result<SceneSession, String> {
        if rows <= PANEL_ROWS || cols == 0 {
            return Err("the frame needs at least one world row above the panel".into());
        }
        let ctx = GpuContext::new_blocking().map_err(|e| e.to_string())?;
        let renderer = SceneRenderer::new(&ctx.device, &ctx.queue, tier, OUT_FORMAT)
            .map_err(|e| e.to_string())?;
        let target = make_tex(
            &ctx.device,
            "scene target",
            (u32::from(cols) * cell.w, u32::from(rows) * cell.h),
            OUT_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        Ok(SceneSession {
            ctx,
            renderer,
            grid: (cols, rows),
            cell,
            text_strength: TEXT_STRENGTH,
            view: SceneView::new(game),
            target,
        })
    }

    /// The camera centred on the party.
    pub fn camera_for(&self, game: &Game) -> GridCamera {
        self.view
            .camera_for(game, self.cell, self.grid.0, self.grid.1)
            .unwrap_or_else(|| GridCamera::centred_on(self.cell, self.grid.0, 1, [0.0, 0.0, 0.0]))
    }

    /// The camera about the party at `yaw` (a resting orientation, or a turn in progress).
    pub fn camera_at_yaw(&self, game: &Game, yaw: crate::scene::turn::Yaw) -> GridCamera {
        self.view
            .camera_at_yaw(game, self.cell, self.grid.0, self.grid.1, yaw)
            .unwrap_or_else(|| GridCamera::centred_on(self.cell, self.grid.0, 1, [0.0, 0.0, 0.0]))
    }

    /// The scene view, to set its clock or its light record.
    pub fn view_mut(&mut self) -> &mut SceneView {
        &mut self.view
    }

    /// Dresses the level of `game` again (after a level change).
    pub fn redress(&mut self, game: &Game) {
        self.view.redress(game);
        // no cube of the old level (or floor) may be sampled
        self.renderer.reset_shadows();
        // a new level is a cut: the zone history belongs to the old one
        self.renderer.reset_history();
    }

    /// Dresses the level of `game` with `plan`'s materials.
    pub fn set_material_plan(&mut self, game: &Game, plan: crate::scene::snapshot::MaterialPlan) {
        self.view.set_material_plan(game, plan);
        self.renderer.reset_shadows();
        self.renderer.reset_history();
    }

    /// Rebuilds the session on a new device after the old one was lost: a new context, a renderer
    /// of the same tier, a target of the same size, warmed. The view, the text strength and the
    /// grid are kept. The caller can set the shadow switch and font again. Retries inside
    /// `budget_ms`, end to end: the context,
    /// the renderer, the target and the warm-up frame are all built and waited on inside it, each
    /// step checked against the deadline (a step that finishes late is a failure). Returns the
    /// number of attempts it took. The session's own state is replaced only after the new one is
    /// built and warmed, so a recovery that fails, at any step, leaves the session exactly as it
    /// was.
    pub fn recover(&mut self, game: &Game, budget_ms: u64) -> Result<u32, String> {
        self.recover_with(game, budget_ms, None)
    }

    /// [`SceneSession::recover`] with a failure made on purpose at `fail_at`, for the tests, which
    /// cannot make a real device fail at one chosen step. `None` is the real recovery. Every
    /// attempt that reaches `fail_at` fails there, so the call ends in the budget's error, with the
    /// session as it was.
    pub fn recover_with(
        &mut self,
        game: &Game,
        budget_ms: u64,
        fail_at: Option<RecoverStep>,
    ) -> Result<u32, String> {
        let tier = self.renderer.tier();
        let size = self.target.size;
        let camera = self.camera_for(game);
        let view = &self.view;
        let ((ctx, renderer, target), attempts) =
            super::recovery::recover_blocking(budget_ms, |deadline| {
                let ctx = GpuContext::new_blocking().map_err(|e| e.to_string())?;
                deadline.check("the new device")?;
                let mut renderer = SceneRenderer::new(&ctx.device, &ctx.queue, tier, OUT_FORMAT)
                    .map_err(|e| e.to_string())?;
                let target = make_tex(
                    &ctx.device,
                    "scene target",
                    size,
                    OUT_FORMAT,
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                );
                deadline.check("the new renderer")?;
                if fail_at == Some(RecoverStep::AfterRenderer) {
                    return Err("forced failure after the renderer was built".to_string());
                }
                let submission = view
                    .warm(&mut renderer, &ctx.device, &ctx.queue, game, &camera)
                    .map_err(|e| e.to_string())?;
                ctx.device
                    .poll(wgpu::PollType::Wait {
                        submission_index: Some(submission),
                        timeout: Some(deadline.remaining()),
                    })
                    .map_err(|e| format!("the warm-up frame did not finish in time: {e}"))?;
                deadline.check("the warm-up frame")?;
                if fail_at == Some(RecoverStep::AfterWarm) {
                    return Err("forced failure after the warm-up frame".to_string());
                }
                Ok((ctx, renderer, target))
            })?;
        self.ctx = ctx;
        self.renderer = renderer;
        self.target = target;
        Ok(attempts)
    }

    /// The load's warm-up frame ([`SceneView::warm`]) for `game` seen from the centred camera,
    /// waited on. The next frame drawn is the first of a fresh session's.
    pub fn warm(&mut self, game: &Game) -> Result<(), String> {
        let camera = self.camera_for(game);
        let submission = self
            .view
            .warm(
                &mut self.renderer,
                &self.ctx.device,
                &self.ctx.queue,
                game,
                &camera,
            )
            .map_err(|e| e.to_string())?;
        self.ctx
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(|e| format!("poll: {e}"))?;
        Ok(())
    }

    /// Draws one frame of `game` seen through `camera` into the session's target.
    pub fn draw(&mut self, game: &Game, camera: &GridCamera) -> Result<(), String> {
        self.draw_edited(game, camera, &|_| {})
    }

    /// [`SceneSession::draw`] with `edit` applied to the frame snapshot first (tests that vary
    /// what the snapshot holds and compare the pictures).
    pub fn draw_edited(
        &mut self,
        game: &Game,
        camera: &GridCamera,
        edit: &dyn Fn(&mut FrameSnapshot),
    ) -> Result<(), String> {
        self.draw_full(game, camera, edit, &|_| {})
    }

    /// [`SceneSession::draw_edited`] with `edit_lights` applied to the light list as well (a test
    /// that isolates one light, say).
    pub fn draw_full(
        &mut self,
        game: &Game,
        camera: &GridCamera,
        edit: &dyn Fn(&mut FrameSnapshot),
        edit_lights: &dyn Fn(&mut LightFeed),
    ) -> Result<(), String> {
        self.view.text_strength = self.text_strength;
        let scope = self
            .ctx
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let drawn = self.view.render_edited(
            &mut self.renderer,
            &self.ctx.device,
            &self.ctx.queue,
            game,
            camera,
            &self.target.view,
            edit,
            edit_lights,
        );
        // The scope is popped before any error propagates, so a failed draw does not leave
        // it open on the device for the next one.
        let captured = pollster::block_on(scope.pop());
        drawn.map_err(|e| e.to_string())?;
        if let Some(error) = captured {
            return Err(format!("wgpu validation error: {error}"));
        }
        Ok(())
    }

    /// Draws the frame as a window presents an event ([`SceneView::render_settled`]): until the
    /// picture is settled, one frame when nothing changed. Returns how many frames were drawn.
    pub fn draw_settled(&mut self, game: &Game, camera: &GridCamera) -> Result<u32, String> {
        self.view.text_strength = self.text_strength;
        let scope = self
            .ctx
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let drawn = self.view.render_settled(
            &mut self.renderer,
            &self.ctx.device,
            &self.ctx.queue,
            game,
            camera,
            &self.target.view,
        );
        let captured = pollster::block_on(scope.pop());
        let drawn = drawn.map_err(|e| e.to_string())?;
        if let Some(error) = captured {
            return Err(format!("wgpu validation error: {error}"));
        }
        Ok(drawn.frames)
    }

    /// The target's pixels, `cols * cell.w` by `rows * cell.h`, four bytes each.
    pub fn read_pixels(&self) -> Result<Vec<u8>, String> {
        read_texture(
            &self.ctx.device,
            &self.ctx.queue,
            &self.target.texture,
            self.target.size.0,
            self.target.size.1,
            4,
        )
    }

    /// The target size in pixels.
    pub fn size(&self) -> (u32, u32) {
        self.target.size
    }

    /// Draws `game` centred on the party and returns the pixels.
    pub fn capture(&mut self, game: &Game) -> Result<(u32, u32, Vec<u8>), String> {
        let camera = self.camera_for(game);
        self.draw(game, &camera)?;
        let (w, h) = self.size();
        Ok((w, h, self.read_pixels()?))
    }
}

/// A scene session as a source of captured frames: each frame draws `game` through the session's
/// camera, with the render clock's step fixed at 1/30 s, and reads the pixels back. The manual
/// clock it is given is not used. `settled` is the renderer's own: until the zone history has
/// warmed up, [`capture_settled`](crate::capture::capture_settled) refuses the capture.
pub struct SceneSource {
    /// The session.
    pub session: SceneSession,
    /// The game drawn.
    pub game: Game,
    /// The camera; `None` centres on the party each frame.
    pub camera: Option<GridCamera>,
}

impl crate::capture::FrameSource for SceneSource {
    fn render(
        &mut self,
        _clock: crate::capture::ManualClock,
    ) -> Result<crate::capture::Frame, crate::capture::CaptureError> {
        let source = |e: String| crate::capture::CaptureError::Source(e);
        let camera = self
            .camera
            .unwrap_or_else(|| self.session.camera_for(&self.game));
        self.session
            .renderer
            .set_frame_dt(super::cell::DEFAULT_DT_S);
        self.session.draw(&self.game, &camera).map_err(source)?;
        let (width, height) = self.session.size();
        let rgba = self.session.read_pixels().map_err(source)?;
        Ok(crate::capture::Frame {
            width,
            height,
            rgba,
        })
    }

    fn settled(&self) -> bool {
        self.session.renderer.settled()
    }
}
