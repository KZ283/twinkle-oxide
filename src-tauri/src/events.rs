//! Display, power, session and theme events. Port of addEventListeners(), the
//! hookWindowMessage() handlers, the powerMonitor handlers, handleMonitorChange(),
//! handleMetricsChange() and handleAccentChange() of electron.js.
//!
//! One hidden top-level window on its own thread gets the messages. (A message-only window
//! does not get broadcasts such as WM_DISPLAYCHANGE.) The thread sleeps in GetMessageW.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parking_lot::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows::core::{w, GUID};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{RegisterPowerSettingNotification, POWERBROADCAST_SETTING};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics, RegisterClassW,
    TranslateMessage, DEVICE_NOTIFY_WINDOW_HANDLE, MSG, SM_CMONITORS, WINDOW_EX_STYLE, WM_DISPLAYCHANGE,
    WM_DWMCOLORIZATIONCOLORCHANGED, WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_WTSSESSION_CHANGE,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::app::{app as get_app, App};
use crate::util::{calibration_from_value, normalize_brightness, truthy};

const GUID_SESSION_USER_PRESENCE: GUID = GUID::from_u128(0x3c0f4548_c03f_4c4d_b9f2_237ede686376);
const GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS: GUID = GUID::from_u128(0x8ffee2c6_2d01_46be_adb9_398addc5b4ff);

const PBT_APMSUSPEND: usize = 0x4;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;
const PBT_POWERSETTINGCHANGE: usize = 0x8013;
const WTS_SESSION_LOCK: usize = 0x7;
const WTS_SESSION_UNLOCK: usize = 0x8;

type Job = Box<dyn FnOnce() + Send>;

struct DebounceState {
    deadline: Option<Instant>,
    job: Option<Job>,
    timer_running: bool,
}

/// A timer that a new call replaces (`clearTimeout` + `setTimeout`). One thread waits for
/// the newest deadline, so a burst of events does not start one thread for each event.
struct Debounce(Mutex<DebounceState>);

impl Debounce {
    const fn new() -> Self {
        Debounce(Mutex::new(DebounceState { deadline: None, job: None, timer_running: false }))
    }

    fn schedule(&'static self, delay: Duration, f: impl FnOnce() + Send + 'static) {
        let mut s = self.0.lock();
        s.deadline = Some(Instant::now() + delay);
        s.job = Some(Box::new(f));
        if s.timer_running {
            return;
        }
        s.timer_running = true;
        thread::spawn(move || loop {
            let wait = {
                let mut s = self.0.lock();
                match s.deadline {
                    Some(t) if t > Instant::now() => t - Instant::now(),
                    Some(_) => {
                        let job = s.job.take();
                        s.deadline = None;
                        s.timer_running = false;
                        drop(s);
                        if let Some(job) = job {
                            job();
                        }
                        return;
                    }
                    None => {
                        s.timer_running = false;
                        return;
                    }
                }
            };
            thread::sleep(wait);
        });
    }

    fn cancel(&self) {
        let mut s = self.0.lock();
        s.deadline = None;
        s.job = None;
    }

    fn is_pending(&self) -> bool {
        self.0.lock().deadline.is_some()
    }
}

static METRICS_TIMER: Debounce = Debounce::new(); // handleChangeTimeout1
static MONITOR_TIMER: Debounce = Debounce::new(); // handleChangeTimeout2
static ACCENT_TIMER: Debounce = Debounce::new();
static RECENTLY_WOKE: Debounce = Debounce::new(); // pending = recentlyWokeUp
static WINDOWS_IDLE: AtomicBool = AtomicBool::new(false);

/// `recentlyWokeUp`: true for 15 s after a wake-up, a suspend or an unlock.
pub fn recently_woke() -> bool {
    RECENTLY_WOKE.is_pending()
}

/// `isWindowsUserIdle`: Windows turned the displays off for inactivity.
pub fn windows_idle() -> bool {
    WINDOWS_IDLE.load(Ordering::SeqCst)
}
static MONITOR_COUNT: AtomicU64 = AtomicU64::new(0);

/// Start the event thread.
pub fn start() {
    thread::Builder::new()
        .name("events".into())
        .spawn(run)
        .expect("could not start the event thread");
}

fn run() {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: module.into(), lpszClassName: w!("TwinkleTrayRsEvents"), ..Default::default() };
        RegisterClassW(&class);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0),
            w!("TwinkleTrayRsEvents"),
            w!(""),
            WS_POPUP,
            0, 0, 0, 0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        MONITOR_COUNT.store(GetSystemMetrics(SM_CMONITORS) as u64, Ordering::SeqCst);
        if !truthy(Some(&get_app().settings.get_key("disablePowerNotifications"))) {
            let h = HANDLE(hwnd.0);
            let _ = RegisterPowerSettingNotification(h, &GUID_SESSION_USER_PRESENCE, DEVICE_NOTIFY_WINDOW_HANDLE);
            let _ = RegisterPowerSettingNotification(h, &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS, DEVICE_NOTIFY_WINDOW_HANDLE);
        }
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn setting(a: &App, key: &str) -> bool {
    truthy(Some(&a.settings.get_key(key)))
}

/// Seconds from a setting, with the default for 0 or a missing value (`parseInt(x || d)`).
fn seconds(a: &App, key: &str, default: u64) -> Duration {
    let v = a.settings.get_key(key).as_f64().unwrap_or(0.0);
    let s = if v > 0.0 { v.min(600.0) as u64 } else { default };
    Duration::from_secs(s)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(a) = crate::app::try_app() {
        match msg {
            WM_DISPLAYCHANGE => on_display_change(a),
            WM_POWERBROADCAST => match wparam.0 {
                PBT_APMSUSPEND => {
                    crate::dlog!("events", "Event: suspend");
                    woke_up();
                }
                PBT_APMRESUMEAUTOMATIC => on_resume(a),
                PBT_POWERSETTINGCHANGE if lparam.0 != 0 => {
                    let s = &*(lparam.0 as *const POWERBROADCAST_SETTING);
                    // `Data` is declared as [u8; 1], but Windows puts `DataLength` bytes there.
                    let data = if s.DataLength >= 4 { std::ptr::read_unaligned(s.Data.as_ptr() as *const u32) } else { 0 };
                    on_power_setting(a, s.PowerSetting, data);
                }
                _ => {}
            },
            WM_WTSSESSION_CHANGE => match wparam.0 {
                WTS_SESSION_LOCK => {
                    crate::dlog!("events", "Event: lock-screen");
                    if setting(a, "disableOnLockScreen") {
                        woke_up();
                    }
                }
                WTS_SESSION_UNLOCK => {
                    crate::dlog!("events", "Event: unlock-screen");
                    crate::hotkeys::apply();
                    if RECENTLY_WOKE.is_pending() {
                        if !setting(a, "disableAutoRefresh") {
                            handle_metrics_change(a, "unlock-screen");
                        }
                        woke_up();
                    }
                }
                _ => {}
            },
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED
                if !setting(a, "disableThemeChanges") =>
            {
                handle_accent_change();
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Set `recentlyWokeUp` for 15 s.
fn woke_up() {
    RECENTLY_WOKE.schedule(Duration::from_secs(15), || {});
}

/// WM_DISPLAYCHANGE. A change of the display count is a hardware change (`display-added`,
/// `display-removed` and the win32-displayconfig listener). Other changes are metrics changes
/// (`display-metrics-changed` and the WM_DISPLAYCHANGE hook).
fn on_display_change(a: &App) {
    let count = unsafe { GetSystemMetrics(SM_CMONITORS) } as u64;
    let old = MONITOR_COUNT.swap(count, Ordering::SeqCst);
    if count != old {
        if setting(a, "useWin32Event") || setting(a, "useElectronEvents") {
            handle_monitor_change(a, "display-count");
        }
    } else if (setting(a, "useWmDisplayChangeEvent") && !setting(a, "disablePowerNotifications")) || setting(a, "useElectronEvents") {
        handle_metrics_change(a, "wm_displaychange");
    }
}

fn on_power_setting(a: &App, guid: GUID, data: u32) {
    if setting(a, "disablePowerNotifications") {
        return;
    }
    if guid == GUID_SESSION_USER_PRESENCE {
        if !setting(a, "useGuidPresenceEvent") {
            return;
        }
        if data == 2 {
            if !WINDOWS_IDLE.swap(true, Ordering::SeqCst) {
                crate::dlog!("events", "Displays have gone to sleep.");
                // If a hardware event was about to run, stop it.
                METRICS_TIMER.cancel();
                MONITOR_TIMER.cancel();
            }
        } else if data == 0 && WINDOWS_IDLE.swap(false, Ordering::SeqCst) {
            crate::dlog!("events", "Displays have woken up.");
            woke_up();
            handle_metrics_change(a, "GUID_SESSION_USER_PRESENCE");
        }
    } else if guid == GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS {
        // The brightness of an internal display changed (for example with its keys).
        if !setting(a, "useGuidBrightnessEvent") || a.brightness_event_ignored() {
            return;
        }
        let snapshot = {
            let mut mons = a.monitors.lock();
            for m in mons.values_mut() {
                if m.get("type").and_then(Value::as_str) == Some("wmi") {
                    let min = m.get("min").and_then(Value::as_f64).unwrap_or(0.0);
                    let max = m.get("max").and_then(Value::as_f64).unwrap_or(100.0);
                    let cal = calibration_from_value(m.get("calibration"));
                    m["brightness"] = json!(normalize_brightness(data.min(100) as f64, true, min, max, &cal));
                    m["brightnessRaw"] = json!(data.min(100));
                }
            }
            mons.clone()
        };
        a.emit("monitors-updated", snapshot);
    }
}

/// `powerMonitor.on("resume")` (both handlers of the original).
fn on_resume(a: &App) {
    crate::dlog!("events", "Event: resume");
    // Register the hotkeys again. Another app can take a key while the PC sleeps.
    crate::hotkeys::apply();
    if setting(a, "restartOnWake") {
        a.handle.restart();
    }
    let block = a.block_bad_displays();
    a.clear_recently_interacted();
    a.thread.send(crate::backend::Cmd::FlushVcp);
    let wait = seconds(a, "wakeRestoreSeconds", 8);
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(100) + wait);
        let a = get_app();
        block.release();
        if !setting(a, "disableAutoRefresh") {
            a.refresh_monitors(true, false);
            if !setting(a, "disableAutoApply") && !a.recently_interacted() {
                a.set_known_brightness();
            }
            after_hardware_change(a);
        }
    });
    // The second resume handler of the original.
    woke_up();
    if !setting(a, "disableAutoRefresh") {
        handle_metrics_change(a, "resume");
    }
}

/// Settings that reload the tray or the panel after a hardware change, and the time
/// adjustments check.
fn after_hardware_change(a: &App) {
    if setting(a, "reloadTray") {
        crate::tray::update_icon(a);
    }
    if setting(a, "reloadFlyout") && !crate::panel::is_visible() {
        crate::panel::restart_panel(a);
    }
    crate::schedule::apply_current_event(a, true);
}

/// `handleMonitorChange()`: a display was added or removed.
fn handle_monitor_change(a: &App, kind: &str) {
    crate::dlog!("events", "Event: handleMonitorChange ({kind})");
    let block = a.block_bad_displays();
    let wait = seconds(a, "hardwareRestoreSeconds", 5);
    MONITOR_TIMER.schedule(wait, || {
        let a = get_app();
        a.refresh_monitors(true, true);
        if !setting(a, "disableAutoApply") {
            a.set_known_brightness();
        }
        after_hardware_change(a);
    });
    block.release_after(wait);
}

/// `handleMetricsChange()`: the displays changed mode, woke up, or the session unlocked.
fn handle_metrics_change(a: &App, kind: &str) {
    crate::dlog!("events", "Event: handleMetricsChange ({kind})");
    let block = a.block_bad_displays();
    METRICS_TIMER.schedule(seconds(a, "idleRestoreSeconds", 7), || {
        // If handleMonitorChange is going to run, it does this work.
        if MONITOR_TIMER.is_pending() {
            return;
        }
        let a = get_app();
        a.refresh_monitors(true, true);
        if !setting(a, "disableAutoApply") && !a.recently_interacted() {
            a.set_known_brightness();
        }
        crate::schedule::apply_current_event(a, true);
    });
    let release = seconds(a, "idleRestoreSeconds", 3);
    block.release_after(release);
}

/// `handleAccentChange()`: Windows sends many of these messages at once; act 2 s after the last.
fn handle_accent_change() {
    ACCENT_TIMER.schedule(Duration::from_secs(2), || {
        let a = get_app();
        a.send_accent();
        a.get_theme_registry();
        thread::sleep(Duration::from_millis(100));
        crate::panel::send_mica_wallpaper(a);
        crate::tray::update_icon(a);
    });
}
