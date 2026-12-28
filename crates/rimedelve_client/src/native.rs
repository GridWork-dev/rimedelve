//! The native client: a winit window drawing the glyph grid through wgpu, and
//! the offscreen PNG screenshot.

use crate::KeyAction;
use crate::keymap::KeyInput;
use crate::settings_ctl::Applied;
use crate::settings_native::NativeSettings;
use crate::ui_host::{UiHost, render_docked};
use crate::ui_input::{
    Effect, KeyRoute, PointerEvent, UiSession, effects, physical_px, wheel_lines_from_line_delta,
    wheel_lines_from_pixel_delta,
};
use rimedelve_game::Game;
use rimedelve_render::passes::recovery::{
    BUDGET_MS, LossWatch, REPEAT_LOSS_WINDOW_MS, is_repeat_loss, recover_blocking, worth_recovering,
};
use rimedelve_render::passes::tier::Tier;
use rimedelve_render::passes::tier_select::{AdapterFacts, AdapterKind, TierGovernor};
use rimedelve_render::passes::{SceneRenderer, SceneView};
use rimedelve_render::{
    CellSize, DEFAULT_TARGET, OffscreenRenderer, Renderer, view_within_limits, viewport_cells,
    zoom_step,
};
use rimedelve_ui::input::{Button, Cursor};
use std::io::BufWriter;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Window, WindowId};

// The settlement mode's picture and window, a child module so it can reuse the private parts of
// `Gfx`.
pub mod settlement_window;

/// A `--frames` run that has not finished by now is stuck (for example, the
/// window never became visible), and fails instead of hanging.
const FRAMES_DEADLINE: Duration = Duration::from_secs(30);

// The display factor and the physical cell are shared with the page (`ui_host`).
pub(crate) use crate::ui_host::{physical_cell, pixel_scale};

/// Renders the current frame offscreen and writes it to `path` as an RGBA PNG. The picture is
/// `view` cells of size `cell` and is laid out like the window: the world at the top-left and the
/// HUD over the bottom of it. Returns the image size.
pub fn screenshot(
    game: &Game,
    path: &str,
    view: (u16, u16),
    cell: CellSize,
) -> Result<(u32, u32), String> {
    let window = (u32::from(view.0) * cell.w, u32::from(view.1) * cell.h);
    let mut gpu = OffscreenRenderer::new().map_err(|e| e.to_string())?;
    let host = UiHost::english();
    let (width, height, rgba) = render_docked(&mut gpu, &host, game, window, cell, None)?;
    write_rgba_png(path, width, height, &rgba)?;
    Ok((width, height))
}

/// Writes `rgba`, `width * height` pixels, to `path` as an 8-bit RGBA PNG: the one writer
/// the screenshot and the settled capture use.
pub fn write_rgba_png(path: &str, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("cannot create {path}: {e}"))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("cannot write {path}: {e}"))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| format!("cannot write {path}: {e}"))?;
    writer
        .finish()
        .map_err(|e| format!("cannot finish {path}: {e}"))
}

/// Opens the window and plays until it closes, at cell size `cell` until the
/// player zooms. With `frames` set, draws that many frames and then exits.
pub fn run_window(
    game: Game,
    frames: Option<u32>,
    cell: CellSize,
    scene: bool,
    // The player's `--tier` for the scene, or `None` for the adapter's pick.
    tier: Option<Tier>,
) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| format!("cannot start the event loop: {e}"))?;
    event_loop.set_control_flow(if frames.is_some() {
        ControlFlow::Poll
    } else {
        ControlFlow::Wait
    });
    // Read the player's settings only for an interactive window.
    let settings = if frames.is_none() {
        NativeSettings::open()
    } else {
        NativeSettings::in_memory()
    };
    let mut app = App {
        settings,
        game,
        cell,
        scene,
        tier,
        frames,
        frames_drawn: 0,
        started: Instant::now(),
        gfx: None,
        failure: None,
        gpu_errors: Arc::new(Mutex::new(Vec::new())),
        shift: false,
        focused: true,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop failed: {e}"))?;
    app.finish()
}

/// A window's surface, its device and everything that draws on it.
pub(crate) struct Gfx {
    pub(crate) window: Arc<Window>,
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    configured: bool,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    renderer: Renderer,
    /// `--scene`: the GPU scene draws the world instead of the CPU view.
    scene: Option<(SceneRenderer, SceneView)>,
    /// The quarter turn of the scene's camera and the time of the last scene frame (the turn is
    /// stepped by the seconds between frames). `[` and `]` turn it, and the key map reads the
    /// movement keys as directions on the screen.
    turn: crate::turn_driver::TurnDriver,
    turn_epoch: Instant,
    /// Why the last scene frame fell back to the CPU view, until a scene frame draws again.
    scene_error: Option<String>,
    /// The tier in force for the scene. `--tier` fixes it; without the flag it starts on the
    /// adapter's pick and moves down when frames stay slow.
    governor: Option<TierGovernor>,
    /// When the device was last recovered: a second loss within ten seconds of it is final.
    recovered_at: Option<Instant>,
    /// The errors the device raised, kept to set the handler on a new device.
    gpu_errors: Arc<Mutex<Vec<String>>>,
    /// Set when the device's lost callback runs.
    lost: LossWatch,
    /// The loss was reported once and the window stays without a device.
    unavailable: bool,
    /// The UI: its state, its strings and atlas, and the pointer and key routing.
    pub(crate) ui: UiSession,
    /// Whether the frame being drawn (or last drawn) is a docked one.
    docked_drawn: bool,
    /// The adapter's identity, from which the tier governor picks.
    pub(crate) adapter_info: wgpu::AdapterInfo,
}

/// What one draw attempt came to.
enum Drawn {
    Presented,
    Skipped,
}

/// An adapter that can present to `surface`, a device on it with the error handler set and a watch
/// on its lost callback. [`Gfx::new`] and [`Gfx::recover`] both use it.
async fn open_device(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
    gpu_errors: &Arc<Mutex<Vec<String>>>,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue, LossWatch), String> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(surface),
            ..wgpu::RequestAdapterOptions::default()
        })
        .await
        .map_err(|e| format!("no graphics adapter: {e}"))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .map_err(|e| format!("cannot create a graphics device: {e}"))?;
    let errors = gpu_errors.clone();
    device.on_uncaptured_error(Arc::new(move |error| {
        eprintln!("wgpu error: {error}");
        if let Ok(mut errors) = errors.lock() {
            errors.push(error.to_string());
        }
    }));
    let lost = LossWatch::new();
    lost.arm(&device);
    Ok((adapter, device, queue, lost))
}

impl Gfx {
    pub(crate) async fn new(
        display: OwnedDisplayHandle,
        window: Arc<Window>,
        gpu_errors: Arc<Mutex<Vec<String>>>,
    ) -> Result<Gfx, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(display),
        ));
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("cannot create the surface: {e}"))?;
        // The adapter and device come from `open_device`, which `recover` uses too.
        let (adapter, device, queue, lost) = open_device(&instance, &surface, &gpu_errors).await?;

        // The shader writes palette bytes straight through, so it needs a
        // surface format without an sRGB conversion.
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .ok_or("the surface offers no non-sRGB format")?;
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            view_formats: vec![],
            alpha_mode,
            width: size.width,
            height: size.height,
            desired_maximum_frame_latency: 2,
            present_mode: wgpu::PresentMode::AutoVsync,
        };
        let renderer = Renderer::new(&device, &queue, format);
        let mut gfx = Gfx {
            window,
            instance,
            surface,
            config,
            configured: false,
            device,
            queue,
            renderer,
            scene: None,
            scene_error: None,
            governor: None,
            recovered_at: None,
            gpu_errors,
            lost,
            unavailable: false,
            turn: crate::turn_driver::TurnDriver::new(),
            turn_epoch: Instant::now(),
            ui: UiSession::new(),
            docked_drawn: false,
            adapter_info: adapter.get_info(),
        };
        gfx.configure();
        Ok(gfx)
    }

    /// Sets the window's cursor from the UI: a hand over an enabled button, the arrow elsewhere.
    fn set_cursor_shape(&self) {
        let icon = match self.ui.cursor() {
            Cursor::Hand => CursorIcon::Pointer,
            Cursor::Arrow => CursorIcon::Default,
        };
        self.window.set_cursor(icon);
    }

    /// Builds the GPU scene for `game` and draws with it from now on (`--scene`). On failure
    /// the CPU view stays and the reason is returned.
    fn enable_scene(
        &mut self,
        game: &Game,
        cell: CellSize,
        choice: Option<Tier>,
    ) -> Result<(), String> {
        // Use the player's pinned tier when set. Otherwise the adapter picks the tier. A
        // software adapter keeps the CPU view, whatever `--scene` asks, because a heavy pass chain
        // on a software rasteriser is not a picture anyone waits for.
        let facts = AdapterFacts::of(&self.adapter_info);
        if facts.kind == AdapterKind::Software {
            return Err(format!(
                "the adapter {} is a software one, and the scene is drawn on hardware only",
                self.adapter_info.name
            ));
        }
        let governor = TierGovernor::new(&facts, choice);
        let renderer = SceneRenderer::new(
            &self.device,
            &self.queue,
            governor.tier(),
            self.config.format,
        )
        .map_err(|e| e.to_string())?;
        self.governor = Some(governor);
        self.scene = Some((renderer, SceneView::new(game)));
        self.warm_scene(game, cell);
        Ok(())
    }

    /// The watchdog dropped the tier: the scene renderer is built again for `tier` (same view,
    /// same format), warmed, and the next frame draws with it. A renderer that cannot be built
    /// leaves the old one in place.
    fn change_tier(&mut self, tier: Tier, game: &Game, cell: CellSize) {
        let Some((old, view)) = self.scene.take() else {
            return;
        };
        match SceneRenderer::new(&self.device, &self.queue, tier, self.config.format) {
            Ok(renderer) => {
                eprintln!(
                    "frames stayed over budget for two seconds: the scene drops from the {} tier to the {} tier",
                    old.tier().name,
                    tier.name
                );
                self.scene = Some((renderer, view));
                self.warm_scene(game, cell);
            }
            Err(e) => {
                eprintln!(
                    "the scene could not be built for the {} tier ({e}); staying",
                    tier.name
                );
                self.scene = Some((old, view));
            }
        }
    }

    /// Draws a frame nobody sees, at the window's own size, so the first frame the player sees is
    /// not the one that builds the targets, the atlas and the font table. A window with no room
    /// for a frame, or a warm-up that fails, leaves it to the first draw (which says why it cannot
    /// draw).
    fn warm_scene(&mut self, game: &Game, cell: CellSize) {
        let cell = physical_cell(cell, pixel_scale(self.window.scale_factor()));
        let (cols, rows) = viewport_cells((self.config.width, self.config.height), cell);
        if cols == 0 || rows == 0 || !view_within_limits(cols, rows) {
            return;
        }
        let Some((scene, scene_view)) = self.scene.as_mut() else {
            return;
        };
        if let Some(camera) = scene_view.camera_for(game, cell, cols, rows)
            && let Err(e) = scene_view.warm(scene, &self.device, &self.queue, game, &camera)
        {
            eprintln!("the scene's warm-up frame did not draw ({e}); the first frame will say why");
        }
    }

    /// The device was lost. Asks for a new adapter and device on a new surface, retrying inside
    /// the five-second budget, then rebuilds what depended on the old one: the glyph renderer and
    /// the scene renderer (same tier, warmed). `Ok(attempts)` and the window draws on; `Err` and
    /// it is unavailable. The game is untouched: no GPU state is the game's.
    fn recover(&mut self, game: &Game, cell: CellSize) -> Result<u32, String> {
        // Everything the attempt needs is read first. It builds the new surface, device, glyph
        // renderer and scene renderer, warms the scene and waits for the warm-up frame, all
        // inside the five seconds, and the window's own state is replaced only when the whole of
        // it is ready.
        let tier = self.scene.as_ref().map(|(renderer, _)| renderer.tier());
        let phys = physical_cell(cell, pixel_scale(self.window.scale_factor()));
        let (cols, rows) = viewport_cells((self.config.width, self.config.height), phys);
        let camera = self
            .scene
            .as_ref()
            .filter(|_| cols > 0 && rows > 0 && view_within_limits(cols, rows))
            .and_then(|(_, view)| view.camera_for(game, phys, cols, rows));
        let view = self.scene.as_ref().map(|(_, view)| view);
        let (instance, window, gpu_errors) = (&self.instance, &self.window, &self.gpu_errors);
        let old_format = self.config.format;
        let (fresh, attempts) = recover_blocking(BUDGET_MS, |deadline| {
            let surface = instance
                .create_surface(window.clone())
                .map_err(|e| format!("cannot create the surface: {e}"))?;
            let (adapter, device, queue, lost) =
                pollster::block_on(open_device(instance, &surface, gpu_errors))?;
            deadline.check("the new device")?;
            let format = surface
                .get_capabilities(&adapter)
                .formats
                .iter()
                .copied()
                .find(|f| *f == old_format)
                .ok_or("the new adapter does not offer the surface's old format")?;
            let renderer = Renderer::new(&device, &queue, format);
            let scene = match tier {
                None => None,
                Some(tier) => {
                    let mut built = SceneRenderer::new(&device, &queue, tier, format)
                        .map_err(|e| format!("the scene could not be rebuilt: {e}"))?;
                    if let (Some(view), Some(camera)) = (view, camera.as_ref()) {
                        let submission = view
                            .warm(&mut built, &device, &queue, game, camera)
                            .map_err(|e| format!("the warm-up frame did not draw: {e}"))?;
                        device
                            .poll(wgpu::PollType::Wait {
                                submission_index: Some(submission),
                                timeout: Some(deadline.remaining()),
                            })
                            .map_err(|e| {
                                format!("the warm-up frame did not finish in time: {e}")
                            })?;
                    }
                    Some(built)
                }
            };
            deadline.check("the rebuilt renderers")?;
            Ok((surface, device, queue, lost, renderer, scene))
        })?;
        let (surface, device, queue, lost, renderer, scene) = fresh;
        self.surface = surface;
        self.device = device;
        self.queue = queue;
        self.lost = lost;
        self.renderer = renderer;
        if let (Some(built), Some((slot, _))) = (scene, self.scene.as_mut()) {
            *slot = built;
        }
        self.scene_error = None;
        self.recovered_at = Some(Instant::now());
        self.configure();
        Ok(attempts)
    }

    /// Whether the GPU scene draws (the camera turns only there).
    fn scene_on(&self) -> bool {
        self.scene.is_some()
    }

    /// The orientation the movement keys mean "up" against (the nearest resting one to the
    /// camera's yaw), `Deg0` when the CPU view draws.
    fn key_orientation(&self) -> rimedelve_render::scene::follow::Orientation {
        if self.scene_on() {
            self.turn.key_orientation()
        } else {
            rimedelve_render::scene::follow::Orientation::Deg0
        }
    }

    /// Seconds on the turn driver's clock.
    fn turn_now_s(&self) -> f64 {
        self.turn_epoch.elapsed().as_secs_f64()
    }

    /// Asks for a quarter turn of the scene's camera.
    fn request_turn(&mut self, dir: rimedelve_render::scene::turn::TurnDir) {
        if self.scene_on() {
            let now = self.turn_now_s();
            self.turn.request(dir, now);
            self.window.request_redraw();
        }
    }

    /// Whether the scene's camera is turning or has a turn queued (the window keeps drawing until
    /// both are done; a queued turn must not wait for another event).
    fn turning(&self) -> bool {
        self.scene_on() && self.turn.wants_frame()
    }

    /// Configures the surface for the current size. A zero-sized window
    /// (minimised) cannot be configured, so it is left alone until it grows.
    pub(crate) fn configure(&mut self) {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            self.configured = false;
            return;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.device, &self.config);
        self.configured = true;
        // The window's geometry changed: what the UI knew of the old layout is stale, until the
        // next frame is drawn.
        self.ui.invalidate();
    }

    /// Draws one frame at cell size `cell` (in logical points), with as many
    /// cells as fit the window. Returns true when a frame was presented; a
    /// window too small for one cell skips the frame.
    fn draw(&mut self, game: &Game, cell: CellSize) -> bool {
        matches!(self.draw_frame(game, cell), Drawn::Presented)
    }

    fn draw_frame(&mut self, game: &Game, cell: CellSize) -> Drawn {
        self.docked_drawn = false;
        let drawn = self.draw_frame_inner(game, cell);
        // A frame that was skipped, or drawn another way (the scene), has no docked layout on the
        // screen: the pointer hits nothing until one is drawn.
        if !self.docked_drawn {
            self.ui.forget_layout();
        }
        // Escape opens the menu only where the docked UI is what the window shows (a frame that
        // was skipped says nothing new).
        if matches!(drawn, Drawn::Presented) {
            self.ui.set_docked(self.docked_drawn);
        }
        self.set_cursor_shape();
        drawn
    }

    fn draw_frame_inner(&mut self, game: &Game, cell: CellSize) -> Drawn {
        // A lost device is rebuilt before anything is drawn on it. A deliberate destroy, or a
        // rebuild that finds no device in five seconds, leaves the window unavailable: it says so
        // once and draws nothing, and the game is untouched.
        if let Some(loss) = self.lost.lost() {
            if self.unavailable {
                return Drawn::Skipped;
            }
            if !worth_recovering(&loss, false) {
                self.unavailable = true;
                eprintln!(
                    "the graphics device was destroyed ({}); drawing stops",
                    loss.message
                );
                return Drawn::Skipped;
            }
            // A second loss soon after a recovery is final: wgpu reports an out-of-memory in the
            // backend as an unknown loss, and a frame that loses the device every time it draws
            // would otherwise be rebuilt for ever.
            let since = self
                .recovered_at
                .map(|at| u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX));
            if is_repeat_loss(since) {
                self.unavailable = true;
                eprintln!(
                    "the graphics device was lost again inside {} s of a recovery ({}); drawing stops",
                    REPEAT_LOSS_WINDOW_MS / 1000,
                    loss.message
                );
                return Drawn::Skipped;
            }
            eprintln!(
                "the graphics device was lost ({}); recovering",
                loss.message
            );
            match self.recover(game, cell) {
                Ok(attempts) => {
                    eprintln!("the graphics device is back after {attempts} attempt(s)")
                }
                Err(why) => {
                    self.unavailable = true;
                    eprintln!("the graphics device could not be recovered ({why}); drawing stops");
                    return Drawn::Skipped;
                }
            }
        }
        if !self.configured {
            self.configure();
            if !self.configured {
                return Drawn::Skipped;
            }
        }
        let logical_cell = cell;
        let cell = physical_cell(cell, pixel_scale(self.window.scale_factor()));
        let (cols, rows) = viewport_cells((self.config.width, self.config.height), cell);
        // No room for one cell, or a window so large at this zoom that the frame
        // would pass the limits: skip it, the game is unharmed.
        if cols == 0 || rows == 0 || !view_within_limits(cols, rows) {
            return Drawn::Skipped;
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                drop(frame);
                self.configure();
                return Drawn::Skipped;
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.configure();
                return Drawn::Skipped;
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                if let Ok(surface) = self.instance.create_surface(self.window.clone()) {
                    self.surface = surface;
                }
                self.configure();
                return Drawn::Skipped;
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return Drawn::Skipped;
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                return Drawn::Skipped;
            }
            // A validation error: skip this frame.
            _ => return Drawn::Skipped,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        // With `--scene`, a frame the scene cannot draw (too large for the device, say) is
        // drawn by the CPU view instead on the same frame; the reason is printed once per
        // distinct reason, not once a frame.
        let mut drew_scene = false;
        let mut tier_drop = None;
        if let Some((scene, scene_view)) = self.scene.as_mut() {
            // The turn steps by the seconds since the last scene frame (`turn_driver`: at most a
            // tenth of a second, none for the frame a turn opens with); the panel's compass marker
            // names the direction up the screen.
            let now_s = self.turn_epoch.elapsed().as_secs_f64();
            let turn_frame = self.turn.frame(now_s);
            scene_view.compass = Some(crate::camera_keys::compass_marker(
                self.turn.key_orientation(),
            ));
            // At rest the camera is snapped to whole cells, as in a screenshot. Between two
            // orientations its grid is pinned to the point it turns about.
            if let Some(camera) = scene_view.camera_at_yaw(game, cell, cols, rows, turn_frame.yaw) {
                // A resting camera draws until the picture is settled, which is one frame when
                // nothing changed. A turning camera draws one frame per redraw (the window asks
                // for the next), and its zone smoothing blends by the real time step. The burst is
                // timed to completion below, so both arms give the last submission and the number
                // of frames drawn.
                let began = Instant::now();
                let drawn = match turn_frame.draw {
                    crate::turn_driver::Draw::Single { dt } => {
                        scene.set_frame_dt(dt);
                        scene_view
                            .render(scene, &self.device, &self.queue, game, &camera, &view)
                            .map(|submission| (submission, 1))
                    }
                    crate::turn_driver::Draw::Settled => {
                        scene.set_frame_dt(rimedelve_render::passes::cell::DEFAULT_DT_S);
                        scene_view
                            .render_settled(scene, &self.device, &self.queue, game, &camera, &view)
                            .map(|d| (d.submission, d.frames))
                    }
                };
                match drawn {
                    Ok((submission, frames)) => {
                        self.scene_error = None;
                        drew_scene = true;
                        // The burst is fed to the governor, which holds a pinned choice and drops
                        // a tier after two seconds of frames over budget. A GPU that does not
                        // finish in five seconds gives no reading.
                        let done = self.device.poll(wgpu::PollType::Wait {
                            submission_index: Some(submission),
                            timeout: Some(Duration::from_secs(5)),
                        });
                        if done.is_ok()
                            && let Some(governor) = self.governor.as_mut()
                        {
                            let ms = began.elapsed().as_secs_f32() * 1000.0;
                            tier_drop = governor.observe_burst(frames, ms);
                        }
                    }
                    Err(e) => {
                        let reason = e.to_string();
                        if self.scene_error.as_deref() != Some(reason.as_str()) {
                            eprintln!(
                                "the scene cannot draw this frame, drawing the CPU view: {reason}"
                            );
                        }
                        self.scene_error = Some(reason);
                    }
                }
            }
        }
        if !drew_scene {
            // The docked frame: the world at the window's top-left, then the UI layer (the HUD and
            // any open modal) over the rest.
            let window = (self.config.width, self.config.height);
            let factor = pixel_scale(self.window.scale_factor());
            let docked = self.ui.frame(game, window, factor, cell);
            self.docked_drawn = true;
            // The whole frame is the palette background first, so a world that draws nothing (no
            // rows, no room for a cell) is still a whole picture.
            self.renderer.clear(&self.device, &self.queue, &view);
            self.renderer.draw_at(
                &self.device,
                &self.queue,
                &docked.world,
                cell,
                (0, 0),
                &view,
                window,
            );
            self.renderer.draw_ui(
                &self.device,
                &self.queue,
                &self.ui.host().layer(&docked),
                &view,
                window,
            );
        }
        self.window.pre_present_notify();
        self.queue.present(frame);
        // The frame is on screen; only now is the scene rebuilt for a lower tier.
        if let Some(tier) = tier_drop {
            self.change_tier(tier, game, logical_cell);
        }
        Drawn::Presented
    }
}

struct App {
    /// What the player set (keys and text size) and where it is kept.
    settings: NativeSettings,
    game: Game,
    cell: CellSize,
    /// `--scene`: draw with the GPU scene.
    scene: bool,
    /// `--tier`, the player's choice for the scene.
    tier: Option<Tier>,
    frames: Option<u32>,
    frames_drawn: u32,
    started: Instant,
    gfx: Option<Gfx>,
    failure: Option<String>,
    gpu_errors: Arc<Mutex<Vec<String>>>,
    /// Whether a shift key is held (Tab goes backwards in a modal).
    shift: bool,
    /// Whether the window has the keyboard focus. While it has not, presses are ignored.
    focused: bool,
}

impl App {
    /// Draws again.
    fn redraw(&self) {
        if let Some(gfx) = self.gfx.as_ref() {
            gfx.window.request_redraw();
        }
    }

    /// Applies a command to the game and adds its messages to the UI's message log.
    fn apply(&mut self, cmd: rimedelve_game::Command) {
        let events = self.game.apply(cmd);
        if let Some(gfx) = self.gfx.as_mut() {
            if let Some((_, scene_view)) = gfx.scene.as_mut() {
                scene_view.note_command(&self.game, &events);
            }
            gfx.ui.note_command(&self.game, cmd, &events);
        }
    }

    /// Does what the UI's intents ask: a command the way its key would, or quit.
    fn run_effects(&mut self, event_loop: &ActiveEventLoop, list: &[Effect]) {
        for effect in list {
            match effect {
                Effect::Command(cmd) => self.apply(*cmd),
                Effect::Quit => event_loop.exit(),
                // A row of the settings panel or the key panel.
                Effect::Settings(intent) => {
                    let done = self.gfx.as_mut().map(|gfx| {
                        let (session, store) = self.settings.parts();
                        gfx.ui.apply_settings(*intent, session, store)
                    });
                    if let Some(done) = done {
                        self.settings_applied(&done);
                    }
                }
            }
        }
    }

    /// Reports a refused change or a failed settings write.
    fn settings_applied(&mut self, done: &Applied) {
        // A native store completes inside the call: take the completion, so the next change can
        // start its own write.
        let failed = self.settings.poll();
        if let Some(why) = done.error.clone().or(failed) {
            eprintln!("settings: {why}");
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, message: String) {
        self.failure.get_or_insert(message);
        event_loop.exit();
    }

    /// The outcome of the run once the loop has ended.
    fn finish(self) -> Result<(), String> {
        if let Some(message) = self.failure {
            return Err(message);
        }
        if let Ok(errors) = self.gpu_errors.lock()
            && let Some(first) = errors.first()
        {
            return Err(format!("{} wgpu error(s), first: {first}", errors.len()));
        }
        match self.frames {
            Some(wanted) if self.frames_drawn < wanted => Err(format!(
                "closed after {} of {wanted} frames",
                self.frames_drawn
            )),
            _ => Ok(()),
        }
    }
}

/// A winit key press as the key map knows it: the physical key as its DOM code (winit's `KeyCode`
/// variants are the DOM's `code` names, so its `Debug` text is the code) and what it prints.
/// `None` for a key that has neither.
pub(crate) fn key_input(physical: &PhysicalKey, logical: &Key) -> Option<KeyInput> {
    let code = match physical {
        PhysicalKey::Code(code) => dom_code(*code),
        PhysicalKey::Unidentified(_) => String::new(),
    };
    let key = key_name(logical).unwrap_or_default();
    if code.is_empty() && key.is_empty() {
        return None;
    }
    Some(KeyInput::new(&code, &key))
}

/// The DOM `KeyboardEvent.code` name of a winit physical key. The two differ for the Super keys:
/// winit says `SuperLeft` and `SuperRight` where the page says `MetaLeft` and `MetaRight`, and the
/// key map refuses to bind the DOM names, so a Super key must arrive under them.
fn dom_code(code: KeyCode) -> String {
    match code {
        KeyCode::SuperLeft => "MetaLeft".into(),
        KeyCode::SuperRight => "MetaRight".into(),
        other => format!("{other:?}"),
    }
}

/// The DOM-style name of a winit key, as [`crate::action_for_key`] takes it.
fn key_name(key: &Key) -> Option<String> {
    match key {
        Key::Named(NamedKey::ArrowUp) => Some("ArrowUp".into()),
        Key::Named(NamedKey::ArrowDown) => Some("ArrowDown".into()),
        Key::Named(NamedKey::ArrowLeft) => Some("ArrowLeft".into()),
        Key::Named(NamedKey::ArrowRight) => Some("ArrowRight".into()),
        Key::Named(NamedKey::Escape) => Some("Escape".into()),
        Key::Named(NamedKey::Space) => Some(" ".into()),
        Key::Named(NamedKey::Enter) => Some("Enter".into()),
        Key::Named(NamedKey::Tab) => Some("Tab".into()),
        Key::Character(text) => Some(text.to_string()),
        _ => None,
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("Rimedelve")
            .with_inner_size(LogicalSize::new(
                f64::from(DEFAULT_TARGET.0),
                f64::from(DEFAULT_TARGET.1),
            ));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => return self.fail(event_loop, format!("cannot create the window: {e}")),
        };
        let gfx = pollster::block_on(Gfx::new(
            event_loop.owned_display_handle(),
            window.clone(),
            self.gpu_errors.clone(),
        ));
        match gfx {
            Ok(mut gfx) => {
                if self.scene
                    && let Err(why) = gfx.enable_scene(&self.game, self.cell, self.tier)
                {
                    // The CPU view stays: never a blank window.
                    eprintln!("--scene is unavailable ({why}); drawing the CPU view");
                }
                // The player's keys and text size.
                gfx.ui.load_settings(self.settings.settings());
                self.gfx = Some(gfx);
                window.request_redraw();
            }
            Err(message) => self.fail(event_loop, message),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ScaleFactorChanged { .. } => {
                // The window moved to a display with another scale: the cells
                // change size in pixels, so draw again. The UI's layout is stale until then.
                if let Some(gfx) = self.gfx.as_mut() {
                    gfx.ui.invalidate();
                    gfx.window.request_redraw();
                }
            }
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                if !focused {
                    // Nothing held or pending carries across a loss of focus: the pointer, a
                    // pending press, the modifiers and the wheel's remainder are forgotten.
                    self.shift = false;
                    if let Some(gfx) = self.gfx.as_mut() {
                        gfx.ui.lose_focus();
                        gfx.set_cursor_shape();
                    }
                    self.redraw();
                }
            }
            WindowEvent::Resized(_) => {
                if let Some(gfx) = self.gfx.as_mut() {
                    gfx.configure();
                    gfx.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.shift = modifiers.state().shift_key();
            }
            // A key winit made up (the ones held when the window gains focus) is not a press.
            WindowEvent::KeyboardInput {
                is_synthetic: true, ..
            } => {}
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Released => {
                if let (Some(input), Some(gfx)) = (
                    key_input(&event.physical_key, &event.logical_key),
                    self.gfx.as_mut(),
                ) {
                    gfx.ui.key_released_input(&input);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if !self.focused {
                    return;
                }
                let Some(input) = key_input(&event.physical_key, &event.logical_key) else {
                    return;
                };
                let Some(gfx) = self.gfx.as_mut() else {
                    return;
                };
                // The key map turns a screen direction into a compass one with the camera's
                // orientation, so a move arrives here as a world direction.
                gfx.ui.set_orientation(crate::keymap::Orientation::new(
                    gfx.key_orientation().index(),
                ));
                match gfx.ui.route_input(&input, event.repeat, self.shift) {
                    // The two turn keys, when no modal has the keyboard and the scene draws.
                    KeyRoute::Ignored => {
                        if let Some(dir) = crate::camera_keys::turn_for_key(input.key())
                            && !event.repeat
                            && !gfx.ui.blocks_game()
                        {
                            gfx.request_turn(dir);
                        }
                    }
                    // A modal is open: the key was the UI's and the game takes no command.
                    KeyRoute::Ui(intents) => {
                        self.run_effects(event_loop, &effects(&intents));
                        self.redraw();
                    }
                    // The key panel waited for this key.
                    KeyRoute::Capture(input) => {
                        let (session, store) = self.settings.parts();
                        let done = gfx.ui.capture_key(&input, session, store);
                        self.settings_applied(&done);
                        self.redraw();
                    }
                    // Escape opens the pause menu; Quit is a row of it. The GPU scene does not
                    // draw the docked UI, so there Escape closes the window: a menu nobody can see
                    // is worse than none.
                    KeyRoute::Game(KeyAction::OpenMenu) => {
                        if gfx.ui.open_menu_if_docked() {
                            self.redraw();
                        } else {
                            event_loop.exit();
                        }
                    }
                    KeyRoute::Game(KeyAction::Zoom(delta)) => {
                        self.cell = zoom_step(self.cell, delta);
                        self.redraw();
                    }
                    KeyRoute::Game(KeyAction::Command(cmd)) => {
                        self.apply(cmd);
                        self.redraw();
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                // The float stays at the winit boundary: the UI sees whole pixels, floored.
                let px = physical_px(position.x, position.y);
                if let Some(gfx) = self.gfx.as_mut() {
                    let out = gfx.ui.pointer_event(PointerEvent::Move { px });
                    gfx.set_cursor_shape();
                    if out.redraw {
                        gfx.window.request_redraw();
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(gfx) = self.gfx.as_mut() {
                    let out = gfx.ui.pointer_event(PointerEvent::Leave);
                    gfx.set_cursor_shape();
                    if out.redraw {
                        gfx.window.request_redraw();
                    }
                }
            }
            // While the window is not focused a press is not for it: the click that gives it
            // focus must not also press a button under the pointer.
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } if !self.focused => {}
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    _ => Button::Middle,
                };
                let pressed = state == ElementState::Pressed;
                let intents = self
                    .gfx
                    .as_mut()
                    .map(|g| g.ui.pointer_event(PointerEvent::Button { button, pressed }))
                    .unwrap_or_default()
                    .intents;
                self.run_effects(event_loop, &effects(&intents));
                if let Some(gfx) = self.gfx.as_mut() {
                    gfx.set_cursor_shape();
                }
                self.redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // Lines, positive down: winit's y is positive away from the user (up).
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => wheel_lines_from_line_delta(y),
                    MouseScrollDelta::PixelDelta(p) => wheel_lines_from_pixel_delta(p.y),
                };
                // Whole lines go to the list now; the fraction waits for the next event.
                if let Some(gfx) = self.gfx.as_mut()
                    && gfx.ui.pointer_event(PointerEvent::Wheel { lines }).redraw
                {
                    gfx.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(gfx) = self.gfx.as_mut() else {
                    return;
                };
                let presented = gfx.draw(&self.game, self.cell);
                // The pointer has not moved but what is under it may have (a key closed a
                // modal, the layout changed): the frame worked the hover out, and one more
                // draw shows it.
                if gfx.ui.take_dirty() || gfx.turning() {
                    // (A turning camera asks for its next frame here too.)
                    gfx.window.request_redraw();
                }
                if let Some(wanted) = self.frames {
                    if presented {
                        self.frames_drawn += 1;
                    }
                    if self.frames_drawn >= wanted {
                        event_loop.exit();
                    } else if self.started.elapsed() > FRAMES_DEADLINE {
                        let drawn = self.frames_drawn;
                        self.fail(
                            event_loop,
                            format!("only {drawn} of {wanted} frames in {FRAMES_DEADLINE:?}"),
                        );
                    } else {
                        gfx.window.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_render::DEFAULT_CELL_SIZE;

    /// The window's adapter and the page's (`KeyInput::new` of a DOM event's `code` and `key`) give
    /// the same press for the same key, on a QWERTY and an AZERTY layout, and so the same action
    /// from the one key map.
    #[test]
    fn the_real_native_and_browser_adapters_agree() {
        use crate::keymap::{KeyMap, Orientation};
        let map = KeyMap::default();
        // The key, what the window's event holds (the physical key and the printed character or
        // named key), and what the page's event holds (`code`, `key`).
        let character = |c: &str| Key::Character(c.into());
        let pairs: Vec<(KeyCode, Key, &str, &str)> = vec![
            // QWERTY.
            (KeyCode::KeyW, character("w"), "KeyW", "w"),
            (KeyCode::KeyW, character("W"), "KeyW", "W"),
            (KeyCode::KeyQ, character("q"), "KeyQ", "q"),
            // AZERTY: the key in the `w` position prints `z`, the one in `a` prints `q`.
            (KeyCode::KeyW, character("z"), "KeyW", "z"),
            (KeyCode::KeyA, character("q"), "KeyA", "q"),
            // The zoom aliases, shifted and not, and the number pad.
            (KeyCode::Equal, character("="), "Equal", "="),
            (KeyCode::Equal, character("+"), "Equal", "+"),
            (KeyCode::Minus, character("-"), "Minus", "-"),
            (KeyCode::Minus, character("_"), "Minus", "_"),
            (KeyCode::NumpadAdd, character("+"), "NumpadAdd", "+"),
            (
                KeyCode::NumpadSubtract,
                character("-"),
                "NumpadSubtract",
                "-",
            ),
            (KeyCode::Numpad8, character("8"), "Numpad8", "8"),
            // AZERTY's `-` is on the `Digit6` key.
            (KeyCode::Digit6, character("-"), "Digit6", "-"),
            // Named keys.
            (
                KeyCode::ArrowUp,
                Key::Named(NamedKey::ArrowUp),
                "ArrowUp",
                "ArrowUp",
            ),
            (KeyCode::Space, Key::Named(NamedKey::Space), "Space", " "),
            (
                KeyCode::Escape,
                Key::Named(NamedKey::Escape),
                "Escape",
                "Escape",
            ),
            (
                KeyCode::Enter,
                Key::Named(NamedKey::Enter),
                "Enter",
                "Enter",
            ),
            (KeyCode::Tab, Key::Named(NamedKey::Tab), "Tab", "Tab"),
            // A numpad key with NumLock off is an arrow to the layout.
            (
                KeyCode::Numpad8,
                Key::Named(NamedKey::ArrowUp),
                "Numpad8",
                "ArrowUp",
            ),
        ];
        for (physical, logical, code, key) in pairs {
            let native = key_input(&PhysicalKey::Code(physical), &logical)
                .unwrap_or_else(|| panic!("{physical:?} has a press"));
            let page = KeyInput::new(code, key);
            assert_eq!(native, page, "{code} {key}");
            assert_eq!(
                map.action_for(&native, Orientation::NORTH_UP),
                map.action_for(&page, Orientation::NORTH_UP),
                "{code} {key}: the same action"
            );
        }
        // The key in the `w` position moves north on an AZERTY layout too.
        let azerty = key_input(&PhysicalKey::Code(KeyCode::KeyW), &character("z")).expect("press");
        assert_eq!(
            map.action_for(&azerty, Orientation::NORTH_UP),
            Some(KeyAction::Command(rimedelve_game::Command::Move(
                rimedelve_game::Compass::N
            )))
        );
        // A key with neither a code nor a name is no press.
        assert_eq!(
            key_input(
                &PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified),
                &Key::Named(NamedKey::F20)
            ),
            None
        );
    }

    /// winit says `SuperLeft` where the page says `MetaLeft`, and the key map refuses to bind the
    /// DOM names, so the window maps the Super keys onto them; Meta, Hyper, FnLock and a press with
    /// no physical code cannot be bound whichever side they come from.
    #[test]
    fn the_super_keys_arrive_under_the_dom_names_and_none_of_them_can_be_bound() {
        use crate::keymap::is_bindable;
        let none = Key::Named(NamedKey::Super);
        let left = key_input(&PhysicalKey::Code(KeyCode::SuperLeft), &none).expect("press");
        let right = key_input(&PhysicalKey::Code(KeyCode::SuperRight), &none).expect("press");
        assert_eq!(left, KeyInput::new("MetaLeft", ""));
        assert_eq!(right, KeyInput::new("MetaRight", ""));
        for code in [
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
            KeyCode::Meta,
            KeyCode::Hyper,
            KeyCode::FnLock,
            KeyCode::Fn,
            KeyCode::ShiftLeft,
            KeyCode::ControlLeft,
            KeyCode::AltLeft,
            KeyCode::CapsLock,
            KeyCode::NumLock,
        ] {
            let press = key_input(&PhysicalKey::Code(code), &none).expect("press");
            assert!(
                !is_bindable(press.code()),
                "{code:?} reached the key map as {:?}, which it would accept",
                press.code()
            );
        }
        // No physical code: the press is derived, and a derived press is never bound.
        let loose = key_input(
            &PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified),
            &Key::Character("w".into()),
        )
        .expect("a named key still presses");
        assert!(loose.is_derived());
    }

    #[test]
    fn pixel_scale_rounds_the_display_scale_to_a_whole_number() {
        assert_eq!(pixel_scale(1.0), 1);
        assert_eq!(pixel_scale(2.0), 2);
        assert_eq!(pixel_scale(3.0), 3);
        assert_eq!(pixel_scale(1.25), 1);
        assert_eq!(pixel_scale(1.5), 2);
        assert_eq!(pixel_scale(1.75), 2);
    }

    #[test]
    fn pixel_scale_is_never_below_one_or_absurd() {
        assert_eq!(pixel_scale(0.0), 1);
        assert_eq!(pixel_scale(0.5), 1);
        assert_eq!(pixel_scale(-3.0), 1);
        assert_eq!(pixel_scale(f64::NAN), 1);
        assert_eq!(pixel_scale(f64::INFINITY), 1);
        assert_eq!(pixel_scale(f64::NEG_INFINITY), 1);
        assert_eq!(pixel_scale(1e9), 8);
    }

    #[test]
    fn physical_cell_multiplies_both_sides() {
        assert_eq!(physical_cell(DEFAULT_CELL_SIZE, 1), DEFAULT_CELL_SIZE);
        assert_eq!(
            physical_cell(DEFAULT_CELL_SIZE, 2),
            CellSize { w: 16, h: 32 }
        );
        assert_eq!(
            physical_cell(CellSize { w: u32::MAX, h: 7 }, 8),
            CellSize { w: u32::MAX, h: 56 },
            "saturates instead of overflowing"
        );
    }

    #[test]
    fn a_retina_window_shows_the_same_frame_as_the_dump() {
        // The first window is 640 x 480 logical points: 1280 x 960 pixels at a
        // scale factor of 2. Cells of 8 x 16 points are 16 x 32 pixels there, so
        // the grid is 80 x 30 cells, as in the headless dump and on the page.
        let cell = physical_cell(DEFAULT_CELL_SIZE, pixel_scale(2.0));
        assert_eq!(viewport_cells((1280, 960), cell), (80, 30));
        let cell = physical_cell(DEFAULT_CELL_SIZE, pixel_scale(1.0));
        assert_eq!(viewport_cells((640, 480), cell), (80, 30));
    }
}
