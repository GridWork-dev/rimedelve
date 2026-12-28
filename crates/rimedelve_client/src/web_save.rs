//! Page glue for the browser store and the settings: opens the store and the settings session at
//! startup, shows the "saving failed" banner until a write succeeds, and puts
//! `window.__rimedelve.save` on the report. The page stores the player's settings and nothing else:
//! a game is never saved.
//!
//! `web.rs` replaces `window.__rimedelve` with a new object on every publish, so [`attach`] runs
//! from `store_report` and hands each new object the same `save` object. The functions on it are
//! made once.
//!
//! The functions of `window.__rimedelve.save` only report:
//! - `lockMode()`: `"web-locks"` or `"best-effort"`, read live (a failed lock request turns
//!   it to best-effort); `warnings()`: strings such as `no-web-locks` and
//!   `second-writer:settings`; `persist()`: `pending`, `granted`, `denied` or `unavailable`.
//! - `status()`: `{ failed, error, banner, pending, queued }`. `failed` is true from a
//!   failed write (or storage that is not available) until a write succeeds.
//!
//! The banner is a plain HTML element with its English text written here. It is not part of the
//! game's own UI, which is drawn on the canvas, and its words are not in the text table.

use crate::store_web::WebStore;
use rimedelve_save::settings::{SettingsNote, SettingsSession};
use rimedelve_save::store::{Store, StoreWarning};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::HtmlElement;

/// The game version on the `meta` line of the settings this page stores.
const GAME: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct Save {
    pub(crate) store: WebStore,
    pub(crate) session: SettingsSession,
    /// Why the last write failed (or why storage is unavailable); `None` when all is well.
    failed: Option<String>,
}

thread_local! {
    static SAVE: RefCell<Option<Save>> = const { RefCell::new(None) };
    /// The `save` object, created on first use and kept for the page's life.
    static API: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

pub(crate) fn with<R>(f: impl FnOnce(&mut Save) -> R) -> Option<R> {
    SAVE.with(|save| save.borrow_mut().as_mut().map(f))
}

/// Opens the store and the settings session and shows the banner when storage is not
/// available. Writes nothing.
pub fn init() {
    let store = WebStore::new();
    store.set_on_complete(Rc::new(|| {
        with(Save::pump);
    }));
    let session = SettingsSession::open(&store, GAME);
    let unavailable = session
        .notes()
        .iter()
        .any(|n| matches!(n, SettingsNote::StoreUnavailable(_)));
    let mut save = Save {
        store,
        session,
        failed: None,
    };
    if unavailable {
        save.failed = Some("storage is not available in this browser".to_string());
        show_banner(&save.failed.clone().unwrap_or_default());
    }
    SAVE.with(|slot| *slot.borrow_mut() = Some(save));
}

impl Save {
    /// Takes the results of finished settings writes and updates the failure state.
    fn pump(&mut self) {
        while let Some(result) = self.session.poll(&mut self.store) {
            match result {
                Ok(()) => {
                    self.failed = None;
                    hide_banner();
                }
                Err(error) => {
                    let message = error.to_string();
                    show_banner(&message);
                    self.failed = Some(message);
                }
            }
        }
    }

    pub(crate) fn retry(&mut self) -> String {
        match self.session.retry(&mut self.store) {
            Ok(()) => String::new(),
            Err(e) => e.to_string(),
        }
    }
}

fn banner_parts() -> Option<(HtmlElement, HtmlElement)> {
    let document = web_sys::window()?.document()?;
    if let Some(banner) = document.get_element_by_id("save-banner") {
        let text = document.get_element_by_id("save-banner-text")?;
        return Some((banner.dyn_into().ok()?, text.dyn_into().ok()?));
    }
    let banner: HtmlElement = document.create_element("div").ok()?.dyn_into().ok()?;
    banner.set_id("save-banner");
    let _ = banner.set_attribute("role", "alert");
    // Styled by `#save-banner` and `#save-retry` in web/index.html, not by style attributes, so a
    // Content-Security-Policy may forbid those.
    let text: HtmlElement = document.create_element("span").ok()?.dyn_into().ok()?;
    text.set_id("save-banner-text");
    let button: HtmlElement = document.create_element("button").ok()?.dyn_into().ok()?;
    button.set_id("save-retry");
    button.set_text_content(Some("Retry"));
    let after_click = document.clone();
    let on_click = Closure::<dyn FnMut()>::new(move || {
        with(Save::retry);
        // The game takes keys only when the canvas or nothing has the focus, so a click on Retry
        // hands the focus back: otherwise the game would stop hearing keys.
        if let Some(canvas) = after_click
            .get_element_by_id("canvas")
            .and_then(|e| e.dyn_into::<HtmlElement>().ok())
        {
            let _ = canvas.focus();
        }
    });
    let _ = button.add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref());
    on_click.forget();
    banner.append_child(&text).ok()?;
    banner.append_child(&button).ok()?;
    document.body()?.append_child(&banner).ok()?;
    Some((banner, text))
}

fn show_banner(message: &str) {
    if let Some((banner, text)) = banner_parts() {
        text.set_text_content(Some(&format!("Settings could not be saved: {message}.")));
        banner.set_hidden(false);
    }
}

fn hide_banner() {
    if let Some(banner) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("save-banner"))
        .and_then(|e| e.dyn_into::<HtmlElement>().ok())
    {
        banner.set_hidden(true);
    }
}

fn warning_text(warning: &StoreWarning) -> String {
    match warning {
        StoreWarning::NoWebLocks => "no-web-locks".to_string(),
        StoreWarning::SecondWriterSeen { key } => format!("second-writer:{key}"),
        StoreWarning::NoDirectorySync => "no-directory-sync".to_string(),
        StoreWarning::DirectorySyncFailed(why) => format!("directory-sync-failed:{why}"),
        StoreWarning::NoRevisionRegister => "no-revision-register".to_string(),
    }
}

pub(crate) fn set(object: &js_sys::Object, key: &str, value: JsValue) {
    let _ = js_sys::Reflect::set(object, &JsValue::from_str(key), &value);
}

pub(crate) fn obj(pairs: Vec<(&str, JsValue)>) -> JsValue {
    let object = js_sys::Object::new();
    for (k, v) in pairs {
        set(&object, k, v);
    }
    object.into()
}

pub(crate) fn function0(f: impl Fn() -> JsValue + 'static) -> JsValue {
    Closure::<dyn Fn() -> JsValue>::new(f).into_js_value()
}

fn api() -> JsValue {
    API.with(|slot| {
        slot.borrow_mut()
            .get_or_insert_with(|| {
                let save = js_sys::Object::new();
                set(
                    &save,
                    "lockMode",
                    function0(|| {
                        JsValue::from_str(match with(|s| s.store.has_web_locks()) {
                            Some(true) => "web-locks",
                            _ => "best-effort",
                        })
                    }),
                );
                set(
                    &save,
                    "warnings",
                    function0(|| {
                        let list = js_sys::Array::new();
                        with(|s| {
                            for w in s.store.warnings() {
                                list.push(&JsValue::from_str(&warning_text(&w)));
                            }
                        });
                        list.into()
                    }),
                );
                set(
                    &save,
                    "persist",
                    function0(|| {
                        JsValue::from_str(
                            with(|s| s.store.persist().as_str()).unwrap_or("unavailable"),
                        )
                    }),
                );
                set(
                    &save,
                    "status",
                    function0(|| {
                        with(|s| {
                            let banner_visible = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.get_element_by_id("save-banner"))
                                .and_then(|e| e.dyn_into::<HtmlElement>().ok())
                                .is_some_and(|e| !e.hidden());
                            obj(vec![
                                ("failed", JsValue::from_bool(s.failed.is_some())),
                                (
                                    "error",
                                    s.failed.as_deref().map_or(JsValue::NULL, JsValue::from_str),
                                ),
                                ("banner", JsValue::from_bool(banner_visible)),
                                (
                                    "pending",
                                    JsValue::from_bool(
                                        s.session.is_pending() || s.session.is_dirty(),
                                    ),
                                ),
                                ("queued", JsValue::from_f64(s.store.queued() as f64)),
                            ])
                        })
                        .unwrap_or(JsValue::NULL)
                    }),
                );
                save.into()
            })
            .clone()
    })
}

/// Adds `save` to a report object about to become `window.__rimedelve`.
pub fn attach(report: &js_sys::Object) {
    set(report, "save", api());
}
