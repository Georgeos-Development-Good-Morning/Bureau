//! Bureau's tray app (stage E): a tray icon, the companion running in it, and a settings window
//! that exists only while it is open. Built in WSL for x86_64-pc-windows-gnu, see
//! docs/adr/0006-tauri-build.md.

pub mod autostart;
pub mod commands;
pub mod controls;
pub mod hidden_window;
pub mod lifecycle;
pub mod logfile;
pub mod migration_cleanup;
pub mod single;
pub mod tray;
pub mod update_check;
pub mod usage;

use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use bureau_core::status::UpdateView;
use tauri::RunEvent;
use tokio::runtime::Builder;
use tokio::sync::watch;

use commands::{Ctx, Shared};

/// Notes where each panic happened in the tray log, then runs the default hook. Only the place:
/// the message can carry text from outside (a reading, a reply) that the log must not hold.
fn log_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread = thread.name().unwrap_or("unnamed");
        match info.location() {
            Some(at) => tracing::error!(
                "panic at {}:{}:{} (thread {thread})",
                at.file(),
                at.line(),
                at.column()
            ),
            None => tracing::error!("panic at an unknown place (thread {thread})"),
        }
        default(info);
    }));
}

/// Starts the tray app and returns when it ends.
pub fn run() -> ExitCode {
    // First, while the process has one thread (see `take_env_secrets`).
    bureau_core::secrets::take_env_secrets();
    let dir = bureau_core::paths::config_dir();
    let dir = std::path::absolute(&dir).unwrap_or(dir);
    let _ = std::fs::create_dir_all(&dir);
    bureau_core::logging::init_logging_to(logfile::LogFile::open(&dir.join(logfile::LOG_NAME)));
    log_panics();

    let instance = single::mutex_name(&dir);
    let _single = match single::acquire(&instance) {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            // Starting it again (the Start menu entry) shows the running one's settings.
            let told = hidden_window::ask_running_instance_to_open_settings(&instance);
            tracing::info!(
                "already running for this config folder (told it to open settings: {told})"
            );
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            tracing::error!("couldn't take the single-instance mutex: {e}");
            return ExitCode::FAILURE;
        }
    };

    // One small runtime for the commands and the update check. Tauri would otherwise start its
    // own with a worker per core. The companion's runtime is separate (pause drops it).
    let app_runtime = match Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("bureau-app")
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!("couldn't start the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    tauri::async_runtime::set(app_runtime.handle().clone());

    let secrets = bureau_core::secrets::system();
    if !secrets.has_keychain() {
        tracing::error!("no OS keychain on this platform");
        return ExitCode::FAILURE;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let companion = lifecycle::Companion::new(&dir, lifecycle::real_runner(), tray::show_state);
    let ctx: Shared = Arc::new(Ctx {
        dir: dir.clone(),
        version: env!("CARGO_PKG_VERSION"),
        secrets,
        controls: Arc::new(controls::AppControls::new(
            companion.clone(),
            autostart::Autostart::system(),
            exe,
        )),
        update: Mutex::new(UpdateView::unknown()),
        paired: Box::new(commands::real_paired),
        paired_seen: Mutex::new(None),
        write_lock: Mutex::new(()),
        update_gate: commands::Gate::new(commands::UPDATE_MIN_INTERVAL),
        pause_gate: commands::Gate::new(commands::PAUSE_MIN_INTERVAL),
        secrets_seen: Mutex::new(None),
    });
    let (cancel_tx, cancel_rx) = watch::channel(false);

    let instance_name = instance.clone();
    let setup_companion = companion.clone();
    let setup_ctx = ctx.clone();
    let tray_ctx = ctx.clone();
    let runtime_handle = app_runtime.handle().clone();
    let built = tauri::Builder::default()
        .manage(ctx)
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_settings,
            commands::set_setting,
            commands::set_light_layout,
            commands::check_update_now,
            commands::set_secret,
            commands::get_config,
            commands::set_paused,
            commands::rescan_lights,
            commands::open_log_folder,
            commands::open_config_file,
        ])
        .setup(move |app| {
            tray::build(app, tray_ctx.clone())?;
            let (quit_handle, open_handle) = (app.handle().clone(), app.handle().clone());
            if let Err(e) = hidden_window::spawn(
                &instance_name,
                move || quit_handle.exit(0),
                move || {
                    // Windows are made on the main thread.
                    let on_main = open_handle.clone();
                    let _ = open_handle.run_on_main_thread(move || tray::open_settings(&on_main));
                },
            ) {
                tracing::warn!("couldn't create the window the installer closes: {e}");
            }
            setup_companion.start();
            let (mut cancel, mut cancel_cleanup) = (cancel_rx.clone(), cancel_rx);
            // The copy of the Python app kept for a rollback goes after 24 hours.
            runtime_handle.spawn(async move {
                migration_cleanup::run(
                    migration_cleanup::Dirs::from_environment().ok(),
                    migration_cleanup::EVERY,
                    &mut cancel_cleanup,
                )
                .await;
            });
            runtime_handle.spawn(async move {
                let found = lifecycle::after_delay(
                    lifecycle::FIRST_UPDATE_CHECK_AFTER,
                    &mut cancel,
                    || setup_ctx.check_update_now(),
                )
                .await;
                if let Some(view) = found {
                    tracing::info!("update check: {}", view.message);
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!());
    let app = match built {
        Ok(app) => app,
        Err(e) => {
            tracing::error!("couldn't build the app: {e}");
            return ExitCode::FAILURE;
        }
    };
    app.run(move |_app, event| match event {
        // Closing the settings window must not end the tray: only Quit (code Some) does.
        RunEvent::ExitRequested { api, code, .. } if code.is_none() => api.prevent_exit(),
        RunEvent::Exit => {
            let _ = cancel_tx.send(true);
            companion.stop_for_exit();
        }
        _ => {}
    });
    ExitCode::SUCCESS
}
