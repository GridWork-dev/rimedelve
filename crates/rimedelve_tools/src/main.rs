//! Developer tools for Rimedelve: `rimedelve_tools <command> ...`.
//!
//! Replays and levels:
//!
//! - `replay`, `record`: play and write replay files of whole descents.
//! - `validate-level`: prints `ok` and exits 0, or prints the error and exits 1.
//! - `validate-ruin`: looks for places where the ice of a ruin could lock a party in.
//! - `assign-ids`: writes the ids file of a ruin.

use rimedelve_tools::{cli, validate};
use std::process::ExitCode;

const USAGE: &str = "usage: rimedelve_tools validate-level <level>
       rimedelve_tools validate-ruin <manifest> [--rules FILE] [--floor-limit N] [--hall-window N] [--id-drift N]
       rimedelve_tools assign-ids <manifest> [--check] [--id-drift N]
       rimedelve_tools replay [--root DIR] [--rerecord | --print | --trace] <file.replay>...
       rimedelve_tools record --level NAME|PATH --keys LETTERS --out <file.replay> [...]
(each subcommand prints its own usage when given a bad argument)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, rest @ ..] if cmd == "validate-level" => validate::validate_level_command(rest),
        [cmd, rest @ ..] if cmd == "validate-ruin" => validate::validate_ruin_command(rest),
        [cmd, rest @ ..] if cmd == "assign-ids" => validate::assign_ids_command(rest),
        [cmd, rest @ ..] if cmd == "replay" => cli::replay_command(rest),
        [cmd, rest @ ..] if cmd == "record" => cli::record_command(rest),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
