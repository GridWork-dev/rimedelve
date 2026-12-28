//! The page's pointer: the DOM's pointer and wheel events on the canvas, turned into the same
//! stream of events the native window sends.
//!
//! The decisions are in `ui_input::pointer` (pure, tested on the host): a mouse, a pen and a
//! finger all arrive as DOM pointer events, and `dom_pointer_events` says which `PointerEvent`s
//! each stands for. This file only reads the events' numbers (through `Reflect`, so no extra
//! `web-sys` feature is needed), measures the canvas's box and hands the stream to the page's
//! handler, which owns the game and the UI.
//!
//! A handler that returns true took the event: while a panel is open, a wheel turn or a press on
//! the canvas is not also the browser's (the page does not scroll under an open message log).
//! Nothing here runs before the page is ready: the listeners are installed after the first
//! report is published.

use crate::ui_input::{
    CanvasBox, DomKind, DomPointer, PointerEvent, dom_pointer_events, wheel_lines_from_dom,
};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::HtmlCanvasElement;

/// What the page does with a stream of pointer events; true while an open panel takes the input.
pub(crate) type Handler = Rc<dyn Fn(&[PointerEvent]) -> bool>;

fn get(object: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(object, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn number(object: &JsValue, key: &str) -> f64 {
    get(object, key).as_f64().unwrap_or(0.0)
}

/// The canvas's box on the page, as `getBoundingClientRect` gives it, with its drawing size.
fn canvas_box(canvas: &HtmlCanvasElement) -> CanvasBox {
    let rect = get(canvas, "getBoundingClientRect")
        .dyn_into::<js_sys::Function>()
        .ok()
        .and_then(|f| f.call0(canvas).ok())
        .unwrap_or(JsValue::UNDEFINED);
    CanvasBox {
        left: number(&rect, "left"),
        top: number(&rect, "top"),
        css_w: number(&rect, "width"),
        css_h: number(&rect, "height"),
        px_w: canvas.width(),
        px_h: canvas.height(),
    }
}

fn listen(canvas: &HtmlCanvasElement, name: &str, handler: impl FnMut(web_sys::Event) + 'static) {
    let closure = Closure::<dyn FnMut(web_sys::Event)>::new(handler);
    // The listener lives as long as the page.
    let _ = canvas.add_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
    closure.forget();
}

/// Listens on `canvas` for the pointer and the wheel and sends what they mean to `handler`.
pub(crate) fn install(canvas: &HtmlCanvasElement, handler: Handler) {
    let document = canvas.owner_document();
    for (name, kind) in [
        ("pointermove", DomKind::Move),
        ("pointerdown", DomKind::Down),
        ("pointerup", DomKind::Up),
        ("pointerleave", DomKind::Leave),
        ("pointercancel", DomKind::Leave),
    ] {
        let handler = handler.clone();
        let target = canvas.clone();
        let document = document.clone();
        listen(canvas, name, move |event| {
            let value: &JsValue = event.as_ref();
            let dom = DomPointer {
                kind,
                client_x: number(value, "clientX"),
                client_y: number(value, "clientY"),
                button: number(value, "button") as i16,
                touch: get(value, "pointerType").as_string().as_deref() == Some("touch"),
                primary: get(value, "isPrimary").as_bool().unwrap_or(true),
            };
            // A press while the page has no focus is not for the game.
            let focused = document
                .as_ref()
                .is_none_or(|d| d.has_focus().unwrap_or(true));
            let events = dom_pointer_events(dom, &canvas_box(&target), focused);
            if !events.is_empty() && handler(&events) && kind == DomKind::Down {
                event.prevent_default();
            }
        });
    }
    let wheel_handler = handler;
    listen(canvas, "wheel", move |event| {
        let value: &JsValue = event.as_ref();
        // Ctrl, Meta or Alt with the wheel is the browser's (a page zoom, a gesture): it scrolls
        // no panel and is never `preventDefault`ed.
        let held = |key: &str| get(value, key).as_bool().unwrap_or(false);
        if held("ctrlKey") || held("metaKey") || held("altKey") {
            return;
        }
        let mode = number(value, "deltaMode") as u32;
        let lines = wheel_lines_from_dom(mode, number(value, "deltaY"));
        if wheel_handler(&[PointerEvent::Wheel { lines }]) {
            event.prevent_default();
        }
    });
}
