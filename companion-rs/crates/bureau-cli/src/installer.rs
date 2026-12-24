//! The commands the installer and uninstaller call: `stop-app` and `shortcut`. They run before
//! anything else starts (no config load: a damaged config must not stop an install) and print
//! plain lines for the installer's log.
//!
//! Exit codes the installer reads: 0 done or nothing to do, 3 a running app would not close, 1 any
//! other failure (the message says what).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

pub const EXIT_APP_RUNNING: u8 = 3;

#[derive(Parser)]
#[command(name = "bureau", about = "Bureau installer helpers")]
struct InstallerCli {
    #[command(subcommand)]
    command: Installer,
}

#[derive(Subcommand)]
enum Installer {
    /// Ask the running tray of one program to quit and wait for it
    StopApp {
        /// The program whose tray to close (a window of any other program is left alone)
        #[arg(long)]
        exe: PathBuf,
        /// Also require this window class
        #[arg(long)]
        class: Option<String>,
        /// Seconds to wait for it to end
        #[arg(long, default_value_t = 15)]
        timeout: u64,
    },
    /// Write a Start menu shortcut that carries the app's AppUserModelID
    Shortcut(ShortcutArgs),
}

#[derive(Args)]
struct ShortcutArgs {
    #[arg(long)]
    lnk: PathBuf,
    #[arg(long)]
    target: PathBuf,
    #[arg(long, default_value = "")]
    arguments: String,
    #[arg(long, default_value = "Bureau companion")]
    description: String,
    #[arg(long, default_value = bureau_core::installed::APP_USER_MODEL_ID)]
    aumid: String,
}

const NAMES: [&str; 2] = ["stop-app", "shortcut"];

/// Runs an installer command if `args` is one (the first word after the program names it).
pub fn dispatch(args: &[OsString]) -> Option<ExitCode> {
    let first = args.get(1)?.to_string_lossy();
    if !NAMES.contains(&first.as_ref()) {
        return None;
    }
    let cli = match InstallerCli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return Some(ExitCode::from(u8::try_from(e.exit_code()).unwrap_or(2)));
        }
    };
    Some(run(cli.command))
}

#[cfg(not(windows))]
fn run(_command: Installer) -> ExitCode {
    eprintln!("the installer commands are for Windows");
    ExitCode::FAILURE
}

#[cfg(windows)]
fn run(command: Installer) -> ExitCode {
    use bureau_core::installed::{AppStopper, StopResult, TRAY_WINDOW_TITLE};
    use std::time::Duration;

    use crate::installer_windows::{ShortcutSpec, WindowStopper, create_shortcut};

    match command {
        Installer::StopApp {
            exe,
            class,
            timeout,
        } => {
            let stopper = WindowStopper {
                title: TRAY_WINDOW_TITLE.into(),
                class,
                timeout: Duration::from_secs(timeout),
            };
            match stopper.stop(&exe) {
                StopResult::Stopped => {
                    println!("closed {}", exe.display());
                    ExitCode::SUCCESS
                }
                StopResult::NotRunning => ExitCode::SUCCESS,
                StopResult::StillRunning(why) => {
                    eprintln!("{why}");
                    ExitCode::from(EXIT_APP_RUNNING)
                }
            }
        }
        Installer::Shortcut(a) => {
            match create_shortcut(&ShortcutSpec {
                lnk: &a.lnk,
                target: &a.target,
                arguments: &a.arguments,
                description: &a.description,
                aumid: &a.aumid,
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("couldn't write {}: {e}", a.lnk.display());
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_installer_commands_are_taken() {
        assert!(dispatch(&args(&["bureau"])).is_none());
        assert!(dispatch(&args(&["bureau", "run"])).is_none());
        assert!(dispatch(&args(&["bureau", "--host", "x", "stop-app"])).is_none());
    }

    /// The installer script and the Rust code share names and numbers; this pins them together.
    #[test]
    fn the_installer_script_agrees_with_the_code() {
        use bureau_core::installed as m;
        let nsi = include_str!("../../../installer/bureau.nsi");
        let has = |text: &str| assert!(nsi.contains(text), "bureau.nsi lacks {text}");
        has(m::RUN_KEY);
        has(&format!("\"{}\"", m::RUN_VALUE));
        // Everything the installer puts in the folder, the uninstaller deletes.
        for name in [
            "Bureau.exe",
            "bureau-cli.exe",
            "WebView2Loader.dll",
            bureau_core::selfupdate::MARKER_FILE,
            "uninstall.exe",
        ] {
            has(&format!("Delete \"$INSTDIR\\{name}\""));
        }
        // The exit codes the script reads.
        has(&format!("EXIT_APP_RUNNING {EXIT_APP_RUNNING}"));
        has(bureau_core::selfupdate::DIR_ARG);
        // Program files are staged, never written in place: a plain `File` skips a locked one
        // silently.
        let batch = include_str!("../../../installer/replace_file.nsh");
        for script in [nsi, batch] {
            assert!(!script.contains("File \"/oname=$INSTDIR"));
            assert!(!script.contains("  File \"${STAGE}"));
        }
        has("!insertmacro InstallFiles");
        let at = |step: &str, name: &str| {
            batch
                .find(&format!("!insertmacro {step} \"{name}\""))
                .unwrap_or_else(|| panic!("{step} missing for {name}"))
        };
        for name in ["bureau-cli.exe", "Bureau.exe", "WebView2Loader.dll"] {
            assert!(at("StageFile", name) < at("ReserveFile", "bureau-cli.exe"));
        }
        for name in [
            "bureau-cli.exe",
            "Bureau.exe",
            "WebView2Loader.dll",
            "installed.marker",
            "uninstall.exe",
        ] {
            assert!(at("ReserveFile", name) < at("PublishFile", "bureau-cli.exe"));
            assert!(at("PublishFile", name) < at("RestoreFile", name));
        }
        // The self-update's arguments (stage C) and the marker it looks for.
        for arg in bureau_core::selfupdate::INSTALLER_ARGS {
            has(arg.split('=').next().unwrap());
        }
        has(bureau_core::selfupdate::MARKER_FILE);
        // The install folder may not climb out of where it seems to be.
        has("${StrStr} $R5 \"$INSTDIR\" \"..\"");
        has("${OrIf} $R5 != \"\"");
        // Nor may one picked on the folder page.
        let page = nsi.find("!insertmacro MUI_PAGE_DIRECTORY").unwrap();
        let leave = nsi.find("MUI_PAGE_CUSTOMFUNCTION_LEAVE DirectoryChosen");
        assert!(leave.is_some_and(|at| at < page));
        has("Function DirectoryChosen\n  Call CheckInstDir");
        // A program file in use is moved aside; what was moved goes with the next setup or the
        // uninstaller.
        assert_eq!(
            nsi.matches("${DeleteOld} \"$INSTDIR\\bureau-cli.exe\"")
                .count(),
            2
        );
        // So does the staging folder of a setup that was stopped.
        assert!(nsi.contains("!insertmacro CleanBatches"));
        assert!(batch.contains("  !insertmacro CleanBatches"));
        // The uninstaller takes Bureau out of the agents' settings before its program goes.
        let deleted = nsi.find("Delete \"$INSTDIR\\bureau-cli.exe\"").unwrap();
        for command in ["claude-setup", "omp-setup"] {
            let call = format!("helper.exe\" {command} --remove --write'");
            assert!(nsi.find(&call).is_some_and(|at| at < deleted), "{command}");
        }
        // Non-solid compression.
        assert!(nsi.lines().any(|l| l.starts_with("SetCompressor lzma")));
        assert!(!nsi.contains("SetCompressor /SOLID"));
    }

    #[test]
    fn the_commands_parse() {
        for line in [
            &[
                "bureau",
                "stop-app",
                "--exe",
                "C:/x/Bureau.exe",
                "--timeout",
                "3",
            ][..],
            &["bureau", "shortcut", "--lnk", "a.lnk", "--target", "b.exe"],
        ] {
            assert!(InstallerCli::try_parse_from(line).is_ok(), "{line:?}");
        }
        // Gone with the move from the Python app: not taken here, and no command of the program's.
        assert!(dispatch(&args(&["bureau", "migrate", "check"])).is_none());
        assert!(dispatch(&args(&["bureau", "rollback"])).is_none());
    }
}
