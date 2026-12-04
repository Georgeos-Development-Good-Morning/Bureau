//! The tray icon, its menu (Open settings, Pause/Resume, Quit) and the settings window.
//!
//! The window is created when asked for and destroyed when closed, never hidden: a hidden
//! window keeps all six WebView2 processes alive (docs/adr/0006-tauri-build.md).
//!
//! Pause only flips the menu text here; stage E4 connects it to the companion.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

pub const SETTINGS_LABEL: &str = "settings";

static PAUSED: AtomicBool = AtomicBool::new(false);

pub fn menu_text(paused: bool) -> &'static str {
    if paused { "Resume" } else { "Pause" }
}

pub fn open_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(SETTINGS_LABEL) {
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    let _ = tauri::WebviewWindowBuilder::new(
        app,
        SETTINGS_LABEL,
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("Bureau")
    .inner_size(560.0, 640.0)
    .build();
}

pub fn build(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open settings", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", menu_text(false), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &pause, &quit])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| tauri::Error::AssetNotFound("icon".into()))?;
    let pause_item = pause.clone();
    TrayIconBuilder::new()
        .icon(icon)
        .tooltip("Bureau")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => open_settings(app),
            "pause" => {
                let paused = !PAUSED.fetch_xor(true, Ordering::SeqCst);
                let _ = pause_item.set_text(menu_text(paused));
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open_settings(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pause_item_says_what_it_will_do() {
        assert_eq!(menu_text(false), "Pause");
        assert_eq!(menu_text(true), "Resume");
    }
}
