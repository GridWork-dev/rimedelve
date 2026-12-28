//! The browser store: `localStorage`, one key per slot holding both generations, a Web
//! Lock around the revision check and the write, and a queued, asynchronous completion.
//!
//! The slot logic (the revision check, the two generations, the size limit, no temporary
//! key) is `rimedelve_save::store::SlotValues`, shared with the in-memory store and tested
//! natively; this file is the part that touches the page: [`LocalKv`] over
//! `window.localStorage`, and [`WebStore`], which queues a write behind
//! `navigator.locks.request(name, callback)`. The check of the stored revision and the
//! `setItem` both run inside that one exclusive lock, named for the slot, so two tabs that
//! read revision N cannot both write: the second finds N+1 and is rejected as stale.
//!
//! `navigator.locks` is reached through `js_sys::Reflect`, not `web_sys::LockManager`:
//! web-sys 0.3.107 gates the lock API behind `--cfg=web_sys_unstable_apis`, a build-wide
//! flag, and a missing `navigator.locks` is then a plain undefined check. Where it is
//! missing the protocol is **best-effort**: the write runs without exclusion, the store
//! says so ([`StoreWarning::NoWebLocks`]), and a `storage` event from another tab is
//! reported ([`StoreWarning::SecondWriterSeen`]) after the fact.
//!
//! A write never completes inside `begin_write`: the lock callback (or, without locks, a
//! zero-delay timer) runs it later and calls the completion hook, so a caller can never
//! mistake a queued write for a finished one.
//!
//! **The revision register.** A lock alone is not enough. Each tab's `localStorage` view is
//! updated by the browser asynchronously, so the tab that gets a slot's lock right after
//! another tab's write can still read the old revision and let a stale write win. The
//! latest revision of every key is therefore also kept in IndexedDB, whose transactions are
//! coherent across tabs ([`crate::store_web_register`]): inside the lock a job reads it,
//! takes the greater of it and the stored text's revision, and, after the write, commits
//! the new revision before it releases the lock. Without IndexedDB the store runs on the
//! text alone and warns ([`StoreWarning::NoRevisionRegister`]).

use crate::store_web_register::{Register, delay};
use rimedelve_save::store::{
    Key, RegisterEntry, SlotValues, Store, StoreError, StoreWarning, WriteId,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;

fn get(object: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(object, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// What `navigator.storage.persist()` said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persist {
    /// Asked, no answer yet.
    Pending,
    /// The browser will not evict the origin's storage without asking the user. A grant
    /// does not reserve capacity.
    Granted,
    Denied,
    /// This browser has no `navigator.storage.persist`.
    Unavailable,
}

impl Persist {
    pub fn as_str(self) -> &'static str {
        match self {
            Persist::Pending => "pending",
            Persist::Granted => "granted",
            Persist::Denied => "denied",
            Persist::Unavailable => "unavailable",
        }
    }
}

/// How an error from `setItem` and friends maps onto the store's typed errors.
fn classify(error: &JsValue) -> StoreError {
    let name = get(error, "name").as_string().unwrap_or_default();
    let message = get(error, "message").as_string().unwrap_or_default();
    match name.as_str() {
        "QuotaExceededError" | "NS_ERROR_DOM_QUOTA_REACHED" => StoreError::Quota,
        "SecurityError" | "NotAllowedError" => StoreError::Denied,
        _ if message.to_lowercase().contains("quota") => StoreError::Quota,
        _ => StoreError::Io(format!("{name}: {message}")),
    }
}

/// `window.localStorage` as a [`rimedelve_save::store::KvStorage`]. The getter is read on every
/// call, because it can throw (private mode, blocked site data) and can start throwing
/// later; each such case is `StoreError::Denied`.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalKv;

impl LocalKv {
    fn storage() -> Result<web_sys::Storage, StoreError> {
        web_sys::window()
            .ok_or(StoreError::Denied)?
            .local_storage()
            .map_err(|_| StoreError::Denied)?
            .ok_or(StoreError::Denied)
    }
}

impl rimedelve_save::store::KvStorage for LocalKv {
    fn get(&self, key: &str) -> Result<Option<String>, StoreError> {
        LocalKv::storage()?.get_item(key).map_err(|e| classify(&e))
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), StoreError> {
        LocalKv::storage()?
            .set_item(key, value)
            .map_err(|e| classify(&e))
    }

    fn remove(&mut self, key: &str) -> Result<(), StoreError> {
        LocalKv::storage()?
            .remove_item(key)
            .map_err(|e| classify(&e))
    }

    fn names(&self) -> Result<Vec<String>, StoreError> {
        let storage = LocalKv::storage()?;
        let n = storage.length().map_err(|e| classify(&e))?;
        let mut names = Vec::new();
        for i in 0..n {
            if let Some(name) = storage.key(i).map_err(|e| classify(&e))? {
                names.push(name);
            }
        }
        Ok(names)
    }
}

#[derive(Default)]
struct Shared {
    next: u64,
    done: BTreeMap<WriteId, Result<u64, StoreError>>,
    warnings: Vec<StoreWarning>,
    persist: Option<Persist>,
    queued: usize,
    on_complete: Option<Rc<dyn Fn()>>,
    /// Whether writes are serialised by a Web Lock right now. It starts true where
    /// `navigator.locks` exists and turns false for good the first time a lock request
    /// fails (synchronously or by rejection) and a job runs without one.
    locks_ok: bool,
}

/// Records that a job had to run without a Web Lock: the mode is best-effort from now on,
/// and the store says so.
fn lose_locks(shared: &Rc<RefCell<Shared>>) {
    let mut s = shared.borrow_mut();
    s.locks_ok = false;
    if !s.warnings.contains(&StoreWarning::NoWebLocks) {
        s.warnings.push(StoreWarning::NoWebLocks);
    }
}

/// The browser [`Store`].
pub struct WebStore {
    values: Rc<RefCell<SlotValues<LocalKv>>>,
    shared: Rc<RefCell<Shared>>,
    /// `navigator.locks`, or `None` where it is missing (best-effort).
    locks: Option<JsValue>,
    /// The coherent revision register (IndexedDB).
    register: Rc<Register>,
}

impl WebStore {
    /// Opens the store, asks the browser for persistent storage and, where Web Locks are
    /// missing, starts watching `storage` events from other tabs.
    pub fn new() -> WebStore {
        let window = web_sys::window();
        let navigator = window.as_ref().map(|w| JsValue::from(w.navigator()));
        let locks = navigator
            .as_ref()
            .map(|n| get(n, "locks"))
            .filter(|l| l.is_object() && get(l, "request").is_function());
        let shared = Rc::new(RefCell::new(Shared {
            next: 1,
            locks_ok: locks.is_some(),
            ..Shared::default()
        }));
        if locks.is_none() {
            shared.borrow_mut().warnings.push(StoreWarning::NoWebLocks);
            if let Some(window) = &window {
                watch_storage_events(window, &shared);
            }
        }
        if let Some(navigator) = &navigator {
            request_persistence(navigator, &shared);
        } else {
            shared.borrow_mut().persist = Some(Persist::Unavailable);
        }
        WebStore {
            values: Rc::new(RefCell::new(SlotValues::new(LocalKv))),
            shared,
            locks,
            register: Rc::new(Register::new()),
        }
    }

    /// Whether writes are serialised by a Web Lock (otherwise best-effort). This follows
    /// what happened, not what was found at startup: a lock request that failed turns it
    /// false.
    pub fn has_web_locks(&self) -> bool {
        self.shared.borrow().locks_ok
    }

    /// The answer to the persistence request.
    pub fn persist(&self) -> Persist {
        self.shared.borrow().persist.unwrap_or(Persist::Pending)
    }

    /// Writes begun and not yet completed.
    pub fn queued(&self) -> usize {
        self.shared.borrow().queued
    }

    /// Sets the function called after every write completes (successfully or not), so the
    /// owner can poll and react without a timer.
    pub fn set_on_complete(&self, hook: Rc<dyn Fn()>) {
        self.shared.borrow_mut().on_complete = Some(hook);
    }
}

impl Default for WebStore {
    fn default() -> WebStore {
        WebStore::new()
    }
}

fn request_persistence(navigator: &JsValue, shared: &Rc<RefCell<Shared>>) {
    let storage = get(navigator, "storage");
    let persist = get(&storage, "persist");
    let promise = persist
        .dyn_ref::<js_sys::Function>()
        .and_then(|f| f.call0(&storage).ok())
        .and_then(|p| p.dyn_into::<js_sys::Promise>().ok());
    let Some(promise) = promise else {
        shared.borrow_mut().persist = Some(Persist::Unavailable);
        return;
    };
    shared.borrow_mut().persist = Some(Persist::Pending);
    let shared = shared.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let answer = match JsFuture::from(promise).await {
            Ok(v) if v.is_truthy() => Persist::Granted,
            _ => Persist::Denied,
        };
        shared.borrow_mut().persist = Some(answer);
    });
}

fn watch_storage_events(window: &web_sys::Window, shared: &Rc<RefCell<Shared>>) {
    let shared = shared.clone();
    let handler = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
        // Only another document's writes fire this event in this one.
        let Some(name) = get(&event, "key").as_string() else {
            return;
        };
        let Some(key) = Key::from_web_name(&name) else {
            return;
        };
        let warning = StoreWarning::SecondWriterSeen { key: key.name() };
        let mut shared = shared.borrow_mut();
        if !shared.warnings.contains(&warning) {
            shared.warnings.push(warning);
        }
    });
    let _ = window.add_event_listener_with_callback("storage", handler.as_ref().unchecked_ref());
    handler.forget();
}

/// A queued job: it returns the future that does the work. The Web Lock is held until that
/// future finishes.
type Job = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()>>>>;

impl WebStore {
    /// Runs `job` later, behind the Web Lock named `lock_name` if there is one, else on a
    /// zero-delay timer (best-effort). With a lock, the lock is held until the job's future
    /// is done: the revision register's commit is part of the critical section.
    fn schedule(&self, lock_name: &str, job: Job) {
        // Whichever path gets there first takes the job; the others find it gone.
        let cell: Rc<RefCell<Option<Job>>> = Rc::new(RefCell::new(Some(job)));
        let take = {
            let cell = cell.clone();
            move || cell.borrow_mut().take()
        };
        if let Some(locks) = &self.locks {
            let in_lock = {
                let take = take.clone();
                Closure::once_into_js(move |_lock: JsValue| -> JsValue {
                    match take() {
                        // Returning the promise is what keeps the lock held.
                        Some(job) => wasm_bindgen_futures::future_to_promise(async move {
                            job().await;
                            Ok(JsValue::UNDEFINED)
                        })
                        .into(),
                        None => JsValue::UNDEFINED,
                    }
                })
            };
            let request = get(locks, "request");
            let promise = request
                .dyn_ref::<js_sys::Function>()
                .and_then(|f| f.call2(locks, &JsValue::from_str(lock_name), &in_lock).ok())
                .and_then(|p| p.dyn_into::<js_sys::Promise>().ok());
            if let Some(promise) = promise {
                // A lock request the browser rejects (a sandboxed frame) must not strand the
                // write: it runs best-effort, and the store says so.
                let shared = self.shared.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    if JsFuture::from(promise).await.is_err() {
                        lose_locks(&shared);
                        if let Some(job) = take() {
                            job().await;
                        }
                    }
                });
                return;
            }
            // The request itself failed (it threw, or `request` is not a function): the
            // job runs without the lock, and the mode and the warning say so.
            lose_locks(&self.shared);
        }
        // No usable lock: run it on a timer, with the same asynchronous completion.
        if let Some(window) = web_sys::window() {
            let after_timer = Closure::once_into_js(move || {
                if let Some(job) = take() {
                    wasm_bindgen_futures::spawn_local(job());
                }
            });
            if let Some(function) = after_timer.dyn_ref::<js_sys::Function>() {
                let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(function, 0);
            }
        }
    }
}

impl Store for WebStore {
    fn read(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.values.borrow().read(key)
    }

    fn read_backup(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.values.borrow().read_backup(key)
    }

    fn begin_write(&mut self, key: &str, text: &str, expect_revision: Option<u64>) -> WriteId {
        let text = text.to_string();
        self.enqueue(key, move |cx| {
            Box::pin(async move {
                let web = Key::parse(&cx.key)?.web_name();
                // The coherent revision, then the check and the setItem, then the commit of
                // the new revision: all inside the one lock.
                let known = cx.entry(&web).await;
                let new =
                    cx.values
                        .borrow_mut()
                        .write_known(&cx.key, &text, known, expect_revision)?;
                // Live replaces any tombstone: the slot is a campaign again.
                cx.register.put(&web, RegisterEntry::Live(new)).await;
                Ok(new)
            })
        })
    }

    fn poll_write(&mut self, id: WriteId) -> Option<Result<u64, StoreError>> {
        self.shared.borrow_mut().done.remove(&id)
    }

    fn begin_remove(&mut self, key: &str, expect_revision: Option<u64>) -> WriteId {
        // The same lock and the same revision check as a write.
        self.enqueue(key, move |cx| {
            Box::pin(async move {
                let web = Key::parse(&cx.key)?.web_name();
                let known = cx.entry(&web).await;
                let plan = cx
                    .values
                    .borrow()
                    .plan_remove(&cx.key, known, expect_revision)?;
                if plan.present {
                    // The tombstone first, then the text: a failure in between (or a
                    // register that cannot be reached) never leaves the register claiming a
                    // revision for a slot with no text, which would turn every later
                    // writer away for good. The tombstone stays until the next write.
                    cx.register
                        .put(&web, RegisterEntry::Removed(plan.revision))
                        .await;
                    cx.values.borrow_mut().finish_remove(&cx.key)?;
                }
                Ok(plan.revision)
            })
        })
    }

    fn keys(&self) -> Result<Vec<String>, StoreError> {
        self.values.borrow().keys()
    }

    fn warnings(&self) -> Vec<StoreWarning> {
        let mut warnings = self.shared.borrow().warnings.clone();
        if self.register.is_unusable() {
            warnings.push(StoreWarning::NoRevisionRegister);
        }
        warnings
    }

    fn mark_refused(&mut self, key: &str, revision: Option<u64>) {
        self.values.borrow_mut().mark_refused(key, revision);
    }
}

/// What a queued job gets to work with.
struct JobContext {
    key: String,
    values: Rc<RefCell<SlotValues<LocalKv>>>,
    register: Rc<Register>,
}

/// How long a register entry that vouches for a revision may be believed over text that is
/// not there, in steps of [`HEAL_STEP_MS`].
const HEAL_STEPS: u32 = 10;
const HEAL_STEP_MS: i32 = 25;

impl JobContext {
    /// The register's entry for `web`, reconciled with the text being absent.
    ///
    /// A `Live(N)` entry over a slot with no text is one of two things: another tab's write
    /// that this tab's `localStorage` view has not caught up with yet (a moment), or text
    /// that was cleared without the register (the user cleared site data in one place, a
    /// removal that could not reach the register): the second must not turn writers away
    /// for good. So the text gets a short while to show up; if it does not, the entry is
    /// void for this job and the write that follows replaces it.
    async fn entry(&self, web: &str) -> Option<RegisterEntry> {
        let entry = self.register.get(web).await;
        if !matches!(entry, Some(RegisterEntry::Live(_))) {
            return entry;
        }
        for _ in 0..HEAL_STEPS {
            if !matches!(self.values.borrow().read(&self.key), Ok(None)) {
                return entry;
            }
            delay(HEAL_STEP_MS).await;
        }
        if matches!(self.values.borrow().read(&self.key), Ok(None)) {
            None
        } else {
            entry
        }
    }
}

type JobFuture = Pin<Box<dyn Future<Output = Result<u64, StoreError>>>>;

impl WebStore {
    /// Queues `job` (a write or a removal of `key`) behind the slot's Web Lock; its
    /// completion arrives through `poll_write`.
    fn enqueue(
        &mut self,
        key: &str,
        job: impl FnOnce(JobContext) -> JobFuture + 'static,
    ) -> WriteId {
        let id = {
            let mut shared = self.shared.borrow_mut();
            let id = WriteId(shared.next);
            shared.next += 1;
            shared.queued += 1;
            id
        };
        let lock_name = match Key::parse(key) {
            Ok(k) => format!("rimedelve:lock:{}", k.web_name()),
            Err(_) => "rimedelve:lock:invalid".to_string(),
        };
        let cx = JobContext {
            key: key.to_string(),
            values: self.values.clone(),
            register: self.register.clone(),
        };
        let shared = self.shared.clone();
        self.schedule(
            &lock_name,
            Box::new(move || {
                Box::pin(async move {
                    // The revision check and the setItem (or the removal), and the commit
                    // of the register, inside the one lock.
                    let result = job(cx).await;
                    let hook = {
                        let mut shared = shared.borrow_mut();
                        shared.done.insert(id, result);
                        shared.queued = shared.queued.saturating_sub(1);
                        shared.on_complete.clone()
                    };
                    if let Some(hook) = hook {
                        hook();
                    }
                })
            }),
        );
        id
    }
}
