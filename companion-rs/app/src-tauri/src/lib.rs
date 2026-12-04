//! Bureau's tray app (stage E): a tray icon and a settings window that exists only while it is
//! open. Built in WSL for x86_64-pc-windows-gnu, see docs/adr/0006-tauri-build.md.

pub mod commands;
pub mod hidden_window;
pub mod tray;
pub mod update_check;

use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use bureau_core::status::{Live, RunState, UpdateView};
use tauri::RunEvent;

use commands::{Controls, Ctx, Shared};

/// Until stage E4 connects the companion and the registry: nothing runs, so the status says so.
struct NotConnectedYet;

impl Controls for NotConnectedYet {
    fn live(&self) -> Live {
        Live {
            state: RunState::Paused,
            detail: "The companion is not connected to the tray yet.".into(),
        }
    }
    fn restart_if_running(&self) {}
    fn autostart_enabled(&self) -> bool {
        false
    }
    fn set_autostart(&self, _on: bool) -> std::io::Result<()> {
        Err(std::io::Error::other("not available yet"))
    }
}

/// Starts the tray app and returns when it ends.
pub fn run() -> ExitCode {
    // First, while the process has one thread (see `take_env_secrets`).
    bureau_core::secrets::take_env_secrets();
    let Some(keyring) = bureau_core::system_keyring() else {
        return ExitCode::FAILURE;
    };
    let ctx: Shared = Arc::new(Ctx {
        dir: bureau_core::paths::config_dir(),
        version: env!("CARGO_PKG_VERSION"),
        keyring,
        controls: Arc::new(NotConnectedYet),
        update: Mutex::new(UpdateView::unknown()),
        paired: Box::new(commands::real_paired),
    });
    let built = tauri::Builder::default()
        .manage(ctx)
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_settings,
            commands::set_setting,
            commands::check_update_now,
            commands::set_secret,
        ])
        .setup(|app| {
            tray::build(app)?;
            let handle = app.handle().clone();
            // If the window can't be made the tray still works; the installer then has to
            // end the app some other way.
            let _ = hidden_window::spawn(move || handle.exit(0));
            Ok(())
        })
        .build(tauri::generate_context!());
    let Ok(app) = built else {
        return ExitCode::FAILURE;
    };
    app.run(|_app, event| {
        // Closing the settings window must not end the tray: only Quit (code Some) does.
        if let RunEvent::ExitRequested { api, code, .. } = event
            && code.is_none()
        {
            api.prevent_exit();
        }
    });
    ExitCode::SUCCESS
}
