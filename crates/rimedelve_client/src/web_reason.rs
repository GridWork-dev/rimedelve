//! Why the page cannot draw, and where a visitor's words for it come from.
//!
//! When WebGPU is missing or cannot draw, `window.__rimedelve.gpu` says `unavailable: <reason>` and
//! the `#message` element says "WebGPU is required". This module adds the part a visitor needs: the
//! class of the problem and what to do. The classes are few on purpose (never a stack, never an
//! internal error string), and the choice of class is pure, so it is tested on the host without a
//! browser.
//!
//! The words are keys of the English table (`assets/text/en.txt`, `page.*`). The table is embedded,
//! so it is there before any file is fetched. The text that shows before the wasm has loaded cannot
//! come from it: that is written out in `web/index.html` and `web/shell.js`.

use rimedelve_ui::keys;
use rimedelve_ui::text::{Args, Strings};

thread_local! {
    /// The embedded English table, parsed once.
    static ENGLISH: Strings = Strings::english();
}

/// The English text of a key of the table (the key itself when the table lacks it, which a
/// test rules out for every key this module asks for).
pub fn text(key: &str) -> String {
    ENGLISH.with(|strings| strings.get(key, &Args::new()))
}

/// The headline of the page that cannot draw, shown in `#message`.
pub fn headline() -> String {
    text(keys::PAGE_HEADLINE)
}

/// What the game needs and where it runs: a current desktop Chrome or Edge. Firefox and Safari may
/// work but are not tested, phones and tablets are not supported. There is no link in it.
pub fn support() -> String {
    text(keys::PAGE_SUPPORT)
}

/// Shown on a device whose main pointer is a finger (a phone or a tablet).
pub fn touch_notice() -> String {
    text(keys::PAGE_TOUCH)
}

/// Shown when the page could not start for a reason of its own (a bad address, say).
pub fn start_failed() -> String {
    text(keys::PAGE_START_FAILED)
}

/// Shown when the game code stopped with an internal error after it had started.
pub fn crashed() -> String {
    text(keys::PAGE_CRASHED)
}

/// Shown when the browser has not answered a request for an adapter or a device after
/// [`GPU_ANSWER_LIMIT_MS`].
pub fn gpu_timeout() -> String {
    text(keys::PAGE_GPU_TIMEOUT)
}

/// How long the page waits for the browser to answer its request for an adapter and a device
/// before it says so. A slow machine can take seconds; twenty is a hung request.
pub const GPU_ANSWER_LIMIT_MS: i32 = 20_000;

/// The class of reason shown to a visitor. Each has a separate message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The page was opened over plain `http` on a name that is not `localhost`.
    InsecureContext,
    /// The browser has no `navigator.gpu`.
    NoWebGpu,
    /// The browser has WebGPU but gave no adapter, or no device.
    NoAdapter,
    /// The adapter is a software renderer that cannot draw the page's canvas.
    SoftwareAdapter,
    /// The canvas could not be drawn to (set-up failed, or the first frame failed on hardware).
    CanvasInvalid,
    /// The browser reported the device lost.
    DeviceLost,
    /// The device ran out of memory while the page's big resources were made.
    OutOfMemory,
}

/// What the page's set-up saw, before it becomes a [`Reason`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// `navigator.gpu` is undefined.
    NoNavigatorGpu,
    /// `requestAdapter` or `requestDevice` failed or returned nothing.
    NoAdapter,
    /// The surface could not be created or configured.
    CanvasSetup,
    /// The first frame failed. `device_lost` is true when the device was gone by then.
    FirstFrameFailed { device_lost: bool },
    /// The browser reported the device lost after set-up.
    DeviceLost,
    /// An out-of-memory error scope caught an error.
    OutOfMemory,
}

/// Chooses the reason a visitor is told. `secure_context` is `window.isSecureContext`;
/// `software_adapter` is the adapter report's `software` flag (false when there was no adapter).
pub fn classify(cause: Cause, secure_context: bool, software_adapter: bool) -> Reason {
    match cause {
        Cause::NoNavigatorGpu if !secure_context => Reason::InsecureContext,
        Cause::NoNavigatorGpu => Reason::NoWebGpu,
        Cause::NoAdapter => Reason::NoAdapter,
        Cause::CanvasSetup => Reason::CanvasInvalid,
        Cause::FirstFrameFailed { device_lost: true } | Cause::DeviceLost => Reason::DeviceLost,
        Cause::FirstFrameFailed { device_lost: false } if software_adapter => {
            Reason::SoftwareAdapter
        }
        Cause::FirstFrameFailed { device_lost: false } => Reason::CanvasInvalid,
        Cause::OutOfMemory => Reason::OutOfMemory,
    }
}

/// Maps an error an error scope caught to a cause, when the page has a message for it.
/// Only an out-of-memory error has one: a validation error is a bug the console shows, and
/// the first-frame check already turns it into [`Cause::FirstFrameFailed`].
pub fn cause_of_scope_error(error: &wgpu::Error) -> Option<Cause> {
    match error {
        wgpu::Error::OutOfMemory { .. } => Some(Cause::OutOfMemory),
        wgpu::Error::Validation { .. } | wgpu::Error::Internal { .. } => None,
    }
}

impl Reason {
    /// Every reason, in a fixed order.
    pub const ALL: [Reason; 7] = [
        Reason::InsecureContext,
        Reason::NoWebGpu,
        Reason::NoAdapter,
        Reason::SoftwareAdapter,
        Reason::CanvasInvalid,
        Reason::DeviceLost,
        Reason::OutOfMemory,
    ];

    /// A stable word for tests and for `window.__rimedelve.reason`.
    pub fn code(self) -> &'static str {
        match self {
            Reason::InsecureContext => "insecure-context",
            Reason::NoWebGpu => "no-webgpu",
            Reason::NoAdapter => "no-adapter",
            Reason::SoftwareAdapter => "software-adapter",
            Reason::CanvasInvalid => "canvas-invalid",
            Reason::DeviceLost => "device-lost",
            Reason::OutOfMemory => "out-of-memory",
        }
    }

    /// The last part of this reason's table keys: `page.reason.<name>` and `page.advice.<name>`.
    fn key_name(self) -> &'static str {
        match self {
            Reason::InsecureContext => "insecure_context",
            Reason::NoWebGpu => "no_webgpu",
            Reason::NoAdapter => "no_adapter",
            Reason::SoftwareAdapter => "software_adapter",
            Reason::CanvasInvalid => "canvas_invalid",
            Reason::DeviceLost => "device_lost",
            Reason::OutOfMemory => "out_of_memory",
        }
    }

    /// What is wrong, in one line a visitor can read.
    pub fn line(self) -> String {
        text(&format!("{}{}", keys::PAGE_REASON_PREFIX, self.key_name()))
    }

    /// What to do about it, in one line.
    pub fn advice(self) -> String {
        text(&format!("{}{}", keys::PAGE_ADVICE_PREFIX, self.key_name()))
    }
}

/// The reason a page start failed, as a short plain line: whitespace collapsed, cut at 200
/// characters, never a stack (the page's own error strings are one line already).
pub fn start_detail(message: &str) -> String {
    let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_without_navigator_gpu_in_an_insecure_context_is_told_to_open_https() {
        let reason = classify(Cause::NoNavigatorGpu, false, false);
        assert_eq!(reason, Reason::InsecureContext);
        assert!(reason.advice().contains("HTTPS"));
    }

    #[test]
    fn a_browser_without_navigator_gpu_in_a_secure_context_has_no_webgpu() {
        assert_eq!(
            classify(Cause::NoNavigatorGpu, true, false),
            Reason::NoWebGpu
        );
    }

    #[test]
    fn a_missing_adapter_or_device_is_its_own_reason() {
        assert_eq!(classify(Cause::NoAdapter, true, false), Reason::NoAdapter);
    }

    #[test]
    fn a_first_frame_that_failed_on_a_software_adapter_is_the_software_reason() {
        let cause = Cause::FirstFrameFailed { device_lost: false };
        assert_eq!(classify(cause, true, true), Reason::SoftwareAdapter);
        assert_eq!(classify(cause, true, false), Reason::CanvasInvalid);
    }

    #[test]
    fn a_device_lost_before_or_after_the_first_frame_is_one_reason() {
        let early = Cause::FirstFrameFailed { device_lost: true };
        assert_eq!(classify(early, true, true), Reason::DeviceLost);
        assert_eq!(classify(Cause::DeviceLost, true, false), Reason::DeviceLost);
    }

    #[test]
    fn a_failed_canvas_setup_is_the_canvas_reason() {
        assert_eq!(
            classify(Cause::CanvasSetup, true, false),
            Reason::CanvasInvalid
        );
    }

    #[test]
    fn an_out_of_memory_scope_error_maps_to_the_out_of_memory_reason() {
        let error = wgpu::Error::OutOfMemory {
            source: Box::new(std::fmt::Error),
        };
        assert_eq!(cause_of_scope_error(&error), Some(Cause::OutOfMemory));
        assert_eq!(
            classify(Cause::OutOfMemory, true, false),
            Reason::OutOfMemory
        );
    }

    #[test]
    fn a_validation_or_internal_scope_error_has_no_message_of_its_own() {
        let validation = wgpu::Error::Validation {
            source: Box::new(std::fmt::Error),
            description: "bad usage".into(),
        };
        let internal = wgpu::Error::Internal {
            source: Box::new(std::fmt::Error),
            description: "limit".into(),
        };
        assert_eq!(cause_of_scope_error(&validation), None);
        assert_eq!(cause_of_scope_error(&internal), None);
    }

    #[test]
    fn every_reason_has_its_own_code_and_line_and_plain_advice() {
        let table = Strings::english();
        for (i, a) in Reason::ALL.iter().enumerate() {
            for b in &Reason::ALL[i + 1..] {
                assert_ne!(a.code(), b.code());
                assert_ne!(a.line(), b.line());
            }
            // The words come from the table, not from the key standing in for a missing one.
            assert!(table.has(&format!("{}{}", keys::PAGE_REASON_PREFIX, a.key_name())));
            assert!(table.has(&format!("{}{}", keys::PAGE_ADVICE_PREFIX, a.key_name())));
            for text in [a.line(), a.advice()] {
                assert!(!text.is_empty());
                assert!(text.len() < 120, "{text:?} is too long for one line");
                assert!(!text.contains("::") && !text.contains("panicked"));
                assert!(!text.starts_with("page."), "{text:?} is a missing key");
                assert!(text.ends_with('.'));
            }
        }
    }

    #[test]
    fn the_page_words_are_in_the_table_and_name_the_supported_browsers() {
        assert_eq!(headline(), "WebGPU is required");
        // The support text names the supported browsers and has no link in it.
        assert!(support().contains("Chrome or Edge"));
        assert!(!support().contains("http"));
        assert!(touch_notice().contains("Phones and tablets"));
        for word in [start_failed(), crashed(), gpu_timeout()] {
            assert!(!word.starts_with("page."), "{word:?} is a missing key");
        }
        assert!(gpu_timeout().contains("did not answer"));
    }

    #[test]
    fn the_adapter_wait_is_twenty_seconds() {
        assert_eq!(GPU_ANSWER_LIMIT_MS, 20_000);
    }

    #[test]
    fn a_start_detail_is_one_short_line() {
        let long = format!("unknown level\n  {}", "x".repeat(500));
        let detail = start_detail(&long);
        assert!(!detail.contains('\n'));
        assert_eq!(detail.chars().count(), 200);
        assert_eq!(start_detail("  a   b "), "a b");
    }
}
