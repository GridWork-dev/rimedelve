//! The page's own text elements: the loading line, the failure panel, the "WebGPU is required"
//! message with its reason, and the touch notice.
//!
//! `web/index.html` holds the elements and `web/shell.js` handles what can go wrong before this
//! code exists (a file that did not load). From the moment the wasm runs, this module writes the
//! same elements, so a visitor never sees a bare canvas with nothing said: the page is either
//! drawing, saying what it is waiting for, or saying what went wrong.
//!
//! Two kinds of failure panel. A **provisional** one is shown by `shell.js` (a file that may or
//! may not have mattered) or by the adapter timeout; if the game then starts, [`ready`] takes it
//! down. A **hard** one is shown by [`fail`] (the page could not start, the code panicked or the
//! wasm trapped) and stays: `ready` never hides it.
//!
//! The words come from [`crate::web_reason`]. Element ids: `loading`, `failure`,
//! `failure-text`, `message`, `reason`, `advice`, `notice`.

use crate::web_reason::{self, Reason};
use std::cell::Cell;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::HtmlElement;

thread_local! {
    /// Set when the notice for a phone or a tablet was shown, so every report says so.
    static TOUCH: Cell<bool> = const { Cell::new(false) };
    /// Set by [`fail`]: a failure that [`ready`] must not take down.
    static HARD_FAILURE: Cell<bool> = const { Cell::new(false) };
}

/// Whether the page took this for a phone or a tablet.
pub(crate) fn is_touch() -> bool {
    TOUCH.with(Cell::get)
}

fn element(id: &str) -> Option<HtmlElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id(id)?
        .dyn_into::<HtmlElement>()
        .ok()
}

/// Shows `text` in the element `id` (and reveals it), or hides it for `None`.
fn put(id: &str, text: Option<&str>) {
    if let Some(element) = element(id) {
        match text {
            Some(text) => {
                element.set_text_content(Some(text));
                element.set_hidden(false);
            }
            None => element.set_hidden(true),
        }
    }
}

/// The game has started (its first frame was tried): the loading line goes away, and so does a
/// provisional failure panel, because a page that runs is not a failed page. A hard failure stays.
pub(crate) fn ready() {
    put("loading", None);
    if !HARD_FAILURE.with(Cell::get) {
        put("failure", None);
    }
}

/// Shows the plain "WebGPU is required" headline and, under it, the reason class and what to do.
pub(crate) fn show_unavailable(reason: Reason) {
    put("loading", None);
    put("message", Some(&web_reason::headline()));
    put("reason", Some(&reason.line()));
    put(
        "advice",
        Some(&format!("{} {}", reason.advice(), web_reason::support())),
    );
}

/// Takes the "WebGPU is required" lines down again while the page tries once more to recover a lost
/// device. `give_up` shows them again if that attempt fails too.
pub(crate) fn hide_unavailable() {
    put("message", None);
    put("reason", None);
    put("advice", None);
}

fn show_panel(text: &str) {
    put("loading", None);
    // The panel takes the place of the "WebGPU is required" lines.
    put("message", None);
    put("reason", None);
    put("advice", None);
    put("failure-text", Some(text));
    if let Some(panel) = element("failure") {
        panel.set_hidden(false);
    }
}

/// Shows the failure panel with `text`, for good: the page could not start or the code stopped.
pub(crate) fn fail(text: &str) {
    HARD_FAILURE.with(|hard| hard.set(true));
    show_panel(text);
}

/// Shows the failure panel for now: the browser has not answered. If the game starts after all,
/// [`ready`] takes the panel down.
pub(crate) fn fail_for_now(text: &str) {
    show_panel(text);
}

/// Tells a visitor on a phone or a tablet that the game is for a keyboard and a mouse. The
/// game still runs where it can: this is a notice, not a gate.
pub(crate) fn show_touch_notice() {
    TOUCH.with(|touch| touch.set(true));
    put("notice", Some(&web_reason::touch_notice()));
}

/// After the wasm runs, a trap that bypassed the panic hook (an `unreachable`, an out-of-bounds
/// access) arrives as an uncaught `WebAssembly.RuntimeError` on the window: the game is dead, so
/// the page says so. Other uncaught errors (an extension's, a cross-origin "Script error.") are
/// not the game's and are left alone.
pub(crate) fn install_trap_listener() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let handler = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
        let error = js_sys::Reflect::get(&event, &JsValue::from_str("error")).unwrap_or_default();
        if error.is_instance_of::<js_sys::WebAssembly::RuntimeError>() {
            fail(&web_reason::crashed());
        }
    });
    let _ = window.add_event_listener_with_callback("error", handler.as_ref().unchecked_ref());
    // The listener lives as long as the page.
    handler.forget();
}
