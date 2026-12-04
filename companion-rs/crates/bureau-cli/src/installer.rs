//! The commands the installer and the Start menu call: `migrate`, `rollback`, `stop-app` and
//! `shortcut`. They run before anything else starts (no config load: a damaged config must not
//! stop an install) and print plain lines for the installer's log.
//!
//! Exit codes the installer reads: 0 done or nothing to do, 20 migrated from the Python app,
//! 21 a Python install is registered that doesn't look like ours (left alone: the installer
//! stops), 3 a running app would not close, 1 any other failure (the message says what, and whether
//! anything was changed).

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

pub const EXIT_MIGRATED: u8 = 20;
pub const EXIT_LEFT_ALONE: u8 = 21;
pub const EXIT_APP_RUNNING: u8 = 3;

#[derive(Parser)]
#[command(name = "bureau", about = "Bureau installer helpers")]
struct InstallerCli {
    #[command(subcommand)]
    command: Installer,
}

#[derive(Subcommand)]
enum Installer {
    /// Move from the Python app's install (keeps a copy to go back to)
    Migrate {
        #[command(subcommand)]
        action: MigrateAction,
    },
    /// Go back to the Python app from the copy the migration kept
    Rollback {
        /// The Rust Bureau.exe to close and replace (default: Bureau.exe beside this program)
        #[arg(long)]
        exe: Option<PathBuf>,
    },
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

#[derive(Subcommand)]
enum MigrateAction {
    /// Say whether a Python install is there and would be migrated (changes nothing)
    Check,
    /// Do it: close the Python app, keep a copy, uninstall it, restore autostart
    Apply {
        /// The Rust Bureau.exe that is about to be installed (autostart will name it)
        #[arg(long)]
        exe: PathBuf,
    },
    /// Remove the kept copy (after 24 hours, or now with --force)
    Cleanup {
        #[arg(long)]
        force: bool,
    },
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
    #[arg(long, default_value = bureau_core::migrate::APP_USER_MODEL_ID)]
    aumid: String,
}

const NAMES: [&str; 4] = ["migrate", "rollback", "stop-app", "shortcut"];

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
    use bureau_core::migrate::{self, Cleanup, Dirs, Migration};
    use std::time::Duration;

    use crate::installer_windows::{
        HkcuRegistry, InnoUninstaller, ShortcutSpec, WindowStopper, create_shortcut,
    };

    /// The folders, each of them absolute (an empty or relative %APPDATA% would otherwise
    /// aim file operations at the current folder).
    fn dirs() -> Result<Dirs, String> {
        let data = bureau_core::private::updates_dir()
            .parent()
            .map(PathBuf::from)
            .unwrap_or_default();
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default();
        let dirs = Dirs {
            config: bureau_core::paths::config_dir(),
            data,
            start_menu: appdata
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        };
        for (name, dir) in [
            ("settings", &dirs.config),
            ("data", &dirs.data),
            ("Start menu", &dirs.start_menu),
        ] {
            let text = dir.to_string_lossy();
            if !migrate::is_drive_path(&text) {
                return Err(format!(
                    "the {name} folder ({text}) is not an absolute local path; check %APPDATA% and %LOCALAPPDATA%"
                ));
            }
        }
        Ok(dirs)
    }
    /// Commands that change files or the registry do not run elevated: they would write
    /// into the wrong profile and trust the wrong keys.
    fn refuse_elevated() -> Option<ExitCode> {
        match bureau_core::private::refuse_if_elevated(bureau_core::private::is_elevated()) {
            Ok(()) => None,
            Err(e) => {
                eprintln!("{e}");
                Some(ExitCode::FAILURE)
            }
        }
    }
    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }
    fn tray_stopper(class: Option<&str>, timeout: u64) -> WindowStopper {
        WindowStopper {
            title: migrate::TRAY_WINDOW_TITLE.into(),
            class: class.map(String::from),
            timeout: Duration::from_secs(timeout),
        }
    }
    fn fail(e: &migrate::MigrateError) -> ExitCode {
        eprintln!("{e}");
        match e {
            migrate::MigrateError::AppRunning(_) => ExitCode::from(EXIT_APP_RUNNING),
            _ => ExitCode::FAILURE,
        }
    }

    let mut log = |line: &str| println!("{line}");
    match command {
        Installer::StopApp {
            exe,
            class,
            timeout,
        } => match migrate::AppStopper::stop(&tray_stopper(class.as_deref(), timeout), &exe) {
            migrate::StopResult::Stopped => {
                println!("closed {}", exe.display());
                ExitCode::SUCCESS
            }
            migrate::StopResult::NotRunning => ExitCode::SUCCESS,
            migrate::StopResult::StillRunning(why) => {
                eprintln!("{why}");
                ExitCode::from(EXIT_APP_RUNNING)
            }
        },
        Installer::Migrate { action } => match action {
            MigrateAction::Check => {
                match migrate::detect(&HkcuRegistry::system()) {
                    Ok(Some(found)) => println!(
                        "the Python Bureau {} is installed in {}",
                        found.version.as_deref().unwrap_or("(version unknown)"),
                        found.dir.display()
                    ),
                    Ok(None) => println!("no Python Bureau install found"),
                    Err(why) => println!("{why}"),
                }
                ExitCode::SUCCESS
            }
            MigrateAction::Apply { exe } => {
                if let Some(code) = refuse_elevated() {
                    return code;
                }
                let dirs = match dirs() {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::FAILURE;
                    }
                };
                let mut registry = HkcuRegistry::system();
                let uninstaller = InnoUninstaller {
                    registry: HkcuRegistry::system(),
                    wait: Duration::from_secs(90),
                };
                // The Python tray has the same title but not our window class, so only the
                // program path identifies it.
                let stopper = tray_stopper(None, 15);
                let result = migrate::migrate(&mut migrate::Env {
                    dirs: &dirs,
                    registry: &mut registry,
                    stopper: &stopper,
                    uninstaller: &uninstaller,
                    now_unix: now(),
                    new_exe: &exe,
                    log: &mut log,
                });
                match result {
                    Ok(Migration::NothingToMigrate(None)) => ExitCode::SUCCESS,
                    Ok(Migration::NothingToMigrate(Some(why))) => {
                        eprintln!("{why}");
                        ExitCode::from(EXIT_LEFT_ALONE)
                    }
                    Ok(Migration::Migrated { .. }) => {
                        println!("migrated; `bureau-cli rollback` goes back");
                        ExitCode::from(EXIT_MIGRATED)
                    }
                    Err(e) => fail(&e),
                }
            }
            MigrateAction::Cleanup { force } => {
                let dirs = match dirs() {
                    Ok(d) => d,
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::FAILURE;
                    }
                };
                match migrate::cleanup(&dirs, now(), force) {
                    Ok(Cleanup::NoCopy) => {
                        println!("no copy of the Python app is kept");
                        ExitCode::SUCCESS
                    }
                    Ok(Cleanup::TooEarly(left)) => {
                        println!(
                            "the copy is kept for {} more hour(s) (--force removes it now)",
                            left.div_ceil(3600)
                        );
                        ExitCode::SUCCESS
                    }
                    Ok(Cleanup::Removed) => {
                        println!("removed the copy of the Python app");
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(&e),
                }
            }
        },
        Installer::Rollback { exe } => {
            if let Some(code) = refuse_elevated() {
                return code;
            }
            let dirs = match dirs() {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            let exe = exe.or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.join("Bureau.exe")))
            });
            let Some(exe) = exe else {
                eprintln!("can't tell which Bureau.exe to replace; pass --exe");
                return ExitCode::FAILURE;
            };
            match migrate::rollback(
                &dirs,
                &mut HkcuRegistry::system(),
                &tray_stopper(None, 15),
                &exe,
                &mut log,
            ) {
                Ok(done) => {
                    println!(
                        "the Python Bureau {} is back in {}",
                        done.version.as_deref().unwrap_or(""),
                        done.dir.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(&e),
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
        assert!(dispatch(&args(&["bureau", "--host", "x", "migrate", "check"])).is_none());
    }

    /// The installer script and the Rust code share names and numbers; this pins them together.
    #[test]
    fn the_installer_script_agrees_with_the_code() {
        use bureau_core::migrate as m;
        let nsi = include_str!("../../../installer/bureau.nsi");
        let has = |text: &str| assert!(nsi.contains(text), "bureau.nsi lacks {text}");
        // The Inno key (written in the script as a define) and the Rust uninstall key.
        has(m::INNO_UNINSTALL_KEY);
        has(m::RUST_UNINSTALL_KEY);
        has(m::RUST_INSTALL_KEY);
        has(m::RUN_KEY);
        has(&format!("\"{}\"", m::RUN_VALUE));
        has(m::ROLLBACK_SHORTCUT);
        // What the uninstaller deletes is what the rollback removes.
        for name in m::RUST_FILES {
            has(&format!("\\{name}\""));
        }
        // The exit codes the script reads.
        has(&format!("EXIT_APP_RUNNING {EXIT_APP_RUNNING}"));
        has(&format!("EXIT_MIGRATED {EXIT_MIGRATED}"));
        has(&format!("EXIT_LEFT_ALONE {EXIT_LEFT_ALONE}"));
        has(bureau_core::selfupdate::DIR_ARG);
        // The self-update's arguments (stage C) and the marker it looks for.
        for arg in bureau_core::selfupdate::INSTALLER_ARGS {
            has(arg.split('=').next().unwrap());
        }
        has(bureau_core::selfupdate::MARKER_FILE);
        // Non-solid compression.
        assert!(nsi.lines().any(|l| l.starts_with("SetCompressor lzma")));
        assert!(!nsi.contains("SetCompressor /SOLID"));
    }

    #[test]
    fn the_commands_parse() {
        for line in [
            &["bureau", "migrate", "check"][..],
            &["bureau", "migrate", "apply", "--exe", "C:/x/Bureau.exe"],
            &["bureau", "migrate", "cleanup", "--force"],
            &["bureau", "rollback"],
            &[
                "bureau",
                "stop-app",
                "--exe",
                "C:/x/Bureau.exe",
                "--timeout",
                "3",
            ],
            &["bureau", "shortcut", "--lnk", "a.lnk", "--target", "b.exe"],
        ] {
            assert!(InstallerCli::try_parse_from(line).is_ok(), "{line:?}");
        }
        assert!(InstallerCli::try_parse_from(["bureau", "migrate", "apply"]).is_err());
    }
}
