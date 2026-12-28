//! The browser client: the same game on a `<canvas>`.
//!
//! On load it plays a script only when `?script=` supplies one. The level is
//! named by `?level=` (`scaffold`, `scroll-test`, `proving`, `grey-box` or the authored `ruin`,
//! default `scaffold`) at the cell size given by `?cell=WxH` (default `8x16`), draws the first
//! frame if WebGPU is available, and publishes the result on `window.__rimedelve`, where a script
//! or the browser's console can read it. The canvas is the window's size in CSS pixels (at least
//! 960 x 576, 1280 x 800 before the page knows its window) times the display's whole-number pixel
//! ratio, and the page draws the docked frame the native window draws: the world above the HUD,
//! with any open panel over them. `+` and `-` zoom. The mouse, a pen and a finger reach the UI
//! through the same pointer stream as the window's (`web_pointer.rs`). `?mode=settlement` opens the
//! settlement instead (`web/settlement_page.rs`).
//!
//! - `ready`: true once setup has finished.
//! - `hash`, `state`, `frameText`, `cells`: the sim hash, the 16 hex digit game state
//!   hash (empty on a setup failure), the text frame of the current window (the world rows,
//!   then the `ui` block, as `--headless --dump --window` prints them) and the 16 hex digit
//!   checksum of the world's cells. All four match the native build's.
//! - `ui_text`: the `ui` block of that frame alone (the UI rows with a modal open, if one is).
//! - `gpu`: `"ok"`, `"unavailable: <reason>"`, or `"recovering"` while the page replaces a lost
//!   device. It says `ok` only after the first draw raised no error, and only while the device has
//!   not been lost.
//! - `frame`, `settled`: frames drawn so far (0 before the first), and whether the last action is
//!   applied and the last redraw neither failed nor was skipped. With no GPU there is nothing to
//!   draw and the text frame is enough.
//! - `adapter`: what the browser offered, `{ vendor, architecture, device, description,
//!   isFallback, software }`, or `null` when there was no adapter at all.
//! - `scene`: `"ok"` when the pipelines of the GPU scene (the world lit in 3D and drawn as glyphs)
//!   were built with no validation error and the last scene frame did not fail, else
//!   `"unavailable: <reason>"`. `?scene=1` draws the page with the scene instead of the CPU view;
//!   when the scene is unavailable the CPU view is drawn, never a blank canvas.
//! - `gpuErrors`: how many uncaptured GPU errors the device has raised (an integer, 0 with no
//!   GPU); `web_gpu_errors.rs`. `build`: the build stamp, a short git sha or `dev`.
//! - `tier`, `tier_request`: the quality tier the scene is built for, and what `?tier=` asked for.
//! - `gpuInitMs`, `firstFrameMs`, `recoveries`: how long the GPU set-up took, how long after the
//!   start the first frame was drawn, and how many lost devices were replaced.
//! - `save`: the state of the settings store (see `web_save.rs`): `status()`, `lockMode()`,
//!   `persist()`, `warnings()`.
//! - `reason`: the class of reason a visitor is told when the page cannot draw
//!   (`no-adapter`, `software-adapter`, `device-lost`, ...; see `web_reason.rs`), else `""`.
//! - `touch`: true when the page took the device for a phone or a tablet.
//! - `lifecycle`: counters for the window's events (`web_lifecycle.rs`).
//!
//! Without a working WebGPU the sim and the text frame still run, and the page shows a plain
//! "WebGPU is required" message with the reason and what to do (`web_shell.rs`). A page that
//! cannot start, or whose code panics, shows a failure panel with a reload button instead of a
//! bare canvas.

use crate::cli::parse_cell_size;
use crate::keymap::KeyInput;
use crate::settings_ctl::Applied;
use crate::ui_host::{DockedFit, docked_fit, dump_text, physical_cell, pixel_scale, ui_block};
use crate::ui_input::{Effect, KeyRoute, UiSession, css_cursor, effects};
use crate::web_reason::{self, Cause, Reason};
use crate::{
    KeyAction, cells_hex, hash_hex, is_software_adapter, play_script, state_hex, web_keys,
    web_lifecycle, web_pointer, web_shell,
};
use rimedelve_game::{Command, Game};
use rimedelve_render::passes::recovery::{
    Loss, LossReason, REPEAT_LOSS_WINDOW_MS, Schedule, Step, is_repeat_loss, worth_recovering,
};
use rimedelve_render::passes::tier::Tier;
use rimedelve_render::passes::tier_select::{
    AdapterFacts, AdapterKind, TierGovernor, VENDOR_APPLE, VENDOR_NVIDIA,
};
use rimedelve_render::passes::{SceneRenderer, SceneView};
use rimedelve_render::{CellSize, DEFAULT_CELL_SIZE, Renderer, viewport_cells, zoom_step};
use rimedelve_ui::grid::page_canvas_drawing;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;
use web_sys::{HtmlCanvasElement, HtmlElement, KeyboardEvent};

// The settlement page (`?mode=settlement`): a child module, so it can reuse this page's private GPU
// set-up and report without widening them.
mod settlement_page;

/// The level used when the page has no `?level=` parameter.
const DEFAULT_LEVEL: &str = "scaffold";

thread_local! {
    /// Set when the browser reports the GPU device lost, so every later report says so.
    static DEVICE_LOST: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Set when an out-of-memory scope around a later scene allocation caught an error.
    static LATE_OOM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Device-loss recovery. The page's state, for the lost callback (which cannot hold an `Rc`:
    // wgpu wants it `Send`), the recovery in flight, and how many recoveries worked.
    static APP: RefCell<Option<std::rc::Weak<RefCell<App>>>> = const { RefCell::new(None) };
    static RECOVERY: std::cell::Cell<Recovery> = const { std::cell::Cell::new(Recovery::Idle) };
    static RECOVERIES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    // A monotonic count of recovery attempts: every loss that starts one takes the next number,
    // and its timers and the verification of its device act only while it is the current one.
    static ATTEMPTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    // Devices are numbered as they are made. Only the device the page has adopted
    // (`CURRENT_DEVICE`) can mark a loss: the callback of a device from a timed-out attempt, or
    // one that was replaced, does nothing.
    static NEXT_DEVICE: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
    static CURRENT_DEVICE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    // When the last recovery finished (the browser's clock), 0 before one: a second loss within
    // ten seconds of it is final.
    static RECOVERED_AT_MS: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    // The one draw a recovering page allows itself: the verification of the replacement device.
    static ALLOW_DRAW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // The numbers of the devices reported lost, the page's current one or not (the last 32). A
    // replacement lost before the page adopts it is found here.
    static LOST_GENERATIONS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    // Set when a recovery gave up while the tab was hidden; the next time the tab becomes visible
    // allows one more attempt, once.
    static RETRY_ON_VISIBLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Set once that one retry has been used, so the page never gets a second.
    static HIDDEN_RETRY_USED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // When `start` ran, how long the browser took to give the adapter and the device with the
    // scene's pipelines built, and when the first frame was drawn (both in milliseconds, 0 until
    // known), published as `window.__rimedelve.gpuInitMs` and `firstFrameMs`.
    static STARTED_MS: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    static GPU_INIT_MS: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    static FIRST_FRAME_MS: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// The browser's clock in milliseconds: `performance.now()`, the wall clock if it has none.
fn now_ms() -> f64 {
    let performance = web_sys::window()
        .map(|w| get(&w, "performance"))
        .unwrap_or(JsValue::UNDEFINED);
    if let Ok(now) = get(&performance, "now").dyn_into::<js_sys::Function>()
        && let Ok(value) = now.call0(&performance)
        && let Some(ms) = value.as_f64()
    {
        return ms;
    }
    js_sys::Date::now()
}

/// Where the page's recovery from a lost device stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    /// No loss, or one that was recovered.
    Idle,
    /// Attempt number `.0` is asking for a new device; every timer and every verification of it
    /// checks that it is still this one.
    Running(u32),
    /// Attempt `.0` was given up on: the page said unavailable, and a late success is dropped.
    Abandoned(u32),
}

/// `app.gpu_status` while a lost device is being replaced, and after the recovery was given up on.
/// Neither is `ok`: the report says `recovering` or unavailable and is not settled, and nothing is
/// drawn except the frame that verifies the replacement.
const STATUS_RECOVERING: &str = "recovering";
const STATUS_LOST: &str = "lost";

/// Whether `status` is one of the two above.
fn status_is_lost(status: &str) -> bool {
    status == STATUS_RECOVERING || status == STATUS_LOST
}

/// What `draw` did, for the report's `settled`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawn {
    /// A frame was presented.
    Frame,
    /// There was nothing to draw to or no room for a cell (no GPU, a zoom that fits no cell):
    /// the text frame is all there is, and it is current.
    NothingToShow,
    /// The frame was skipped on purpose (a hidden tab, a canvas with no area): the last frame
    /// drawn is not current.
    Skipped,
}

/// Whether a draw leaves the page settled: its last action is on screen, or there is no screen.
fn settled_after(result: &Result<Drawn, String>) -> bool {
    matches!(result, Ok(Drawn::Frame | Drawn::NothingToShow))
}

/// Entry point: runs the page's setup without blocking the browser.
pub fn start() {
    STARTED_MS.with(|t| t.set(now_ms()));
    console_error_panic_hook::set_once();
    show_failure_on_panic();
    web_shell::install_trap_listener();
    wasm_bindgen_futures::spawn_local(async {
        if let Err(message) = run().await {
            web_sys::console::error_1(&JsValue::from_str(&message));
            publish_failure(&message);
            // Never a bare canvas: a page that could not start says so.
            web_shell::fail(&format!(
                "{} {}",
                web_reason::start_failed(),
                web_reason::start_detail(&message)
            ));
        }
    });
}

/// After a panic the game is dead, so the page says so instead of freezing on its last frame.
/// The panic hook set above still prints the panic to the console first.
fn show_failure_on_panic() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        web_shell::fail(&web_reason::crashed());
    }));
}

/// Why `init_gpu` stopped: the class a visitor is told and the detail `window.__rimedelve.gpu`
/// carries after `unavailable: `.
struct Failure {
    cause: Cause,
    detail: String,
}

fn failure(cause: Cause, detail: impl Into<String>) -> Failure {
    Failure {
        cause,
        detail: detail.into(),
    }
}

/// `window.isSecureContext`, read through Reflect (true when the browser does not say).
fn secure_context() -> bool {
    web_sys::window()
        .map(|w| get(&w, "isSecureContext"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Whether the adapter report (see `probe_adapter`) says the adapter is a software renderer.
fn adapter_is_software(adapter: &JsValue) -> bool {
    get(adapter, "software").is_truthy()
}

/// Whether the main pointer is a finger (a phone or a tablet): coarse and unable to hover.
fn is_touch_device() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let Ok(match_media) = get(&window, "matchMedia").dyn_into::<js_sys::Function>() else {
        return false;
    };
    match_media
        .call1(
            &window,
            &JsValue::from_str("(pointer: coarse) and (hover: none)"),
        )
        .map(|list| get(&list, "matches").is_truthy())
        .unwrap_or(false)
}

struct Gpu {
    /// The canvas the surface draws to; its pixel size is read before every frame.
    canvas: HtmlCanvasElement,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    /// The GPU scene, when its pipelines built cleanly.
    scene: Option<SceneRenderer>,
    /// `"ok"` or `"unavailable: <reason>"` for the scene, as decided when its pipelines built.
    scene_status: String,
    /// Why the last scene frame fell back to the CPU view (a frame too large for the device,
    /// say); cleared when a scene frame draws again. Kept apart from the GPU status: the
    /// canvas still shows the CPU view and the page stays usable.
    scene_error: Option<String>,
    /// What the last scene render was sized by (grid, cell, canvas): when it changes the scene may
    /// allocate new targets, so that render runs inside an out-of-memory scope.
    scene_alloc_key: Option<SceneAllocKey>,
    /// This device's number; only the adopted device's lost callback counts.
    generation: u32,
}

/// The grid size in cells, the cell size and the canvas size in pixels.
type SceneAllocKey = (u16, u16, CellSize, u32, u32);

struct App {
    /// The canvas, sized by `fit_canvas`.
    canvas: HtmlCanvasElement,
    /// The UI: the HUD and its modals, the pointer, and where the last frame put them.
    ui: UiSession,
    /// The last draw put the GPU scene on the screen (`?scene=1`), which has a few plain text rows
    /// at the bottom instead of the HUD.
    scene_on_screen: bool,
    /// The layout the UI holds is the one on the screen: a docked frame was drawn, or there is
    /// no GPU and the text frame is all there is. False after a frame that was skipped or drawn
    /// as the scene, so a click hits nothing instead of a HUD nobody can see.
    layout_current: bool,
    game: Game,
    /// The cell size, changed by the zoom keys.
    cell: CellSize,
    /// The tier the scene renderer is built for: `?tier=`, else the adapter's pick, and lower once
    /// the governor has dropped it.
    tier: Tier,
    /// Lowers the tier when frames stay over budget; a valid `?tier=` pins it.
    governor: TierGovernor,
    /// What `?tier=` asked: empty when it was absent, the tier's name when it was valid and
    /// `invalid` when it named none (the adapter's pick is then used and a warning logged).
    tier_request: String,
    /// The scene's dressing and camera for this game.
    scene_view: SceneView,
    /// `?scene=1`: draw with the scene instead of the CPU view (when it is available).
    scene_mode: bool,
    gpu: Option<Gpu>,
    /// `"ok"` or `"unavailable: <reason>"`, as decided at setup; after a lost device
    /// [`STATUS_RECOVERING`], then `"ok"` again or [`STATUS_LOST`].
    gpu_status: String,
    /// Why the page cannot draw, as a visitor is told it (`window.__rimedelve.reason`); `None`
    /// while it can.
    reason: Option<Reason>,
    /// The adapter report for `window.__rimedelve.adapter`, or null.
    adapter: JsValue,
}

async fn run() -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let canvas = document
        .get_element_by_id("canvas")
        .ok_or("the page has no #canvas")?
        .dyn_into::<HtmlCanvasElement>()
        .map_err(|_| "#canvas is not a canvas")?;
    fit_canvas(&window, &canvas);
    // The build stamp on the page element, readable without the game's own UI.
    if let Some(root) = document.document_element() {
        let _ = root.set_attribute("data-build", crate::BUILD_STAMP);
    }
    // Open the store and the settings (this only reads, it writes nothing), so a setting written
    // before a reload is there before the first report.
    crate::web_save::init();

    let query = Query::read(&window)?;
    // `?mode=settlement` is its own page (web/settlement_page.rs).
    if query.mode.as_deref() == Some("settlement") {
        let cell = match query.cell {
            Some(value) => parse_cell_size("cell", &value).map_err(|e| e.to_string())?,
            None => DEFAULT_CELL_SIZE,
        };
        return settlement_page::run(window, canvas, query.script, query.live, cell).await;
    }
    let script = query.script.unwrap_or_default();
    let name = query.level.unwrap_or_else(|| DEFAULT_LEVEL.to_string());
    // `?level=ruin` is the authored ruin, several embedded files, not one text.
    let level =
        crate::embedded_parsed(&name).ok_or_else(|| format!("unknown level {name:?}"))??;
    let game = play_script(level, &script).map_err(|e| e.to_string())?;
    let cell = match query.cell {
        Some(value) => parse_cell_size("cell", &value).map_err(|e| e.to_string())?,
        None => DEFAULT_CELL_SIZE,
    };

    // Ask the browser what it offers before wgpu takes the adapter, so the report says
    // which kind of adapter the frame was (or was not) drawn on.
    let answered = arm_gpu_watchdog(&window);
    let adapter = probe_adapter().await;
    // The governor picks the tier the scene renderer is built for and may lower it later; a valid
    // `?tier=` pins it. On a software adapter the scene renderer is skipped, so `?scene=1` keeps
    // the CPU view there instead of depending on the build failing.
    let (governor, tier_request) = page_governor(&adapter, query.tier.as_deref());
    let tier = governor.tier();
    let init_began = now_ms();
    let initialised = init_gpu(&canvas, tier, !adapter_is_software(&adapter), true).await;
    GPU_INIT_MS.with(|t| t.set((now_ms() - init_began).max(0.0)));
    answered.set(true);
    let (gpu, gpu_status, reason) = match initialised {
        Ok(gpu) => (Some(gpu), "ok".to_string(), None),
        Err(Failure { cause, detail }) => {
            // a device made on the way to this failure is dropped with it: that is no loss
            disown_device();
            (
                None,
                format!("unavailable: {detail}"),
                Some(web_reason::classify(
                    cause,
                    secure_context(),
                    adapter_is_software(&adapter),
                )),
            )
        }
    };
    let app = Rc::new(RefCell::new(App {
        canvas: canvas.clone(),
        ui: UiSession::new(),
        scene_on_screen: false,
        layout_current: true,
        scene_view: SceneView::new(&game),
        scene_mode: query.scene.as_deref() == Some("1"),
        game,
        cell,
        tier,
        governor,
        tier_request,
        gpu,
        gpu_status,
        reason,
        adapter,
    }));
    // Load the player's key bindings and text size before the first frame.
    if let Some(settings) = crate::web_save::with(|save| save.session.settings().clone()) {
        let mut app = app.borrow_mut();
        app.ui.load_settings(&settings);
    }
    verify_first_frame(&app).await;
    // The lost callback finds the page through this, so a loss from here on can start a recovery.
    // The handle is weak: the page's event listeners keep the page alive. It is set after the first
    // frame is verified: a device lost before then is a failed first frame, whatever kind of loss
    // it was.
    APP.with(|slot| *slot.borrow_mut() = Some(Rc::downgrade(&app)));
    if let Some(reason) = app.borrow().reason {
        web_shell::show_unavailable(reason);
    }
    // The first frame is tried and the page says what it is: the loading line goes away.
    web_shell::ready();
    if is_touch_device() {
        web_shell::show_touch_notice();
    }
    install_focus(&document, &canvas);
    install_keyboard(&document, app.clone())?;
    install_lifecycle(app.clone())?;
    // A window that changed while the page was starting was heard by nothing: fit the canvas
    // once now that something is listening, and draw it again if that moved it.
    let refitted = fit_canvas(&window, &canvas);
    if refitted {
        let mut app = app.borrow_mut();
        app.ui.invalidate();
        set_settled(settled_after(&draw(&mut app)));
    } else {
        // The script was played and the first frame drawn (or the page fell back to the text frame)
        // before this publish, so the first report is settled.
        set_settled(true);
    }
    publish(&mut app.borrow_mut())
        .map_err(|e| format!("cannot publish window.__rimedelve: {e:?}"))?;
    // The pointer is heard only once the page has published its first report: an event can
    // never publish a frame before `ready`.
    install_pointer(&canvas, app);
    Ok(())
}

/// What `fit_canvas` last fitted the canvas to.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fit {
    /// The window's inner size in CSS pixels and the display's whole-number pixel ratio.
    asked: ((u32, u32), u32),
    /// The ratio the canvas is drawn at: the one asked, lowered where the drawing would pass
    /// the surface bound.
    factor: u32,
}

thread_local! {
    static FIT: std::cell::Cell<Fit> = const { std::cell::Cell::new(Fit { asked: ((0, 0), 1), factor: 1 }) };
}

/// The window's inner size in CSS pixels (0 where the browser says nothing).
fn window_inner(window: &web_sys::Window) -> (u32, u32) {
    let side = |value: Result<JsValue, JsValue>| {
        value
            .ok()
            .and_then(|v| v.as_f64())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map_or(0, |v| v.min(f64::from(u32::MAX)) as u32)
    };
    (side(window.inner_width()), side(window.inner_height()))
}

/// The whole-number pixel ratio the canvas is drawn at (the display's, or less where the drawing
/// would be larger than a surface may be).
fn fit_factor() -> u32 {
    FIT.with(|fit| fit.get().factor)
}

/// Sizes the canvas to the window: its CSS size is `rimedelve_ui::grid::page_canvas` of the
/// window's inner size, its drawing size that times the pixel ratio. Returns whether the window or
/// the ratio changed since the last fit, so a synthetic resize that changes neither leaves the
/// canvas as it is.
fn fit_canvas(window: &web_sys::Window, canvas: &HtmlCanvasElement) -> bool {
    let inner = window_inner(window);
    let asked = (inner, pixel_scale(window.device_pixel_ratio()));
    if FIT.with(|fit| fit.get().asked) == asked {
        return false;
    }
    // The drawing is never larger than a surface may be: past that the ratio is lowered.
    let (css, factor) = page_canvas_drawing(Some(inner), asked.1);
    FIT.with(|fit| fit.set(Fit { asked, factor }));
    canvas.set_width(css.0.saturating_mul(factor));
    canvas.set_height(css.1.saturating_mul(factor));
    let style = get(canvas, "style");
    for (key, value) in [("width", css.0), ("height", css.1)] {
        let _ = js_sys::Reflect::set(
            &style,
            &JsValue::from_str(key),
            &JsValue::from_str(&format!("{value}px")),
        );
    }
    true
}

/// Applies a command to the game the way its key would and lets the UI note
/// what it said (the scroll-back).
fn apply_command(app: &mut App, cmd: Command) {
    let events = app.game.apply(cmd);
    app.scene_view.note_command(&app.game, &events);
    app.ui.note_command(&app.game, cmd, &events);
}

/// Does what the UI's intents ask: a command runs as its key would run it. The page has no window
/// to close, so a quit does nothing.
fn run_effects(app: &mut App, list: &[Effect]) {
    for effect in list {
        match effect {
            Effect::Command(cmd) => apply_command(app, *cmd),
            Effect::Quit => {}
            // A row of the settings panel or the key panel.
            Effect::Settings(intent) => {
                let done = crate::web_save::with(|save| {
                    app.ui
                        .apply_settings(*intent, &mut save.session, &mut save.store)
                });
                if let Some(done) = done {
                    settings_applied(&done);
                }
            }
        }
    }
}

/// Reports a refused change. A failed write shows the settings banner.
fn settings_applied(done: &Applied) {
    if let Some(why) = done.error.as_ref() {
        web_sys::console::warn_1(&JsValue::from_str(&format!("settings: {why}")));
    }
}

/// The canvas's cursor follows the UI's hint: a hand over an enabled button.
fn set_cursor(app: &App) {
    let style = get(&app.canvas, "style");
    let _ = js_sys::Reflect::set(
        &style,
        &JsValue::from_str("cursor"),
        &JsValue::from_str(css_cursor(app.ui.cursor())),
    );
}

/// Wires the canvas's pointer to the UI.
fn install_pointer(canvas: &HtmlCanvasElement, app: Rc<RefCell<App>>) {
    let handler: web_pointer::Handler = Rc::new(move |events| {
        let mut app = app.borrow_mut();
        let (mut redraw_wanted, mut stepped) = (false, false);
        for event in events {
            let out = app.ui.pointer_event(*event);
            redraw_wanted |= out.redraw;
            let list = effects(&out.intents);
            stepped |= !list.is_empty();
            run_effects(&mut app, &list);
        }
        // A move that changes nothing draws nothing and publishes nothing; the game never steps
        // for the pointer except through a panel's own intent.
        if redraw_wanted || stepped {
            set_settled(settled_after(&draw(&mut app)));
            if let Err(e) = publish(&mut app) {
                web_sys::console::error_1(&e);
            }
        }
        // The cursor is the one the frame just drawn found, not the one before it.
        set_cursor(&app);
        app.ui.blocks_game()
    });
    web_pointer::install(canvas, handler);
}

/// Starts the wait for the browser's answer to the requests for an adapter and a device. If it has
/// not come after [`web_reason::GPU_ANSWER_LIMIT_MS`] the page says so; the returned flag is set
/// when the answer (or a refusal) arrives. A late answer still starts the game, and
/// `web_shell::ready` then takes the notice down.
fn arm_gpu_watchdog(window: &web_sys::Window) -> Rc<std::cell::Cell<bool>> {
    let answered = Rc::new(std::cell::Cell::new(false));
    let flag = answered.clone();
    let on_timeout = Closure::once_into_js(move || {
        if !flag.get() {
            web_shell::fail_for_now(&web_reason::gpu_timeout());
        }
    });
    let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
        on_timeout.unchecked_ref(),
        web_reason::GPU_ANSWER_LIMIT_MS,
    );
    answered
}

/// The page's query parameters, as given: none is checked here.
struct Query {
    script: Option<String>,
    level: Option<String>,
    cell: Option<String>,
    scene: Option<String>,
    /// `?tier=full|reduced|low`: the player's choice over the adapter's pick.
    tier: Option<String>,
    /// `?mode=settlement`: the settlement page.
    mode: Option<String>,
    /// `?live=1`: the settlement page ticks after its script too.
    live: Option<String>,
}

impl Query {
    fn read(window: &web_sys::Window) -> Result<Query, String> {
        let search = window
            .location()
            .search()
            .map_err(|_| "cannot read the query string")?;
        let params = web_sys::UrlSearchParams::new_with_str(&search)
            .map_err(|_| "cannot parse the query string")?;
        Ok(Query {
            script: params.get("script"),
            level: params.get("level"),
            cell: params.get("cell"),
            scene: params.get("scene"),
            tier: params.get("tier"),
            mode: params.get("mode"),
            live: params.get("live"),
        })
    }
}

/// The tier governor of the page and what `?tier=` asked. A valid `?tier=` is the player's choice
/// and pins the tier; an invalid one keeps the page running on the adapter's pick, says so in the
/// console and is reported as `invalid` in `window.__rimedelve.tier_request` (the command line
/// refuses such a value; a page cannot refuse to start). Otherwise the adapter's own description
/// picks. A browser gives a vendor and an architecture, no PCI id and no kind, so the facts are
/// those strings, the vendor known by name (`apple`, `nvidia`) and the kind unknown unless the
/// browser says the adapter is a software one.
fn page_governor(adapter: &JsValue, asked: Option<&str>) -> (TierGovernor, String) {
    let choice = asked.and_then(Tier::by_name);
    let request = match (asked, choice) {
        (None, _) => String::new(),
        (Some(_), Some(tier)) => tier.name.to_string(),
        (Some(wrong), None) => {
            web_sys::console::warn_1(&JsValue::from_str(&format!(
                "?tier={wrong} is not full, reduced or low: the adapter's pick is used"
            )));
            "invalid".to_string()
        }
    };
    let name = format!(
        "{} {} {} {}",
        text(adapter, "vendor"),
        text(adapter, "architecture"),
        text(adapter, "device"),
        text(adapter, "description")
    );
    let vendor = match text(adapter, "vendor").to_ascii_lowercase().as_str() {
        "apple" => VENDOR_APPLE,
        "nvidia" => VENDOR_NVIDIA,
        _ => 0,
    };
    let kind = if get(adapter, "software").is_truthy() {
        AdapterKind::Software
    } else {
        AdapterKind::Unknown
    };
    let facts = AdapterFacts {
        kind,
        vendor,
        name: name.trim(),
    };
    (TierGovernor::new(&facts, choice), request)
}

fn get(object: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(object, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn text(object: &JsValue, key: &str) -> String {
    get(object, key).as_string().unwrap_or_default()
}

/// Collapses runs of whitespace and cuts long browser messages short.
fn tidy(message: &str) -> String {
    let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line.chars().take(300).collect()
}

/// Asks the browser for an adapter and describes it as
/// `{ vendor, architecture, device, description, isFallback, software }`.
/// Returns null when there is no `navigator.gpu` or no adapter.
async fn probe_adapter() -> JsValue {
    let Some(window) = web_sys::window() else {
        return JsValue::NULL;
    };
    let gpu = get(&window.navigator(), "gpu");
    let Ok(request) = get(&gpu, "requestAdapter").dyn_into::<js_sys::Function>() else {
        return JsValue::NULL;
    };
    let Some(promise) = request
        .call0(&gpu)
        .ok()
        .and_then(|p| p.dyn_into::<js_sys::Promise>().ok())
    else {
        return JsValue::NULL;
    };
    let Ok(adapter) = JsFuture::from(promise).await else {
        return JsValue::NULL;
    };
    if adapter.is_null() || adapter.is_undefined() {
        return JsValue::NULL;
    }
    let info = get(&adapter, "info");
    let (vendor, architecture) = (text(&info, "vendor"), text(&info, "architecture"));
    let (device, description) = (text(&info, "device"), text(&info, "description"));
    // `isFallbackAdapter` lives on the info object in current browsers and on the
    // adapter itself in older ones.
    let is_fallback = get(&info, "isFallbackAdapter").is_truthy()
        || get(&adapter, "isFallbackAdapter").is_truthy();
    let software = is_software_adapter(is_fallback, &vendor, &architecture, &description);

    let report = js_sys::Object::new();
    let _ = set(&report, "vendor", &JsValue::from_str(&vendor));
    let _ = set(&report, "architecture", &JsValue::from_str(&architecture));
    let _ = set(&report, "device", &JsValue::from_str(&device));
    let _ = set(&report, "description", &JsValue::from_str(&description));
    let _ = set(&report, "isFallback", &JsValue::from_bool(is_fallback));
    let _ = set(&report, "software", &JsValue::from_bool(software));
    report.into()
}

/// Asks for an adapter and a device on `canvas` and builds what draws with them. `build_scene` is
/// false where the scene is not to be built (a software adapter). `adopt` makes this device the
/// page's at once (the first device: its lost callback counts from the moment it exists, so a loss
/// during the first frame is seen); a replacement device is adopted by the recovery when it
/// installs it, and until then its callback does nothing.
async fn init_gpu(
    canvas: &HtmlCanvasElement,
    tier: Tier,
    build_scene: bool,
    adopt: bool,
) -> Result<Gpu, Failure> {
    let generation = NEXT_DEVICE.with(|n| {
        let this = n.get();
        n.set(this.saturating_add(1));
        this
    });
    if adopt {
        CURRENT_DEVICE.with(|c| c.set(generation));
    }
    let navigator = web_sys::window()
        .ok_or_else(|| failure(Cause::NoNavigatorGpu, "no window"))?
        .navigator();
    let gpu_object = js_sys::Reflect::get(&navigator, &JsValue::from_str("gpu"))
        .map_err(|_| failure(Cause::NoNavigatorGpu, "cannot read navigator.gpu"))?;
    if gpu_object.is_undefined() || gpu_object.is_null() {
        return Err(failure(
            Cause::NoNavigatorGpu,
            "navigator.gpu is undefined, this browser has no WebGPU",
        ));
    }

    let instance = wgpu::Instance::default();
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
        .map_err(|e| {
            failure(
                Cause::CanvasSetup,
                format!("cannot create the surface: {e}"),
            )
        })?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..wgpu::RequestAdapterOptions::default()
        })
        .await
        .map_err(|e| failure(Cause::NoAdapter, format!("no WebGPU adapter: {e}")))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .map_err(|e| {
            failure(
                Cause::NoAdapter,
                format!("cannot create a WebGPU device: {e}"),
            )
        })?;
    // The one place the uncaptured-error handler is set; it counts the errors and logs them.
    crate::web_gpu_errors::install_error_counter(&device);
    // A lost device is an environment problem, not a page bug: warn and report it.
    device.set_device_lost_callback(move |reason, message| {
        let why = match reason {
            wgpu::DeviceLostReason::Destroyed => LossReason::Destroyed,
            _ => LossReason::Unknown,
        };
        on_device_lost(generation, &format!("{reason:?}: {}", tidy(&message)), why);
    });

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| !f.is_srgb())
        .ok_or_else(|| failure(Cause::CanvasSetup, "the canvas offers no non-sRGB format"))?;
    let alpha_mode = caps
        .alpha_modes
        .first()
        .copied()
        .unwrap_or(wgpu::CompositeAlphaMode::Auto);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        view_formats: vec![],
        alpha_mode,
        width: canvas.width(),
        height: canvas.height(),
        desired_maximum_frame_latency: 2,
        present_mode: wgpu::PresentMode::AutoVsync,
    };
    surface.configure(&device, &config);
    // What this out-of-memory scope covers, exactly: the glyph renderer's atlas and buffers
    // (`Renderer::new`) and the scene's pipelines (`SceneRenderer::new`). In WebGPU a texture that
    // cannot be allocated is not an error at the call: the error arrives in the scope. It does NOT
    // cover the scene's render targets, atlas and tile texture: those are made by the first scene
    // render, which `verify_frame` wraps in its own out-of-memory scope, and by any later render
    // that needs new ones, which `draw_frame` wraps (`scene_alloc_key`).
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let renderer = Renderer::new(&device, &queue, format);
    // The scene's pipelines are built here, inside a validation scope, so a browser that rejects
    // one reports "unavailable" and keeps the CPU view instead of a console error. (`build_scene`
    // is false on a software adapter, which keeps the CPU view.)
    let scope = build_scene.then(|| device.push_error_scope(wgpu::ErrorFilter::Validation));
    let built = build_scene.then(|| SceneRenderer::new(&device, &queue, tier, format));
    let captured = match scope {
        Some(scope) => scope.pop().await,
        None => None,
    };
    if let Some(error) = memory.pop().await
        && let Some(cause) = web_reason::cause_of_scope_error(&error)
    {
        return Err(failure(cause, "out of memory"));
    }
    let (scene, scene_status) = match (built, captured) {
        (None, _) => (
            None,
            "unavailable: the scene is not drawn on this adapter, the CPU view is".to_string(),
        ),
        (Some(Ok(scene)), None) => (Some(scene), "ok".to_string()),
        (Some(Ok(_)), Some(error)) => (
            None,
            format!(
                "unavailable: validation error: {}",
                tidy(&error.to_string())
            ),
        ),
        (Some(Err(error)), _) => (None, format!("unavailable: {error}")),
    };
    Ok(Gpu {
        canvas: canvas.clone(),
        surface,
        config,
        device,
        queue,
        renderer,
        scene,
        scene_status,
        scene_error: None,
        scene_alloc_key: None,
        generation,
    })
}

/// The page lets go of its device on purpose (a first frame that failed, a recovery that was
/// given up, a replacement that did not draw): the lost callback that dropping it raises
/// (`Unknown`: the instance is gone) is not a loss, and must not start a recovery. No device has
/// the number the page keeps for the current one from here, until one is adopted.
pub(crate) fn disown_device() {
    CURRENT_DEVICE.with(|current| current.set(u32::MAX));
}

/// What drawing a frame inside the error scopes proved (the first frame and a recovery's
/// replacement device are verified the same way).
enum Verified {
    /// No scope caught an error and the device outlived the draw.
    Yes,
    /// It failed, and why; `out_of_memory` when the memory scope caught it.
    No { reason: String, out_of_memory: bool },
    /// No frame was drawn (a hidden tab, a canvas with no area, no room for a cell): nothing is
    /// proved either way. Only a verification that needs a real frame (`require_frame`) gives this.
    Skipped,
}

/// Draws the first frame inside a validation error scope and downgrades the GPU status
/// when it did not work. Creating an adapter, a device and a canvas configuration can all
/// succeed on a software adapter that then cannot hand out a usable canvas texture, so
/// `ok` is only claimed after a draw was tried.
async fn verify_first_frame(app: &Rc<RefCell<App>>) {
    if let Verified::No {
        reason,
        out_of_memory,
    } = verify_frame(app, false).await
    {
        let mut app = app.borrow_mut();
        // Drop the unusable GPU state so nothing keeps drawing into it. Dropping the device is
        // the page's doing, not a loss.
        disown_device();
        app.gpu = None;
        app.gpu_status = format!("unavailable: first frame failed: {reason}");
        app.reason = Some(web_reason::classify(
            if out_of_memory {
                Cause::OutOfMemory
            } else {
                Cause::FirstFrameFailed {
                    device_lost: device_lost_detail().is_some(),
                }
            },
            secure_context(),
            adapter_is_software(&app.adapter),
        ));
        web_sys::console::warn_1(&JsValue::from_str(&app.gpu_status));
    }
}

/// Draws one frame inside an out-of-memory and a validation scope and says what that proved.
/// `require_frame` is true for a recovery, where a draw that was skipped proves nothing and gives
/// `Skipped`; for the first frame a skipped draw passes. Counts the frame only when it passed.
async fn verify_frame(app: &Rc<RefCell<App>>, require_frame: bool) -> Verified {
    // Two scopes round the first frame: out-of-memory outside (the scene's targets, atlas and
    // tile texture are made by the first scene render), validation inside. Both are popped, inner
    // first, before either is awaited, so the stack stays in order. A captured out-of-memory
    // error takes precedence over a validation error: the validation error is what a texture
    // that was never allocated looks like downstream.
    let scopes = app.borrow().gpu.as_ref().map(|gpu| {
        (
            gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory),
            gpu.device.push_error_scope(wgpu::ErrorFilter::Validation),
        )
    });
    let frames_before = FRAMES.with(std::cell::Cell::get);
    ALLOW_DRAW.with(|allow| allow.set(true));
    let drawn = draw(&mut app.borrow_mut());
    ALLOW_DRAW.with(|allow| allow.set(false));
    // The draw may have counted a frame that the scopes then reject: it is taken back below.
    let was_counted = FRAMES.with(std::cell::Cell::get) > frames_before;
    let (captured, out_of_memory) = match scopes {
        Some((memory, validation)) => {
            let validation = validation.pop();
            let memory = memory.pop();
            let captured = validation.await;
            let out_of_memory = memory
                .await
                .and_then(|error| web_reason::cause_of_scope_error(&error))
                == Some(Cause::OutOfMemory);
            (captured, out_of_memory)
        }
        None => (None, false),
    };
    if require_frame && matches!(drawn, Ok(Drawn::Skipped | Drawn::NothingToShow)) && !out_of_memory
    {
        // nothing was drawn, so nothing was proved; a scope that caught an error still counts
        if captured.is_none() {
            return Verified::Skipped;
        }
    }
    let failure = match (drawn, captured) {
        _ if out_of_memory => Some("out of memory".to_string()),
        (Err(reason), _) => Some(reason),
        (Ok(_), Some(error)) => Some(format!(
            "wgpu validation error: {}",
            tidy(&error.to_string())
        )),
        // A device destroyed before or during the first frame raises no validation error, so
        // the empty scope proves nothing: a frame is only real if the device outlived it.
        // Nothing awaits between here and the first publish, so the loss callback cannot run
        // in between: this is the last point where an early loss can be told from a later one.
        (Ok(_), None) => device_lost_detail()
            .map(|detail| format!("device lost: {detail}"))
            // Or this device's own number was reported lost, adopted or not.
            .or_else(|| {
                app.borrow()
                    .gpu
                    .as_ref()
                    .is_some_and(|gpu| generation_lost(gpu.generation))
                    .then(|| "device lost".to_string())
            }),
    };
    if let Some(reason) = failure {
        if was_counted {
            uncount_frame(); // the downgraded frame does not count
        }
        return Verified::No {
            reason,
            out_of_memory,
        };
    }
    if was_counted && FIRST_FRAME_MS.with(std::cell::Cell::get) == 0.0 {
        // The first playable frame, from `start` to a frame that drew and passed the validation
        // scope: the browser's own adapter and device requests, the pipelines and the first draw.
        // A recovered page keeps the first one.
        FIRST_FRAME_MS.with(|t| t.set((now_ms() - STARTED_MS.with(std::cell::Cell::get)).max(0.0)));
    }
    Verified::Yes
}

/// Draws the current frame, if there is a GPU to draw with. Having no GPU is not an error. The UI
/// keeps the layout of the frame on the screen only when that frame is a docked one (or there is
/// no GPU, and the text frame is all there is): a skipped frame or the scene's own picture has no
/// HUD, so a click hits nothing (as in the window).
fn draw(app: &mut App) -> Result<Drawn, String> {
    app.scene_on_screen = false;
    let drawn = draw_frame(app);
    app.layout_current = match &drawn {
        Ok(Drawn::Frame) => !app.scene_on_screen,
        Ok(Drawn::NothingToShow) => app.gpu.is_none(),
        _ => false,
    };
    if !app.layout_current {
        app.ui.forget_layout();
    }
    // Escape opens the menu only where the docked UI is on the screen.
    app.ui.set_docked(app.layout_current);
    drawn
}

fn draw_frame(app: &mut App) -> Result<Drawn, String> {
    let App {
        game,
        cell,
        gpu,
        scene_view,
        scene_mode,
        ui,
        scene_on_screen,
        gpu_status,
        ..
    } = app;
    let Some(gpu) = gpu.as_mut() else {
        return Ok(Drawn::NothingToShow);
    };
    // A page recovering from a lost device draws nothing but the frame that verifies the
    // replacement: a key press in between must not put a frame on a device that has not been
    // proved, nor count it.
    if status_is_lost(gpu_status) && !ALLOW_DRAW.with(std::cell::Cell::get) {
        return Ok(Drawn::Skipped);
    }
    // A tab in the background draws nothing; the first frame is always tried, so a page opened in
    // the background still says whether it can draw. The sim has no clock, so a tab that comes
    // back is redrawn once and nothing is caught up.
    if web_lifecycle::is_hidden() && FRAMES.with(std::cell::Cell::get) > 0 {
        web_lifecycle::note_skipped_hidden();
        return Ok(Drawn::Skipped);
    }
    // A canvas with no area is never drawn to; one whose pixel size changed gets its surface
    // configured again first.
    if !fit_surface(gpu) {
        return Ok(Drawn::Skipped);
    }
    // A lost device draws nothing: say so, and do not count a frame that was never drawn.
    if let Some(detail) = device_lost_detail() {
        return Err(format!("device lost: {detail}"));
    }
    if LATE_OOM.with(std::cell::Cell::get) {
        return Err("out of memory".to_string());
    }
    // The cell sizes the player picks are in CSS pixels: a canvas drawn at ratio 2 draws every
    // cell twice as many pixels wide and high and shows the same grid.
    let factor = fit_factor();
    let cell_px = physical_cell(*cell, factor);
    let window = (gpu.config.width, gpu.config.height);
    // A zoom that leaves no room for one cell skips the frame; so does a window too large for its
    // cell size. The game is unharmed.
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
    // `?scene=1` asks for the scene; if it cannot draw this frame (too large for the device, say)
    // the CPU view is drawn on the same frame, the reason is kept for `window.__rimedelve.scene`,
    // and it is logged once per distinct reason, not once a frame.
    let mut drew_scene = false;
    if *scene_mode
        && let (Some(scene), Some(camera)) = (
            gpu.scene.as_mut(),
            scene_view.camera_for(game, cell_px, cols, rows),
        )
    {
        // The scene makes its render targets, atlas and tile texture on a render whose sizes
        // changed. The first scene render is inside `verify_frame`'s scopes; a later one whose key
        // changed gets an out-of-memory scope of its own, popped at once and read when the browser
        // answers (`on_late_out_of_memory`).
        let key: SceneAllocKey = (cols, rows, cell_px, gpu.config.width, gpu.config.height);
        let first = FRAMES.with(std::cell::Cell::get) == 0;
        let allocating = gpu.scene_alloc_key != Some(key);
        gpu.scene_alloc_key = Some(key);
        let memory = (allocating && !first)
            .then(|| gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory));
        // After an input the scene is drawn again until its picture settles; a redraw with nothing
        // changed is one frame.
        let began = now_ms();
        let rendered =
            scene_view.render_settled(scene, &gpu.device, &gpu.queue, game, &camera, &view);
        if let Ok(drawn) = &rendered
            && !first
            && !ALLOW_DRAW.with(std::cell::Cell::get)
        {
            // The burst is timed to the GPU's completion and fed to the tier governor, which holds
            // a pinned `?tier=` and drops a tier after two seconds of frames over budget
            // (`feed_burst`). The first frame, which builds the targets, is not fed.
            let (generation, frames) = (gpu.generation, drawn.frames);
            gpu.queue
                .on_submitted_work_done(move || feed_burst(generation, frames, began));
        }
        if let Some(memory) = memory {
            let caught = memory.pop();
            wasm_bindgen_futures::spawn_local(async move {
                if caught
                    .await
                    .and_then(|error| web_reason::cause_of_scope_error(&error))
                    == Some(Cause::OutOfMemory)
                {
                    on_late_out_of_memory();
                }
            });
        }
        match rendered {
            Ok(_) => {
                gpu.scene_error = None;
                drew_scene = true;
                *scene_on_screen = true;
            }
            Err(error) => {
                let reason = error.to_string();
                if gpu.scene_error.as_deref() != Some(reason.as_str()) {
                    web_sys::console::warn_1(&JsValue::from_str(&format!(
                        "the scene cannot draw this frame, drawing the CPU view: {reason}"
                    )));
                }
                gpu.scene_error = Some(reason);
            }
        }
    }
    if !drew_scene {
        // The docked frame: the world at the top-left, then the UI layer (the HUD and any open
        // modal) over the rest, as the window draws it. The hover under a still pointer is worked
        // out before the frame is presented, so one request for a frame is one frame.
        let docked = ui.frame_settled(game, window, factor, cell_px);
        gpu.renderer.clear(&gpu.device, &gpu.queue, &view);
        gpu.renderer.draw_at(
            &gpu.device,
            &gpu.queue,
            &docked.world,
            cell_px,
            (0, 0),
            &view,
            window,
        );
        gpu.renderer.draw_ui(
            &gpu.device,
            &gpu.queue,
            &ui.host().layer(&docked),
            &view,
            window,
        );
    }
    gpu.queue.present(frame);
    count_frame(); // __rimedelve.frame
    Ok(Drawn::Frame)
}

/// Makes the surface match the canvas: false when the canvas has no area (nothing is drawn), true
/// after configuring the surface again if the canvas's pixel size changed since the last frame.
fn fit_surface(gpu: &mut Gpu) -> bool {
    let (width, height) = (gpu.canvas.width(), gpu.canvas.height());
    if width == 0 || height == 0 {
        web_lifecycle::note_skipped_zero();
        return false;
    }
    if (width, height) != (gpu.config.width, gpu.config.height) {
        gpu.config.width = width;
        gpu.config.height = height;
        gpu.surface.configure(&gpu.device, &gpu.config);
    }
    true
}

/// Draws the current state again and publishes it: what a resize, a change of the pixel ratio
/// and a tab coming back to the foreground ask for (`web_lifecycle`).
fn install_lifecycle(app: Rc<RefCell<App>>) -> Result<(), String> {
    web_lifecycle::install(Rc::new(move |why| {
        // Before the page is borrowed: a retry starts a recovery, which borrows it.
        if why == web_lifecycle::Why::Visible {
            retry_after_hidden_give_up();
        }
        let mut app = app.borrow_mut();
        // A window or a ratio that changed gets a canvas of its size, and the UI forgets where
        // it was (the pointer is looked up in the next frame's layout, not a stale one). Every
        // reason but the tab going away fits it: several requests before one animation frame are
        // one redraw that carries only the first reason, and a resize that came with a tab's return
        // must not be lost. The fit does nothing when the window and the ratio are as they were.
        if why != web_lifecycle::Why::Hidden
            && let Some(window) = web_sys::window()
            && fit_canvas(&window, &app.canvas)
        {
            app.ui.invalidate();
        }
        // A tab that went to the background draws nothing, but the report says that it went. It has
        // no pointer either: nothing held or pending carries across.
        if why == web_lifecycle::Why::Hidden {
            app.ui.lose_focus();
        } else {
            set_settled(settled_after(&draw(&mut app)));
        }
        set_cursor(&app);
        if let Err(e) = publish(&mut app) {
            web_sys::console::error_1(&e);
        }
    }))
}

/// The tag and editability of every element on an event's composed path, innermost first. The
/// path reaches inside shadow trees, which the event's target (the shadow host) does not.
fn path_elements(event: &web_sys::Event) -> Vec<(String, bool)> {
    event
        .composed_path()
        .iter()
        .filter_map(|node| node.dyn_into::<web_sys::Element>().ok())
        .map(|element| {
            let editable = element
                .dyn_ref::<HtmlElement>()
                .is_some_and(HtmlElement::is_content_editable);
            (element.tag_name(), editable)
        })
        .collect()
}

/// The tag name of the element that has the keyboard focus (empty when none has).
fn focused_tag(document: &web_sys::Document) -> String {
    document
        .active_element()
        .map(|element| element.tag_name())
        .unwrap_or_default()
}

/// The canvas is where the keys go: it is focused when the page starts and after any click that
/// is not on a button, a link or a field. Without this a click on the page would leave the
/// focus on whatever took it last, and the game would stop hearing keys.
fn install_focus(document: &web_sys::Document, canvas: &HtmlCanvasElement) {
    let _ = canvas.focus();
    let canvas = canvas.clone();
    let handler = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        let path = path_elements(&event);
        if !path
            .iter()
            .any(|(tag, editable)| web_keys::element_takes_keys(tag, *editable))
        {
            let _ = canvas.focus();
        }
    });
    let _ = document.add_event_listener_with_callback("click", handler.as_ref().unchecked_ref());
    handler.forget();
}

fn install_keyboard(document: &web_sys::Document, app: Rc<RefCell<App>>) -> Result<(), String> {
    let release_app = app.clone();
    let blur_app = app.clone();
    let focus_document = document.clone();
    let handler = Closure::<dyn FnMut(KeyboardEvent)>::new(move |event: KeyboardEvent| {
        // The game takes keys only when the canvas or nothing has the focus. Browser shortcuts
        // such as Cmd+T, and the keys of a focused button, link, field or shadow-tree control,
        // are left alone.
        let path = path_elements(&event);
        if web_keys::leaves_to_browser(
            event.ctrl_key(),
            event.meta_key(),
            event.alt_key(),
            &focused_tag(&focus_document),
            path.iter().map(|(tag, editable)| (tag.as_str(), *editable)),
        ) {
            return;
        }
        // The key map goes by the physical key (`code`), so a non-QWERTY layout plays the same; the
        // UI's hot keys are what the key prints (`key`), as in the window. One press holds both.
        let input = KeyInput::new(&event.code(), &event.key());
        let mut app = app.borrow_mut();
        // One place decides where a key goes: with a modal open it is the UI's and never a
        // command; otherwise it is the key map's. Whether the browser keeps the key (no
        // `preventDefault`) is a different answer from whether the key did something: a held
        // Space does nothing and must not scroll the page, a letter no hot key wants must not be
        // taken from the browser.
        let (route, prevent) =
            app.ui
                .route_input_for_page(&input, event.repeat(), event.shift_key());
        if prevent {
            event.prevent_default();
        }
        match route {
            KeyRoute::Ignored => return,
            // Escape with no modal open opens the pause menu. Where the docked UI is not on the
            // screen (`?scene=1`) it does nothing.
            KeyRoute::Game(KeyAction::OpenMenu) => {
                if !app.ui.open_menu_if_docked() {
                    return;
                }
            }
            // The key panel waited for this key.
            KeyRoute::Capture(input) => {
                let done = crate::web_save::with(|save| {
                    app.ui
                        .capture_key(&input, &mut save.session, &mut save.store)
                });
                if let Some(done) = done {
                    settings_applied(&done);
                }
            }
            KeyRoute::Ui(intents) => run_effects(&mut app, &effects(&intents)),
            KeyRoute::Game(KeyAction::Zoom(delta)) => app.cell = zoom_step(app.cell, delta),
            KeyRoute::Game(KeyAction::Command(cmd)) => apply_command(&mut app, cmd),
        }
        // A failed redraw after a good first frame is transient (an occluded tab, say). The page is
        // settled only when the redraw neither failed nor was skipped (a hidden tab, a canvas with
        // no area). With no GPU at all it is settled: the text frame is all there is.
        set_settled(settled_after(&draw(&mut app)));
        if let Err(e) = publish(&mut app) {
            web_sys::console::error_1(&e);
        }
        set_cursor(&app);
    });
    document
        .add_event_listener_with_callback("keydown", handler.as_ref().unchecked_ref())
        .map_err(|_| "cannot listen for keys".to_string())?;
    // The listener lives as long as the page.
    handler.forget();
    // A key let go ends the hold the UI was swallowing (the press that closed a modal).
    let released = Closure::<dyn FnMut(KeyboardEvent)>::new(move |event: KeyboardEvent| {
        let input = KeyInput::new(&event.code(), &event.key());
        if let Ok(mut app) = release_app.try_borrow_mut() {
            app.ui.key_released_input(&input);
        }
    });
    document
        .add_event_listener_with_callback("keyup", released.as_ref().unchecked_ref())
        .map_err(|_| "cannot listen for keys".to_string())?;
    released.forget();
    // The window lost the focus: the pointer, a pending press and the key whose repeats were being
    // swallowed are forgotten, as in the window (a key let go elsewhere is never heard here).
    if let Some(window) = web_sys::window() {
        let blurred = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
            if let Ok(mut app) = blur_app.try_borrow_mut() {
                app.ui.lose_focus();
                set_cursor(&app);
                // The hover goes with the pointer: one frame without it, if the tab is shown.
                if !web_lifecycle::is_hidden() {
                    set_settled(settled_after(&draw(&mut app)));
                    if let Err(e) = publish(&mut app) {
                        web_sys::console::error_1(&e);
                    }
                }
            }
        });
        window
            .add_event_listener_with_callback("blur", blurred.as_ref().unchecked_ref())
            .map_err(|_| "cannot listen for focus".to_string())?;
        blurred.forget();
    }
    Ok(())
}

fn set(object: &js_sys::Object, key: &str, value: &JsValue) -> Result<(), JsValue> {
    js_sys::Reflect::set(object, &JsValue::from_str(key), value).map(|_| ())
}

/// What the browser said when it reported the device lost, or `None` while it is not lost.
fn device_lost_detail() -> Option<String> {
    DEVICE_LOST.with(|lost| lost.borrow().clone())
}

/// The status for `window.__rimedelve.gpu`: the setup verdict, unless the device has since been
/// lost.
fn gpu_status(app_status: &str) -> String {
    // A page recovering from a lost device, or that gave the recovery up, is not `ok`. While it
    // recovers it says `recovering` (the message "WebGPU is required" is not shown for it); once
    // it gave up it says `unavailable`.
    if app_status == STATUS_RECOVERING {
        return STATUS_RECOVERING.to_string();
    }
    if status_is_lost(app_status) {
        return format!(
            "unavailable: device lost: {}",
            device_lost_detail().unwrap_or_else(|| "recovering".to_string())
        );
    }
    match device_lost_detail() {
        Some(detail) if app_status == "ok" => format!("unavailable: device lost: {detail}"),
        _ if app_status == "ok" && LATE_OOM.with(std::cell::Cell::get) => {
            "unavailable: out of memory".to_string()
        }
        _ => app_status.to_string(),
    }
}

thread_local! {
    /// Frames drawn and presented so far, published as `window.__rimedelve.frame`.
    static FRAMES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// True when the last requested action has been applied and the last redraw neither failed nor
    /// was skipped, so the last drawn frame (or, with no GPU, the text frame) shows it. Set just
    /// before each `publish`.
    static SETTLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Counts one drawn frame.
fn count_frame() {
    FRAMES.with(|frames| frames.set(frames.get().saturating_add(1)));
}

/// Takes back the last counted frame: it was drawn, but the check after it failed.
fn uncount_frame() {
    FRAMES.with(|frames| frames.set(frames.get().saturating_sub(1)));
}

/// Records whether the next `publish` reports a settled page.
fn set_settled(settled: bool) {
    SETTLED.with(|s| s.set(settled));
}

/// Whether a device was lost while `gpu` was still `ok`: the page had a working GPU and no longer
/// does, so it is not settled until a recovery brings one back. A page that had already fallen back
/// to the text frame (a software adapter that could not draw) has nothing to lose and stays
/// settled.
fn lost_a_working_gpu(app: &App) -> bool {
    status_is_lost(&app.gpu_status)
        || (app.gpu_status == "ok"
            && (DEVICE_LOST.with(|lost| lost.borrow().is_some())
                || LATE_OOM.with(std::cell::Cell::get)))
}

/// Publishes the current state on `window.__rimedelve`.
fn publish(app: &mut App) -> Result<(), JsValue> {
    let report = js_sys::Object::new();
    set(&report, "ready", &JsValue::TRUE)?;
    set(
        &report,
        "frame",
        &JsValue::from_f64(f64::from(FRAMES.with(std::cell::Cell::get))),
    )?;
    set(
        &report,
        "settled",
        &JsValue::from_bool(SETTLED.with(std::cell::Cell::get) && !lost_a_working_gpu(app)),
    )?;
    set(&report, "hash", &JsValue::from_str(&hash_hex(&app.game)))?;
    set(&report, "state", &JsValue::from_str(&state_hex(&app.game)))?;
    // The frame of the canvas as it is now: the docked frame at the canvas's pixel size, the same
    // one the draw makes. At a pixel ratio of 2 the canvas and the cells are both twice as large,
    // so the text is the one the headless dump prints for the CSS window.
    let window = (app.canvas.width(), app.canvas.height());
    let cell_px = physical_cell(app.cell, fit_factor());
    // The same limit the draw keeps: a window too large for its cell size composes nothing, so a
    // huge window and a tiny cell cannot ask for millions of cells when no GPU is drawing.
    let (frame_text, cells, ui_text) = if docked_fit(window, cell_px) == DockedFit::Fits {
        let frame = app
            .ui
            .frame_settled(&app.game, window, fit_factor(), cell_px);
        // Building the report registered the docked layout: keep it only when that is what the
        // screen shows (the scene's own picture has no HUD to click).
        if !app.layout_current {
            app.ui.forget_layout();
        }
        (
            dump_text(app.ui.host(), &frame).trim_end().to_string(),
            cells_hex(&frame.world),
            ui_block(app.ui.host(), &frame).trim_end().to_string(),
        )
    } else {
        app.ui.forget_layout();
        (String::new(), String::new(), String::new())
    };
    set(&report, "frameText", &JsValue::from_str(&frame_text))?;
    set(&report, "cells", &JsValue::from_str(&cells))?;
    set(&report, "ui_text", &JsValue::from_str(&ui_text))?;
    set(
        &report,
        "gpu",
        &JsValue::from_str(&gpu_status(&app.gpu_status)),
    )?;
    set(&report, "adapter", &app.adapter)?;
    // The class of reason a visitor is told ("" while the page can draw), and whether the page
    // took this for a phone or a tablet.
    let reason = if app.gpu_status == STATUS_RECOVERING {
        "" // nothing is wrong yet: the page is getting its GPU back
    } else if lost_a_working_gpu(app) {
        if LATE_OOM.with(std::cell::Cell::get) {
            Reason::OutOfMemory.code()
        } else {
            Reason::DeviceLost.code()
        }
    } else {
        app.reason.map_or("", Reason::code)
    };
    set(&report, "reason", &JsValue::from_str(reason))?;
    set(&report, "touch", &JsValue::from_bool(web_shell::is_touch()))?;
    let scene = match app.gpu.as_ref() {
        Some(gpu) => match &gpu.scene_error {
            Some(reason) => format!("unavailable: {reason}"),
            None => gpu.scene_status.clone(),
        },
        None => "unavailable: no GPU".to_string(),
    };
    set(&report, "scene", &JsValue::from_str(&scene))?;
    // The tier the scene renderer is built for, and how many lost devices were recovered.
    set(&report, "tier", &JsValue::from_str(app.tier.name))?;
    set(
        &report,
        "tier_request",
        &JsValue::from_str(&app.tier_request),
    )?;
    set(
        &report,
        "firstFrameMs",
        &JsValue::from_f64(FIRST_FRAME_MS.with(std::cell::Cell::get)),
    )?;
    set(
        &report,
        "gpuInitMs",
        &JsValue::from_f64(GPU_INIT_MS.with(std::cell::Cell::get)),
    )?;
    set(
        &report,
        "recoveries",
        &JsValue::from_f64(f64::from(RECOVERIES.with(std::cell::Cell::get))),
    )?;
    set_build_and_gpu_error_fields(&report)?;
    store_report(&report)
}

/// Sets the two fields that are on every report, a failed setup's too: `gpuErrors` (an integer,
/// zero with no device) and `build` (the build stamp, [`crate::BUILD_STAMP`]).
fn set_build_and_gpu_error_fields(report: &js_sys::Object) -> Result<(), JsValue> {
    set(
        report,
        "gpuErrors",
        &JsValue::from_f64(f64::from(crate::web_gpu_errors::count())),
    )?;
    set(report, "build", &JsValue::from_str(crate::BUILD_STAMP))
}

/// Publishes a setup failure, so a script that waits for `ready` learns of it.
fn publish_failure(message: &str) {
    let report = js_sys::Object::new();
    let _ = set(&report, "ready", &JsValue::TRUE);
    // A failed setup is never settled: there is no frame to look at.
    let _ = set(&report, "frame", &JsValue::from_f64(0.0));
    let _ = set(&report, "settled", &JsValue::FALSE);
    let _ = set(&report, "hash", &JsValue::from_str(""));
    let _ = set(&report, "state", &JsValue::from_str(""));
    let _ = set(&report, "frameText", &JsValue::from_str(""));
    let _ = set(&report, "cells", &JsValue::from_str(""));
    let _ = set(&report, "ui_text", &JsValue::from_str(""));
    let _ = set(
        &report,
        "gpu",
        &JsValue::from_str(&format!("unavailable: {message}")),
    );
    let _ = set(&report, "adapter", &JsValue::NULL);
    let _ = set(&report, "reason", &JsValue::from_str(""));
    let _ = set(&report, "touch", &JsValue::from_bool(web_shell::is_touch()));
    let _ = set(
        &report,
        "scene",
        &JsValue::from_str("unavailable: setup failed"),
    );
    let _ = set(&report, "error", &JsValue::from_str(message));
    let _ = set_build_and_gpu_error_fields(&report);
    let _ = store_report(&report);
}

fn store_report(report: &js_sys::Object) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    // The state of the settings store, `window.__rimedelve.save`.
    crate::web_save::attach(report);
    // What the page's window events did, `window.__rimedelve.lifecycle`.
    web_lifecycle::attach(report);
    js_sys::Reflect::set(&window, &JsValue::from_str("__rimedelve"), report).map(|_| ())
}

/// Updates an already published report whose GPU was working and no longer is, and shows the
/// message for `reason`. The page is not settled from here on (`publish` keeps it so through
/// `lost_a_working_gpu`), unless a later recovery brings the GPU back.
fn mark_gpu_unusable(reason: Reason, status: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let report = get(&window, "__rimedelve");
    let was = get(&report, "gpu").as_string();
    if report.is_object() && matches!(was.as_deref(), Some("ok" | STATUS_RECOVERING)) {
        let _ = js_sys::Reflect::set(&report, &JsValue::from_str("settled"), &JsValue::FALSE);
        let _ = js_sys::Reflect::set(
            &report,
            &JsValue::from_str("gpu"),
            &JsValue::from_str(status),
        );
        let _ = js_sys::Reflect::set(
            &report,
            &JsValue::from_str("reason"),
            &JsValue::from_str(reason.code()),
        );
        web_shell::show_unavailable(reason);
    }
}

/// Updates an already published report whose GPU was working: the page is getting it back, so it
/// is not `ok` and not settled until a replacement has drawn a verified frame. Shows nothing.
fn mark_gpu_recovering() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let report = get(&window, "__rimedelve");
    if report.is_object() {
        let _ = js_sys::Reflect::set(&report, &JsValue::from_str("settled"), &JsValue::FALSE);
        let _ = js_sys::Reflect::set(
            &report,
            &JsValue::from_str("gpu"),
            &JsValue::from_str(STATUS_RECOVERING),
        );
    }
}

/// Records a lost device and, unless a recovery starts, updates an already published report and
/// shows the message. An unexpected loss starts a recovery, which has five seconds to bring the
/// page back or give up. While it runs the page shows
/// no message and draws no frame (a lost device draws nothing), and the report is not settled.
fn on_device_lost(generation: u32, detail: &str, reason: LossReason) {
    // Every loss is written down by the device's number, the page's current device or not: a
    // replacement that is lost before the page adopts it must still be known as lost when the page
    // comes to verify it.
    LOST_GENERATIONS.with(|lost| {
        let mut lost = lost.borrow_mut();
        if !lost.contains(&generation) {
            if lost.len() >= 32 {
                lost.remove(0);
            }
            lost.push(generation);
        }
    });
    // Only the device the page has adopted can start a recovery or mark the page lost: the
    // callback of a replacement from a timed-out attempt, or of a device that was dropped on
    // purpose, is not the page's news.
    if CURRENT_DEVICE.with(std::cell::Cell::get) != generation {
        return;
    }
    web_sys::console::warn_1(&JsValue::from_str(&format!("WebGPU device lost, {detail}")));
    DEVICE_LOST.with(|lost| *lost.borrow_mut() = Some(detail.to_string()));
    let loss = Loss {
        reason,
        message: detail.to_string(),
    };
    // A second loss within ten seconds of a recovery is final: wgpu reports an out-of-memory in
    // the backend as an unknown loss, and a page that loses its device every time it draws must
    // not be rebuilt for ever.
    let recovered = RECOVERED_AT_MS.with(std::cell::Cell::get);
    let since = (recovered > 0.0).then(|| (now_ms() - recovered).max(0.0) as u64);
    if is_repeat_loss(since) {
        web_sys::console::warn_1(&JsValue::from_str(&format!(
            "the device was lost again inside {} s of a recovery, so the page stays without it",
            REPEAT_LOSS_WINDOW_MS / 1000
        )));
    } else if worth_recovering(&loss, false) && start_recovery() {
        return;
    }
    mark_gpu_unusable(
        Reason::DeviceLost,
        &format!("unavailable: device lost: {detail}"),
    );
}

/// Whether the device with this number was reported lost.
fn generation_lost(generation: u32) -> bool {
    LOST_GENERATIONS.with(|lost| lost.borrow().contains(&generation))
}

/// Waits `ms` milliseconds on the browser's timer.
async fn sleep_ms(ms: u64) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            &resolve,
            i32::try_from(ms).unwrap_or(i32::MAX),
        );
    });
    let _ = JsFuture::from(promise).await;
}

/// Starts the recovery from a lost device. Returns true when a recovery runs now, this one or one
/// already under way, and false when there is no page to recover (it has not finished starting, or
/// it is the settlement page) or the page is in use. Two timers keep the five seconds: the
/// recovery's own schedule gives up at the deadline, and a timer 250 ms before the deadline gives
/// up even when the browser never answers an awaited request.
fn start_recovery() -> bool {
    let Some(app) = APP.with(|slot| slot.borrow().as_ref().and_then(std::rc::Weak::upgrade)) else {
        return false;
    };
    if matches!(RECOVERY.with(std::cell::Cell::get), Recovery::Running(_)) {
        return true;
    }
    // Every recovery has a number of its own, from a count that only goes up: its timers and the
    // verification of its device act only while it is the current one, so a stale watchdog cannot
    // end a later recovery and a stale success cannot publish `ok` after `unavailable`.
    let id = ATTEMPTS.with(|n| {
        let next = n.get().saturating_add(1);
        n.set(next);
        next
    });
    // The old GPU state goes first: a dropped surface unconfigures its canvas context, and the
    // new surface is made on the same canvas, so the old one must not outlive the new. The page
    // is not `ok` from here until a replacement has drawn a verified frame.
    match app.try_borrow_mut() {
        Ok(mut page) => {
            disown_device(); // the lost device's own drop is not another loss
            page.gpu = None;
            page.gpu_status = STATUS_RECOVERING.to_string();
        }
        Err(_) => return false,
    }
    RECOVERY.with(|state| state.set(Recovery::Running(id)));
    mark_gpu_recovering();
    if let Some(window) = web_sys::window() {
        let on_time = Closure::once_into_js(move || give_up(id));
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
            on_time.unchecked_ref(),
            i32::try_from(rimedelve_render::passes::recovery::BUDGET_MS - 250).unwrap_or(4_750),
        );
    }
    wasm_bindgen_futures::spawn_local(recover(app, id));
    true
}

/// Attempt `id` ran out of time: the page says the device is lost, and whatever GPU state the
/// attempt held, a replacement still being verified included, is dropped so nothing can publish
/// `ok` afterwards. Does nothing unless `id` is the attempt running now.
fn give_up(id: u32) {
    if RECOVERY.with(std::cell::Cell::get) != Recovery::Running(id) {
        return;
    }
    RECOVERY.with(|state| state.set(Recovery::Abandoned(id)));
    // A page that gave up while its tab was hidden (a laptop that slept with the game in the
    // background loses its device that way) gets one more attempt when the tab comes back; a page
    // that gave up in plain view, or that already had its retry, does not.
    let hidden = web_sys::window()
        .and_then(|window| window.document())
        .is_some_and(|document| document.hidden());
    RETRY_ON_VISIBLE.with(|retry| {
        retry.set(hidden && !HIDDEN_RETRY_USED.with(std::cell::Cell::get));
    });
    let detail = device_lost_detail().unwrap_or_else(|| "the device was lost".to_string());
    DEVICE_LOST.with(|lost| *lost.borrow_mut() = Some(detail.clone()));
    disown_device(); // dropping the attempt's device below is not a new loss
    if let Some(app) = APP.with(|slot| slot.borrow().as_ref().and_then(std::rc::Weak::upgrade))
        && let Ok(mut page) = app.try_borrow_mut()
    {
        page.gpu = None;
        page.gpu_status = STATUS_LOST.to_string();
    }
    web_sys::console::warn_1(&JsValue::from_str(
        "WebGPU device lost and not recovered in time, so the page stays without it",
    ));
    mark_gpu_unusable(
        Reason::DeviceLost,
        &format!("unavailable: device lost: {detail}"),
    );
    // `mark_gpu_unusable` shows the message only when the report said `ok` or `recovering`; it is
    // shown here whatever the report said.
    web_shell::show_unavailable(Reason::DeviceLost);
}

/// Asks for a new adapter and device on the same canvas until one draws a frame or the budget is
/// spent. That frame is verified as the first one is at the start (`verify_frame`): a device that
/// cannot hand out a canvas texture is not a recovery.
async fn recover(app: Rc<RefCell<App>>, id: u32) {
    let started = js_sys::Date::now();
    let elapsed = || (js_sys::Date::now() - started).max(0.0) as u64;
    let mut schedule = Schedule::new(0);
    loop {
        if RECOVERY.with(std::cell::Cell::get) != Recovery::Running(id) {
            return;
        }
        match schedule.next(elapsed()) {
            Step::GiveUp => {
                give_up(id);
                return;
            }
            Step::Wait { ms } => sleep_ms(ms).await,
            Step::Attempt => {
                let (canvas, tier, build_scene) = {
                    let page = app.borrow();
                    (
                        page.canvas.clone(),
                        page.governor.tier(),
                        !adapter_is_software(&page.adapter),
                    )
                };
                let asked = init_gpu(&canvas, tier, build_scene, false)
                    .await
                    .map_err(|failure| failure.detail);
                match asked {
                    Ok(gpu) => {
                        if RECOVERY.with(std::cell::Cell::get) != Recovery::Running(id) {
                            // too late: the page already said unavailable. The device is not the
                            // page's (its callback is ignored) and is let go.
                            gpu.device.destroy();
                            return;
                        }
                        if install_recovered(&app, gpu, id).await {
                            return;
                        }
                        if RECOVERY.with(std::cell::Cell::get) != Recovery::Running(id) {
                            return;
                        }
                        schedule.failed(elapsed());
                    }
                    Err(detail) => {
                        web_sys::console::warn_1(&JsValue::from_str(&format!(
                            "recovery attempt failed: {detail}"
                        )));
                        schedule.failed(elapsed());
                    }
                }
            }
        }
    }
}

/// The tab came back after a recovery gave up while it was hidden. Tries once more, under the same
/// five second bound and the same attempt counter, and only once for the page's life. Does nothing
/// when no such give-up is waiting.
fn retry_after_hidden_give_up() {
    if !RETRY_ON_VISIBLE.with(std::cell::Cell::take) {
        return;
    }
    if !matches!(RECOVERY.with(std::cell::Cell::get), Recovery::Abandoned(_)) {
        return;
    }
    HIDDEN_RETRY_USED.with(|used| used.set(true));
    web_sys::console::warn_1(&JsValue::from_str(
        "the tab is visible again: trying to get the WebGPU device back once",
    ));
    web_shell::hide_unavailable();
    if !start_recovery() {
        // there is no page to recover (it never finished starting): say what was said before
        web_shell::show_unavailable(Reason::DeviceLost);
    }
}

/// Adopts the replacement device and proves it: a frame has to be drawn on it, inside the error
/// scopes, with the device still there afterwards, and the attempt still the current one. Until
/// then the page is `recovering`: not `ok`, not settled, and drawing only that frame. A frame that
/// is skipped (a hidden tab, a canvas with no area) proves nothing, so the page keeps waiting for
/// one (the budget still ends it). Returns whether the page is back; on `false` the replacement
/// is dropped and nothing was published as `ok`.
async fn install_recovered(app: &Rc<RefCell<App>>, gpu: Gpu, id: u32) -> bool {
    let generation = gpu.generation;
    // A replacement that was lost before the page got to adopt it is dead already (its callback
    // was written down by its number): the page never adopts it, and `DEVICE_LOST` below is not
    // cleared for it.
    if generation_lost(generation) {
        web_sys::console::warn_1(&JsValue::from_str(
            "the replacement device was lost before the page adopted it",
        ));
        return false;
    }
    {
        let mut page = app.borrow_mut();
        page.gpu = Some(gpu);
        page.ui.invalidate();
    }
    // from here the replacement is the page's device: a loss of it counts, one of an older
    // device does not
    CURRENT_DEVICE.with(|current| current.set(generation));
    DEVICE_LOST.with(|lost| *lost.borrow_mut() = None);
    let drop_it = || {
        if let Ok(mut page) = app.try_borrow_mut()
            && page.gpu.as_ref().map(|g| g.generation) == Some(generation)
        {
            disown_device(); // the replacement's drop is not a loss
            page.gpu = None;
        }
    };
    loop {
        if RECOVERY.with(std::cell::Cell::get) != Recovery::Running(id) {
            drop_it();
            return false;
        }
        match verify_frame(app, true).await {
            Verified::Yes => break,
            Verified::No { reason, .. } => {
                web_sys::console::warn_1(&JsValue::from_str(&format!(
                    "the replacement device did not draw: {reason}"
                )));
                drop_it();
                return false;
            }
            Verified::Skipped => sleep_ms(250).await,
        }
    }
    // The check and the commit are one synchronous step: nothing publishes `ok` after the
    // attempt was given up on.
    if RECOVERY.with(std::cell::Cell::get) != Recovery::Running(id) || generation_lost(generation) {
        drop_it();
        return false;
    }
    let mut page = app.borrow_mut();
    page.gpu_status = "ok".to_string();
    page.reason = None;
    RECOVERIES.with(|n| n.set(n.get().saturating_add(1)));
    RECOVERED_AT_MS.with(|at| at.set(now_ms().max(1.0)));
    RECOVERY.with(|state| state.set(Recovery::Idle));
    set_settled(true);
    if let Err(e) = publish(&mut page) {
        web_sys::console::error_1(&e);
    }
    true
}

/// A burst of `frames` frames drawn together that began at `began_ms`, whose completion has just
/// been reported by the GPU: fed to the tier governor of the page.
fn feed_burst(generation: u32, frames: u32, began_ms: f64) {
    let ms = (now_ms() - began_ms).max(0.0) as f32;
    feed_governor(generation, frames, ms);
}

/// Gives the governor a burst; when it drops the tier, the scene renderer is built again for it.
/// Ignored when the device it was timed on has been replaced or the page is not `ok`.
fn feed_governor(generation: u32, frames: u32, elapsed_ms: f32) {
    let Some(app) = APP.with(|slot| slot.borrow().as_ref().and_then(std::rc::Weak::upgrade)) else {
        return;
    };
    let Ok(mut page) = app.try_borrow_mut() else {
        return;
    };
    if status_is_lost(&page.gpu_status)
        || page.gpu.as_ref().map(|g| g.generation) != Some(generation)
    {
        return;
    }
    if let Some(tier) = page.governor.observe_burst(frames, elapsed_ms) {
        drop(page);
        wasm_bindgen_futures::spawn_local(change_tier(app, tier, generation));
    }
}

/// Builds the scene renderer again for the tier the governor dropped to, inside a validation
/// scope as at the start, and draws with it from the next frame. A device that was replaced
/// meanwhile, a page without a scene or a renderer that cannot be built leaves things as they
/// were; only the last of these is logged in the console.
async fn change_tier(app: Rc<RefCell<App>>, tier: Tier, generation: u32) {
    let (device, queue, format) = {
        let page = app.borrow();
        match page.gpu.as_ref() {
            Some(gpu) if gpu.generation == generation && gpu.scene.is_some() => {
                (gpu.device.clone(), gpu.queue.clone(), gpu.config.format)
            }
            _ => return,
        }
    };
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let built = SceneRenderer::new(&device, &queue, tier, format);
    let captured = scope.pop().await;
    let mut page = app.borrow_mut();
    let installed = match (built, captured, page.gpu.as_mut()) {
        (Ok(scene), None, Some(gpu)) if gpu.generation == generation => {
            gpu.scene = Some(scene);
            gpu.scene_alloc_key = None;
            gpu.scene_error = None;
            true
        }
        (Ok(_), Some(error), _) => {
            web_sys::console::warn_1(&JsValue::from_str(&format!(
                "the scene could not be built for the {} tier: {}",
                tier.name,
                tidy(&error.to_string())
            )));
            false
        }
        (Err(error), _, _) => {
            web_sys::console::warn_1(&JsValue::from_str(&format!(
                "the scene could not be built for the {} tier: {error}",
                tier.name
            )));
            false
        }
        _ => false,
    };
    if installed {
        web_sys::console::warn_1(&JsValue::from_str(&format!(
            "frames stayed over budget for two seconds: the scene drops to the {} tier",
            tier.name
        )));
        page.tier = tier;
        if page.scene_mode {
            set_settled(settled_after(&draw(&mut page)));
        }
        if let Err(e) = publish(&mut page) {
            web_sys::console::error_1(&e);
        }
    }
}

/// An out-of-memory scope around a scene allocation after the first frame caught an error: the
/// GPU can no longer be trusted to draw, so the page says so like it does for a lost device.
fn on_late_out_of_memory() {
    web_sys::console::warn_1(&JsValue::from_str(
        "WebGPU out of memory while the scene's targets were made",
    ));
    LATE_OOM.with(|oom| oom.set(true));
    mark_gpu_unusable(Reason::OutOfMemory, "unavailable: out of memory");
}
