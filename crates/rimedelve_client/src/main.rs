//! `rimedelve_client`: the Rimedelve client. `--help` lists the flags of the native program; in the
//! browser the same binary starts the canvas client.

/// In the browser the binary's entry point starts the canvas client.
#[cfg(target_arch = "wasm32")]
fn main() {
    rimedelve_client::web::start();
}

#[cfg(not(target_arch = "wasm32"))]
use rimedelve_client::cli::{USAGE, parse_args, run_headless};
#[cfg(not(target_arch = "wasm32"))]
use std::process::ExitCode;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let offscreen = args.headless || args.screenshot.is_some();
    // The `--scene` window has the three tiers (`--tier` is the player's choice over the adapter's
    // pick); the cell view and the offscreen captures have only `full`.
    let scene_window = !offscreen && args.scene;
    if !scene_window && let Err(message) = rimedelve_client::capture::check_supported(args.tier) {
        eprintln!("{message}");
        return ExitCode::from(2);
    }
    if !offscreen && (args.camera.is_some() || (args.tier.is_some() && !args.scene)) {
        eprintln!(
            "Use --scene with --tier in a window. Use --camera with --headless --dump or --screenshot.\n{USAGE}"
        );
        return ExitCode::from(2);
    }
    if args.headless {
        return match run_headless(&args) {
            Ok(out) => {
                print!("{out}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("{message}");
                ExitCode::from(1)
            }
        };
    }
    run_native(&args)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_native(args: &rimedelve_client::cli::Args) -> ExitCode {
    use rimedelve_client::{
        capture,
        cli::{cell_size, load_level, view_size},
        native, play_script,
    };

    // The settlement mode's picture and window; its headless dump comes from `run_headless`.
    if args.settlement {
        return match native::settlement_window::run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::from(1)
            }
        };
    }
    let game = match load_level(args).and_then(|level| {
        play_script(level, args.script.as_deref().unwrap_or("")).map_err(|e| e.to_string())
    }) {
        Ok(game) => game,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    let cell = cell_size(args);
    let result = if let Some(path) = &args.screenshot {
        if args.wants_capture() {
            // The settled multi-frame capture: N frames on the manual clock, the last one
            // written. A plain `--screenshot` takes the one-shot path below; `--scene` always takes
            // this path, because the scene needs several frames to settle.
            capture::capture_screenshot(
                game,
                path,
                view_size(args),
                cell,
                args.camera,
                // The scene is settled after 20 frames, so a scene screenshot with no `--frames`
                // draws 24. The cell view is settled after one.
                args.frames.unwrap_or(if args.scene { 24 } else { 1 }),
                args.scene,
            )
            .map(|report| {
                println!("wrote {path} ({}x{})", report.width, report.height);
                println!("{}", report.line());
            })
        } else {
            native::screenshot(&game, path, view_size(args), cell)
                .map(|(w, h)| println!("wrote {path} ({w}x{h})"))
        }
    } else {
        native::run_window(
            game,
            args.frames,
            cell,
            args.scene,
            args.tier.map(rimedelve_client::cli::Tier::render),
        )
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}
