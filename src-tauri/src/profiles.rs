//! App profiles. Port of startFocusTracking(), windowMatchesProfile() and
//! applyProfileBrightness() of electron.js.
//!
//! A WinEvent hook tells the app when the active window changes. The app does not poll.
//! The hook thread only reads the exe path; a worker thread does the brightness work.

use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::thread;

use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, EVENT_SYSTEM_FOREGROUND, MSG, WINEVENT_OUTOFCONTEXT,
};

use crate::app::{app as get_app, App};
use crate::util::truthy;

/// Apps that never go into the window history.
const IGNORE_APPS: &[&str] = &["twinkletray.exe", "twinkle-tray-rs.exe", "explorer.exe", "electron.exe"];
const HISTORY_LEN: usize = 8;

/// `currentProfile`
static CURRENT: Mutex<Option<Value>> = Mutex::new(None);
/// `preProfileBrightness`
static PRE_PROFILE: Mutex<Option<Map<String, Value>>> = Mutex::new(None);
/// `windowHistory`: app names and exe paths, in memory only.
static HISTORY: Mutex<Vec<Value>> = Mutex::new(Vec::new());
static WORKER: OnceLock<Sender<(String, u32)>> = OnceLock::new();
/// The process of the active brightness profile, while a thread waits for it to exit.
static WATCHED_PID: Mutex<u32> = Mutex::new(0);

/// The overlay type of the active profile, if it sets one.
pub fn current_overlay_type() -> Option<String> {
    let cur = CURRENT.lock();
    let t = cur.as_ref()?.get("overlayType")?.as_str()?;
    matches!(t, "safe" | "aggressive" | "disabled").then(|| t.to_string())
}

/// True when the active profile sets the brightness.
pub fn current_sets_brightness() -> bool {
    CURRENT.lock().as_ref().is_some_and(|p| truthy(p.get("setBrightness")))
}

pub fn window_history() -> Value {
    Value::Array(HISTORY.lock().clone())
}

pub fn start() {
    let (tx, rx) = channel::<(String, u32)>();
    let _ = WORKER.set(tx);
    thread::Builder::new()
        .name("profiles".into())
        .spawn(move || {
            for (path, pid) in rx {
                on_foreground(get_app(), &path, pid);
            }
        })
        .expect("could not start the profile thread");
    thread::Builder::new()
        .name("focus-hook".into())
        .spawn(|| unsafe {
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_win_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            if hook.is_invalid() {
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
        })
        .expect("could not start the focus hook thread");
}

unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    let Some(tx) = WORKER.get() else { return };
    // Skip all work while no profile exists.
    let has_profiles = crate::app::try_app()
        .is_some_and(|a| a.settings.get_key("profiles").as_array().is_some_and(|l| !l.is_empty()));
    if !has_profiles {
        return;
    }
    // A window of an elevated process gives no path. It matches no profile, so a profile
    // that sets the brightness still ends.
    let _ = tx.send(window_process(hwnd));
}

/// The exe path and process id of a window. The path is empty when Windows does not give it.
fn window_process(hwnd: HWND) -> (String, u32) {
    unsafe {
        let mut pid = 0u32;
        if hwnd.is_invalid() {
            return (String::new(), 0);
        }
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return (String::new(), 0);
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return (String::new(), pid) };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        let path = if ok { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() };
        (path, pid)
    }
}

/// When the process of a brightness profile ends, Windows may activate no other window, so
/// no foreground event comes. Wait for the process to exit (no CPU while it waits), then
/// check the active window again.
fn watch_process(pid: u32) {
    {
        let mut w = WATCHED_PID.lock();
        if *w == pid {
            return;
        }
        *w = pid;
    }
    thread::spawn(move || unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, INFINITE);
            let _ = CloseHandle(h);
        }
        let mut w = WATCHED_PID.lock();
        if *w == pid {
            *w = 0;
            if let Some(tx) = WORKER.get() {
                let _ = tx.send(window_process(GetForegroundWindow()));
            }
        }
    });
}

/// `windowMatchesProfile()`: the last profile whose path list matches the exe path.
fn matching_profile(profiles: &[Value], path: &str) -> Option<Value> {
    let lower = path.to_lowercase();
    let mut found = None;
    for p in profiles.iter().take(100) {
        let Some(list) = p.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
        for part in list.split(',') {
            let part = part.trim().to_lowercase();
            if !part.is_empty() && lower.contains(&part) {
                found = Some(p.clone());
            }
        }
    }
    found
}

fn on_foreground(a: &App, path: &str, pid: u32) {
    let profiles = a.settings.get_key("profiles");
    let Some(profiles) = profiles.as_array().filter(|l| !l.is_empty()) else { return };
    let profile = if path.is_empty() { None } else { matching_profile(profiles, path) };
    if cfg!(debug_assertions) {
        eprintln!("[profiles] foreground {path:?} -> {:?}", profile.as_ref().and_then(|p| p.get("name")));
    }

    let exe = path.rsplit(['\\', '/']).next().unwrap_or(path).to_string();
    if !path.is_empty() && !IGNORE_APPS.contains(&exe.to_lowercase().as_str()) {
        let history = {
            let mut h = HISTORY.lock();
            h.retain(|w| w.get("path").and_then(Value::as_str) != Some(path));
            let app_name = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(&exe).to_string();
            h.insert(0, json!({ "app": app_name, "path": path }));
            h.truncate(HISTORY_LEN);
            Value::Array(h.clone())
        };
        a.emit_to(crate::settings_window::SETTINGS_LABEL, "window-history", history);
    }

    let new_sets = profile.as_ref().is_some_and(|p| truthy(p.get("setBrightness")));
    if new_sets {
        // Keep the current levels, then apply the profile.
        if !current_sets_brightness() {
            *PRE_PROFILE.lock() = Some(a.known_displays_snapshot());
        }
        if let Some(p) = &profile {
            apply_profile_brightness(a, p);
        }
        if pid != 0 {
            watch_process(pid);
        }
    } else if current_sets_brightness() {
        // The last profile set the brightness: restore the levels from before it.
        if let Some(known) = PRE_PROFILE.lock().take() {
            a.apply_profile(known);
        }
    }
    *CURRENT.lock() = profile;
}

/// `applyProfileBrightness()`
pub fn apply_profile_brightness(a: &App, profile: &Value) {
    let ids: Vec<String> = a.monitors.lock().values().filter_map(|m| m.get("id")?.as_str().map(str::to_string)).collect();
    for id in ids {
        let Some(level) = profile.get("monitors").and_then(|m| m.get(&id)).and_then(Value::as_f64) else { continue };
        a.update_brightness(&json!(id), level.clamp(0.0, 100.0), true, &json!("brightness"), true);
    }
    a.emit("monitors-updated", a.monitors.lock().clone());
}

/// The tray menu item of a profile.
pub fn apply_profile_brightness_index(a: &App, index: usize) {
    let profiles = a.settings.get_key("profiles");
    if let Some(p) = profiles.as_array().and_then(|l| l.get(index)) {
        apply_profile_brightness(a, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_match_any_part_of_the_path_list() {
        let profiles = vec![
            json!({ "name": "A", "path": "notepad.exe" }),
            json!({ "name": "B", "path": "game.exe, C:\\Games\\" }),
            json!({ "name": "C", "path": "" }),
        ];
        let name = |p: Option<Value>| p.and_then(|p| p["name"].as_str().map(str::to_string));
        assert_eq!(name(matching_profile(&profiles, "C:\\Windows\\notepad.exe")), Some("A".into()));
        assert_eq!(name(matching_profile(&profiles, "C:\\Games\\other.exe")), Some("B".into()));
        assert_eq!(name(matching_profile(&profiles, "D:\\x\\GAME.EXE")), Some("B".into()));
        assert_eq!(name(matching_profile(&profiles, "D:\\x\\calc.exe")), None);
    }
}
