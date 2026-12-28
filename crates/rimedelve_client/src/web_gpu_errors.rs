//! Counts uncaptured GPU errors.
//!
//! [`install_error_counter`] is the only place the device's uncaptured-error handler is set. Every
//! error that reaches it adds one to a page-wide count and logs one `console.error` line. The count
//! is published as the integer `window.__rimedelve.gpuErrors` by every report, with or without a
//! GPU (0 when there is no device), and is patched into the live report when an error arrives
//! between two publishes: `web.rs` replaces `window.__rimedelve` on each publish, and the browser
//! raises these errors on its own schedule.
//!
//! An error caught in a validation scope is captured, not uncaptured, and is not counted here. The
//! page reports it in `scene` (the build of the scene's pipelines) or in `gpu` (the check of the
//! first frame) instead.

use std::cell::Cell;
use std::sync::Arc;
use wasm_bindgen::JsValue;

thread_local! {
    /// Uncaptured errors so far on this page.
    static COUNT: Cell<u32> = const { Cell::new(0) };
}

/// How many uncaptured GPU errors the page has seen.
pub fn count() -> u32 {
    COUNT.with(Cell::get)
}

/// Adds one to the count and returns the new total.
fn bump() -> u32 {
    COUNT.with(|count| {
        let next = count.get().saturating_add(1);
        count.set(next);
        next
    })
}

/// Sets the device's uncaptured-error handler: count, log once, update the live report.
pub fn install_error_counter(device: &wgpu::Device) {
    device.on_uncaptured_error(Arc::new(|error| {
        let total = bump();
        web_sys::console::error_1(&JsValue::from_str(&format!("wgpu error: {error}")));
        patch_live_report(total);
    }));
}

/// Writes the new total into `window.__rimedelve`, when a report is already published.
fn patch_live_report(total: u32) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(report) = js_sys::Reflect::get(&window, &JsValue::from_str("__rimedelve")) else {
        return;
    };
    if report.is_object() {
        let _ = js_sys::Reflect::set(
            &report,
            &JsValue::from_str("gpuErrors"),
            &JsValue::from_f64(f64::from(total)),
        );
    }
}
