//! The camera and the keys: movement keys that follow the camera, the two keys that turn it, and
//! the marker that shows which way it faces.
//!
//! "Up" always moves away from the viewer on screen, whichever way the camera faces. Only the
//! client's keys work like that: a movement key means a direction on the screen (`w` is up, `d` is
//! right), which is turned into the world's compass direction before a `Command` is built. The
//! game's commands, its scripts and its replays always name world directions.
//!
//! In play the key map does this (`KeyMap::action_for` in `keymap.rs`), at the
//! `keymap::Orientation` the native window sets from the scene's camera before it routes a key
//! (`UiSession::set_orientation`), so the command the window gets is already a world direction.
use rimedelve_render::scene::follow::Orientation;
use rimedelve_render::scene::turn::TurnDir;

/// The camera turn a key asks for: `[` a quarter turn counter-clockwise, `]` clockwise (seen from
/// above). They are not actions of the key map, so the key panel does not list them.
pub fn turn_for_key(name: &str) -> Option<TurnDir> {
    match name {
        "[" => Some(TurnDir::Left),
        "]" => Some(TurnDir::Right),
        _ => None,
    }
}

/// The compass marker the scene's panel shows: which world direction is up the screen, as two
/// characters (`^N`, `^E`, `^S`, `^W`).
pub fn compass_marker(orientation: Orientation) -> &'static str {
    match orientation {
        Orientation::Deg0 => "^N",
        Orientation::Deg90 => "^E",
        Orientation::Deg180 => "^S",
        Orientation::Deg270 => "^W",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_turn_keys_and_the_marker() {
        assert_eq!(turn_for_key("["), Some(TurnDir::Left));
        assert_eq!(turn_for_key("]"), Some(TurnDir::Right));
        for other in ["w", "q", "e", "[]", "", "ArrowLeft", "Tab", "{", "}"] {
            assert_eq!(turn_for_key(other), None, "{other:?}");
        }
        // the marker names the world direction up the screen, which is what the keys use
        for (k, want) in ["^N", "^E", "^S", "^W"].iter().enumerate() {
            let o = Orientation::from_index(k as u8);
            assert_eq!(compass_marker(o), *want);
        }
    }
}
