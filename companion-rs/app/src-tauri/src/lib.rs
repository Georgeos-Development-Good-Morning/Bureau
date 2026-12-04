//! Bureau's tray app (stage E): a tray icon and a settings window that exists only while it is
//! open. Built in WSL for x86_64-pc-windows-gnu, see docs/adr/0006-tauri-build.md.

pub mod hidden_window;
pub mod tray;

use std::process::ExitCode;

use tauri::RunEvent;

/// Starts the tray app and returns when it ends.
pub fn run() -> ExitCode {
    let built = tauri::Builder::default()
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
