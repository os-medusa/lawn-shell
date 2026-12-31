// SPDX-License-Identifier: GPL-3.0-only

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!(
            "Lawn Shell\n\nUsage: lawn-shell [--help | --version]\n\nInternal modules: notifications, OSD, Control Center, launcher, clipboard history, screenshot UI, Dock, Panel.\nLive runtime is disabled until verified session, native presentation and external service ownership contracts are available."
        );
        return ExitCode::SUCCESS;
    }
    if args.len() == 1 && args[0] == "--version" {
        println!("lawn-shell {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args.is_empty() {
        eprintln!("Lawn Shell live runtime is not enabled; no service name was acquired.");
    } else {
        eprintln!("Unknown options; see --help.");
    }
    ExitCode::FAILURE
}
