//! The tray icon, its menu (Open settings, Pause/Resume, Quit) and the settings window.
//!
//! The window is created when asked for and destroyed when closed, never hidden: a hidden
//! window keeps all six WebView2 processes alive (docs/adr/0006-tauri-build.md).

use std::sync::{Arc, OnceLock};

use bureau_core::standing::Standing;
use bureau_core::status::RunState;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::commands::Shared;

pub const SETTINGS_LABEL: &str = "settings";

struct Ui {
    pause: MenuItem<Wry>,
    tray: TrayIcon<Wry>,
}

/// Set once the tray exists; state changes before that have nothing to update.
static UI: OnceLock<Ui> = OnceLock::new();

pub fn menu_text(state: RunState) -> &'static str {
    match state {
        RunState::Running => "Pause",
        RunState::Paused | RunState::Blocked | RunState::Stopped => "Resume",
    }
}

/// The icon's tooltip: what the window's Status page says (`Standing`), shortened.
pub fn tooltip(standing: &Standing) -> String {
    standing.tooltip()
}

/// Called from whichever thread changed the companion's state or standing, and never waits for the
/// main thread: `set_text` and `set_tooltip` do when called elsewhere, the caller may hold the
/// companion's lock, and Quit takes that lock on the main thread (the two waited for each other).
/// So the drawing is only handed over; the main thread draws in the order it was handed.
pub fn show_state(state: RunState, standing: &Standing) {
    let Some(ui) = UI.get() else { return };
    let (text, tip) = (menu_text(state), tooltip(standing));
    let _ = ui.tray.app_handle().run_on_main_thread(move || {
        if let Some(ui) = UI.get() {
            let _ = ui.pause.set_text(text);
            let _ = ui.tray.set_tooltip(Some(tip));
        }
    });
}

/// The only addresses the settings window may be at: the app's own page. (Windows serves the
/// bundled page as `http://tauri.localhost`; `tauri://localhost` is the same origin elsewhere.)
pub fn allowed_navigation(url: &tauri::Url) -> bool {
    matches!(
        (url.scheme(), url.host_str(), url.port()),
        ("http", Some("tauri.localhost"), None) | ("tauri", Some("localhost"), None)
    )
}

/// The sections of the settings window, for opening it on one (`BUREAU_SETTINGS_PAGE`, used by
/// the screenshot run); anything else opens it on Status.
pub const PAGES: &[&str] = &[
    "status",
    "board",
    "lights",
    "shortcuts",
    "github",
    "transit",
    "websites",
    "claude",
    "keys",
    "updates",
];

pub fn settings_page(page: Option<&str>) -> String {
    match page.filter(|p| PAGES.contains(p)) {
        Some(p) => format!("index.html#{p}"),
        None => "index.html".into(),
    }
}

pub fn open_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(SETTINGS_LABEL) {
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    let built = tauri::WebviewWindowBuilder::new(
        app,
        SETTINGS_LABEL,
        tauri::WebviewUrl::App(
            settings_page(std::env::var("BUREAU_SETTINGS_PAGE").ok().as_deref()).into(),
        ),
    )
    .title("Bureau")
    .inner_size(900.0, 600.0)
    .min_inner_size(720.0, 480.0)
    .on_navigation(allowed_navigation)
    .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
    .build();
    if let Err(e) = built {
        tracing::warn!("couldn't open the settings window: {e}");
    }
}

pub fn build(app: &tauri::App, ctx: Shared) -> tauri::Result<()> {
    let state = ctx.controls.live().state;
    let standing = ctx.controls.standing();
    let open = MenuItem::with_id(app, "open", "Open settings", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", menu_text(state), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &pause, &quit])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| tauri::Error::AssetNotFound("icon".into()))?;
    let tray = TrayIconBuilder::new()
        .icon(icon)
        .tooltip(tooltip(&standing))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => open_settings(app),
            "pause" => {
                // As the window's button: through the pause gate, and off the UI thread (a
                // resume joins the old runtime, which can take seconds).
                let ctx = Arc::clone(&ctx);
                drop(tauri::async_runtime::spawn_blocking(move || {
                    ctx.toggle_paused();
                }));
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
    let _ = UI.set(Ui { pause, tray });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_may_only_be_at_the_apps_own_origin() {
        let ok = |u: &str| allowed_navigation(&u.parse().unwrap());
        assert!(ok("http://tauri.localhost/index.html"));
        assert!(ok("tauri://localhost/index.html"));
        for bad in [
            "https://example.com/",
            "http://tauri.localhost.evil.example/",
            "http://tauri.localhost:8080/",
            "https://tauri.localhost/",
            "http://localhost/",
            "http://ipc.localhost/",
            "file:///C:/x.html",
            "data:text/html,hi",
            "javascript:alert(1)",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    #[test]
    fn the_window_opens_on_a_known_section_or_on_status() {
        assert_eq!(settings_page(None), "index.html");
        assert_eq!(settings_page(Some("lights")), "index.html#lights");
        for bad in ["", "x", "lights/../../a", "status#a", "LIGHTS"] {
            assert_eq!(settings_page(Some(bad)), "index.html", "{bad}");
        }
    }

    #[test]
    fn the_menu_offers_pause_only_while_running() {
        assert_eq!(menu_text(RunState::Running), "Pause");
        for s in [RunState::Paused, RunState::Blocked, RunState::Stopped] {
            assert_eq!(menu_text(s), "Resume");
            assert_ne!(tooltip(&Standing::of_gate(s, "")), "Bureau");
        }
        assert_eq!(tooltip(&Standing::paused()), "Bureau (paused)");
    }
}
