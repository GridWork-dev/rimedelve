//! What the page does when its window changes under it: a resize, a change of the display's pixel
//! ratio, the tab going to the background and coming back, and a right click on the canvas.
//!
//! The descent has no clock and its page has no frame loop (a frame is drawn when a key or the
//! pointer changed something), so there is nothing to pause or to catch up; the settlement page,
//! which does tick, pauses its own feeder. What can go wrong is the picture: a frame drawn into a
//! canvas that has no area, a canvas whose pixel size changed under the surface, a tab that comes
//! back with a stale canvas. This module owns the events; the page that uses it owns the drawing
//! and gives [`install`] one function that redraws.
//!
//! A resize and a change of the pixel ratio do not draw on the spot: they ask for a redraw at the
//! next animation frame, and any number of requests before it become one (a drag of the window
//! edge draws at most once a frame, and a browser zoom, which raises both events, once). The page
//! fits its canvas to the window for every reason but the tab going away, because a redraw that
//! stands for several requests carries only the first one's reason.
//!
//! `window.__rimedelve.lifecycle` says what happened:
//! `{ hidden, dprWatch, resizes, dprChanges, redraws, skippedHidden, skippedZero, dpr }`.

use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;

/// Why the page is asked to redraw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    Resize,
    PixelRatio,
    /// The tab came back to the foreground: draw one fresh frame.
    Visible,
    /// The tab went to the background: draw nothing, but publish that it did.
    Hidden,
}

#[derive(Default)]
struct State {
    hidden: bool,
    resizes: u32,
    dpr_changes: u32,
    /// Redraws that ran (each draws at most one frame).
    redraws: u32,
    skipped_hidden: u32,
    skipped_zero: u32,
    dpr: f64,
    /// A redraw is waiting for the next animation frame.
    pending: bool,
    /// The pixel-ratio media query accepted a listener.
    dpr_watch: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|state| f(&mut state.borrow_mut()))
}

/// Whether the tab is in the background: presentation is skipped while it is.
pub(crate) fn is_hidden() -> bool {
    with(|state| state.hidden)
}

/// A frame was not drawn because the tab is hidden.
pub(crate) fn note_skipped_hidden() {
    with(|state| state.skipped_hidden = state.skipped_hidden.saturating_add(1));
}

/// A frame was not drawn because the canvas has no area.
pub(crate) fn note_skipped_zero() {
    with(|state| state.skipped_zero = state.skipped_zero.saturating_add(1));
}

fn add(target: &web_sys::EventTarget, name: &str, handler: impl FnMut(web_sys::Event) + 'static) {
    let closure = Closure::<dyn FnMut(web_sys::Event)>::new(handler);
    // The listener lives as long as the page.
    let _ = target.add_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
    closure.forget();
}

/// Asks for one redraw at the next animation frame. Any number of requests before that frame
/// (a drag of the window edge, a resize and a pixel-ratio change that arrive together) become
/// one redraw, which checks whether the tab is still visible when it runs.
fn request_redraw(window: &web_sys::Window, redraw: &Rc<dyn Fn(Why)>, why: Why) {
    if with(|state| std::mem::replace(&mut state.pending, true)) {
        return;
    }
    let run = redraw.clone();
    let callback = Closure::once_into_js(move || {
        with(|state| {
            state.pending = false;
            state.redraws = state.redraws.saturating_add(1);
        });
        run(why);
    });
    if window
        .request_animation_frame(callback.unchecked_ref())
        .is_err()
    {
        // No animation frames (it should not happen): the page redraws at once rather than not at
        // all.
        with(|state| state.pending = false);
        redraw(why);
    }
}

/// Reads `devicePixelRatio` and returns true when it differs from the last one seen.
fn pixel_ratio_changed(window: &web_sys::Window) -> bool {
    let now = window.device_pixel_ratio();
    with(|state| {
        let changed = (state.dpr - now).abs() > f64::EPSILON;
        state.dpr = now;
        if changed {
            state.dpr_changes = state.dpr_changes.saturating_add(1);
        }
        changed
    })
}

/// Listens for the next change of the pixel ratio, once: a media query for the current ratio
/// stops matching when it changes, and the listener re-arms itself for the new ratio.
fn watch_pixel_ratio(window: web_sys::Window, redraw: Rc<dyn Fn(Why)>) {
    // `matchMedia` through Reflect, so no extra web-sys feature is needed.
    let query = format!("(resolution: {}dppx)", window.device_pixel_ratio());
    let list = js_sys::Reflect::get(&window, &JsValue::from_str("matchMedia"))
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        .and_then(|f| f.call1(&window, &JsValue::from_str(&query)).ok())
        .filter(JsValue::is_object);
    let Some(list) = list else { return };
    let next_window = window.clone();
    let next_redraw = redraw.clone();
    let handler = Closure::<dyn FnMut(web_sys::Event)>::new(move |_event: web_sys::Event| {
        if pixel_ratio_changed(&next_window) {
            request_redraw(&next_window, &next_redraw, Why::PixelRatio);
        }
        // Re-armed for the new ratio. Each arm leaks one small closure (`forget` below), and a
        // visitor changes the ratio a handful of times a session.
        watch_pixel_ratio(next_window.clone(), next_redraw.clone());
    });
    // `{ once: true }` through Reflect, so no extra web-sys feature is needed.
    let options = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&options, &JsValue::from_str("once"), &JsValue::TRUE);
    let add = js_sys::Reflect::get(&list, &JsValue::from_str("addEventListener"))
        .ok()
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    // Whether the browser took the listener is published (`dprWatch`): a refusal leaves only the
    // resize event to notice a change of the ratio, which a browser zoom raises too.
    let registered = add.is_some_and(|add| {
        add.call3(
            &list,
            &JsValue::from_str("change"),
            handler.as_ref(),
            &options,
        )
        .is_ok()
    });
    with(|state| state.dpr_watch = registered);
    handler.forget();
}

/// Wires the page's window events. `redraw` draws the current state and publishes it: it is called
/// at the next animation frame after a resize, a change of the pixel ratio or the return of a
/// hidden tab. It is also called at once when the tab is hidden ([`Why::Hidden`]), only to publish.
pub(crate) fn install(redraw: Rc<dyn Fn(Why)>) -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    with(|state| {
        state.hidden = document.hidden();
        state.dpr = window.device_pixel_ratio();
    });

    {
        let redraw = redraw.clone();
        let window_for_ratio = window.clone();
        add(window.as_ref(), "resize", move |_event| {
            with(|state| state.resizes = state.resizes.saturating_add(1));
            pixel_ratio_changed(&window_for_ratio);
            request_redraw(&window_for_ratio, &redraw, Why::Resize);
        });
    }
    {
        let redraw = redraw.clone();
        let window_for_frame = window.clone();
        let document_for_state = document.clone();
        add(document.as_ref(), "visibilitychange", move |_event| {
            let hidden = document_for_state.hidden();
            with(|state| state.hidden = hidden);
            // A tab that comes back gets one fresh frame: the time it was hidden is not caught up.
            // A tab that goes away draws nothing.
            if hidden {
                redraw(Why::Hidden);
            } else {
                request_redraw(&window_for_frame, &redraw, Why::Visible);
            }
        });
    }
    watch_pixel_ratio(window.clone(), redraw);

    // A right click on the canvas does not open the browser's menu. Elsewhere on the page the
    // menu stays, so a visitor can still copy text or open the developer tools.
    if let Some(canvas) = document.get_element_by_id("canvas") {
        add(canvas.as_ref(), "contextmenu", |event| {
            event.prevent_default();
        });
    }
    Ok(())
}

/// Adds `lifecycle` to a report object about to become `window.__rimedelve`.
pub(crate) fn attach(report: &js_sys::Object) {
    let lifecycle = js_sys::Object::new();
    let (hidden, resizes, dpr_changes, redraws, skipped_hidden, skipped_zero, dpr, dpr_watch) =
        with(|s| {
            (
                s.hidden,
                s.resizes,
                s.dpr_changes,
                s.redraws,
                s.skipped_hidden,
                s.skipped_zero,
                s.dpr,
                s.dpr_watch,
            )
        });
    let number = |n: u32| JsValue::from_f64(f64::from(n));
    for (key, value) in [
        ("hidden", JsValue::from_bool(hidden)),
        ("dprWatch", JsValue::from_bool(dpr_watch)),
        ("resizes", number(resizes)),
        ("dprChanges", number(dpr_changes)),
        ("redraws", number(redraws)),
        ("skippedHidden", number(skipped_hidden)),
        ("skippedZero", number(skipped_zero)),
        ("dpr", JsValue::from_f64(dpr)),
    ] {
        let _ = js_sys::Reflect::set(&lifecycle, &JsValue::from_str(key), &value);
    }
    let _ = js_sys::Reflect::set(report, &JsValue::from_str("lifecycle"), &lifecycle);
}
