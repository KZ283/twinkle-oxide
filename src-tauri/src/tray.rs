//! Port of createTray(), setTrayMenu(), setTrayPercent() and getTrayIconPath().

use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::Value;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::Wry;

use crate::app::{app as get_app, App};
use crate::localization::t;
use crate::util::truthy;
use crate::panel;

const TRAY_ID: &str = "main";

static LAST_MOUSE_MOVE: Mutex<Option<Instant>> = Mutex::new(None);

fn icon_bytes(light: bool, icon: &str) -> &'static [u8] {
    match (light, icon) {
        (true, "mdl2") => include_bytes!("../assets/tray-icons/light/mdl2.ico"),
        (true, "fluent") => include_bytes!("../assets/tray-icons/light/fluent.ico"),
        (true, _) => include_bytes!("../assets/tray-icons/light/icon.ico"),
        (false, "mdl2") => include_bytes!("../assets/tray-icons/dark/mdl2.ico"),
        (false, "fluent") => include_bytes!("../assets/tray-icons/dark/fluent.ico"),
        (false, _) => include_bytes!("../assets/tray-icons/dark/icon.ico"),
    }
}

/// `getTrayIconPath()`
/// The icon that the theme and the `icon` setting select: (light theme, icon style).
fn icon_choice(app: &App) -> (bool, String) {
    let light = truthy(app.last_theme.lock().get("SystemUsesLightTheme"));
    let icon = app.settings.get_key("icon");
    (light, icon.as_str().unwrap_or("icon").to_string())
}

fn tray_icon(app: &App) -> Option<Image<'static>> {
    let (light, icon) = icon_choice(app);
    Image::from_bytes(icon_bytes(light, &icon)).ok()
}

/// The icon choice that the tray shows now. A tray click does not decode the icon again.
static SHOWN_ICON: Mutex<Option<(bool, String)>> = Mutex::new(None);

pub fn create_tray(app: &App) -> tauri::Result<()> {
    *SHOWN_ICON.lock() = None;
    let menu = build_menu(app)?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Twinkle Oxide")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|_handle, event| on_menu_event(event.id().as_ref()))
        .on_tray_icon_event(|_tray, event| match event {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => {
                panel::toggle_tray(get_app(), true);
            }
            TrayIconEvent::Move { rect, .. } => {
                let mut last = LAST_MOUSE_MOVE.lock();
                if matches!(*last, Some(t) if t.elapsed() < Duration::from_millis(500)) {
                    return;
                }
                *last = Some(Instant::now());
                drop(last);
                let a = get_app();
                a.try_eager_update(false);
                a.emit("panel-unsleep", ());
                let pos = rect.position.to_physical::<i32>(1.0);
                let size = rect.size.to_physical::<i32>(1.0);
                crate::scroll::on_tray_move(pos.x, pos.y, size.width, size.height);
            }
            _ => {}
        });
    if let Some(icon) = tray_icon(app) {
        builder = builder.icon(icon);
    }
    builder.build(&app.handle)?;
    Ok(())
}

fn build_menu(app: &App) -> tauri::Result<Menu<Wry>> {
    let h = &app.handle;
    let s = app.settings.get();
    let menu = Menu::new(h)?;

    let has_tod = s["adjustmentTimes"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
    let has_idle = truthy(s.get("detectIdleTimeEnabled"));
    if has_tod {
        menu.append(&CheckMenuItem::with_id(h, "pause-tod", t(app, "GENERIC_PAUSE_TOD"), true, crate::schedule::PAUSED.load(std::sync::atomic::Ordering::SeqCst), None::<&str>)?)?;
    }
    if has_idle {
        menu.append(&CheckMenuItem::with_id(h, "pause-idle", t(app, "GENERIC_PAUSE_IDLE"), true, crate::idle::PAUSED.load(std::sync::atomic::Ordering::SeqCst), None::<&str>)?)?;
    }
    // Profiles submenu
    if let Some(profiles) = s["profiles"].as_array() {
        let items: Vec<(usize, String)> = profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| truthy(p.get("showInMenu")) && truthy(p.get("setBrightness")))
            .map(|(i, p)| (i, p.get("name").and_then(Value::as_str).unwrap_or("").to_string()))
            .collect();
        if !items.is_empty() {
            let sub = Submenu::new(h, t(app, "SETTINGS_PROFILES_TITLE"), true)?;
            for (i, name) in items {
                sub.append(&MenuItem::with_id(h, format!("profile-{i}"), name, true, None::<&str>)?)?;
            }
            menu.append(&sub)?;
        }
    }
    if has_idle || has_tod {
        menu.append(&PredefinedMenuItem::separator(h)?)?;
    }
    menu.append(&MenuItem::with_id(h, "refresh", t(app, "GENERIC_REFRESH_DISPLAYS"), true, None::<&str>)?)?;
    menu.append(&MenuItem::with_id(h, "settings", t(app, "GENERIC_SETTINGS"), true, None::<&str>)?)?;
    menu.append(&PredefinedMenuItem::separator(h)?)?;
    if truthy(s.get("isDev")) {
        let dbg = Submenu::new(h, "DEBUG", true)?;
        dbg.append(&MenuItem::with_id(h, "debug-restart-panel", "RESTART PANEL", true, None::<&str>)?)?;
        dbg.append(&MenuItem::with_id(h, "debug-hide-panel", "HIDE PANEL", true, None::<&str>)?)?;
        dbg.append(&MenuItem::with_id(h, "debug-tod", "DO CURRENT TOD", true, None::<&str>)?)?;
        menu.append(&dbg)?;
    }
    menu.append(&MenuItem::with_id(h, "quit", t(app, "GENERIC_QUIT"), true, None::<&str>)?)?;
    Ok(menu)
}

fn on_menu_event(id: &str) {
    let a = get_app();
    match id {
        "refresh" => a.refresh_monitors_async(true, true),
        // Build the web view off the UI thread: window creation in an event handler can block it.
        "settings" => {
            std::thread::spawn(|| crate::settings_window::open(get_app()));
        }
        "quit" => a.quit(),
        "debug-restart-panel" => panel::restart_panel(a),
        "debug-hide-panel" => panel::show_panel(a, false),
        "debug-tod" => crate::schedule::apply_now(),
        // The check items flip their own mark on a click. Keep the flags in step.
        "pause-tod" => {
            crate::schedule::PAUSED.fetch_xor(true, std::sync::atomic::Ordering::SeqCst);
        }
        "pause-idle" => {
            crate::idle::PAUSED.fetch_xor(true, std::sync::atomic::Ordering::SeqCst);
        }
        other => {
            if let Some(i) = other.strip_prefix("profile-").and_then(|i| i.parse::<usize>().ok()) {
                std::thread::spawn(move || crate::profiles::apply_profile_brightness_index(get_app(), i));
            }
        }
    }
}

/// `setTrayMenu()`
pub fn set_menu(app: &App) {
    let Some(tray) = app.handle.tray_by_id(TRAY_ID) else { return };
    if let Ok(menu) = build_menu(app) {
        let _ = tray.set_menu(Some(menu));
    }
}

/// Run a tray change on the UI thread and do not wait for it.
///
/// From another thread, each Tauri tray call (`set_icon`, `set_tooltip`) waits for the UI thread
/// without a time limit. A hotkey, the pipe, UDP and the timers change the brightness on worker
/// threads, so a busy or blocked UI thread stopped them for good. On the UI thread, the job runs
/// at once.
fn on_ui_thread(app: &App, job: impl FnOnce(&tauri::AppHandle) + Send + 'static) {
    let handle = app.handle.clone();
    let _ = app.handle.run_on_main_thread(move || job(&handle));
}

pub fn update_icon(app: &App) {
    let choice = icon_choice(app);
    // SHOWN_ICON is locked only on the UI thread. Before, a worker thread kept the lock while
    // `set_icon` waited for the UI thread, and a tray click on the UI thread waited for the
    // lock: the two threads waited for each other for good.
    on_ui_thread(app, move |h| {
        let Some(tray) = h.tray_by_id(TRAY_ID) else { return };
        let mut shown = SHOWN_ICON.lock();
        if shown.as_ref() == Some(&choice) {
            return;
        }
        if let Ok(icon) = Image::from_bytes(icon_bytes(choice.0, &choice.1)) {
            if tray.set_icon(Some(icon)).is_ok() {
                *shown = Some(choice);
            }
        }
    });
}

/// The tray tooltip for the monitors: the mean brightness of the DDC/CI and WMI displays.
fn tray_percent_text<'a>(monitors: impl IntoIterator<Item = &'a Value>) -> Option<String> {
    let (sum, n) = monitors.into_iter().fold((0.0, 0), |(s, n), m| match m.get("type").and_then(Value::as_str) {
        Some("ddcci") | Some("wmi") => (s + m.get("brightness").and_then(Value::as_f64).unwrap_or(0.0), n + 1),
        _ => (s, n),
    });
    (n > 0).then(|| format!("Twinkle Oxide ({}%)", (sum / n as f64).floor() as i64))
}

/// `setTrayPercent()`
pub fn set_tray_percent(app: &App) {
    let Some(text) = tray_percent_text(app.monitors.lock().values()) else { return };
    on_ui_thread(app, move |h| {
        if let Some(tray) = h.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(text));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tooltip_shows_the_mean_of_ddcci_and_wmi_displays() {
        let list = [
            json!({ "type": "ddcci", "brightness": 40 }),
            json!({ "type": "wmi", "brightness": 61 }),
            json!({ "type": "none", "brightness": 100 }),
            json!({ "type": "studio-display", "brightness": 0 }),
        ];
        assert_eq!(tray_percent_text(&list).as_deref(), Some("Twinkle Oxide (50%)"));
        assert_eq!(tray_percent_text(&[json!({ "type": "none" })]), None);
        assert_eq!(tray_percent_text(&[]), None);
    }
}
