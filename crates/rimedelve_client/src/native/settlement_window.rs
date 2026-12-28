//! The settlement mode's picture and window.
//!
//! A child of `native`, so it reuses [`Gfx`] (the surface, the device, the glyph pass) and its
//! private state. The window draws the simple text frame of `rimedelve_render::settlement_frame`
//! and nothing of the UI layer. The settlement is driven by the script and the tick feeder, so the
//! window takes only a few keys: `+` and `-` zoom, Enter or Escape dismisses the return summary
//! while one shows, and Escape closes the window when none does.
//!
//! The tick feeder is a timer: the event loop waits until the next tick is owed and the feeder is
//! read with the time since the window opened. A window that has lost the focus, or that shows the
//! return summary, is paused: the surface stops, and the time it was away is not owed.

use super::{Drawn, Gfx, key_name, physical_cell, pixel_scale, write_rgba_png};
use crate::cli::{Args, cell_size, view_size};
use crate::settlement::{Feeder, SettlementSession, parse_settlement_script};
use crate::{KeyAction, action_for_key};
use rimedelve_render::{CellSize, DEFAULT_TARGET, view_within_limits, viewport_cells, zoom_step};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

/// A `--frames` run that has not finished by now is stuck, and fails instead of hanging.
const FRAMES_DEADLINE: Duration = Duration::from_secs(30);

/// `--settlement` without `--headless`: a picture (`--screenshot`) or the window. The script
/// is played first in both.
pub fn run(args: &Args) -> Result<(), String> {
    let tokens =
        parse_settlement_script(args.script.as_deref().unwrap_or("")).map_err(|e| e.to_string())?;
    let mut session = SettlementSession::new()?;
    session.run(&tokens)?;
    if let Some(path) = &args.screenshot {
        let (cols, rows) = view_size(args);
        if !view_within_limits(cols, rows) {
            return Err(format!("the view {cols}x{rows} is over the limit"));
        }
        let cells = session.frame(cols, rows);
        let (width, height, rgba) =
            rimedelve_render::render_to_rgba(&cells, cell_size(args)).map_err(|e| e.to_string())?;
        write_rgba_png(path, width, height, &rgba)?;
        println!("wrote {path} ({width}x{height})");
        return Ok(());
    }
    run_window(session, args.frames, cell_size(args))
}

impl Gfx {
    /// Draws the settlement's frame at cell size `cell` (logical points), with as many cells as
    /// fit the window. A frame that cannot be drawn now is skipped and says why.
    fn draw_settlement(&mut self, session: &SettlementSession, cell: CellSize) -> Drawn {
        if !self.configured {
            self.configure();
            if !self.configured {
                return Drawn::Skipped;
            }
        }
        let cell = physical_cell(cell, pixel_scale(self.window.scale_factor()));
        let window = (self.config.width, self.config.height);
        let (cols, rows) = viewport_cells(window, cell);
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
            _ => return Drawn::Skipped,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let cells = session.frame(cols, rows);
        self.renderer.clear(&self.device, &self.queue, &view);
        self.renderer.draw_at(
            &self.device,
            &self.queue,
            &cells,
            cell,
            (0, 0),
            &view,
            window,
        );
        self.window.pre_present_notify();
        self.queue.present(frame);
        Drawn::Presented
    }
}

/// Opens the window and ticks the surface until it closes. With `frames` set, draws that many
/// frames and exits.
fn run_window(
    session: SettlementSession,
    frames: Option<u32>,
    cell: CellSize,
) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| format!("cannot start the event loop: {e}"))?;
    event_loop.set_control_flow(if frames.is_some() {
        ControlFlow::Poll
    } else {
        ControlFlow::Wait
    });
    let feeder = Feeder::new(session.real_ms_per_tick());
    let mut app = SettlementApp {
        session,
        feeder,
        cell,
        frames,
        frames_drawn: 0,
        started: Instant::now(),
        gfx: None,
        failure: None,
        gpu_errors: Arc::new(Mutex::new(Vec::new())),
        focused: true,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop failed: {e}"))?;
    app.finish()
}

struct SettlementApp {
    session: SettlementSession,
    feeder: Feeder,
    cell: CellSize,
    frames: Option<u32>,
    frames_drawn: u32,
    started: Instant,
    gfx: Option<Gfx>,
    failure: Option<String>,
    gpu_errors: Arc<Mutex<Vec<String>>>,
    /// Whether the window has the keyboard focus; the surface runs only while it has.
    focused: bool,
}

impl SettlementApp {
    fn redraw(&self) {
        if let Some(gfx) = self.gfx.as_ref() {
            gfx.window.request_redraw();
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, message: String) {
        self.failure.get_or_insert(message);
        event_loop.exit();
    }

    /// Milliseconds since the window was opened: the clock the feeder reads.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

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

impl ApplicationHandler for SettlementApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("Rimedelve settlement")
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
            Ok(gfx) => {
                self.gfx = Some(gfx);
                window.request_redraw();
            }
            Err(message) => self.fail(event_loop, message),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                self.redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.redraw(),
            WindowEvent::Resized(_) => {
                if let Some(gfx) = self.gfx.as_mut() {
                    gfx.configure();
                }
                self.redraw();
            }
            WindowEvent::KeyboardInput {
                is_synthetic: false,
                event,
                ..
            } if event.state == ElementState::Pressed && self.focused => {
                let Some(name) = key_name(&event.logical_key) else {
                    return;
                };
                // Enter or Escape dismisses the return summary; Escape quits only when none is
                // showing.
                if matches!(name.as_str(), "Enter" | "Escape") && self.session.dismiss_summary() {
                    self.redraw();
                    return;
                }
                match action_for_key(&name) {
                    // Escape is `OpenMenu` in the game. The settlement window has no pause menu,
                    // so here Escape closes the window.
                    Some(KeyAction::OpenMenu) => event_loop.exit(),
                    Some(KeyAction::Zoom(delta)) => {
                        self.cell = zoom_step(self.cell, delta);
                        self.redraw();
                    }
                    // The settlement takes no other key.
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                let Some(gfx) = self.gfx.as_mut() else {
                    return;
                };
                let presented = matches!(
                    gfx.draw_settlement(&self.session, self.cell),
                    Drawn::Presented
                );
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

    /// The timer: read the feeder, run the ticks it owes and draw, then wait until the next one.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = self.now_ms();
        // An unfocused window and a showing return summary both owe nothing, and the time is
        // not owed after.
        let owed = self
            .feeder
            .poll(now, !self.focused || self.session.summary_showing());
        let mut ran = false;
        for _ in 0..owed {
            match self.session.feed_tick() {
                Ok(true) => ran = true,
                Ok(false) => break,
                Err(message) => return self.fail(event_loop, message),
            }
        }
        if ran {
            self.redraw();
        }
        if self.frames.is_none() {
            let wait = Duration::from_millis(self.feeder.wait_ms(now).max(1));
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + wait));
        }
    }
}
