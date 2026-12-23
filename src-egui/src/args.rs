//! Command-line flags for `claudette-egui`.
//!
//! Three flags do not justify `clap` (about 330 KB of the release binary),
//! so this is a small parser with the same surface the `clap` derive had:
//! `--data-dir <PATH>`, `--debug-port <PORT>` (also
//! `CLAUDETTE_EGUI_DEBUG_PORT`, read by `debug_server::configured_port`),
//! `--no-ipc`, `--no-background` (also `CLAUDETTE_EGUI_NO_BACKGROUND=1`,
//! read in `main`), `--help` and `--version`, each value flag also accepting
//! `--flag=value`. An unknown flag or a bad value prints usage and exits 2,
//! as `clap` did. macOS `-psn_*` process-serial arguments are ignored.

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    /// Override the data directory (same as `CLAUDETTE_DATA_DIR`).
    pub data_dir: Option<PathBuf>,
    /// Start the opt-in localhost automation server on this port.
    pub debug_port: Option<u16>,
    /// Do not start the local IPC server the `claudette` CLI talks to.
    pub no_ipc: bool,
    /// Run no background automation (scheduler, factory supervisor, SCM
    /// polling, remote auto-connect, startup sweeps, notifications).
    pub no_background: bool,
}

/// What the command line asked for.
#[derive(Debug, PartialEq)]
pub enum Parsed {
    Run(Args),
    Help,
    Version,
}

pub const USAGE: &str = "\
Claudette (egui shell)

Usage: claudette-egui [OPTIONS]

Options:
      --data-dir <PATH>    Override the data directory (same as CLAUDETTE_DATA_DIR)
      --debug-port <PORT>  Start the opt-in localhost automation server on this port
                           (127.0.0.1 only) [env: CLAUDETTE_EGUI_DEBUG_PORT=]
      --no-ipc             Do not start the local IPC server the `claudette` CLI talks to
      --no-background      Run no schedules, factories, SCM polling, remote auto-connect
                           or notifications (benchmarks) [env: CLAUDETTE_EGUI_NO_BACKGROUND=1]
  -h, --help               Print help
  -V, --version            Print version
";

/// Parse the arguments after the program name.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Parsed, String> {
    let mut out = Args::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        let text = arg.to_string_lossy().into_owned();
        let (flag, inline) = match text.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (text.clone(), None),
        };
        match flag.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "-V" | "--version" => return Ok(Parsed::Version),
            "--no-ipc" if inline.is_none() => out.no_ipc = true,
            "--no-background" if inline.is_none() => out.no_background = true,
            "--data-dir" => {
                let value = match inline {
                    Some(v) => OsString::from(v),
                    None => it
                        .next()
                        .ok_or("a value is required for '--data-dir <PATH>'")?,
                };
                if value.is_empty() {
                    return Err("a value is required for '--data-dir <PATH>'".into());
                }
                out.data_dir = Some(PathBuf::from(value));
            }
            "--debug-port" => {
                let value = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .ok_or("a value is required for '--debug-port <PORT>'")?
                        .to_string_lossy()
                        .into_owned(),
                };
                let port = value.parse::<u16>().map_err(|_| {
                    format!("invalid value '{value}' for '--debug-port <PORT>': not a port number")
                })?;
                out.debug_port = Some(port);
            }
            // Finder / LaunchServices on old macOS versions.
            f if f.starts_with("-psn_") => {}
            _ => return Err(format!("unexpected argument '{text}' found")),
        }
    }
    Ok(Parsed::Run(out))
}

/// Parse `std::env::args_os()`, handling `--help`, `--version` and errors
/// the way `clap` does (print, then exit 0 or 2).
pub fn from_env() -> Args {
    match parse(std::env::args_os().skip(1)) {
        Ok(Parsed::Run(args)) => args,
        Ok(Parsed::Help) => {
            print!("{USAGE}");
            std::process::exit(0);
        }
        Ok(Parsed::Version) => {
            println!("claudette-egui {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("error: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Parsed, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn no_arguments_runs_with_defaults() {
        assert_eq!(run(&[]), Ok(Parsed::Run(Args::default())));
    }

    #[test]
    fn value_flags_take_separate_or_inline_values() {
        let want = Args {
            data_dir: Some(PathBuf::from("/tmp/c d")),
            debug_port: Some(7432),
            no_ipc: true,
            no_background: true,
        };
        assert_eq!(
            run(&[
                "--data-dir",
                "/tmp/c d",
                "--debug-port",
                "7432",
                "--no-ipc",
                "--no-background"
            ]),
            Ok(Parsed::Run(want))
        );
        let Ok(Parsed::Run(a)) = run(&["--data-dir=/x=y", "--debug-port=0"]) else {
            panic!("inline values parse");
        };
        assert_eq!(a.data_dir, Some(PathBuf::from("/x=y")));
        assert_eq!(a.debug_port, Some(0));
    }

    #[test]
    fn help_and_version_short_circuit() {
        assert_eq!(run(&["--no-ipc", "-h"]), Ok(Parsed::Help));
        assert_eq!(run(&["--help"]), Ok(Parsed::Help));
        assert_eq!(run(&["-V"]), Ok(Parsed::Version));
        assert_eq!(run(&["--version"]), Ok(Parsed::Version));
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(run(&["--bogus"]).is_err());
        assert!(run(&["positional"]).is_err());
        assert!(run(&["--data-dir"]).is_err());
        assert!(run(&["--data-dir="]).is_err());
        assert!(run(&["--debug-port", "http"]).is_err());
        assert!(run(&["--debug-port", "70000"]).is_err());
        assert!(run(&["--no-ipc=1"]).is_err());
        assert!(run(&["--no-background=1"]).is_err());
    }

    #[test]
    fn macos_process_serial_number_is_ignored() {
        assert_eq!(run(&["-psn_0_12345"]), Ok(Parsed::Run(Args::default())));
    }
}
