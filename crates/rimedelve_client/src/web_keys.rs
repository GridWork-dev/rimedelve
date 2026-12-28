//! Which key presses the page leaves to the browser. Pure:
//! the DOM event is read in `web.rs` and the decisions are made here, so each is tested on the
//! host.
//!
//! Two rules:
//!
//! - **Letters follow the physical key.** A `KeyboardEvent.code` of `KeyW` is the key in the QWERTY
//!   `w` position whatever the layout prints on it, so `w a s d` and the diagonals move the party
//!   on an AZERTY or a Dvorak keyboard the way they do on a QWERTY one. The page's key map
//!   (`keymap.rs`) goes by the physical key.
//! - **The game takes keys only when it has the focus, and browser shortcuts are left alone.**
//!   The game has the focus when the canvas is the focused element, or when nothing is (the
//!   document's body). Focus on anything else keeps its keys: a button, a link, a form field,
//!   an editable element, or a control inside a shadow tree (the event's whole `composedPath` is
//!   read, not only its target, because a shadow tree hides the control behind its host). A press
//!   with Ctrl, Meta or Alt is the browser's. In both cases the game neither acts on the key
//!   nor calls `preventDefault`, so Space still presses a focused button and Ctrl+R still reloads.

/// Whether an element that has the keyboard focus keeps the keys for itself: a button, a link,
/// a form field, or anything editable. `tag` is the element's tag name in any case.
pub fn element_takes_keys(tag: &str, editable: bool) -> bool {
    editable
        || matches!(
            tag.to_ascii_lowercase().as_str(),
            "button" | "a" | "input" | "textarea" | "select" | "summary"
        )
}

/// Whether the element that has the focus is one the game may take keys from: nothing, the
/// document's body or root, or the canvas. `active_tag` is its tag name (empty for none).
pub fn game_has_focus(active_tag: &str) -> bool {
    matches!(
        active_tag.to_ascii_lowercase().as_str(),
        "" | "body" | "html" | "canvas"
    )
}

/// Whether the game leaves a key press to the browser: a shortcut modifier is down, the focus is
/// not the canvas or the body, or any element on the event's composed path takes keys. `path` is
/// the (tag, editable) of each element of `composedPath()`.
pub fn leaves_to_browser<'a>(
    ctrl: bool,
    meta: bool,
    alt: bool,
    active_tag: &str,
    path: impl IntoIterator<Item = (&'a str, bool)>,
) -> bool {
    ctrl || meta
        || alt
        || !game_has_focus(active_tag)
        || path
            .into_iter()
            .any(|(tag, editable)| element_takes_keys(tag, editable))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_modifier_leaves_the_press_to_the_browser() {
        let path = [("body", false), ("html", false)];
        assert!(leaves_to_browser(true, false, false, "body", path));
        assert!(leaves_to_browser(false, true, false, "BODY", path));
        assert!(leaves_to_browser(false, false, true, "canvas", path));
        assert!(!leaves_to_browser(false, false, false, "body", path));
        assert!(!leaves_to_browser(false, false, false, "", path));
        assert!(!leaves_to_browser(
            false,
            false,
            false,
            "CANVAS",
            [("canvas", false), ("main", false), ("body", false)]
        ));
    }

    #[test]
    fn a_focused_button_link_or_field_keeps_its_keys() {
        for tag in ["BUTTON", "a", "INPUT", "textarea", "Select", "summary"] {
            // Focus on the control: it is not the canvas or the body.
            assert!(
                leaves_to_browser(false, false, false, tag, [(tag, false)]),
                "{tag}"
            );
        }
        assert!(leaves_to_browser(
            false,
            false,
            false,
            "div",
            [("div", true)]
        ));
    }

    #[test]
    fn focus_on_anything_but_the_canvas_or_the_body_keeps_its_keys() {
        // A focusable div, a custom element and a frame all keep their keys.
        for tag in ["div", "my-widget", "iframe", "video"] {
            assert!(!game_has_focus(tag), "{tag}");
            assert!(
                leaves_to_browser(false, false, false, tag, [(tag, false)]),
                "{tag}"
            );
        }
        assert!(game_has_focus(""));
        assert!(game_has_focus("BODY"));
        assert!(game_has_focus("html"));
        assert!(game_has_focus("canvas"));
    }

    #[test]
    fn a_control_in_a_shadow_tree_is_found_on_the_composed_path() {
        // The focused element looks harmless, but the event's path holds the field inside the
        // shadow tree: a control on the path keeps its keys.
        let path = [("input", false), ("my-widget", false), ("body", false)];
        assert!(leaves_to_browser(false, false, false, "body", path));
    }
}
