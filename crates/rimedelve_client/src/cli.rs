//! Command-line flags and the headless text output.

use crate::ui_host::{UiHost, frame_with_ui, ui_block, world_cells};
use crate::{cells_hex, hash_hex, play_script, state_hex};
use rimedelve_game::{SCAFFOLD_LEVEL, parse_level};
use rimedelve_render::{
    CellSize, DEFAULT_CELL_SIZE, DEFAULT_TARGET, MAX_VIEW_CELLS, MAX_VIEW_SIDE, view_within_limits,
    viewport_cells,
};
use std::fmt;
use std::io::Read;

pub const USAGE: &str = "usage: rimedelve_client [OPTIONS]

Rimedelve opens in a window. With --headless or --screenshot it runs without one,
writes text or pictures and exits.

The game:
  --level NAME|PATH The level to play: `scaffold` (24 x 12 cells), `scroll-test` (120 x 60),
                    `proving` (40 x 12, one enemy of each kind), `grey-box` (68 x 22, a whole
                    descent on one floor), `ruin` (three floors of 44 x 26), or the path of a level
                    file. The default is `scaffold`.
  --script KEYS     Keys to play before the first frame. `w` `a` `s` `d` move north, west, south
                    and east. `q` `e` `z` `c` move north-west, north-east, south-west and
                    south-east. A move into an enemy attacks it. `.` waits, `t` switches thermal
                    sight on and off, `u` climbs out (only on the entrance) and `f` thaws a sealed
                    door or an ice block next to the party (only in `ruin`). Any other character is
                    ignored.
  --cell WxH        The size of one cell in pixels, each side from 1 to 64. The default is 8x16.
  --scene           Draw the world in 3D on the GPU instead of as flat text, in the window or with
                    --screenshot. The window keeps the flat view when the
                    graphics adapter is a software one.
  --tier TIER       The quality of the 3D window: `full`, `reduced` or `low`. Without this flag the
                    game picks a tier for the graphics adapter and lowers it when frames stay slow.
                    --headless and --screenshot accept only `full`.
  --frames N        Open the window, draw N frames and exit. With --screenshot: draw N frames (1 to
                    600), each 1/30 of a second after the last, and save the final one. This fails
                    when the picture has not settled by then. The default with --screenshot is 1,
                    or 24 with --scene, which needs 20 frames to settle.

Text output:
  --headless        Run without a window and without a GPU: play the script, print `hash` with the
                    hash of the simulation (16 hex digits) and exit.
  --dump            With --headless, print the last frame as text before the hash: the rows of the
                    world, a line `ui COLSxROWS scale N locale TAG`, the rows of the interface,
                    `ui_cells` with their checksum, and `state` with the hash of the whole game
                    state.
  --dump-colour     With --dump, add two parts after the world: `luma`, the brightness of each cell
                    as one hex digit, and `cells`, a checksum of every glyph and colour.
  --view COLSxROWS  The frame size in cells for --headless --dump and --screenshot, at most 4096 a
                    side and 4194304 cells in all. The window ignores it. The interface covers the
                    bottom of the frame, so the world has fewer rows than ROWS. The default fills
                    640 x 480 pixels, which is 80x30 at the default cell size. A picture that is
                    too large for the GPU is refused.
  --window WxH      With --headless --dump, the size of the window in pixels, each side from 1 to
                    16384. The default is --view times --cell.
  --locale TAG      With --headless --dump, the language of the interface. The default is `en`, the
                    only one that comes with the game. Another tag must be listed in
                    assets/text/locales.txt, and its files are read from assets/ in the working
                    directory.
  --camera X,Y      Keep the map cell X,Y at the top left of the frame instead of following the
                    party, for --headless --dump and --screenshot. Both are whole
                    numbers and may be negative. With --scene they count the cells of the 3D
                    picture, where one map tile is 16 cells wide and Y grows to the north (the
                    ground of the map is at negative Y).
Pictures (these need a graphics adapter):
  --screenshot PATH Draw one frame, save it to PATH as a PNG and exit. The picture is --view times
                    --cell pixels.
  --settlement      Show the settlement on the surface instead of a descent: the furnace, the warm
                    ring around it and the workers, drawn as text. In the window the surface runs
                    one tick every 800 ms. --headless, --dump, --dump-colour, --screenshot,
                    --view and --cell work as above, but the dump has no part for the interface.
                    --frames works for the window only. --level, --scene,
                    --camera, --tier, --window and --locale are refused.
                    --script takes these commands instead of keys, separated by spaces:
                    tick, tick:N           run one tick, or N ticks (at most 10000)
                    ff:N                   run N ticks as one command (at most 4000)
                    order:J,J,J,J,J,J,J    set which jobs get workers first. The seven names, in
                                           any order: stoker twice, woodcutter three times,
                                           torchmaker, tender
                    buy:lantern            buy the lantern for relics
                    descend:villagers      send a party of villagers down the ruin
                    descend:volunteers     send a party of volunteers down the ruin
                    play:KEYS              move that party with the keys of a normal script (at
                                           most 4096)
                    return                 end the descent and go back to the surface
                    A new settlement opens in steps: `ff` and `buy` do nothing before tick 412,
                    and `descend` is refused before tick 450.

  -h, --help        Show this text.

In the window, + and - zoom through the cell sizes 6x12, 8x16, 12x24 and 16x32. With --scene the
keys [ and ] turn the camera. Escape opens the menu, or closes the window with --scene and with
--settlement.";

/// Parsed command-line flags.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Args {
    pub level: Option<String>,
    pub script: Option<String>,
    pub headless: bool,
    pub dump: bool,
    pub dump_colour: bool,
    pub screenshot: Option<String>,
    pub frames: Option<u32>,
    /// `--view`: the frame size in cells.
    pub view: Option<(u16, u16)>,
    /// `--cell`: the cell size in pixels.
    pub cell: Option<CellSize>,
    /// `--scene`: draw with the GPU scene instead of the CPU view.
    pub scene: bool,
    /// `--camera`: the world cell at the top-left of the world area (with `--scene`, the cell of
    /// the scene's own grid).
    pub camera: Option<(i32, i32)>,
    pub tier: Option<Tier>,
    /// `--window`: the window's size in pixels for the dump; default `--view` times `--cell`.
    pub window: Option<(u32, u32)>,
    /// `--locale`: the locale tag for the dump's UI; default `en`.
    pub locale: Option<String>,
    /// `--settlement`: the settlement mode.
    pub settlement: bool,
    pub help: bool,
}

/// The quality tier. The cell view has the one tier, `Full`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Full,
    Reduced,
    Low,
}

impl Tier {
    /// The renderer's tier of this name (the `--scene` window starts on it).
    pub fn render(self) -> rimedelve_render::passes::tier::Tier {
        match self {
            Tier::Full => rimedelve_render::passes::tier::FULL,
            Tier::Reduced => rimedelve_render::passes::tier::REDUCED,
            Tier::Low => rimedelve_render::passes::tier::LOW,
        }
    }
}

/// The longest side of `--window`, in pixels.
pub const MAX_WINDOW_SIDE: u32 = 16_384;

impl Args {
    /// Whether the flags ask for the settled capture path rather than the one-shot
    /// `--screenshot`: any of `--frames`, `--camera`, `--tier` or `--scene` does.
    pub fn wants_capture(&self) -> bool {
        self.frames.is_some() || self.scene || self.camera.is_some() || self.tier.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgsError {
    /// A value that is not one of the few the flag takes, or not shaped as it wants.
    BadValue {
        flag: String,
        value: String,
        wants: &'static str,
    },
    UnknownFlag(String),
    MissingValue(String),
    /// A value that should be a whole number is not one.
    BadNumber {
        flag: String,
        value: String,
    },
    /// A value that should be two sizes joined by `x`, such as `80x30`, is not
    /// one, or a side is out of range.
    BadSize {
        flag: String,
        value: String,
    },
    /// A flag that only means something beside another one.
    Needs {
        flag: &'static str,
        needs: &'static str,
    },
}

impl fmt::Display for ArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArgsError::BadValue { flag, value, wants } => {
                write!(f, "{flag} wants {wants}, got {value:?}")
            }
            ArgsError::UnknownFlag(flag) => write!(f, "unknown argument {flag:?}"),
            ArgsError::MissingValue(flag) => write!(f, "{flag} needs a value"),
            ArgsError::BadNumber { flag, value } => {
                write!(f, "{flag} needs a whole number, got {value:?}")
            }
            ArgsError::BadSize { flag, value } => {
                write!(
                    f,
                    "{flag} needs two whole-number sizes like 80x30, inside the limits in --help, got {value:?}"
                )
            }
            ArgsError::Needs { flag, needs } => write!(f, "{flag} needs {needs}"),
        }
    }
}

impl std::error::Error for ArgsError {}

/// The largest cell side `--cell` and the page's `?cell=` accept, in pixels.
pub const MAX_CELL_ARG_SIDE: u32 = 64;

/// Parses `COLSxROWS` or `WxH`: two whole numbers of digits only, each from 1
/// to `max`, joined by one `x`.
fn parse_size(flag: &str, value: &str, max: u32) -> Result<(u32, u32), ArgsError> {
    let bad = || ArgsError::BadSize {
        flag: flag.to_string(),
        value: value.to_string(),
    };
    let side = |text: &str| -> Result<u32, ArgsError> {
        if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
            return Err(bad());
        }
        let n: u32 = text.parse().map_err(|_| bad())?;
        if (1..=max).contains(&n) {
            Ok(n)
        } else {
            Err(bad())
        }
    };
    let (a, b) = value.split_once('x').ok_or_else(bad)?;
    Ok((side(a)?, side(b)?))
}

/// Parses a cell size such as `6x12`, each side 1 to [`MAX_CELL_ARG_SIDE`]. `flag`
/// names the source in the error (`--cell`, or `cell` for the page's query).
pub fn parse_cell_size(flag: &str, value: &str) -> Result<CellSize, ArgsError> {
    let (w, h) = parse_size(flag, value, MAX_CELL_ARG_SIDE)?;
    Ok(CellSize { w, h })
}

/// Parses `X,Y`: two whole numbers, each with an optional leading `-`, digits only.
fn parse_camera(flag: &str, value: &str) -> Result<(i32, i32), ArgsError> {
    let bad = || ArgsError::BadValue {
        flag: flag.to_string(),
        value: value.to_string(),
        wants: "X,Y, two whole cell numbers such as 3,-2",
    };
    let num = |text: &str| -> Result<i32, ArgsError> {
        let digits = text.strip_prefix('-').unwrap_or(text);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(bad());
        }
        text.parse::<i32>().map_err(|_| bad())
    };
    let (x, y) = value.split_once(',').ok_or_else(bad)?;
    Ok((num(x)?, num(y)?))
}

/// Parses the arguments after the program name.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Args, ArgsError> {
    let mut parsed = Args::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--level" => {
                parsed.level = Some(it.next().ok_or(ArgsError::MissingValue(arg))?);
            }
            "--script" => {
                parsed.script = Some(it.next().ok_or(ArgsError::MissingValue(arg))?);
            }
            "--screenshot" => {
                parsed.screenshot = Some(it.next().ok_or(ArgsError::MissingValue(arg))?);
            }
            "--frames" => {
                let value = it
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(arg.clone()))?;
                let frames = value
                    .parse()
                    .map_err(|_| ArgsError::BadNumber { flag: arg, value })?;
                parsed.frames = Some(frames);
            }
            "--view" => {
                let value = it
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(arg.clone()))?;
                let (cols, rows) = parse_size(&arg, &value, u32::from(MAX_VIEW_SIDE))?;
                let view = (
                    u16::try_from(cols).unwrap_or(u16::MAX),
                    u16::try_from(rows).unwrap_or(u16::MAX),
                );
                if !view_within_limits(view.0, view.1) {
                    return Err(ArgsError::BadSize { flag: arg, value });
                }
                parsed.view = Some(view);
            }
            "--cell" => {
                let value = it
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(arg.clone()))?;
                parsed.cell = Some(parse_cell_size(&arg, &value)?);
            }
            "--camera" => {
                let value = it
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(arg.clone()))?;
                parsed.camera = Some(parse_camera(&arg, &value)?);
            }
            "--tier" => {
                let value = it
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(arg.clone()))?;
                parsed.tier = Some(match value.as_str() {
                    "full" => Tier::Full,
                    "reduced" => Tier::Reduced,
                    "low" => Tier::Low,
                    _ => {
                        return Err(ArgsError::BadValue {
                            flag: arg,
                            value,
                            wants: "`full`, `reduced` or `low`",
                        });
                    }
                });
            }
            "--window" => {
                let value = it
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(arg.clone()))?;
                parsed.window = Some(parse_size(&arg, &value, MAX_WINDOW_SIDE)?);
            }
            "--locale" => {
                let value = it
                    .next()
                    .ok_or_else(|| ArgsError::MissingValue(arg.clone()))?;
                // Lower-case letters and digits in `-` separated parts, each part not empty and
                // the first starting with a letter (`en`, `zh-hans`; not `en-`, `en--x` or `-x`).
                let tag_ok = value.split('-').all(|part| {
                    !part.is_empty()
                        && part
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                }) && value.starts_with(|c: char| c.is_ascii_lowercase());
                if !tag_ok {
                    return Err(ArgsError::BadValue {
                        flag: arg,
                        value,
                        wants: "a locale tag such as `en`",
                    });
                }
                parsed.locale = Some(value);
            }
            "--headless" => parsed.headless = true,
            "--dump" => parsed.dump = true,
            "--dump-colour" => parsed.dump_colour = true,
            "--scene" => parsed.scene = true,
            "--settlement" => parsed.settlement = true,
            "--help" | "-h" => parsed.help = true,
            _ => return Err(ArgsError::UnknownFlag(arg)),
        }
    }
    // The settlement mode has its own frame: a flag that would be ignored beside it is refused.
    if parsed.settlement {
        for (flag, given) in [
            ("--level", parsed.level.is_some()),
            ("--scene", parsed.scene),
            ("--camera", parsed.camera.is_some()),
            ("--tier", parsed.tier.is_some()),
            ("--window", parsed.window.is_some()),
            ("--locale", parsed.locale.is_some()),
        ] {
            if given {
                return Err(ArgsError::BadValue {
                    flag: flag.into(),
                    value: String::new(),
                    wants: "no such flag beside --settlement",
                });
            }
        }
    }
    // The UI flags mean something only for the headless dump.
    for (flag, given) in [
        ("--window", parsed.window.is_some()),
        ("--locale", parsed.locale.is_some()),
    ] {
        if given && !(parsed.headless && parsed.dump) {
            return Err(ArgsError::Needs {
                flag,
                needs: "--headless --dump",
            });
        }
    }
    Ok(parsed)
}

/// The cell size the flags ask for: `--cell`, else 8 x 16.
pub fn cell_size(args: &Args) -> CellSize {
    args.cell.unwrap_or(DEFAULT_CELL_SIZE)
}

/// The frame size in cells: `--view`, else what fills 640 x 480 pixels at the
/// cell size (80 x 30 at the default).
pub fn view_size(args: &Args) -> (u16, u16) {
    args.view
        .unwrap_or_else(|| viewport_cells(DEFAULT_TARGET, cell_size(args)))
}

/// Loads the level the flags ask for: an embedded level by name ([`crate::embedded_parsed`]), else
/// a file path; the scaffold level when there is no flag.
pub fn load_level(args: &Args) -> Result<rimedelve_game::Level, String> {
    let text = match args.level.as_deref() {
        Some(name) => match crate::embedded_parsed(name) {
            Some(level) => return level,
            None => {
                const MAX_LEVEL_BYTES: u64 = 1024 * 1024;
                let error = |e| format!("cannot read {name}: {e}");
                let metadata = std::fs::metadata(name).map_err(error)?;
                if !metadata.is_file() {
                    return Err(format!("{name} is not a regular file"));
                }
                let too_large = || format!("{name} is over the {MAX_LEVEL_BYTES} byte limit");
                if metadata.len() > MAX_LEVEL_BYTES {
                    return Err(too_large());
                }
                let mut bytes = Vec::new();
                std::fs::File::open(name)
                    .map_err(error)?
                    .take(MAX_LEVEL_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(error)?;
                if bytes.len() as u64 > MAX_LEVEL_BYTES {
                    return Err(too_large());
                }
                String::from_utf8(bytes).map_err(|e| format!("{name} is not UTF-8: {e}"))?
            }
        },
        None => SCAFFOLD_LEVEL.to_string(),
    };
    parse_level(&text).map_err(|e| e.to_string())
}

/// The locale the dump's UI is drawn in when `--locale` is absent.
const DEFAULT_LOCALE: &str = "en";

/// The strings and font for locale `tag`: the embedded English, or a locale read from the
/// `assets` folder of the working directory.
fn ui_host_for(tag: &str) -> Result<UiHost, String> {
    if tag == DEFAULT_LOCALE {
        return Ok(UiHost::english());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let assets = std::path::Path::new("assets");
        UiHost::load(&assets.join("text"), &assets.join("fonts"), tag)
    }
    #[cfg(target_arch = "wasm32")]
    {
        Err(format!(
            "locale {tag} needs files; the page has English only"
        ))
    }
}

/// Plays the script without a window and returns what to print. With `--dump` that is the world's
/// text, the UI block, `state <16 hex digits>` (the game state hash) and `hash <16 hex digits>`
/// (the sim hash). With `--dump-colour` as well, `luma`, the luma rows and `cells <16 hex digits>`
/// follow the world's text. Without `--dump` it is just the hash line.
pub fn run_headless(args: &Args) -> Result<String, String> {
    // The settlement mode has its own script, frame and hashes.
    if args.settlement {
        return crate::settlement::run_headless(args);
    }
    let level = load_level(args)?;
    let script = args.script.as_deref().unwrap_or("");
    let game = play_script(level, script).map_err(|e| e.to_string())?;
    let mut out = String::new();
    if args.dump {
        let (cols, rows) = view_size(args);
        if !view_within_limits(cols, rows) {
            return Err(format!(
                "the view {cols}x{rows} is over the limit of {MAX_VIEW_SIDE} a side and {MAX_VIEW_CELLS} cells"
            ));
        }
        let cell = cell_size(args);
        let window = args
            .window
            .unwrap_or((u32::from(cols) * cell.w, u32::from(rows) * cell.h));
        // The world's cell count is checked like `--view`'s before any buffer is built, so a
        // huge `--window` with a tiny `--cell` is an error, not a gigabyte allocation.
        let (world_cols, world_rows) = world_cells(window, cell);
        if !view_within_limits(world_cols, world_rows) {
            return Err(format!(
                "the window {}x{} at cell {}x{} makes a world of {world_cols}x{world_rows} cells, over the limit of {MAX_VIEW_SIDE} a side and {MAX_VIEW_CELLS} cells",
                window.0, window.1, cell.w, cell.h
            ));
        }
        let host = ui_host_for(args.locale.as_deref().unwrap_or(DEFAULT_LOCALE))?;
        let frame = frame_with_ui(&host, &game, window, cell, args.camera);
        let ui_text = ui_block(&host, &frame);
        let cells = frame.world;
        // A window with no world rows has no world text: no blank line stands in for it.
        let world_text = cells.to_text();
        if !world_text.is_empty() {
            out.push_str(&world_text);
            out.push('\n');
        }
        if args.dump_colour {
            out.push_str("luma\n");
            out.push_str(&cells.to_luma_text());
            out.push('\n');
            out.push_str("cells ");
            out.push_str(&cells_hex(&cells));
            out.push('\n');
        }
        out.push_str(&ui_text);
        out.push_str("state ");
        out.push_str(&state_hex(&game));
        out.push('\n');
    }
    out.push_str("hash ");
    out.push_str(&hash_hex(&game));
    out.push('\n');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, ArgsError> {
        parse_args(list.iter().map(|s| (*s).to_string()))
    }

    #[test]
    fn an_explicit_level_has_a_size_limit() {
        let dir =
            std::env::temp_dir().join(format!("rimedelve-level-limit-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("scratch directory");
        let path = dir.join("level.txt");
        std::fs::File::create_new(&path)
            .and_then(|file| file.set_len(1024 * 1024 + 1))
            .expect("oversized level");
        let options = args(&["--level", path.to_str().expect("path")]).expect("options");
        let result = load_level(&options);
        std::fs::remove_dir_all(&dir).expect("cleanup");
        assert!(result.expect_err("over the limit").contains("byte limit"));
    }

    #[test]
    fn parses_every_flag() {
        let a = args(&[
            "--level",
            "x.txt",
            "--headless",
            "--script",
            "wwdw",
            "--dump",
            "--screenshot",
            "out.png",
            "--frames",
            "60",
            "--view",
            "106x40",
            "--cell",
            "6x12",
            "--dump-colour",
            "--scene",
            "--camera",
            "3,-2",
            "--tier",
            "reduced",
        ])
        .expect("parses");
        assert_eq!(
            a,
            Args {
                level: Some("x.txt".into()),
                script: Some("wwdw".into()),
                headless: true,
                dump: true,
                dump_colour: true,
                screenshot: Some("out.png".into()),
                frames: Some(60),
                view: Some((106, 40)),
                cell: Some(CellSize { w: 6, h: 12 }),
                scene: true,
                camera: Some((3, -2)),
                tier: Some(Tier::Reduced),
                window: None,
                locale: None,
                settlement: false,
                help: false,
            }
        );
        assert_eq!(args(&[]).expect("parses"), Args::default());
        assert!(!Args::default().scene, "the CPU view is the default");
        assert!(args(&["--help"]).expect("parses").help);
    }

    #[test]
    fn each_client_tier_is_the_renderers_tier_of_that_name() {
        use rimedelve_render::passes::tier::{FULL, LOW, REDUCED};
        assert_eq!(Tier::Full.render(), FULL);
        assert_eq!(Tier::Reduced.render(), REDUCED);
        assert_eq!(Tier::Low.render(), LOW);
        for (flag, tier) in [("full", FULL), ("reduced", REDUCED), ("low", LOW)] {
            let a = args(&["--scene", "--tier", flag]).expect("parses");
            assert_eq!(a.tier.map(Tier::render), Some(tier), "--tier {flag}");
        }
    }

    #[test]
    fn parses_the_ui_flags_and_refuses_bad_values() {
        let ui = ["--headless", "--dump"];
        let with = |extra: &[&str]| {
            let list: Vec<&str> = ui.iter().chain(extra).copied().collect();
            args(&list)
        };
        let a = with(&["--window", "960x576", "--locale", "pw"]).expect("parses");
        assert_eq!(a.window, Some((960, 576)));
        assert_eq!(a.locale.as_deref(), Some("pw"));
        assert_eq!(
            with(&["--locale", "zh-hans"])
                .expect("parses")
                .locale
                .as_deref(),
            Some("zh-hans")
        );
        for bad in [
            &["--window", "960"][..],
            &["--window", "0x576"],
            &["--window", "16385x1"],
            &["--locale", "En"],
            &["--locale", "../x"],
            &["--locale", ""],
            &["--locale", "en-"],
            &["--locale", "en--x"],
            &["--locale", "-x"],
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            with(&["--locale"]),
            Err(ArgsError::MissingValue("--locale".into()))
        );
    }

    #[test]
    fn the_ui_flags_need_each_other() {
        let needs = |flag: &'static str, needs: &'static str| Err(ArgsError::Needs { flag, needs });
        const WINDOW_NEEDS: &str = "--headless --dump";
        assert_eq!(
            args(&["--window", "960x576"]),
            needs("--window", WINDOW_NEEDS)
        );
        assert_eq!(
            args(&["--headless", "--locale", "en"]),
            needs("--locale", WINDOW_NEEDS)
        );
        assert!(args(&["--headless", "--dump", "--window", "960x576"]).is_ok());
        assert!(args(&["--headless", "--dump", "--locale", "en"]).is_ok());
    }

    #[test]
    fn a_huge_ui_window_with_a_tiny_cell_is_refused_not_allocated() {
        let out = run_headless(&Args {
            headless: true,
            dump: true,
            window: Some((16_384, 16_384)),
            cell: Some(CellSize { w: 1, h: 1 }),
            ..Args::default()
        });
        let err = out.expect_err("refused");
        assert!(err.contains("over the limit"), "{err}");
    }

    #[test]
    fn a_window_with_no_world_rows_prints_no_blank_world_line() {
        // 960 by 40 pixels is a UI grid of 3 rows at scale 1: all HUD, nothing for the world.
        let out = run_headless(&Args {
            headless: true,
            dump: true,
            window: Some((960, 40)),
            ..Args::default()
        })
        .expect("runs");
        assert!(out.starts_with("ui "), "{out:?}");
    }

    #[test]
    fn a_bad_ui_locale_is_an_error_not_english() {
        let out = run_headless(&Args {
            headless: true,
            dump: true,
            locale: Some("zz".into()),
            ..Args::default()
        });
        assert!(out.is_err());
    }

    #[test]
    fn the_capture_flags_are_checked() {
        let bad = |flag: &str, value: &str, wants: &'static str| {
            Err(ArgsError::BadValue {
                flag: flag.into(),
                value: value.into(),
                wants,
            })
        };
        for value in [
            "3",
            "3,",
            ",3",
            "a,b",
            "1,2,3",
            "--1,0",
            "1.5,0",
            "",
            "99999999999,0",
            "+1,0",
        ] {
            let got = args(&["--camera", value]);
            assert!(
                matches!(got, Err(ArgsError::BadValue { .. })),
                "camera {value:?} gave {got:?}"
            );
        }
        assert_eq!(
            args(&["--camera", "-4,7"]).expect("parses").camera,
            Some((-4, 7))
        );
        assert_eq!(
            args(&["--camera", "0,0"]).expect("parses").camera,
            Some((0, 0))
        );
        assert_eq!(
            args(&["--tier", "ultra"]),
            bad("--tier", "ultra", "`full`, `reduced` or `low`")
        );
        for tier in [
            ("full", Tier::Full),
            ("reduced", Tier::Reduced),
            ("low", Tier::Low),
        ] {
            assert_eq!(
                args(&["--tier", tier.0]).expect("parses").tier,
                Some(tier.1)
            );
        }
        for flag in ["--camera", "--tier"] {
            assert_eq!(args(&[flag]), Err(ArgsError::MissingValue(flag.into())));
        }
        assert!(
            ArgsError::BadValue {
                flag: "--tier".into(),
                value: "x".into(),
                wants: "`full`"
            }
            .to_string()
            .contains("--tier wants `full`")
        );
    }

    #[test]
    fn only_the_settled_capture_flags_choose_the_capture_path() {
        assert!(
            !args(&["--screenshot", "a.png"])
                .expect("parses")
                .wants_capture()
        );
        assert!(
            !args(&[
                "--screenshot",
                "a.png",
                "--level",
                "x",
                "--script",
                "w",
                "--view",
                "80x30",
                "--cell",
                "8x16"
            ])
            .expect("parses")
            .wants_capture(),
            "level, script, view and cell stay on the one-shot path"
        );
        for extra in [["--frames", "3"], ["--camera", "1,1"], ["--tier", "full"]] {
            assert!(
                args(&["--screenshot", "a.png", extra[0], extra[1]])
                    .expect("parses")
                    .wants_capture(),
                "{extra:?}"
            );
        }
    }

    #[test]
    fn a_pinned_camera_changes_the_dump_and_none_follows_the_party() {
        let dump = |camera: Option<(i32, i32)>| {
            run_headless(&Args {
                headless: true,
                dump: true,
                level: Some("scaffold".into()),
                script: Some("wwdw".into()),
                view: Some((30, 12)),
                camera,
                ..Args::default()
            })
            .expect("runs")
        };
        let follow = dump(None);
        assert_eq!(follow, dump(None), "deterministic");
        let pinned = dump(Some((0, 0)));
        assert_ne!(follow, pinned, "a pinned camera moves the picture");
        assert_eq!(pinned, dump(Some((0, 0))));
        assert_ne!(pinned, dump(Some((1, 0))));
    }

    #[test]
    fn bad_sizes_are_errors() {
        let bad = |flag: &str, value: &str| {
            Err(ArgsError::BadSize {
                flag: flag.into(),
                value: value.into(),
            })
        };
        assert_eq!(args(&["--view", "80"]), bad("--view", "80"));
        assert_eq!(args(&["--view", "0x30"]), bad("--view", "0x30"));
        assert_eq!(args(&["--view", "80x0"]), bad("--view", "80x0"));
        assert_eq!(args(&["--view", "65536x30"]), bad("--view", "65536x30"));
        assert_eq!(args(&["--view", "80x30x1"]), bad("--view", "80x30x1"));
        assert_eq!(args(&["--cell", "65x16"]), bad("--cell", "65x16"));
        assert_eq!(args(&["--cell", "8x65"]), bad("--cell", "8x65"));
        assert_eq!(args(&["--cell", "0x16"]), bad("--cell", "0x16"));
        assert_eq!(args(&["--cell", "axb"]), bad("--cell", "axb"));
        assert_eq!(args(&["--cell", "-8x16"]), bad("--cell", "-8x16"));
        assert_eq!(args(&["--cell", ""]), bad("--cell", ""));
        assert_eq!(
            args(&["--view"]),
            Err(ArgsError::MissingValue("--view".into()))
        );
        assert_eq!(
            args(&["--cell"]),
            Err(ArgsError::MissingValue("--cell".into()))
        );
        // The edges are fine.
        assert_eq!(
            args(&["--cell", "64x64"]).expect("parses").cell,
            Some(CellSize { w: 64, h: 64 })
        );
        assert_eq!(
            args(&["--cell", "1x1"]).expect("parses").cell,
            Some(CellSize { w: 1, h: 1 })
        );
        assert_eq!(
            args(&["--view", "4096x1"]).expect("parses").view,
            Some((4096, 1))
        );
        assert!(
            ArgsError::BadSize {
                flag: "--view".into(),
                value: "80".into()
            }
            .to_string()
            .contains("--view")
        );
    }

    #[test]
    fn an_absurd_view_is_bad_size_not_an_allocation() {
        let bad = |value: &str| {
            Err(ArgsError::BadSize {
                flag: "--view".into(),
                value: value.into(),
            })
        };
        // Past the side limit, past the cell limit, and past both.
        assert_eq!(args(&["--view", "65535x65535"]), bad("65535x65535"));
        assert_eq!(args(&["--view", "65535x1"]), bad("65535x1"));
        assert_eq!(args(&["--view", "4097x1"]), bad("4097x1"));
        assert_eq!(args(&["--view", "1x4097"]), bad("1x4097"));
        assert_eq!(args(&["--view", "4096x4096"]), bad("4096x4096"));
        assert_eq!(args(&["--view", "4096x1025"]), bad("4096x1025"));
        // Exactly at the cell limit is accepted, one row more is not.
        assert_eq!(
            args(&["--view", "4096x1024"]).expect("parses").view,
            Some((4096, 1024))
        );
        assert_eq!(
            args(&["--view", "1024x4096"]).expect("parses").view,
            Some((1024, 4096))
        );
        // A caller that builds Args by hand gets an error too, not an abort.
        let err = run_headless(&Args {
            headless: true,
            dump: true,
            view: Some((u16::MAX, u16::MAX)),
            ..Args::default()
        })
        .expect_err("fails");
        assert!(err.contains("view"), "error was {err:?}");
    }

    #[test]
    fn usage_says_view_is_for_headless_output() {
        let line = USAGE
            .lines()
            .find(|l| l.trim_start().starts_with("--view COLSxROWS"))
            .expect("usage lists --view");
        assert!(line.contains("headless"), "{line}");
        assert!(line.contains("--screenshot"), "{line}");
        assert!(line.contains("4096"), "{line}");
    }

    #[test]
    fn view_defaults_follow_the_cell() {
        assert_eq!(view_size(&Args::default()), (80, 30));
        assert_eq!(
            view_size(&Args {
                cell: Some(CellSize { w: 6, h: 12 }),
                ..Args::default()
            }),
            (106, 40)
        );
        assert_eq!(
            view_size(&Args {
                view: Some((10, 5)),
                cell: Some(CellSize { w: 6, h: 12 }),
                ..Args::default()
            }),
            (10, 5),
            "--view wins"
        );
        assert_eq!(cell_size(&Args::default()), DEFAULT_CELL_SIZE);
    }

    #[test]
    fn named_levels_load() {
        let level = load_level(&Args {
            level: Some("scroll-test".into()),
            ..Args::default()
        })
        .expect("loads");
        assert_eq!((level.dims.w, level.dims.h), (120, 60));
        let level = load_level(&Args {
            level: Some("scaffold".into()),
            ..Args::default()
        })
        .expect("loads");
        assert_eq!((level.dims.w, level.dims.h), (24, 12));
        let err = load_level(&Args {
            level: Some("nope".into()),
            ..Args::default()
        })
        .expect_err("fails");
        assert!(err.contains("cannot read"), "error was {err:?}");
    }

    #[test]
    fn rejects_unknown_flags_and_missing_values() {
        assert_eq!(
            args(&["--bogus"]),
            Err(ArgsError::UnknownFlag("--bogus".into()))
        );
        assert_eq!(
            args(&["--script"]),
            Err(ArgsError::MissingValue("--script".into()))
        );
        assert_eq!(
            args(&["--level"]),
            Err(ArgsError::MissingValue("--level".into()))
        );
        assert_eq!(
            args(&["--screenshot"]),
            Err(ArgsError::MissingValue("--screenshot".into()))
        );
        assert_eq!(
            args(&["--frames", "many"]),
            Err(ArgsError::BadNumber {
                flag: "--frames".into(),
                value: "many".into()
            })
        );
        assert_eq!(
            args(&["--frames", "-3"]),
            Err(ArgsError::BadNumber {
                flag: "--frames".into(),
                value: "-3".into()
            })
        );
    }

    #[test]
    fn headless_dump_ends_with_the_hash_line() {
        let out = run_headless(&Args {
            headless: true,
            dump: true,
            script: Some("wwdw".into()),
            ..Args::default()
        })
        .expect("runs");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines.len(),
            27 + 42 + 2,
            "27 world rows, the UI block (the `ui` line, 40 rows, `ui_cells`), the state line, then the hash line"
        );
        let last = lines.last().copied().unwrap_or_default();
        assert!(last.starts_with("hash "), "last line was {last:?}");
        assert_eq!(last.len(), "hash ".len() + 16);
        assert!(last["hash ".len()..].chars().all(|c| c.is_ascii_hexdigit()));
        assert!(
            lines[27 + 1 + 36].contains(&last["hash ".len()..]),
            "the HUD's first row (the 37th UI row) shows the same hash"
        );
    }

    #[test]
    fn dump_prints_state_before_hash() {
        let out = run_headless(&Args {
            headless: true,
            dump: true,
            script: Some("wwdw".into()),
            ..Args::default()
        })
        .expect("runs");
        let lines: Vec<&str> = out.lines().collect();
        let state = lines[27 + 42].strip_prefix("state ").expect("a state line");
        assert_eq!(state.len(), 16);
        assert!(state.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(lines[27 + 43].starts_with("hash "));
        // The state is the game state hash, not the sim hash.
        let game = play_script(
            parse_level(SCAFFOLD_LEVEL).expect("scaffold parses"),
            "wwdw",
        )
        .expect("plays");
        assert_eq!(state, state_hex(&game));
        assert_ne!(state, hash_hex(&game));
    }

    #[test]
    fn a_dump_without_dump_flag_prints_only_the_hash() {
        for dump_colour in [false, true] {
            let out = run_headless(&Args {
                headless: true,
                dump_colour,
                script: Some("wwdw".into()),
                ..Args::default()
            })
            .expect("runs");
            assert_eq!(out.lines().count(), 1, "{out:?}");
            assert!(out.starts_with("hash "));
            assert!(!out.contains("state"));
        }
    }

    /// What `--headless --dump` prints for `args`, without trailing spaces on any
    /// line, so a snapshot of it reads the same on every platform and in every editor.
    fn dump_with(args: Args) -> String {
        let out = run_headless(&Args {
            headless: true,
            dump: true,
            ..args
        })
        .expect("runs");
        let mut text = String::new();
        for line in out.lines() {
            text.push_str(line.trim_end_matches(' '));
            text.push('\n');
        }
        text
    }

    fn assert_dump_snapshot(name: &str, dump: String) {
        let mut settings = insta::Settings::clone_current();
        settings.set_prepend_module_to_snapshot(false);
        settings.bind(|| insta::assert_snapshot!(name, dump));
    }

    fn dump_snapshot(script: &str) -> String {
        dump_with(Args {
            script: Some(script.into()),
            ..Args::default()
        })
    }

    #[test]
    fn headless_dump_snapshot_script_empty() {
        assert_dump_snapshot("dump_script_empty", dump_snapshot(""));
    }

    #[test]
    fn headless_dump_snapshot_script_wwdw() {
        assert_dump_snapshot("dump_script_wwdw", dump_snapshot("wwdw"));
    }

    #[test]
    fn headless_dump_snapshot_script_wwdwt() {
        assert_dump_snapshot("dump_script_wwdwt", dump_snapshot("wwdwt"));
    }

    #[test]
    fn headless_dump_colour_snapshot_script_wwdw() {
        assert_dump_snapshot(
            "dump_colour_script_wwdw",
            dump_with(Args {
                script: Some("wwdw".into()),
                dump_colour: true,
                ..Args::default()
            }),
        );
    }

    #[test]
    fn ui_dump_snapshot_default_window() {
        // 80 x 30 cells of 8 x 16 is a 640 x 480 window: a 106 x 40 UI grid at scale 1, the HUD
        // in its last four rows, and the world 27 rows (432 pixels) high.
        assert_dump_snapshot(
            "ui_dump_script_wwdwt",
            dump_with(Args {
                script: Some("wwdwt".into()),
                ..Args::default()
            }),
        );
    }

    #[test]
    fn ui_dump_snapshot_minimum_window_in_a_fight() {
        assert_dump_snapshot(
            "ui_dump_proving_80x24",
            dump_with(Args {
                level: Some("proving".into()),
                script: Some("sssdd.t".into()),
                view: Some((80, 24)),
                cell: Some(CellSize { w: 6, h: 12 }),
                ..Args::default()
            }),
        );
    }

    #[test]
    fn the_ui_dump_has_the_world_then_the_ui_block_then_state_and_hash() {
        let out = dump_with(Args {
            script: Some("wwdw".into()),
            ..Args::default()
        });
        let lines: Vec<&str> = out.lines().collect();
        // 27 world rows, the `ui` line, 40 UI rows, `ui_cells`, `state`, `hash`.
        assert_eq!(lines.len(), 27 + 1 + 40 + 3, "{out}");
        assert_eq!(lines[27], "ui 106x40 scale 1 locale en");
        assert!(lines[68].starts_with("ui_cells "));
        assert_eq!(lines[68].len(), "ui_cells ".len() + 16);
        assert!(lines[69].starts_with("state "));
        assert!(lines[70].starts_with("hash "));
    }

    #[test]
    fn headless_dump_snapshot_scroll_test_east() {
        assert_dump_snapshot(
            "dump_scroll_test_east",
            dump_with(Args {
                level: Some("scroll-test".into()),
                script: Some("d".repeat(100)),
                ..Args::default()
            }),
        );
    }

    #[test]
    fn headless_dump_snapshot_zoomed_6x12() {
        assert_dump_snapshot(
            "dump_zoomed_6x12",
            dump_with(Args {
                level: Some("scroll-test".into()),
                script: Some("d".repeat(100)),
                cell: Some(CellSize { w: 6, h: 12 }),
                ..Args::default()
            }),
        );
    }

    #[test]
    fn headless_dump_colour_snapshot_proving_thermal_on() {
        assert_dump_snapshot(
            "dump_proving_thermal_on_colour",
            dump_with(Args {
                level: Some("proving".into()),
                script: Some("t.".into()),
                dump_colour: true,
                ..Args::default()
            }),
        );
    }

    // `--level ruin` is the authored ruin, played as one descent with no campaign.
    #[test]
    fn the_ruin_loads_by_name_as_three_floors() {
        let level = load_level(&Args {
            level: Some("ruin".into()),
            ..Args::default()
        })
        .expect("loads");
        assert_eq!(level.floors, 3);
        assert_eq!((level.dims.w, level.dims.h), (44, 26));
        // Only the exact name is embedded: anything else is a path.
        let err = load_level(&Args {
            level: Some("ruin.txt".into()),
            ..Args::default()
        })
        .expect_err("a file that is not there");
        assert!(err.contains("cannot read"), "error was {err:?}");
    }

    #[test]
    fn headless_dump_snapshot_ruin_start() {
        assert_dump_snapshot(
            "dump_ruin_start",
            dump_with(Args {
                level: Some("ruin".into()),
                ..Args::default()
            }),
        );
    }

    #[test]
    fn a_script_on_the_ruin_starts_with_the_doors_already_sealed() {
        // The cold has settled in before step 0, so floor 1's chapel door starts sealed. A plain
        // `Game::new` of the same level does not do that.
        let level = load_level(&Args {
            level: Some("ruin".into()),
            ..Args::default()
        })
        .expect("loads");
        let door = level.doors[0];
        let ruin = crate::play_script(level.clone(), "").expect("plays");
        assert_eq!(
            ruin.terrain(door),
            rimedelve_game::Terrain::Door(rimedelve_game::DoorState::Sealed)
        );
        let plain = rimedelve_game::Game::new(level).expect("builds");
        assert_ne!(ruin.state_hash(), plain.state_hash());
    }

    #[test]
    fn headless_dump_snapshot_grey_box_start() {
        assert_dump_snapshot(
            "dump_grey_box_start",
            dump_with(Args {
                level: Some("grey-box".into()),
                ..Args::default()
            }),
        );
    }

    #[test]
    fn dump_colour_adds_luma_and_cells_lines() {
        let out = run_headless(&Args {
            headless: true,
            dump: true,
            dump_colour: true,
            script: Some("wwdw".into()),
            ..Args::default()
        })
        .expect("runs");
        let lines: Vec<&str> = out.lines().collect();
        // The world is 27 rows at the default 640 by 480 window (the HUD takes the rest), and
        // the UI block is the `ui` line, 40 UI rows and `ui_cells`.
        let world = 27;
        assert_eq!(
            lines.len(),
            world + 1 + world + 1 + (1 + 40 + 1) + 1 + 1,
            "rows, luma, luma rows, cells, the UI block, state, hash"
        );
        assert_eq!(lines[world], "luma");
        for row in &lines[world + 1..world + 1 + world] {
            assert_eq!(row.chars().count(), 80);
            assert!(row.chars().all(|c| c.is_ascii_hexdigit()));
        }
        let cells = lines[world + 1 + world]
            .strip_prefix("cells ")
            .expect("a cells line");
        assert_eq!(cells.len(), 16);
        assert!(cells.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(lines[world + 2 + world].starts_with("ui 106x40 scale 1 locale en"));
        let n = lines.len();
        assert!(lines[n - 3].starts_with("ui_cells "), "{:?}", lines[n - 3]);
        let state = lines[n - 2].strip_prefix("state ").expect("a state line");
        assert_eq!(state.len(), 16);
        assert!(state.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(lines[n - 1].starts_with("hash "));
        assert_eq!(lines[n - 1].len(), "hash ".len() + 16);

        // Without --dump-colour the output is the frame, the state, then the hash.
        let plain = run_headless(&Args {
            headless: true,
            dump: true,
            script: Some("wwdw".into()),
            ..Args::default()
        })
        .expect("runs");
        // The world rows come first in both, then the colour dump's extra lines, and the UI
        // block, state and hash end both.
        assert!(out.starts_with(&plain[..plain.find("ui 106x40").expect("a ui line")]));
        assert!(out.ends_with(&plain[plain.find("ui 106x40").expect("a ui line")..]));
        assert_eq!(plain.lines().count(), 27 + 42 + 2);
        // --dump-colour without --dump prints only the hash.
        let bare = run_headless(&Args {
            headless: true,
            dump_colour: true,
            ..Args::default()
        })
        .expect("runs");
        assert_eq!(bare.lines().count(), 1);
    }

    #[test]
    fn headless_without_dump_prints_only_the_hash() {
        let out = run_headless(&Args {
            headless: true,
            ..Args::default()
        })
        .expect("runs");
        assert_eq!(out.lines().count(), 1);
        assert!(out.starts_with("hash "));
    }

    #[test]
    fn a_missing_level_file_is_an_error_not_a_panic() {
        let err = run_headless(&Args {
            level: Some("/nonexistent/level.txt".into()),
            headless: true,
            ..Args::default()
        })
        .expect_err("fails");
        assert!(err.contains("cannot read"), "error was {err:?}");
    }
}
