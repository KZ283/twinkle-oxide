//! The settings window: `createSettings()` and its window IPC from electron.js.
//!
//! The window exists only while it is open. Close destroys it, so no hidden web view
//! keeps memory.

use crate::app::{app as get_app, App};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

pub const SETTINGS_LABEL: &str = "settings";

/// True while a create call runs, so two fast clicks make one window.
static CREATING: AtomicBool = AtomicBool::new(false);

pub fn settings_window(app: &App) -> Option<WebviewWindow> {
    app.handle.get_webview_window(SETTINGS_LABEL)
}

/// `createSettings()`: open the window, or focus it when it is open.
pub fn open(app: &App) {
    if let Some(w) = settings_window(app) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    if CREATING.swap(true, Ordering::SeqCst) {
        return;
    }
    // Size as the original: 1024x720 on large work areas, else 600x500 (logical pixels).
    let (w, h) = app
        .handle
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| {
            let s = m.scale_factor();
            let wa = m.work_area().size;
            (wa.width as f64 / s, wa.height as f64 / s)
        })
        .unwrap_or((1920.0, 1080.0));
    let built = WebviewWindowBuilder::new(&app.handle, SETTINGS_LABEL, WebviewUrl::App("settings.html".into()))
        .title("Twinkle Oxide Settings")
        .inner_size(if w >= 1200.0 { 1024.0 } else { 600.0 }, if h >= 768.0 { 720.0 } else { 500.0 })
        .min_inner_size(600.0, 450.0)
        .decorations(false)
        .resizable(true)
        .maximizable(true)
        .minimizable(true)
        .visible(false)
        .center()
        .build();
    CREATING.store(false, Ordering::SeqCst);
    let Ok(win) = built else { return };
    win.on_window_event(|event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => send_bounds(get_app()),
        WindowEvent::Focused(f) => get_app().emit_to(SETTINGS_LABEL, "settings-focus", *f),
        _ => {}
    });
}

/// The page is ready: show the window after a short delay, as the original does.
pub fn on_ready(app: &App) {
    let Some(win) = settings_window(app) else { return };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let a = get_app();
        crate::panel::send_mica_wallpaper(a);
        // The original checks when the settings window opens (here: the daily check, if on).
        crate::updates::check(a, false);
        let _ = win.show();
        let _ = win.set_focus();
        send_bounds(a);
    });
}

/// `sendSettingsBounds()`: the window position in logical pixels, for the mica background.
pub fn send_bounds(app: &App) {
    let Some(win) = settings_window(app) else { return };
    let (Ok(pos), Ok(scale)) = (win.inner_position(), win.scale_factor()) else { return };
    app.emit_to(SETTINGS_LABEL, "settingsWindowMove", json!([pos.x as f64 / scale, pos.y as f64 / scale]));
}

/// The custom title bar buttons (`windowMinimize`, `windowToggleMaximize`, `windowClose`)
/// and the drag region (`windowStartDrag`, in place of `-webkit-app-region: drag`).
pub fn window_command(win: &WebviewWindow, channel: &str) {
    match channel {
        "windowMinimize" => {
            let _ = win.minimize();
        }
        "windowToggleMaximize" => {
            if win.is_maximized().unwrap_or(false) {
                let _ = win.unmaximize();
            } else {
                let _ = win.maximize();
            }
        }
        "windowClose" => {
            let _ = win.close();
        }
        "windowStartDrag" => {
            let _ = win.start_dragging();
        }
        _ => {}
    }
}
