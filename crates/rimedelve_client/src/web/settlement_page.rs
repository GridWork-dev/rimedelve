//! The settlement mode's page: `?mode=settlement`.
//!
//! A child of `web`, so it reuses the page's GPU set-up, canvas fitting, report and counters
//! without widening any of them. The page builds one [`SettlementSession`], plays the `?script=`
//! settlement script on it (the grammar of `settlement.rs`; spaces in the query are `%20` or `+`)
//! and draws the text frame of `rimedelve_render::settlement_frame` on the canvas, at the cell size
//! of `?cell=`. It takes no pointer and two keys: Enter or Escape dismisses the return summary.
//!
//! Two kinds of page, by whether the visitor gave a script:
//!
//! - **Scripted** (`?script=` given, `?live=1` absent): the script is played once and the page
//!   never ticks again, so its state hash, sim hash and text frame are exactly the headless
//!   dump's (`--settlement --headless --view COLSxROWS --dump`).
//! - **Live** (no script, or `?live=1`): after the script the surface ticks every
//!   `real_ms_per_tick` milliseconds. The feeder is an accumulator on the animation frame, read
//!   with the frame's timestamp; a hidden tab owes nothing (the lifecycle callback pauses the
//!   feeder on hide and on show), a showing return summary owes nothing, and a long stall owes at
//!   most four ticks (`Feeder`).
//!
//! `window.__rimedelve` carries the usual keys, among them `ready`, `frame`, `settled`, `hash`,
//! `state`, `frameText`, `cells`, `gpu`, `adapter`, `reason` and `touch`, with `ui_text` empty and
//! `scene` unavailable (the settlement draws no scene), plus `mode` (`"settlement"`) and
//! `settlement`: `{ scriptMs, timings, fed, live, summary, tick }`, where `timings` is each script
//! token's name and milliseconds, in order, and `summary` is whether the return summary is
//! showing. A browser with no performance clock fails the page: no time could be measured.

use super::{
    Drawn, FRAMES, Failure, Gpu, SETTLED, adapter_is_software, count_frame, device_lost_detail,
    fit_canvas, fit_factor, fit_surface, gpu_status, init_gpu, is_touch_device, probe_adapter,
    secure_context, set, set_build_and_gpu_error_fields, set_settled, settled_after, store_report,
    tidy, uncount_frame,
};
use crate::settlement::{Feeder, SettlementSession, parse_settlement_script};
use crate::ui_host::{DockedFit, docked_fit, physical_cell};
use crate::web_reason::{self, Cause, Reason};
use crate::{cells_hex, web_lifecycle, web_shell};
use rimedelve_render::{CellSize, viewport_cells};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::HtmlCanvasElement;

/// What the page holds between events.
struct Page {
    canvas: HtmlCanvasElement,
    session: SettlementSession,
    cell: CellSize,
    gpu: Option<Gpu>,
    gpu_status: String,
    reason: Option<Reason>,
    adapter: JsValue,
    feeder: Feeder,
    /// The surface ticks on its own (the feeder runs).
    live: bool,
    /// Milliseconds the script took, in this browser.
    script_ms: f64,
    /// Each script token's name and the milliseconds it took, in order.
    timings: Vec<(&'static str, f64)>,
    /// Ticks the feeder has run.
    fed: u32,
}

/// Starts the settlement page: the script, the GPU, the first frame, the report and, for a
/// live page, the feeder. An error is a script or a build fault: the caller shows it.
pub(super) async fn run(
    window: web_sys::Window,
    canvas: HtmlCanvasElement,
    script: Option<String>,
    live: Option<String>,
    cell: CellSize,
) -> Result<(), String> {
    let tokens =
        parse_settlement_script(script.as_deref().unwrap_or("")).map_err(|e| e.to_string())?;
    let mut session = SettlementSession::new()?;
    // Each token is timed by the browser's own clock; without one the page fails rather than report
    // times that were never measured.
    let clock = window
        .performance()
        .ok_or("the browser has no performance clock to time the script with")?;
    let started = clock.now();
    let mut timings = Vec::with_capacity(tokens.len());
    for token in &tokens {
        let from = clock.now();
        session.run_token(token)?;
        timings.push((token.name(), clock.now() - from));
    }
    let script_ms = clock.now() - started;
    if !script_ms.is_finite() || (!tokens.is_empty() && script_ms <= 0.0) {
        return Err("the performance clock gave no usable time for the script".to_string());
    }
    let live = script.is_none() || live.as_deref() == Some("1");

    let answered = super::arm_gpu_watchdog(&window);
    let adapter = probe_adapter().await;
    // `init_gpu` takes a tier, whether to build the scene renderer and whether this device is the
    // page's (its lost callback counts). This page draws no scene, so none is built.
    let tier = super::page_governor(&adapter, None).0.tier();
    let initialised = init_gpu(&canvas, tier, false, true).await;
    answered.set(true);
    let (gpu, gpu_status, reason) = match initialised {
        Ok(gpu) => (Some(gpu), "ok".to_string(), None),
        Err(Failure { cause, detail }) => (
            None,
            format!("unavailable: {detail}"),
            Some(web_reason::classify(
                cause,
                secure_context(),
                adapter_is_software(&adapter),
            )),
        ),
    };
    let feeder = Feeder::new(session.real_ms_per_tick());
    let page = Rc::new(RefCell::new(Page {
        canvas: canvas.clone(),
        session,
        cell,
        gpu,
        gpu_status,
        reason,
        adapter,
        feeder,
        live,
        script_ms,
        timings,
        fed: 0,
    }));
    verify_first_frame(&page).await;
    if let Some(reason) = page.borrow().reason {
        web_shell::show_unavailable(reason);
    }
    web_shell::ready();
    install_lifecycle(page.clone())?;
    install_keys(page.clone())?;
    if fit_canvas(&window, &canvas) {
        set_settled(settled_after(&draw(&mut page.borrow_mut())));
    } else {
        set_settled(true);
    }
    publish(&page.borrow()).map_err(|e| format!("cannot publish window.__rimedelve: {e:?}"))?;
    if live {
        start_feeder(&window, page)?;
    }
    Ok(())
}

/// Draws the first frame inside a validation scope and downgrades the GPU status when it did
/// not work, as `verify_first_frame` in `web.rs` does for the descent page.
async fn verify_first_frame(page: &Rc<RefCell<Page>>) {
    let scope = page
        .borrow()
        .gpu
        .as_ref()
        .map(|gpu| gpu.device.push_error_scope(wgpu::ErrorFilter::Validation));
    let frames_before = FRAMES.with(std::cell::Cell::get);
    let drawn = draw(&mut page.borrow_mut());
    let was_counted = FRAMES.with(std::cell::Cell::get) > frames_before;
    let captured = match scope {
        Some(scope) => scope.pop().await,
        None => None,
    };
    let failure = match (drawn, captured) {
        (Err(reason), _) => Some(reason),
        (Ok(_), Some(error)) => Some(format!(
            "wgpu validation error: {}",
            tidy(&error.to_string())
        )),
        (Ok(_), None) => device_lost_detail().map(|detail| format!("device lost: {detail}")),
    };
    if let Some(reason) = failure {
        if was_counted {
            uncount_frame();
        }
        let mut page = page.borrow_mut();
        super::disown_device(); // dropping the device is the page's doing, not a loss
        page.gpu = None;
        page.gpu_status = format!("unavailable: first frame failed: {reason}");
        page.reason = Some(web_reason::classify(
            Cause::FirstFrameFailed {
                device_lost: device_lost_detail().is_some(),
            },
            secure_context(),
            adapter_is_software(&page.adapter),
        ));
        web_sys::console::warn_1(&JsValue::from_str(&page.gpu_status));
    }
}

/// Draws the text frame on the canvas, if there is a GPU to draw with. Having none is not an
/// error: the text frame is all there is.
fn draw(page: &mut Page) -> Result<Drawn, String> {
    let Page {
        session, cell, gpu, ..
    } = page;
    let Some(gpu) = gpu.as_mut() else {
        return Ok(Drawn::NothingToShow);
    };
    // A tab in the background draws nothing; the first frame is always tried.
    if web_lifecycle::is_hidden() && FRAMES.with(std::cell::Cell::get) > 0 {
        web_lifecycle::note_skipped_hidden();
        return Ok(Drawn::Skipped);
    }
    if !fit_surface(gpu) {
        return Ok(Drawn::Skipped);
    }
    if let Some(detail) = device_lost_detail() {
        return Err(format!("device lost: {detail}"));
    }
    let cell_px = physical_cell(*cell, fit_factor());
    let window = (gpu.config.width, gpu.config.height);
    match docked_fit(window, cell_px) {
        DockedFit::Empty => return Ok(Drawn::NothingToShow),
        DockedFit::TooLarge => return Ok(Drawn::Skipped),
        DockedFit::Fits => {}
    }
    let (cols, rows) = viewport_cells(window, cell_px);
    let frame = match gpu.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame)
        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
        other => return Err(format!("no surface texture: {other:?}")),
    };
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let cells = session.frame(cols, rows);
    gpu.renderer.clear(&gpu.device, &gpu.queue, &view);
    gpu.renderer.draw_at(
        &gpu.device,
        &gpu.queue,
        &cells,
        cell_px,
        (0, 0),
        &view,
        window,
    );
    gpu.queue.present(frame);
    count_frame();
    Ok(Drawn::Frame)
}

/// Redraws and publishes after a resize, a change of the pixel ratio or a tab coming back.
fn install_lifecycle(page: Rc<RefCell<Page>>) -> Result<(), String> {
    web_lifecycle::install(Rc::new(move |why| {
        let mut page = page.borrow_mut();
        // On hide and on show alike: a browser may stop the animation frames while the tab is
        // hidden, and the first frame after must not owe the hidden time.
        page.feeder.pause();
        if why != web_lifecycle::Why::Hidden
            && let Some(window) = web_sys::window()
        {
            fit_canvas(&window, &page.canvas);
        }
        if why != web_lifecycle::Why::Hidden {
            set_settled(settled_after(&draw(&mut page)));
        }
        if let Err(e) = publish(&page) {
            web_sys::console::error_1(&e);
        }
    }))
}

/// Publishes the page's state on `window.__rimedelve`: the keys it shares with the descent page,
/// and `mode` and `settlement` besides.
fn publish(page: &Page) -> Result<(), JsValue> {
    let report = js_sys::Object::new();
    set(&report, "ready", &JsValue::TRUE)?;
    set(
        &report,
        "frame",
        &JsValue::from_f64(f64::from(FRAMES.with(std::cell::Cell::get))),
    )?;
    let lost = page.gpu_status == "ok" && device_lost_detail().is_some();
    set(
        &report,
        "settled",
        &JsValue::from_bool(SETTLED.with(std::cell::Cell::get) && !lost),
    )?;
    let hash = page.session.hash_hex().map_err(|e| JsValue::from_str(&e))?;
    set(&report, "hash", &JsValue::from_str(&hash))?;
    set(
        &report,
        "state",
        &JsValue::from_str(&page.session.state_hex()),
    )?;
    // The frame of the canvas as it is now, the one the draw makes: native's `--settlement
    // --headless --dump --view COLSxROWS` for the same grid prints the same text.
    let window = (page.canvas.width(), page.canvas.height());
    let cell_px = physical_cell(page.cell, fit_factor());
    let (text, cells) = if docked_fit(window, cell_px) == DockedFit::Fits {
        let (cols, rows) = viewport_cells(window, cell_px);
        let frame = page.session.frame(cols, rows);
        (frame.to_text(), cells_hex(&frame))
    } else {
        (String::new(), String::new())
    };
    set(&report, "frameText", &JsValue::from_str(&text))?;
    set(&report, "cells", &JsValue::from_str(&cells))?;
    set(&report, "ui_text", &JsValue::from_str(""))?;
    set(
        &report,
        "gpu",
        &JsValue::from_str(&gpu_status(&page.gpu_status)),
    )?;
    set(&report, "adapter", &page.adapter)?;
    let reason = if lost {
        Reason::DeviceLost.code()
    } else {
        page.reason.map_or("", Reason::code)
    };
    set(&report, "reason", &JsValue::from_str(reason))?;
    set(&report, "touch", &JsValue::from_bool(is_touch_device()))?;
    set(
        &report,
        "scene",
        &JsValue::from_str("unavailable: the settlement draws no scene"),
    )?;
    set(&report, "mode", &JsValue::from_str("settlement"))?;
    let settlement = js_sys::Object::new();
    set(&settlement, "scriptMs", &JsValue::from_f64(page.script_ms))?;
    set(&settlement, "fed", &JsValue::from_f64(f64::from(page.fed)))?;
    set(&settlement, "live", &JsValue::from_bool(page.live))?;
    // True while the return summary is showing: the feeder sends nothing until Enter or Escape.
    set(
        &settlement,
        "summary",
        &JsValue::from_bool(page.session.summary_showing()),
    )?;
    // Each script token's name and its milliseconds, in order.
    let timings = js_sys::Array::new();
    for (token, ms) in &page.timings {
        let entry = js_sys::Object::new();
        set(&entry, "token", &JsValue::from_str(token))?;
        set(&entry, "ms", &JsValue::from_f64(*ms))?;
        timings.push(&entry);
    }
    set(&settlement, "timings", &timings)?;
    let tick = page
        .session
        .campaign()
        .settlement
        .as_ref()
        .map_or(0.0, |s| s.tick as f64);
    set(&settlement, "tick", &JsValue::from_f64(tick))?;
    set(&report, "settlement", &settlement)?;
    // `gpuErrors` and `build` are on every report, as on the descent page's.
    set_build_and_gpu_error_fields(&report)?;
    store_report(&report)
}

/// Enter or Escape dismisses the return summary; the page takes no other key. The page is drawn and
/// published again when one was showing.
fn install_keys(page: Rc<RefCell<Page>>) -> Result<(), String> {
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("no document")?;
    let handler =
        Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |event: web_sys::KeyboardEvent| {
            if !matches!(event.key().as_str(), "Enter" | "Escape") {
                return;
            }
            let mut page = page.borrow_mut();
            if page.session.dismiss_summary() {
                set_settled(settled_after(&draw(&mut page)));
                if let Err(e) = publish(&page) {
                    web_sys::console::error_1(&e);
                }
            }
        });
    document
        .add_event_listener_with_callback("keydown", handler.as_ref().unchecked_ref())
        .map_err(|_| "cannot listen for keys".to_string())?;
    // The listener lives as long as the page.
    handler.forget();
    Ok(())
}

/// The animation frame callback, held so it can ask for the next frame.
type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

/// The animation frame loop of a live page: the feeder is read with each frame's timestamp, the
/// ticks it owes are run, and the page is drawn and published when any ran.
fn start_feeder(window: &web_sys::Window, page: Rc<RefCell<Page>>) -> Result<(), String> {
    let slot: FrameCallback = Rc::new(RefCell::new(None));
    let again = slot.clone();
    let win = window.clone();
    *slot.borrow_mut() = Some(Closure::new(move |now_ms: f64| {
        feed(&page, now_ms);
        if let Some(callback) = again.borrow().as_ref() {
            let _ = win.request_animation_frame(callback.as_ref().unchecked_ref());
        }
    }));
    let callback = slot.borrow();
    let callback = callback.as_ref().ok_or("no animation callback")?;
    window
        .request_animation_frame(callback.as_ref().unchecked_ref())
        .map(|_| ())
        .map_err(|_| "cannot ask for an animation frame".to_string())
}

fn feed(page: &Rc<RefCell<Page>>, now_ms: f64) {
    let mut page = page.borrow_mut();
    if !page.live {
        return;
    }
    // The browser's timestamp is a non-negative number of milliseconds; anything else reads as 0.
    let now = if now_ms.is_finite() && now_ms > 0.0 {
        now_ms as u64
    } else {
        0
    };
    // A hidden tab and a showing return summary both owe nothing, and the time is not owed after.
    let paused = web_lifecycle::is_hidden() || page.session.summary_showing();
    let owed = page.feeder.poll(now, paused);
    let mut ran = false;
    for _ in 0..owed {
        match page.session.feed_tick() {
            Ok(true) => {
                ran = true;
                page.fed = page.fed.saturating_add(1);
            }
            Ok(false) => break,
            Err(message) => {
                web_sys::console::error_1(&JsValue::from_str(&message));
                page.live = false;
                break;
            }
        }
    }
    if ran {
        set_settled(settled_after(&draw(&mut page)));
        if let Err(e) = publish(&page) {
            web_sys::console::error_1(&e);
        }
    }
}
