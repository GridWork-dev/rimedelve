//! The browser store's revision register: one IndexedDB object store holding, for each key,
//! the latest revision written (`Live(N)`) or the revision a removal took it from
//! (`Removed(N)`, a tombstone).
//!
//! **Why.** A Web Lock serialises two tabs' writes, but it does not make one tab's `localStorage`
//! write visible to the other: the browser updates each tab's view of `localStorage`
//! asynchronously, so a tab that gets the lock right after another tab's write can still read the
//! revision from before it, pass its stale check, and overwrite a newer text. IndexedDB
//! transactions are coherent across tabs, so the revision lives here too: a writer reads it inside
//! the lock, takes the greater of it and the text's own revision as the stored one, and commits the
//! new revision before it releases the lock.
//!
//! **A removal** commits `Removed(N)` before it removes the text, so a failure between the
//! two steps never leaves a register that claims a revision for a slot with no text, which
//! would turn every later writer away for good. (A removal that cannot reach IndexedDB does
//! leave a `Live` entry behind; `store_web.rs` ignores such an entry when no text turns up.)
//! A tombstone is never deleted, only replaced by the next write.
//!
//! **No request may hang.** IndexedDB can stall (a blocked upgrade, a crashed storage
//! process), and the caller holds the slot's Web Lock while it waits, so every wait here
//! races a timer ([`TIMEOUT_MS`]). A timeout marks the register unusable for the rest of
//! the page's life and the store carries on with the text alone, saying so
//! ([`rimedelve_save::store::StoreWarning::NoRevisionRegister`]).
//!
//! The register holds only revisions, never a stored text. IndexedDB is reached through
//! `js_sys::Reflect`, as `navigator.locks` is, so no further `web-sys` feature is needed.

use js_sys::{Array, Function, Promise, Reflect};
use rimedelve_save::store::RegisterEntry;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;

const DB: &str = "rimedelve-save";
const STORE: &str = "revisions";

/// The longest any one IndexedDB wait may take before the register gives up.
pub const TIMEOUT_MS: i32 = 2000;

fn get(object: &JsValue, key: &str) -> JsValue {
    Reflect::get(object, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// `object.name(...args)`.
fn call(object: &JsValue, name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let function: Function = get(object, name)
        .dyn_into()
        .map_err(|_| JsValue::from_str(&format!("{name} is not a function")))?;
    Reflect::apply(&function, object, &args.iter().collect::<Array>())
}

/// A promise that settles after `ms` milliseconds: it resolves (`reject = false`) or
/// rejects with a timeout message. The timer's one-shot closure always runs, so it is
/// always freed.
fn timer(ms: i32, reject: bool) -> Promise {
    Promise::new(&mut |resolve: Function, rejecter: Function| {
        let fire = Closure::once_into_js(move || {
            let _ = if reject {
                rejecter.call1(&JsValue::UNDEFINED, &JsValue::from_str("timed out"))
            } else {
                resolve.call0(&JsValue::UNDEFINED)
            };
        });
        if let (Some(window), Some(function)) = (web_sys::window(), fire.dyn_ref::<Function>()) {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(function, ms);
        }
    })
}

/// Waits `ms` milliseconds.
pub async fn delay(ms: i32) {
    let _ = JsFuture::from(timer(ms, false)).await;
}

/// `promise`, or a rejection after [`TIMEOUT_MS`], whichever comes first.
fn within_timeout(promise: Promise) -> Promise {
    let both = Array::of2(&promise, &timer(TIMEOUT_MS, true));
    Promise::race(&both)
}

/// Settles a promise from events on `target`: `ok_event` resolves it with `target.result`
/// (or nothing when `use_result` is false), each of `error_events` rejects it with
/// `target.error`. Whichever fires first settles it; then every handler is cleared and
/// the closures are dropped, a moment later (not from inside their own call), so nothing
/// is left behind per request.
fn event_promise(
    target: &JsValue,
    ok_event: &str,
    use_result: bool,
    error_events: &[&str],
) -> Promise {
    Promise::new(&mut |resolve: Function, reject: Function| {
        #[allow(clippy::type_complexity)]
        // the one holder of the listeners' closures; an alias would only rename it
        let held: Rc<RefCell<Vec<Closure<dyn FnMut(JsValue)>>>> = Rc::default();
        let names: Vec<String> = std::iter::once(ok_event)
            .chain(error_events.iter().copied())
            .map(|e| format!("on{e}"))
            .collect();
        let settle = {
            let (held, target, names) = (held.clone(), target.clone(), names.clone());
            Rc::new(move || {
                for name in &names {
                    let _ = Reflect::set(&target, &JsValue::from_str(name), &JsValue::NULL);
                }
                let held = held.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    held.borrow_mut().clear();
                });
            })
        };
        let ok = {
            let (settle, target) = (settle.clone(), target.clone());
            Closure::<dyn FnMut(JsValue)>::new(move |_event: JsValue| {
                let value = if use_result {
                    get(&target, "result")
                } else {
                    JsValue::UNDEFINED
                };
                let _ = resolve.call1(&JsValue::UNDEFINED, &value);
                settle();
            })
        };
        let _ = Reflect::set(target, &JsValue::from_str(&names[0]), ok.as_ref());
        held.borrow_mut().push(ok);
        for name in &names[1..] {
            let failed = {
                let (settle, target, reject) = (settle.clone(), target.clone(), reject.clone());
                Closure::<dyn FnMut(JsValue)>::new(move |_event: JsValue| {
                    let _ = reject.call1(&JsValue::UNDEFINED, &get(&target, "error"));
                    settle();
                })
            };
            let _ = Reflect::set(target, &JsValue::from_str(name), failed.as_ref());
            held.borrow_mut().push(failed);
        }
    })
}

fn encode(entry: RegisterEntry) -> JsValue {
    match entry {
        RegisterEntry::Live(n) => JsValue::from_f64(n as f64),
        RegisterEntry::Removed(n) => JsValue::from_str(&format!("removed@{n}")),
    }
}

fn decode(value: &JsValue) -> Option<RegisterEntry> {
    if let Some(f) = value.as_f64() {
        return (f >= 0.0 && f.fract() == 0.0).then_some(RegisterEntry::Live(f as u64));
    }
    value
        .as_string()?
        .strip_prefix("removed@")?
        .parse()
        .ok()
        .map(RegisterEntry::Removed)
}

/// The register: opens its database on first use and keeps it.
pub struct Register {
    db: RefCell<Option<JsValue>>,
    unusable: Cell<bool>,
}

impl Register {
    pub fn new() -> Register {
        Register {
            db: RefCell::new(None),
            unusable: Cell::new(false),
        }
    }

    /// Whether IndexedDB turned out to be unusable (missing, blocked, failing or too slow).
    pub fn is_unusable(&self) -> bool {
        self.unusable.get()
    }

    async fn open(&self) -> Option<JsValue> {
        if self.unusable.get() {
            return None;
        }
        let cached = self.db.borrow().clone();
        if cached.is_some() {
            return cached;
        }
        match open_db().await {
            Ok(db) => {
                *self.db.borrow_mut() = Some(db.clone());
                Some(db)
            }
            Err(_) => {
                self.unusable.set(true);
                None
            }
        }
    }

    /// What the register holds for `key`, or `None` when nothing is recorded or the
    /// register cannot be used.
    pub async fn get(&self, key: &str) -> Option<RegisterEntry> {
        let db = self.open().await?;
        let result = async {
            let transaction = call(&db, "transaction", &[STORE.into(), "readonly".into()])?;
            let store = call(&transaction, "objectStore", &[STORE.into()])?;
            let request = call(&store, "get", &[key.into()])?;
            JsFuture::from(within_timeout(event_promise(
                &request,
                "success",
                true,
                &["error"],
            )))
            .await
        }
        .await;
        match result {
            Ok(value) => decode(&value),
            Err(_) => {
                self.unusable.set(true);
                None
            }
        }
    }

    /// Records `entry` for `key`, resolving when the transaction has committed. A failure
    /// or a timeout marks the register unusable; the caller's write stands.
    pub async fn put(&self, key: &str, entry: RegisterEntry) {
        let Some(db) = self.open().await else {
            return;
        };
        let result = async {
            let transaction = call(&db, "transaction", &[STORE.into(), "readwrite".into()])?;
            let store = call(&transaction, "objectStore", &[STORE.into()])?;
            let committed = within_timeout(event_promise(
                &transaction,
                "complete",
                false,
                &["error", "abort"],
            ));
            call(&store, "put", &[encode(entry), key.into()])?;
            JsFuture::from(committed).await
        }
        .await;
        if result.is_err() {
            self.unusable.set(true);
        }
    }
}

impl Default for Register {
    fn default() -> Register {
        Register::new()
    }
}

async fn open_db() -> Result<JsValue, JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let factory = get(&window, "indexedDB");
    if !factory.is_object() {
        return Err(JsValue::from_str("no indexedDB"));
    }
    let request = call(&factory, "open", &[DB.into(), JsValue::from_f64(1.0)])?;
    // The upgrade handler runs once, when the database is first created.
    let upgrade = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
        let db = get(&get(&event, "target"), "result");
        let _ = call(&db, "createObjectStore", &[STORE.into()]);
    });
    Reflect::set(
        &request,
        &JsValue::from_str("onupgradeneeded"),
        upgrade.as_ref(),
    )?;
    // `blocked` (another tab holds an older version open) is a timeout here, not a hang.
    let opened = within_timeout(event_promise(&request, "success", true, &["error"]));
    let result = JsFuture::from(opened).await;
    // Once per page, not per request: the handler lives as long as the open request does.
    upgrade.forget();
    result
}
