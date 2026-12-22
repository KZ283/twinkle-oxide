//! Global hotkeys. Port of applyHotkeys() and doHotkey() of electron.js.
//!
//! One thread owns the registrations (`RegisterHotKey` binds a hotkey to the thread that
//! registers it) and sleeps in `GetMessageW` until a hotkey or a re-apply message comes.
//! It costs no CPU while no key is pressed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, VkKeyScanW, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY, WM_USER,
};

use crate::app::{app as get_app, App};
use crate::util::{min_max, truthy};

/// The most hotkeys and actions the app takes from the settings.
const MAX_HOTKEYS: usize = 64;
const MAX_ACTIONS: usize = 16;
const MAX_CYCLE_VALUES: usize = 32;

const WM_APPLY: u32 = WM_APP + 1;

static THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// Start the hotkey thread. It registers the hotkeys of the settings at once.
pub fn start() {
    thread::Builder::new()
        .name("hotkeys".into())
        .spawn(run)
        .expect("could not start the hotkey thread");
}

/// `applyHotkeys()`: register the hotkeys of the settings again.
pub fn apply() {
    let tid = THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_APPLY, WPARAM(0), LPARAM(0));
        }
    }
}

fn run() {
    let mut msg = MSG::default();
    unsafe {
        // Make the message queue before other threads post to it.
        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
        THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
    }
    // Registration id (index + 1) -> hotkey id in the settings.
    let mut registered: Vec<String> = Vec::new();
    register_all(&mut registered);
    loop {
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            break;
        }
        match msg.message {
            WM_HOTKEY => {
                let index = msg.wParam.0.wrapping_sub(1);
                if let Some(id) = registered.get(index).cloned() {
                    // Do the work on another thread: a DDC/CI write takes up to 100 ms.
                    thread::spawn(move || run_hotkey(&id));
                }
            }
            WM_APPLY => register_all(&mut registered),
            _ => {}
        }
    }
}

fn register_all(registered: &mut Vec<String>) {
    unsafe {
        for i in 0..registered.len() {
            let _ = UnregisterHotKey(None, (i + 1) as i32);
        }
    }
    registered.clear();
    let a = get_app();
    let hotkeys = a.settings.get_key("hotkeys");
    let Some(list) = hotkeys.as_array() else { return };
    let mut active = Vec::with_capacity(list.len());
    for (i, hk) in list.iter().take(MAX_HOTKEYS).enumerate() {
        let id = hotkey_id(hk, i);
        let ok = match hk.get("accelerator").and_then(Value::as_str).and_then(parse_accelerator) {
            Some((mods, vk)) => unsafe { RegisterHotKey(None, (registered.len() + 1) as i32, mods, vk).is_ok() },
            None => false,
        };
        if ok {
            registered.push(id);
        }
        active.push(ok);
    }
    // `hotkey.active` shows the status in the settings window. Keep it in memory only.
    a.settings.with(|s| {
        if let Some(list) = s.get_mut("hotkeys").and_then(Value::as_array_mut) {
            for (hk, ok) in list.iter_mut().zip(active) {
                if let Some(o) = hk.as_object_mut() {
                    o.insert("active".into(), json!(ok));
                }
            }
        }
    });
    a.send_settings();
}

fn hotkey_id(hk: &Value, index: usize) -> String {
    match hk.get("id") {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 64 => s.clone(),
        _ => format!("#{index}"),
    }
}

/// Parse an Electron accelerator ("Control+Alt+Up", "Super+num5", "F1") into modifiers and a
/// virtual key. One key and any number of modifiers, as Electron needs.
pub fn parse_accelerator(acc: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    if acc.is_empty() || acc.len() > 100 {
        return None;
    }
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key: Option<u32> = None;
    // "Plus" is the name for "+", so a plain split works.
    for part in acc.split('+') {
        let p = part.trim();
        let lower = p.to_ascii_lowercase();
        match lower.as_str() {
            "control" | "ctrl" | "commandorcontrol" | "cmdorctrl" => mods |= MOD_CONTROL,
            "alt" | "option" => mods |= MOD_ALT,
            "altgr" => mods |= MOD_CONTROL | MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "super" | "meta" | "win" | "cmd" | "command" => mods |= MOD_WIN,
            _ => {
                if key.is_some() {
                    return None; // two keys
                }
                key = Some(key_code(p)?);
            }
        }
    }
    key.map(|k| (mods, k))
}

fn key_code(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let named = match lower.as_str() {
        "up" | "arrowup" => 0x26,
        "down" | "arrowdown" => 0x28,
        "left" | "arrowleft" => 0x25,
        "right" | "arrowright" => 0x27,
        "space" => 0x20,
        "plus" => 0xBB,
        "minus" => 0xBD,
        "tab" => 0x09,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" | "ins" => 0x2D,
        "return" | "enter" => 0x0D,
        "escape" | "esc" => 0x1B,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "printscreen" => 0x2C,
        "pause" => 0x13,
        "capslock" => 0x14,
        "numlock" => 0x90,
        "scrolllock" => 0x91,
        "numdec" => 0x6E,
        "numadd" => 0x6B,
        "numsub" => 0x6D,
        "nummult" => 0x6A,
        "numdiv" => 0x6F,
        "volumeup" | "audiovolumeup" => 0xAF,
        "volumedown" | "audiovolumedown" => 0xAE,
        "volumemute" | "audiovolumemute" => 0xAD,
        "medianexttrack" | "mediatracknext" => 0xB0,
        "mediaprevioustrack" | "mediatrackprevious" => 0xB1,
        "mediastop" => 0xB2,
        "mediaplaypause" => 0xB3,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    if let Some(n) = lower.strip_prefix("num").and_then(|d| d.parse::<u32>().ok()) {
        return (n <= 9).then_some(0x60 + n);
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x6F + n);
    }
    let mut chars = name.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    if c.is_ascii_alphanumeric() {
        return Some(c.to_ascii_uppercase() as u32);
    }
    // Punctuation: the key on the current keyboard layout.
    let mut buf = [0u16; 2];
    let units = c.encode_utf16(&mut buf);
    if units.len() != 1 {
        return None;
    }
    let r = unsafe { VkKeyScanW(units[0]) };
    let vk = (r as u16 & 0xFF) as u32;
    (r != -1 && vk != 0xFF).then_some(vk)
}

// ---------------------------------------------------------------- doHotkey

/// The start time of the hotkey that runs now. While it runs, other hotkeys wait, as in the
/// original. A run that takes longer than `DOING_LIMIT` (a DDC/CI read or a window call that
/// does not return) no longer blocks the next key press: before this limit, one blocked run
/// stopped all hotkeys until the app was started again.
static DOING: Mutex<Option<Instant>> = Mutex::new(None);
const DOING_LIMIT: Duration = Duration::from_secs(5);

/// Clears `DOING` when the run ends, also on an early return. A run that went past the limit
/// does not clear the mark of a newer run.
struct DoingGuard(Instant);

impl Drop for DoingGuard {
    fn drop(&mut self) {
        let mut d = DOING.lock();
        if *d == Some(self.0) {
            *d = None;
        }
    }
}

/// Mark the start of a run. None if another run started less than `DOING_LIMIT` ago.
fn begin_doing(now: Instant) -> Option<DoingGuard> {
    let mut d = DOING.lock();
    if let Some(start) = *d {
        if now.duration_since(start) < DOING_LIMIT {
            return None;
        }
        crate::dlog!("hotkeys", "The last hotkey did not end in {} s. Run the new one.", DOING_LIMIT.as_secs());
    }
    *d = Some(now);
    Some(DoingGuard(now))
}

/// True while a thread that opens the brightness bar runs.
static OVERLAY_PENDING: AtomicBool = AtomicBool::new(false);

/// Clears `OVERLAY_PENDING` when the thread that opens the brightness bar ends.
struct OverlayGuard;

impl Drop for OverlayGuard {
    fn drop(&mut self) {
        OVERLAY_PENDING.store(false, Ordering::SeqCst);
    }
}

/// None while another thread opens the brightness bar. The bar of that thread stays open for
/// the new key press too (`overlay_start` extends the open time of a bar that shows).
fn begin_overlay() -> Option<OverlayGuard> {
    (!OVERLAY_PENDING.swap(true, Ordering::SeqCst)).then_some(OverlayGuard)
}

static THROTTLE: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
static CYCLE: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

fn run_hotkey(id: &str) {
    let a = get_app();
    let hotkeys = a.settings.get_key("hotkeys");
    let Some(list) = hotkeys.as_array() else { return };
    let Some(hk) = list.iter().take(MAX_HOTKEYS).enumerate().find(|(i, h)| hotkey_id(h, *i) == id).map(|(_, h)| h) else {
        return;
    };
    do_hotkey(a, id, hk);
}

/// JavaScript `parseInt()` for a number or a string such as "5" or "-10".
fn js_int(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64),
        Value::String(s) => {
            let t = s.trim();
            let end = t
                .char_indices()
                .take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && (*c == '-' || *c == '+')))
                .last()
                .map(|(i, c)| i + c.len_utf8())?;
            t[..end].parse::<i64>().ok()
        }
        _ => None,
    }
}

/// The VCP code of an action target, or None for brightness and SDR.
fn target_vcp(target: &str) -> Option<u32> {
    match target {
        "contrast" => Some(0x12),
        "volume" => Some(0x62),
        // The original writes 0xD2 here but reads 0xD6. 0xD6 is the power mode code.
        "powerState" => Some(0xD6),
        t => crate::backend::parse_int_js(t).filter(|c| *c <= 0xFF),
    }
}

/// True if the action changes all displays: "All displays" is on, or no display is selected.
/// The original does nothing without a selection, so such a hotkey looks broken.
/// The power mode and typed VCP codes (0x04 is a factory reset) need a selection or "All
/// displays". So does a level of 0: older versions started each new action with "set to 0", so an
/// unfinished hotkey would make all displays dark.
fn action_uses_all(action: &Value) -> bool {
    truthy(action.get("allMonitors"))
        || (is_level_target(action)
            && !only_sets_zero(action)
            && !action.get("monitors").and_then(Value::as_object).is_some_and(|m| m.values().any(|v| truthy(Some(v)))))
}

/// True for the targets with a harmless level: not the power mode and not a typed VCP code.
fn is_level_target(action: &Value) -> bool {
    let target = action.get("target").and_then(Value::as_str).unwrap_or("brightness");
    matches!(target, "brightness" | "sdr" | "contrast" | "volume")
}

/// True if a "set" or "cycle" action has no level above 0. A bad value counts as 0.
fn only_sets_zero(action: &Value) -> bool {
    let zero = |v: &Value| js_int(v).unwrap_or(0) <= 0;
    match action.get("type").and_then(Value::as_str) {
        Some("set") => action.get("value").is_none_or(zero),
        Some("cycle") => action.get("values").and_then(Value::as_array).is_none_or(|l| l.iter().all(zero)),
        _ => false,
    }
}

/// The current value of a VCP code. None if the display does not answer.
fn read_vcp(a: &App, monitor_id: &str, code: u32) -> Option<f64> {
    let v = a.thread.get_vcp(monitor_id, code);
    v.get(0).and_then(Value::as_f64).or_else(|| v.as_f64())
}

/// `doHotkey()`
fn do_hotkey(a: &App, id: &str, hk: &Value) {
    let Some(actions) = hk.get("actions").and_then(Value::as_array).filter(|l| !l.is_empty()) else { return };
    {
        let mut t = THROTTLE.lock();
        let t = t.get_or_insert_with(HashMap::new);
        if t.get(id).is_some_and(|last| last.elapsed() < Duration::from_millis(100)) {
            return;
        }
        t.insert(id.to_string(), Instant::now());
    }
    let Some(_doing) = begin_doing(Instant::now()) else { return };
    a.set_recently_interacted();
    let settings = a.settings.get();
    let mut show_overlay = false;
    let mut checked_first_cycle = false;

    for action in actions.iter().take(MAX_ACTIONS) {
        let kind = action.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "refresh" && !a.refreshed_within(Duration::from_secs(10)) {
            a.refresh_monitors(false, false);
        }
        match kind {
            "off" => {
                show_overlay = false;
                let mode = settings["sleepAction"].as_str().unwrap_or("ps").to_string();
                a.sleep_displays(mode, 500);
            }
            "refresh" => {
                show_overlay = false;
                a.refresh_monitors(true, true);
            }
            "set" | "offset" | "cycle" => {
                let target = action.get("target").and_then(Value::as_str).unwrap_or("brightness");
                let all = action_uses_all(action)
                    || (is_level_target(action) && truthy(settings.get("linkedLevelsActive")) && !truthy(settings.get("hotkeysBreakLinkedLevels")));
                let monitors: Vec<Value> = a.monitors.lock().values().cloned().collect();
                let mut changes: Vec<(String, String, f64)> = Vec::new(); // id, key, value
                for m in &monitors {
                    let mid = m.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let key = m.get("key").and_then(Value::as_str).unwrap_or("").to_string();
                    if mid.is_empty() || m.get("type").and_then(Value::as_str) == Some("none") {
                        continue;
                    }
                    if !all && !truthy(action.get("monitors").and_then(|ms| ms.get(&mid))) {
                        continue;
                    }
                    let current = || match target {
                        "brightness" => m.get("brightness").and_then(Value::as_f64),
                        "sdr" => m.get("sdrLevel").and_then(Value::as_f64),
                        t => target_vcp(t).and_then(|c| read_vcp(a, &mid, c)),
                    };
                    let value = match kind {
                        "offset" => {
                            // Without the current value, an offset would write a wrong level.
                            let Some(now) = current() else {
                                crate::dlog!("hotkeys", "No current value of {target} for {mid}. Skip the offset.");
                                continue;
                            };
                            now + js_int(action.get("value").unwrap_or(&Value::Null)).unwrap_or(0) as f64
                        }
                        "cycle" => {
                            let Some(values) = action.get("values").and_then(Value::as_array).filter(|v| !v.is_empty()) else {
                                break;
                            };
                            let values = &values[..values.len().min(MAX_CYCLE_VALUES)];
                            let mut cycles = CYCLE.lock();
                            let idx = cycles.get_or_insert_with(HashMap::new).entry(id.to_string()).or_insert(0);
                            if !checked_first_cycle {
                                checked_first_cycle = true;
                                *idx = if *idx >= values.len() - 1 { 0 } else { *idx + 1 };
                            }
                            js_int(&values[(*idx).min(values.len() - 1)]).unwrap_or(0) as f64
                        }
                        _ => js_int(action.get("value").unwrap_or(&Value::Null)).unwrap_or(0) as f64,
                    };
                    changes.push((mid, key, value));
                }
                for (mid, key, value) in changes {
                    match target {
                        "brightness" => {
                            let level = min_max(value, 0.0, 100.0);
                            let snapshot = {
                                let mut mons = a.monitors.lock();
                                if let Some(m) = mons.get_mut(&key) {
                                    m["brightness"] = json!(level);
                                }
                                mons.clone()
                            };
                            a.emit("monitors-updated", snapshot);
                            a.update_brightness_throttle(json!(mid), level, true, false, json!("brightness"));
                            a.pause_monitor_updates();
                            if truthy(settings.get("hotkeysBreakLinkedLevels")) && truthy(Some(&a.settings.get_key("linkedLevelsActive"))) {
                                let mut m = Map::new();
                                m.insert("linkedLevelsActive".into(), json!(false));
                                a.write_settings(m, true, true);
                            }
                            show_overlay = true;
                        }
                        "sdr" => {
                            a.update_brightness_throttle(json!(mid), min_max(value, 0.0, 100.0), false, true, json!("sdr"));
                        }
                        t => {
                            let Some(code) = target_vcp(t) else { continue };
                            a.update_brightness_throttle(json!(mid), min_max(value, 0.0, 65535.0), false, true, json!(code));
                            a.emit("monitors-updated", a.monitors.lock().clone());
                        }
                    }
                }
            }
            _ => {}
        }
        // Show the brightness bar (the overlay). `overlay_start` does nothing while the panel is
        // open. It calls into the window of the panel, so it runs on its own thread: a window
        // call that waits cannot stop the hotkeys. At most one such thread: fast key presses and
        // runs with many actions do not start one thread each while a window call waits.
        if show_overlay {
            if let Some(pending) = begin_overlay() {
                thread::spawn(move || {
                    let _pending = pending;
                    crate::panel::overlay_start(get_app());
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_hotkey_run_blocks_others_for_5_s_only() {
        let t0 = Instant::now();
        let first = begin_doing(t0).expect("the first run starts");
        assert!(begin_doing(t0 + Duration::from_secs(1)).is_none(), "a second key waits while the first runs");
        // The first run does not end. After the limit, a new run starts.
        let second = begin_doing(t0 + DOING_LIMIT + Duration::from_millis(1)).expect("the run after the limit starts");
        // The late end of the first run keeps the mark of the second run.
        drop(first);
        assert!(begin_doing(t0 + DOING_LIMIT + Duration::from_secs(1)).is_none());
        drop(second);
        // The guard that this call returns is dropped at once, so `DOING` is clear after the test.
        assert!(begin_doing(t0 + DOING_LIMIT + Duration::from_secs(2)).is_some(), "the end of a run clears the mark");
    }

    #[test]
    fn one_brightness_bar_thread_at_a_time() {
        let first = begin_overlay().expect("the first key press opens the bar");
        assert!(begin_overlay().is_none(), "a second press while the first thread waits starts no thread");
        drop(first);
        let again = begin_overlay().expect("after the thread ends, a new press opens the bar");
        drop(again);
    }

    #[test]
    fn accelerators_parse_like_electron() {
        assert_eq!(parse_accelerator("F1"), Some((HOT_KEY_MODIFIERS(0), 0x70)));
        assert_eq!(parse_accelerator("Control+Alt+Up"), Some((MOD_CONTROL | MOD_ALT, 0x26)));
        assert_eq!(parse_accelerator("Super+num5"), Some((MOD_WIN, 0x65)));
        assert_eq!(parse_accelerator("Shift+Plus"), Some((MOD_SHIFT, 0xBB)));
        assert_eq!(parse_accelerator("Control+B"), Some((MOD_CONTROL, 0x42)));
        assert_eq!(parse_accelerator("numadd"), Some((HOT_KEY_MODIFIERS(0), 0x6B)));
        assert_eq!(parse_accelerator("Control+Shift"), None, "modifiers only");
        assert_eq!(parse_accelerator("A+B"), None, "two keys");
        assert_eq!(parse_accelerator("F25"), None);
        assert_eq!(parse_accelerator(""), None);
    }

    #[test]
    fn an_action_without_a_selected_display_uses_all() {
        assert!(action_uses_all(&json!({ "allMonitors": false, "monitors": {} })));
        assert!(action_uses_all(&json!({ "allMonitors": false, "monitors": { "a": false } })));
        assert!(action_uses_all(&json!({})), "no list at all");
        assert!(action_uses_all(&json!({ "allMonitors": true, "monitors": { "a": true } })));
        assert!(!action_uses_all(&json!({ "allMonitors": false, "monitors": { "a": true, "b": false } })));
        assert!(action_uses_all(&json!({ "target": "contrast", "monitors": {} })));
    }

    #[test]
    fn a_level_of_zero_needs_a_selected_display() {
        let all = |kind: &str, value: Value, values: Value| {
            action_uses_all(&json!({ "type": kind, "target": "brightness", "monitors": {}, "value": value, "values": values }))
        };
        assert!(!all("set", json!(0), json!([0])), "the old default action");
        assert!(!all("set", json!("0"), json!([])));
        assert!(!all("set", json!("bad"), json!([])));
        assert!(!all("set", json!("-5"), json!([])), "a negative level becomes 0");
        assert!(!all("cycle", json!(50), json!([0, "0"])));
        assert!(all("set", json!("50"), json!([0])));
        assert!(all("cycle", json!(0), json!([0, 50])));
        assert!(all("offset", json!("-5"), json!([0])));
        assert!(action_uses_all(&json!({ "type": "set", "value": 0, "allMonitors": true })), "\"All displays\" is on");
    }

    #[test]
    fn power_and_typed_codes_need_a_selected_display() {
        for target in ["powerState", "0x04", "4", ""] {
            assert!(!action_uses_all(&json!({ "target": target, "allMonitors": false, "monitors": {} })), "{target}");
            assert!(action_uses_all(&json!({ "target": target, "allMonitors": true, "monitors": {} })), "{target}");
        }
    }

    #[test]
    fn js_int_matches_parse_int() {
        assert_eq!(js_int(&json!("5")), Some(5));
        assert_eq!(js_int(&json!("-10")), Some(-10));
        assert_eq!(js_int(&json!("12abc")), Some(12));
        assert_eq!(js_int(&json!(7.9)), Some(7));
        assert_eq!(js_int(&json!("abc")), None);
        assert_eq!(js_int(&json!(null)), None);
    }

    #[test]
    fn targets_map_to_vcp_codes() {
        assert_eq!(target_vcp("contrast"), Some(0x12));
        assert_eq!(target_vcp("powerState"), Some(0xD6));
        assert_eq!(target_vcp("0x10"), Some(0x10));
        assert_eq!(target_vcp("0x1FF"), None);
        assert_eq!(target_vcp("bogus"), None);
    }
}
