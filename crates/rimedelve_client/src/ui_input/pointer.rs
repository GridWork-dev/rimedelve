//! The pointer, as one stream for the window and the page.
//!
//! The native window and the browser page both turn what their platform sends (winit events, DOM
//! pointer and wheel events) into [`PointerEvent`]s, and [`UiSession::pointer_event`] is the one
//! place those reach the UI. The same gesture is therefore the same stream on both, whatever the
//! platform called it. Nothing here uses a platform's own types: a position is floored to a pixel,
//! a wheel delta is turned into lines, and a test can send either side's events without a window or
//! a browser.
//!
//! The page's listeners on the canvas are in `web_pointer.rs`; this is the part of the page's
//! pointer code that needs no browser.

use super::{UiSession, WHEEL_LINE_PX, physical_px};
use rimedelve_ui::input::{Button, Cursor, UiIntent};

/// What the pointer did, in the window's physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerEvent {
    /// Moved to this pixel (floored; far outside for a position that is not finite).
    Move { px: (i32, i32) },
    /// A button went down or up at the last position.
    Button { button: Button, pressed: bool },
    /// The wheel turned this many lines (positive down; may be a fraction).
    Wheel { lines: f32 },
    /// The pointer left the window or the canvas, or the browser cancelled it.
    Leave,
}

/// What a [`PointerEvent`] did to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PointerOutcome {
    /// The intents a press or a release produced (the client maps them with `effects`).
    pub intents: Vec<UiIntent>,
    /// The picture can have changed: draw a frame (the game does not step).
    pub redraw: bool,
}

impl UiSession {
    /// The one entry for the pointer: the window and the page both send their events here.
    ///
    /// A move redraws only when the pointer is over another cell or another part of the window,
    /// the wheel only when a whole line was due, leaving always (the hover goes), and a button
    /// always (a press or a release can open or close a panel).
    pub fn pointer_event(&mut self, event: PointerEvent) -> PointerOutcome {
        match event {
            PointerEvent::Move { px } => PointerOutcome {
                intents: Vec::new(),
                redraw: self.pointer_moved(px),
            },
            PointerEvent::Button { button, pressed } => PointerOutcome {
                intents: self.button(button, pressed),
                redraw: true,
            },
            PointerEvent::Wheel { lines } => PointerOutcome {
                intents: Vec::new(),
                redraw: self.wheel(lines),
            },
            PointerEvent::Leave => {
                self.leave();
                PointerOutcome {
                    intents: Vec::new(),
                    redraw: true,
                }
            }
        }
    }
}

/// The wheel of a native line delta: winit's y is positive away from the user (up), the UI's
/// lines are positive down.
pub fn wheel_lines_from_line_delta(y: f32) -> f32 {
    -y
}

/// The wheel of a native pixel delta (a trackpad): [`WHEEL_LINE_PX`] pixels are a line.
pub fn wheel_lines_from_pixel_delta(y: f64) -> f32 {
    -(y as f32) / WHEEL_LINE_PX
}

/// Lines one page of the wheel counts for (a browser's `deltaMode` 2).
pub const WHEEL_PAGE_LINES: f32 = 10.0;

/// The wheel of a DOM `WheelEvent`: `delta_mode` 0 is pixels, 1 lines and 2 pages, and a positive
/// `deltaY` is down, so no sign flip. Any other mode counts as pixels, as the DOM's default.
pub fn wheel_lines_from_dom(delta_mode: u32, delta_y: f64) -> f32 {
    match delta_mode {
        1 => delta_y as f32,
        2 => delta_y as f32 * WHEEL_PAGE_LINES,
        _ => delta_y as f32 / WHEEL_LINE_PX,
    }
}

/// A mouse button by its DOM `button` number (0 left, 1 middle, 2 right; the back and forward
/// buttons, 3 and 4, count as middle, as winit's `Back` and `Forward` do on the window).
pub fn button_from_dom(button: i16) -> Button {
    match button {
        0 => Button::Left,
        2 => Button::Right,
        _ => Button::Middle,
    }
}

/// The CSS `cursor` value for the UI's cursor: a hand over an enabled button or row, the arrow
/// elsewhere (the window's `set_cursor` follows the same hint).
pub fn css_cursor(cursor: Cursor) -> &'static str {
    match cursor {
        Cursor::Hand => "pointer",
        Cursor::Arrow => "default",
    }
}

/// Where the canvas is on the page and how big it is, in CSS pixels and in drawing pixels: what
/// turns a DOM position into a pixel of the frame. The drawing size is the canvas's `width` and
/// `height`; the CSS size is its box as `getBoundingClientRect` gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasBox {
    pub left: f64,
    pub top: f64,
    pub css_w: f64,
    pub css_h: f64,
    pub px_w: u32,
    pub px_h: u32,
}

impl CanvasBox {
    /// The frame pixel under a DOM `clientX`, `clientY`, floored. A box with no size puts every
    /// position far outside, so a click on it does nothing.
    pub fn px(&self, client_x: f64, client_y: f64) -> (i32, i32) {
        if !(self.css_w > 0.0 && self.css_h > 0.0) {
            return physical_px(f64::NAN, f64::NAN);
        }
        physical_px(
            (client_x - self.left) * f64::from(self.px_w) / self.css_w,
            (client_y - self.top) * f64::from(self.px_h) / self.css_h,
        )
    }
}

/// What a DOM pointer event was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomKind {
    Down,
    Up,
    Move,
    /// `pointerleave` or `pointercancel`.
    Leave,
}

/// The parts of a DOM `PointerEvent` the UI reads. A touchscreen sends the same events with
/// `touch` set (`pointerType` "touch"), so one listener serves the mouse, a pen and a finger.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DomPointer {
    pub kind: DomKind,
    pub client_x: f64,
    pub client_y: f64,
    /// The DOM `button` number (a move has -1).
    pub button: i16,
    /// `pointerType` was "touch".
    pub touch: bool,
    /// `isPrimary`: the first finger down. A second finger is ignored.
    pub primary: bool,
}

/// The stream a DOM pointer event stands for, on the canvas `canvas`. While the page is not
/// `focused` a press sends nothing, as in the window: the click that gives the page its focus must
/// not also press a button under the pointer.
///
/// A press (a mouse's or a finger's) is preceded by a move to its own position; a move to the
/// cell the pointer is already over changes nothing, so it is the window's stream with nothing
/// extra. A mouse's release is a button. A finger has no hover: its release is followed by a
/// leave, so no button stays lit under a finger that went up, and a cancel is a leave. A touch that
/// is not the primary finger sends nothing.
pub fn dom_pointer_events(ev: DomPointer, canvas: &CanvasBox, focused: bool) -> Vec<PointerEvent> {
    if ev.touch && !ev.primary {
        return Vec::new();
    }
    let px = canvas.px(ev.client_x, ev.client_y);
    // A finger is always the left button; a mouse says which.
    let button = if ev.touch {
        Button::Left
    } else {
        button_from_dom(ev.button)
    };
    match ev.kind {
        DomKind::Move => vec![PointerEvent::Move { px }],
        DomKind::Down if !focused => Vec::new(),
        // A press is preceded by the move to where it is, as in the window's stream. The position
        // is the press's own, so a press the page saw no move before still lands on the right cell.
        DomKind::Down => vec![
            PointerEvent::Move { px },
            PointerEvent::Button {
                button,
                pressed: true,
            },
        ],
        DomKind::Up if ev.touch => vec![
            PointerEvent::Button {
                button,
                pressed: false,
            },
            PointerEvent::Leave,
        ],
        DomKind::Up => vec![PointerEvent::Button {
            button,
            pressed: false,
        }],
        DomKind::Leave => vec![PointerEvent::Leave],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_input::effects;
    use rimedelve_game::{Game, PROVING_LEVEL, parse_level};
    use rimedelve_render::CellSize;
    use rimedelve_ui::input::Panel;

    const WINDOW: (u32, u32) = (1280, 800);
    const CELL: CellSize = CellSize { w: 8, h: 16 };

    fn game() -> Game {
        Game::new(parse_level(PROVING_LEVEL).expect("level")).expect("game")
    }

    /// The pixel in the middle of `needle` on the UI's text frame.
    fn px_of(session: &UiSession, frame: &crate::ui_host::Frame, needle: &str) -> (f64, f64) {
        let text = frame.ui.to_text(&session.host.atlas);
        let (row, line) = text
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(needle))
            .expect("the text is on the screen");
        let col = line[..line.find(needle).expect("found")].chars().count();
        let (cw, ch) = frame.grid.cell_px();
        (
            f64::from(col as u32 * cw + cw / 2) + 0.4,
            f64::from(row as u32 * ch + ch / 2) + 0.4,
        )
    }

    /// A session with the frame drawn, and the pixel of its menu button.
    fn session_with_menu_button() -> (UiSession, (f64, f64)) {
        let game = game();
        let mut session = UiSession::new();
        let frame = session.frame(&game, WINDOW, 1, CELL);
        let at = px_of(&session, &frame, "[menu]");
        (session, at)
    }

    /// The canvas as the page sizes it: its box is the window at 1 to 1, a little in from the
    /// page's corner.
    fn canvas() -> CanvasBox {
        CanvasBox {
            left: 10.0,
            top: 20.0,
            css_w: 1280.0,
            css_h: 800.0,
            px_w: 1280,
            px_h: 800,
        }
    }

    fn mouse(kind: DomKind, at: (f64, f64), button: i16) -> DomPointer {
        DomPointer {
            kind,
            client_x: at.0 + 10.0,
            client_y: at.1 + 20.0,
            button,
            touch: false,
            primary: true,
        }
    }

    fn finger(kind: DomKind, at: (f64, f64), primary: bool) -> DomPointer {
        DomPointer {
            kind,
            client_x: at.0 + 10.0,
            client_y: at.1 + 20.0,
            button: if kind == DomKind::Move { -1 } else { 0 },
            touch: true,
            primary,
        }
    }

    /// The gesture: move onto the menu button, press, release, then a wheel turn of 2 lines down,
    /// as winit would report it.
    fn window_gesture(at: (f64, f64)) -> Vec<PointerEvent> {
        vec![
            PointerEvent::Move {
                px: physical_px(at.0, at.1),
            },
            PointerEvent::Button {
                button: Button::Left,
                pressed: true,
            },
            PointerEvent::Button {
                button: Button::Left,
                pressed: false,
            },
            PointerEvent::Wheel {
                lines: wheel_lines_from_line_delta(-2.0),
            },
        ]
    }

    /// The same gesture as the page's listeners report it.
    fn page_gesture(at: (f64, f64)) -> Vec<PointerEvent> {
        let c = canvas();
        let mut out = Vec::new();
        out.extend(dom_pointer_events(mouse(DomKind::Move, at, -1), &c, true));
        out.extend(dom_pointer_events(mouse(DomKind::Down, at, 0), &c, true));
        out.extend(dom_pointer_events(mouse(DomKind::Up, at, 0), &c, true));
        out.push(PointerEvent::Wheel {
            lines: wheel_lines_from_dom(1, 2.0),
        });
        out
    }

    /// The stream without a move to the pixel the last move was already at: the press's own move
    /// is the same position the pointer was at, and changes nothing.
    fn without_repeated_moves(events: Vec<PointerEvent>) -> Vec<PointerEvent> {
        let mut out: Vec<PointerEvent> = Vec::new();
        let mut at = None;
        for event in events {
            if let PointerEvent::Move { px } = event {
                if at == Some(px) {
                    continue;
                }
                at = Some(px);
            }
            out.push(event);
        }
        out
    }

    #[test]
    fn a_mouse_press_carries_its_own_position() {
        // A press the page saw no move before still lands on the cell under it, and its release
        // does not need a move.
        let (mut session, at) = session_with_menu_button();
        let c = canvas();
        let down = dom_pointer_events(mouse(DomKind::Down, at, 0), &c, true);
        assert_eq!(
            down,
            [
                PointerEvent::Move {
                    px: physical_px(at.0, at.1)
                },
                PointerEvent::Button {
                    button: Button::Left,
                    pressed: true
                }
            ]
        );
        for event in down
            .into_iter()
            .chain(dom_pointer_events(mouse(DomKind::Up, at, 0), &c, true))
        {
            session.pointer_event(event);
        }
        session.frame(&game(), WINDOW, 1, CELL);
        assert_eq!(session.open_panels(), [Panel::Menu]);
    }

    #[test]
    fn the_native_window_and_the_page_send_the_same_pointer_events_for_the_same_gesture() {
        let (_, at) = session_with_menu_button();
        assert_eq!(window_gesture(at), without_repeated_moves(page_gesture(at)));
        // The same wheel by the other two DOM modes: 40 pixels are two lines, a page is ten.
        assert_eq!(wheel_lines_from_dom(0, 40.0), 2.0);
        assert_eq!(
            wheel_lines_from_pixel_delta(-40.0),
            wheel_lines_from_dom(0, 40.0)
        );
        assert_eq!(wheel_lines_from_dom(2, 1.0), WHEEL_PAGE_LINES);
        // And what the UI does with the one stream: it opens the menu on the click.
        let (mut session, at) = session_with_menu_button();
        let mut intents = Vec::new();
        let mut redraws = 0;
        for event in page_gesture(at) {
            let out = session.pointer_event(event);
            intents.extend(out.intents);
            redraws += usize::from(out.redraw);
        }
        assert!(
            redraws >= 3,
            "the move, the press and the release each redraw"
        );
        let frame = session.frame(&game(), WINDOW, 1, CELL);
        assert_eq!(session.open_panels(), [Panel::Menu]);
        assert!(
            effects(&intents).is_empty(),
            "opening a panel is no command"
        );
        assert!(frame.ui.to_text(&session.host.atlas).contains("resume"));
    }

    #[test]
    fn a_finger_is_a_left_click_with_no_hover_left_behind() {
        let (_, at) = session_with_menu_button();
        let c = canvas();
        let mut events = Vec::new();
        events.extend(dom_pointer_events(
            finger(DomKind::Down, at, true),
            &c,
            true,
        ));
        events.extend(dom_pointer_events(finger(DomKind::Up, at, true), &c, true));
        assert_eq!(
            events,
            [
                PointerEvent::Move {
                    px: physical_px(at.0, at.1)
                },
                PointerEvent::Button {
                    button: Button::Left,
                    pressed: true
                },
                PointerEvent::Button {
                    button: Button::Left,
                    pressed: false
                },
                PointerEvent::Leave,
            ]
        );
        // It opens the menu, as the mouse does, and the pointer is gone afterwards.
        let (mut session, at) = session_with_menu_button();
        for event in events {
            session.pointer_event(event);
        }
        session.frame(&game(), WINDOW, 1, CELL);
        assert_eq!(session.open_panels(), [Panel::Menu]);
        assert_eq!(session.pointer, None, "a lifted finger is not hovering");
        let _ = at;
    }

    #[test]
    fn a_second_finger_and_a_press_with_the_page_unfocused_send_nothing() {
        let (_, at) = session_with_menu_button();
        let c = canvas();
        for kind in [DomKind::Down, DomKind::Move, DomKind::Up] {
            assert!(dom_pointer_events(finger(kind, at, false), &c, true).is_empty());
        }
        assert!(dom_pointer_events(mouse(DomKind::Down, at, 0), &c, false).is_empty());
        assert!(dom_pointer_events(finger(DomKind::Down, at, true), &c, false).is_empty());
        // A release and a move still go through while unfocused: a press made before focus was
        // lost must be able to end.
        assert_eq!(
            dom_pointer_events(mouse(DomKind::Up, at, 0), &c, false).len(),
            1
        );
        assert_eq!(
            dom_pointer_events(mouse(DomKind::Move, at, -1), &c, false).len(),
            1
        );
    }

    #[test]
    fn a_cancel_or_a_leave_is_a_leave() {
        let (_, at) = session_with_menu_button();
        let c = canvas();
        assert_eq!(
            dom_pointer_events(mouse(DomKind::Leave, at, -1), &c, true),
            [PointerEvent::Leave]
        );
        assert_eq!(
            dom_pointer_events(finger(DomKind::Leave, at, true), &c, true),
            [PointerEvent::Leave]
        );
    }

    #[test]
    fn dom_positions_are_scaled_from_css_pixels_to_frame_pixels_and_floored() {
        // A canvas drawn at 1280 by 800 pixels but shown at half size: a CSS pixel is two frame
        // pixels, and the box's corner is the origin.
        let c = CanvasBox {
            left: 100.0,
            top: 50.0,
            css_w: 640.0,
            css_h: 400.0,
            px_w: 1280,
            px_h: 800,
        };
        assert_eq!(c.px(100.0, 50.0), (0, 0));
        assert_eq!(c.px(101.0, 51.0), (2, 2));
        assert_eq!(c.px(101.25, 50.5), (2, 1), "floored, never rounded");
        assert_eq!(c.px(99.75, 50.0).0, -1, "left of the box is outside");
        // A box with no size, or a position that is not a number, hits nothing.
        let empty = CanvasBox { css_w: 0.0, ..c };
        assert_eq!(empty.px(100.0, 50.0), (i32::MIN, i32::MIN));
        assert_eq!(c.px(f64::NAN, 0.0).0, i32::MIN);
    }

    #[test]
    fn dom_buttons_are_left_middle_and_right_and_the_rest_are_middle() {
        assert_eq!(button_from_dom(0), Button::Left);
        assert_eq!(button_from_dom(1), Button::Middle);
        assert_eq!(button_from_dom(2), Button::Right);
        assert_eq!(button_from_dom(3), Button::Middle);
        assert_eq!(button_from_dom(4), Button::Middle);
        assert_eq!(button_from_dom(-1), Button::Middle);
    }

    #[test]
    fn the_cursor_follows_the_hint() {
        assert_eq!(css_cursor(Cursor::Hand), "pointer");
        assert_eq!(css_cursor(Cursor::Arrow), "default");
        // Over the menu button the session's hint is the hand, and elsewhere the arrow, so the
        // page's CSS and the window's cursor both read it from the same place.
        let (mut session, at) = session_with_menu_button();
        assert_eq!(css_cursor(session.cursor()), "default");
        session.pointer_event(PointerEvent::Move {
            px: physical_px(at.0, at.1),
        });
        session.frame(&game(), WINDOW, 1, CELL);
        assert_eq!(css_cursor(session.cursor()), "pointer");
        session.pointer_event(PointerEvent::Leave);
        assert_eq!(css_cursor(session.cursor()), "default");
    }

    #[test]
    fn a_pointer_move_over_a_button_draws_a_frame_without_a_game_step() {
        let game = game();
        let state = crate::state_hex(&game);
        let sim = crate::hash_hex(&game);
        let (mut session, at) = session_with_menu_button();
        let out = session.pointer_event(PointerEvent::Move {
            px: physical_px(at.0, at.1),
        });
        assert!(out.redraw, "the hover changed the picture");
        assert!(out.intents.is_empty());
        // The same cell again changes nothing, so no frame is asked for.
        let out = session.pointer_event(PointerEvent::Move {
            px: physical_px(at.0 + 1.0, at.1),
        });
        assert!(!out.redraw);
        assert_eq!(crate::state_hex(&game), state);
        assert_eq!(crate::hash_hex(&game), sim);
    }

    #[test]
    fn a_click_with_no_layout_does_nothing() {
        let mut session = UiSession::new();
        for event in window_gesture((5.0, 5.0)) {
            let out = session.pointer_event(event);
            assert!(out.intents.is_empty());
        }
        assert!(session.open_panels().is_empty());
    }
}
