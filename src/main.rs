// SPDX-License-Identifier: GPL-3.0-only

use std::{ffi::OsString, process::ExitCode};

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Version,
    Dormant,
    Invalid,
    #[cfg(feature = "isolated-content-smoke")]
    Smoke(std::path::PathBuf),
    #[cfg(feature = "isolated-content-smoke")]
    ClockSmoke(std::path::PathBuf),
    #[cfg(feature = "isolated-output-smoke")]
    OutputSmoke(std::path::PathBuf),
}

fn command(args: &[OsString]) -> Command {
    match args {
        [] => Command::Dormant,
        [flag] if flag == "--help" || flag == "-h" => Command::Help,
        [flag] if flag == "--version" => Command::Version,
        #[cfg(feature = "isolated-content-smoke")]
        [flag, socket] if flag == "--isolated-content-smoke" => Command::Smoke(socket.into()),
        #[cfg(feature = "isolated-content-smoke")]
        [flag, socket] if flag == "--isolated-clock-smoke" => Command::ClockSmoke(socket.into()),
        #[cfg(feature = "isolated-output-smoke")]
        [flag, socket] if flag == "--isolated-output-smoke" => Command::OutputSmoke(socket.into()),
        _ => Command::Invalid,
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match command(&args) {
        Command::Help => {
            println!(
                "Lawn Shell\n\nUsage: lawn-shell [--help | --version]\n\nInternal modules: notifications, OSD, Control Center, launcher, clipboard history, screenshot UI, Dock, Panel.\nLive runtime is disabled until verified session, native presentation and external service ownership contracts are available."
            );
            #[cfg(feature = "isolated-content-smoke")]
            println!(
                "Test build: --isolated-content-smoke ABSOLUTE_PRIVATE_SOCKET (disposable harness only)."
            );
            #[cfg(feature = "isolated-content-smoke")]
            println!(
                "Test build: --isolated-clock-smoke ABSOLUTE_PRIVATE_SOCKET (disposable harness only)."
            );
            #[cfg(feature = "isolated-output-smoke")]
            println!(
                "Test build: --isolated-output-smoke ABSOLUTE_PRIVATE_SOCKET (disposable two-output harness only)."
            );
            return ExitCode::SUCCESS;
        }
        Command::Version => {
            println!("lawn-shell {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Command::Dormant => {
            eprintln!("Lawn Shell live runtime is not enabled; no service name was acquired.")
        }
        Command::Invalid => eprintln!("Unknown options; see --help."),
        #[cfg(feature = "isolated-content-smoke")]
        Command::Smoke(socket) => {
            match lawn_shell::notification::run_isolated_content_smoke(&socket) {
                Ok(()) => return ExitCode::SUCCESS,
                Err(error) => eprintln!("Isolated smoke refused or failed: {error}."),
            }
        }
        #[cfg(feature = "isolated-content-smoke")]
        Command::ClockSmoke(socket) => match lawn_shell::panel::run_isolated_clock_smoke(&socket) {
            Ok(()) => return ExitCode::SUCCESS,
            Err(error) => eprintln!("Isolated clock smoke refused or failed: {error}."),
        },
        #[cfg(feature = "isolated-output-smoke")]
        Command::OutputSmoke(socket) => match lawn_shell::panel::run_isolated_output_smoke(&socket)
        {
            Ok(()) => return ExitCode::SUCCESS,
            Err(error) => eprintln!("Isolated output smoke refused or failed: {error}."),
        },
    }
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smoke_never_overrides_default_or_accepts_incomplete_or_mixed_options() {
        assert_eq!(command(&[]), Command::Dormant);
        for args in [
            vec!["--isolated-content-smoke"],
            vec!["--help", "--isolated-content-smoke"],
            vec!["--isolated-content-smoke", "/tmp/a", "--version"],
        ] {
            assert_eq!(
                command(&args.into_iter().map(OsString::from).collect::<Vec<_>>()),
                Command::Invalid
            );
        }
        let args = ["--isolated-content-smoke".into(), "/tmp/a".into()];
        #[cfg(not(feature = "isolated-content-smoke"))]
        assert_eq!(command(&args), Command::Invalid);
        #[cfg(feature = "isolated-content-smoke")]
        assert_eq!(command(&args), Command::Smoke("/tmp/a".into()));
    }

    #[test]
    fn clock_smoke_is_explicit_and_never_mixed_with_other_commands() {
        assert_eq!(command(&[]), Command::Dormant);
        for args in [
            vec!["--isolated-clock-smoke"],
            vec!["--help", "--isolated-clock-smoke"],
            vec!["--isolated-clock-smoke", "/tmp/a", "--version"],
            vec![
                "--isolated-clock-smoke",
                "/tmp/a",
                "--isolated-content-smoke",
                "/tmp/b",
            ],
        ] {
            assert_eq!(
                command(&args.into_iter().map(OsString::from).collect::<Vec<_>>()),
                Command::Invalid
            );
        }
        let args = ["--isolated-clock-smoke".into(), "/tmp/a".into()];
        #[cfg(not(feature = "isolated-content-smoke"))]
        assert_eq!(command(&args), Command::Invalid);
        #[cfg(feature = "isolated-content-smoke")]
        assert_eq!(command(&args), Command::ClockSmoke("/tmp/a".into()));
    }
    #[test]
    fn exact_output_smoke_remains_explicit_and_opt_in() {
        assert_eq!(command(&[]), Command::Dormant);
        for args in [
            vec!["--isolated-output-smoke"],
            vec!["--help", "--isolated-output-smoke"],
            vec![
                "--isolated-output-smoke",
                "/tmp/a",
                "--isolated-clock-smoke",
                "/tmp/b",
            ],
        ] {
            assert_eq!(
                command(&args.into_iter().map(OsString::from).collect::<Vec<_>>()),
                Command::Invalid
            );
        }
        let args = ["--isolated-output-smoke".into(), "/tmp/a".into()];
        #[cfg(not(feature = "isolated-output-smoke"))]
        assert_eq!(command(&args), Command::Invalid);
        #[cfg(feature = "isolated-output-smoke")]
        assert_eq!(command(&args), Command::OutputSmoke("/tmp/a".into()));
    }
}
