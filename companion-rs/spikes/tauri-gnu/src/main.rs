#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Spike: a tray icon with no window at start. The settings window is created when asked and
//! either hidden or destroyed when closed (BUREAU_SPIKE_CLOSE=hide|destroy, default destroy).
//! A file `ctl.txt` next to the exe (contents `open`, `close`, `quit`) drives it for
//! measurements; the real app has no such thread.
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

fn hide_mode() -> bool {
    std::env::var("BUREAU_SPIKE_CLOSE").map(|v| v == "hide").unwrap_or(false)
}

fn open_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Bureau")
        .inner_size(640.0, 480.0)
        .build();
    if let Ok(w) = built {
        if hide_mode() {
            let w2 = w.clone();
            w.on_window_event(move |e| {
                if let WindowEvent::CloseRequested { api, .. } = e {
                    api.prevent_close();
                    let _ = w2.hide();
                }
            });
        }
    }
}

fn close_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.close(); // same path as the X button: CloseRequested first
    }
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let open = MenuItem::with_id(app, "open", "Open settings", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let icon = app.default_window_icon().cloned().expect("icon");
            TrayIconBuilder::new()
                .icon(icon)
                .tooltip("Bureau spike")
                .menu(&menu)
                .on_menu_event(|app, ev| match ev.id().as_ref() {
                    "open" => open_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let path = std::env::current_exe().unwrap().with_file_name("ctl.txt");
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if let Ok(cmd) = std::fs::read_to_string(&path) {
                        let _ = std::fs::remove_file(&path);
                        let h = handle.clone();
                        match cmd.trim() {
                            "open" => { let h2 = h.clone(); let _ = h.run_on_main_thread(move || open_window(&h2)); }
                            "close" => { let h2 = h.clone(); let _ = h.run_on_main_thread(move || close_window(&h2)); }
                            "quit" => h.exit(0),
                            _ => {}
                        }
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("build the spike")
        .run(|_app, event| {
            if let RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit(); // closing the last window must not end the tray
                }
            }
        });
}
