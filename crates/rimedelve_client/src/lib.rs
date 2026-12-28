//! Client glue shared by the native binary, the headless CLI and the browser build.

pub mod cli;
#[cfg(not(target_arch = "wasm32"))]
pub mod native;
// The settlement mode, its script and the tick feeder, pure on every target; the window and the
// page that draw it are `native/settlement_window.rs` and `web/settlement_page.rs`.
pub mod settlement;
// Pictures of settled frames drawn on a manual clock (native).
#[cfg(not(target_arch = "wasm32"))]
pub mod capture;
#[cfg(target_arch = "wasm32")]
pub mod web;
// The docked frame that the window, the page, the pictures and the headless dump share: the world
// above the HUD, and the text and font it needs.
pub mod ui_host;
// The UI session of the window and the page: pointer and key routing. Pure on every target.
pub mod ui_input;
// The key map (physical keys, screen-relative movement, rebinding) and the settings the panels
// change. Pure on every target.
pub mod keymap;
pub mod settings_ctl;
// The window's settings: the player's settings document, or memory for a run that must not touch
// the disk. The page has its own, in `web_save`.
#[cfg(not(target_arch = "wasm32"))]
pub mod settings_native;
// The page's pointer listeners (the pure part is `ui_input`'s).
#[cfg(target_arch = "wasm32")]
pub mod web_pointer;
// The page's key rules, and in `web_reason` what it tells a visitor when it cannot draw, are pure
// on every target; the page glue that uses them is wasm only.
pub mod web_keys;
// Movement keys and camera turns: which way a screen direction points on the map.
pub mod camera_keys;
// The scene window's turn clock (a queued turn runs on its own).
pub mod turn_driver;
#[cfg(target_arch = "wasm32")]
pub mod web_lifecycle;
pub mod web_reason;
#[cfg(target_arch = "wasm32")]
pub mod web_shell;
// The stores. The native one writes files through `std::fs`, behind a trait the tests replace; the
// browser one and its page glue (`window.__rimedelve.save`, the banner) are wasm only.
#[cfg(not(target_arch = "wasm32"))]
pub mod store_native;
#[cfg(target_arch = "wasm32")]
pub mod store_web;
#[cfg(target_arch = "wasm32")]
pub mod store_web_register;
#[cfg(target_arch = "wasm32")]
pub mod web_save;
// The counter of uncaptured GPU errors.
#[cfg(target_arch = "wasm32")]
pub mod web_gpu_errors;

use rimedelve_game::{Command, Game, GameError, Level, parse_script, replay};
use rimedelve_render::{Camera, CellBuffer, compose_world_view, view_for};

/// Plays `script` on a fresh game and returns the final state. A level of more than one floor (the
/// authored `ruin`) starts as a ruin descent: the cold has settled in and sealed the doors, the
/// party is villagers with the standard torch, and every cache, relic and enemy is present.
pub fn play_script(level: Level, script: &str) -> Result<Game, GameError> {
    if level.floors > 1 {
        return play_ruin_script(level, script);
    }
    replay(level, &parse_script(script)).map(|(game, _events)| game)
}

/// [`play_script`] on a ruin (`--level ruin`): one descent by the standard rules, with no campaign
/// and nothing opened by an earlier descent.
fn play_ruin_script(level: Level, script: &str) -> Result<Game, GameError> {
    let rules = rimedelve_game::Rules::standard()?;
    let opened = rimedelve_game::Opened::default();
    let mut game = Game::ruin_descent(level, rules, rimedelve_game::PartyKind::Villagers, &opened)?;
    for cmd in parse_script(script) {
        game.apply(cmd);
    }
    Ok(game)
}

/// The embedded level called `name`, parsed: a single-floor level by
/// `rimedelve_game::embedded_level`, or the authored `ruin`, which is several files and so not in
/// that function.
pub fn embedded_parsed(name: &str) -> Option<Result<Level, String>> {
    if name == "ruin" {
        return Some(rimedelve_world::ruin_level().map_err(|e| e.to_string()));
    }
    rimedelve_game::embedded_level(name)
        .map(|text| rimedelve_game::parse_level(text).map_err(|e| e.to_string()))
}

/// The world view of `game` on a `cols x rows` grid, the last three rows the panel.
pub fn frame_cells(game: &Game, cols: u16, rows: u16) -> CellBuffer {
    frame_cells_at(game, cols, rows, None)
}

/// [`frame_cells`] with the camera pinned to a world cell, the one at the top-left of the
/// world area, instead of following the party. `None` follows the party.
pub fn frame_cells_at(game: &Game, cols: u16, rows: u16, camera: Option<(i32, i32)>) -> CellBuffer {
    let mut view = view_for(game, cols, rows);
    if let Some((x, y)) = camera {
        view.camera = Camera { x, y };
    }
    compose_world_view(game, &view)
}

/// The text of [`frame_cells`].
pub fn frame_text(game: &Game, cols: u16, rows: u16) -> String {
    frame_cells(game, cols, rows).to_text()
}

/// The cell checksum as 16 lowercase hex digits: the colour half of a frame.
pub fn cells_hex(cells: &CellBuffer) -> String {
    format!("{:016x}", cells.checksum())
}

/// The sim hash as 16 lowercase hex digits.
pub fn hash_hex(game: &Game) -> String {
    format!("{:016x}", game.sim().hash())
}

/// The game state hash (`Game::state_hash`) as 16 lowercase hex digits: the
/// rules, the sim and everything the sim does not hold.
pub fn state_hex(game: &Game) -> String {
    format!("{:016x}", game.state_hash())
}

/// The build stamp: the short git sha the build was made from, or `dev` when
/// `RIMEDELVE_BUILD_STAMP` was not set at build time or was not a lowercase hex sha. There is no
/// timestamp, so the same commit gives the same bytes. The browser build publishes it as
/// `window.__rimedelve.build` and on the page's `<html data-build>`.
pub const BUILD_STAMP: &str = stamp_from(option_env!("RIMEDELVE_BUILD_STAMP"));

/// What [`BUILD_STAMP`] makes of the raw build variable. A lowercase hex sha of 7 to 40 digits
/// stays, also with the suffix `-dirty`, which marks a tree with uncommitted changes. Anything else
/// (unset, empty, a stray word, a newline) is `dev`.
pub const fn stamp_from(raw: Option<&'static str>) -> &'static str {
    match raw {
        Some(stamp) if is_stamp(stamp.as_bytes()) => stamp,
        _ => "dev",
    }
}

const DIRTY_SUFFIX: &[u8] = b"-dirty";

const fn is_stamp(bytes: &[u8]) -> bool {
    // The sha part is everything before an optional `-dirty`.
    let mut sha_len = bytes.len();
    if bytes.len() > DIRTY_SUFFIX.len() {
        let start = bytes.len() - DIRTY_SUFFIX.len();
        let mut i = 0;
        let mut dirty = true;
        while i < DIRTY_SUFFIX.len() {
            if bytes[start + i] != DIRTY_SUFFIX[i] {
                dirty = false;
            }
            i += 1;
        }
        if dirty {
            sha_len = start;
        }
    }
    // (a range's `contains` is not const, so a match)
    if !matches!(sha_len, 7..=40) {
        return false;
    }
    let mut i = 0;
    while i < sha_len {
        if !matches!(bytes[i], b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether a WebGPU adapter is a software renderer rather than real graphics hardware.
///
/// The inputs are the fields of the browser's `GPUAdapterInfo`. A fallback adapter is
/// always software. Otherwise the vendor, architecture or description must name a known
/// software rasteriser (SwiftShader, llvmpipe, lavapipe, softpipe, WARP, "software" or
/// "Basic Render"). Whole words are matched, so a name that merely contains `warp` does not count.
pub fn is_software_adapter(
    is_fallback: bool,
    vendor: &str,
    architecture: &str,
    description: &str,
) -> bool {
    if is_fallback {
        return true;
    }
    let text = format!("{vendor} {architecture} {description}").to_lowercase();
    if text.contains("basic render") {
        return true;
    }
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            matches!(
                word,
                "swiftshader" | "llvmpipe" | "lavapipe" | "softpipe" | "software" | "warp"
            )
        })
}

/// What a key press means to the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Command(Command),
    /// Step the cell size along the zoom list: positive zooms in.
    Zoom(i32),
    /// Open the pause menu (Escape). Quit is a row of that menu, asked twice.
    OpenMenu,
}

/// Maps a key name to its action with the default key map and north up the screen, for a caller
/// that knows a key by name only, such as the settlement window. `name` is a DOM
/// `KeyboardEvent.key` value: a character such as `"w"` or `" "`, or a name such as `"ArrowUp"`.
/// Letters match in either case. In a descent the window and the page use the player's own
/// [`keymap::KeyMap`] instead, with a key's physical code.
///
/// `w a s d` and the arrow keys move north, west, south and east. The corners of the QWE / ASD /
/// ZXC block move diagonally, each toward its side: `q` north-west, `e` north-east, `z`
/// south-west, `c` south-east. `x` is unmapped. Space waits, T toggles thermal sight, U climbs out
/// (on the entrance only), F thaws, `+` or `=` zooms in, `-` or `_` zooms out and Escape opens the
/// pause menu.
pub fn action_for_key(name: &str) -> Option<KeyAction> {
    keymap::KeyMap::default().action_for(
        &keymap::KeyInput::from_name(name),
        keymap::Orientation::NORTH_UP,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimedelve_game::{Compass, SCAFFOLD_LEVEL, parse_level};

    // The authored ruin through `play_script` and `embedded_parsed`.
    #[test]
    fn embedded_loader_knows_the_ruin_and_single_floor_maps() {
        let ruin = embedded_parsed("ruin").expect("a name").expect("parses");
        assert_eq!(ruin.floors, 3);
        let grey = embedded_parsed("grey-box")
            .expect("a name")
            .expect("parses");
        assert_eq!(grey.floors, 1);
        assert!(embedded_parsed("nowhere").is_none());
    }

    #[test]
    fn a_script_on_the_ruin_walks_down_the_stairs_and_back() {
        let ruin = embedded_parsed("ruin").expect("a name").expect("parses");
        // From the start (4, 12) sixteen steps east put the party on the stair `>` (20, 12) of
        // floor 1: it arrives on floor 2's `<`.
        let down = play_script(ruin.clone(), &"d".repeat(16)).expect("plays");
        assert_eq!(down.floor(), 1);
        // One step off and one on again goes back up, to floor 1's `>`.
        let up = play_script(ruin.clone(), &format!("{}ad", "d".repeat(16))).expect("plays");
        assert_eq!(up.floor(), 0);
        // The climb works on the entrance (one step west of the start) and only there.
        let elsewhere = play_script(ruin.clone(), "u").expect("plays");
        assert_eq!(elsewhere.outcome(), rimedelve_game::Outcome::Ongoing);
        let out = play_script(ruin, "au").expect("plays");
        assert_eq!(out.outcome(), rimedelve_game::Outcome::Extracted);
    }

    #[test]
    fn software_adapters_are_recognised() {
        // A hardware adapter and a software one, as a browser names them.
        assert!(!is_software_adapter(false, "apple", "metal-3", ""));
        assert!(is_software_adapter(false, "google", "swiftshader", ""));
        // Other hardware and other software renderers.
        assert!(!is_software_adapter(
            false,
            "nvidia",
            "ampere",
            "NVIDIA GeForce RTX 3080"
        ));
        assert!(!is_software_adapter(
            false,
            "amd",
            "rdna-2",
            "AMD Radeon RX 6800"
        ));
        assert!(!is_software_adapter(
            false,
            "intel",
            "gen-12lp",
            "Intel(R) Xe Graphics"
        ));
        assert!(is_software_adapter(
            false,
            "mesa",
            "",
            "Mesa llvmpipe (LLVM 15.0.7, 256 bits)"
        ));
        assert!(is_software_adapter(false, "mesa", "", "lavapipe"));
        assert!(is_software_adapter(false, "microsoft", "warp", ""));
        assert!(is_software_adapter(
            false,
            "",
            "",
            "Microsoft Basic Render Driver"
        ));
        assert!(is_software_adapter(
            false,
            "",
            "",
            "Google SwiftShader Device (Subzero)"
        ));
        // A fallback flag wins whatever the names say.
        assert!(is_software_adapter(true, "apple", "metal-3", ""));
        // Whole words only, and an empty report is not software.
        assert!(!is_software_adapter(false, "", "warpspeed", ""));
        assert!(!is_software_adapter(false, "", "", ""));
    }

    #[test]
    fn zoom_keys_map_to_zoom_actions() {
        assert_eq!(action_for_key("+"), Some(KeyAction::Zoom(1)));
        assert_eq!(action_for_key("="), Some(KeyAction::Zoom(1)));
        assert_eq!(action_for_key("-"), Some(KeyAction::Zoom(-1)));
        assert_eq!(action_for_key("_"), Some(KeyAction::Zoom(-1)));
        assert_eq!(action_for_key("++"), None);
    }

    #[test]
    fn viewport_of_zero_skips() {
        use rimedelve_render::{CellSize, viewport_cells};
        let tiny = viewport_cells((10, 10), CellSize { w: 16, h: 32 });
        assert_eq!(tiny, (0, 0));
        let game = play_script(
            parse_level(SCAFFOLD_LEVEL).expect("scaffold parses"),
            "wwdw",
        )
        .expect("plays");
        let cells = frame_cells(&game, tiny.0, tiny.1);
        assert!(cells.cells.is_empty());
        assert_eq!(frame_text(&game, 0, 0), "");
        assert_eq!(frame_text(&game, 0, 5), "");
    }

    #[test]
    fn frame_cells_text_and_checksum_agree() {
        let game = play_script(
            parse_level(SCAFFOLD_LEVEL).expect("scaffold parses"),
            "wwdw",
        )
        .expect("plays");
        let cells = frame_cells(&game, 80, 30);
        assert_eq!((cells.cols, cells.rows), (80, 30));
        assert_eq!(frame_text(&game, 80, 30), cells.to_text());
        assert_eq!(cells_hex(&cells), format!("{:016x}", cells.checksum()));
        assert_eq!(cells_hex(&cells).len(), 16);
    }

    #[test]
    fn keys_map_to_commands() {
        let go = |d| Some(KeyAction::Command(Command::Move(d)));
        // The four cardinals: letters in either case and the arrow keys.
        for (keys, dir) in [
            (["w", "W", "ArrowUp"], Compass::N),
            (["a", "A", "ArrowLeft"], Compass::W),
            (["s", "S", "ArrowDown"], Compass::S),
            (["d", "D", "ArrowRight"], Compass::E),
        ] {
            for key in keys {
                assert_eq!(action_for_key(key), go(dir), "{key}");
            }
        }
        // The four diagonals take the corners of the QWE / ASD / ZXC block.
        for (keys, dir) in [
            (["q", "Q"], Compass::NW),
            (["e", "E"], Compass::NE),
            (["z", "Z"], Compass::SW),
            (["c", "C"], Compass::SE),
        ] {
            for key in keys {
                assert_eq!(action_for_key(key), go(dir), "{key}");
            }
        }
        assert_eq!(action_for_key(" "), Some(KeyAction::Command(Command::Wait)));
        assert_eq!(
            action_for_key("t"),
            Some(KeyAction::Command(Command::ToggleThermal))
        );
        // Escape opens the pause menu; Quit is a row of that menu.
        assert_eq!(action_for_key("Escape"), Some(KeyAction::OpenMenu));
        assert_eq!(action_for_key("x"), None, "x stays unmapped");
        assert_eq!(action_for_key("Enter"), None);
        assert_eq!(action_for_key(""), None);
        assert_eq!(action_for_key("ww"), None);
    }

    #[test]
    fn climb_key_maps() {
        for key in ["u", "U"] {
            assert_eq!(
                action_for_key(key),
                Some(KeyAction::Command(Command::Climb)),
                "{key}"
            );
        }
        // Space waits, also on the entrance: only the climb key climbs.
        assert_eq!(action_for_key(" "), Some(KeyAction::Command(Command::Wait)));
    }

    #[test]
    fn thaw_key_maps() {
        for key in ["f", "F"] {
            assert_eq!(
                action_for_key(key),
                Some(KeyAction::Command(Command::Thaw)),
                "{key}"
            );
        }
        assert_eq!(rimedelve_game::parse_script("f"), vec![Command::Thaw]);
    }

    #[test]
    fn the_build_stamp_is_the_short_sha_or_dev() {
        // A short sha stays, anything else is `dev`, and an unset build variable never fails the
        // build.
        assert_eq!(stamp_from(None), "dev");
        assert_eq!(stamp_from(Some("")), "dev");
        assert_eq!(stamp_from(Some("2cea07c")), "2cea07c");
        assert_eq!(stamp_from(Some("2cea07c1")), "2cea07c1");
        assert_eq!(
            stamp_from(Some("2CEA07C")),
            "dev",
            "uppercase is not a git sha"
        );
        assert_eq!(stamp_from(Some("2cea07")), "dev", "six digits is too short");
        assert_eq!(stamp_from(Some("2cea07g")), "dev");
        assert_eq!(
            stamp_from(Some("2cea07c\n")),
            "dev",
            "a stray newline never gets in"
        );
        assert_eq!(stamp_from(Some("dev")), "dev");
        assert_eq!(
            stamp_from(Some("0123456789abcdef0123456789abcdef01234567")),
            "0123456789abcdef0123456789abcdef01234567"
        );
        assert_eq!(
            stamp_from(Some("0123456789abcdef0123456789abcdef012345678")),
            "dev",
            "41 digits is not a sha"
        );
        // A dirty tree's stamp keeps its suffix; the suffix alone, or on a bad sha, is `dev`.
        assert_eq!(stamp_from(Some("2cea07c-dirty")), "2cea07c-dirty");
        assert_eq!(stamp_from(Some("2cea07-dirty")), "dev");
        assert_eq!(stamp_from(Some("-dirty")), "dev");
        assert_eq!(stamp_from(Some("2cea07c-dirt")), "dev");
        assert_eq!(stamp_from(Some("2cea07c-dirty-dirty")), "dev");
        assert_eq!(stamp_from(Some("zzzzzzz-dirty")), "dev");
    }

    #[test]
    fn script_u_is_climb() {
        assert_eq!(rimedelve_game::parse_script("u"), vec![Command::Climb]);
        assert_eq!(
            rimedelve_game::parse_script("w.u"),
            vec![Command::Move(Compass::N), Command::Wait, Command::Climb]
        );
    }
}
