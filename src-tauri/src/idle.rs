//! Idle detection and idle dimming. Port of idleCheckLong(), startIdleCheckShort(),
//! idleCheckShort(), isFocusedWindowFullscreen() and isMediaPlaying() of electron.js.
//!
//! The original checks every 5 s. This thread sleeps until the idle limit can be reached,
//! then checks every second only while the user is idle.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use serde_json::{json, Value};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect};

use crate::app::{app as get_app, App};
use crate::util::truthy;

/// `tempSettings.pauseIdleDetection` (tray menu).
pub static PAUSED: AtomicBool = AtomicBool::new(false);
/// `isUserIdle`
static USER_IDLE: AtomicBool = AtomicBool::new(false);
/// `userIdleDimmed`
static DIMMED: AtomicBool = AtomicBool::new(false);

/// Without idle dimming, the app still notices an idle time of 3 minutes, so it can apply the
/// time adjustments when the user comes back.
const DEFAULT_IDLE_SECS: u64 = 180;

static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// The idle settings changed: check again now.
pub fn settings_changed() {
    let (lock, cv) = &WAKE;
    *lock.lock() = true;
    cv.notify_one();
}

pub fn is_dimmed() -> bool {
    DIMMED.load(Ordering::SeqCst)
}

pub fn is_user_idle() -> bool {
    USER_IDLE.load(Ordering::SeqCst)
}

pub fn start() {
    thread::Builder::new()
        .name("idle".into())
        .spawn(run)
        .expect("could not start the idle thread");
}

/// Seconds since the last keyboard or mouse input.
fn idle_secs() -> u64 {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return 0;
        }
        (GetTickCount().wrapping_sub(info.dwTime) / 1000) as u64
    }
}

/// `getIdleSettingValue()`
fn idle_limit(a: &App) -> u64 {
    let s = a.settings.get();
    if !truthy(s.get("detectIdleTimeEnabled")) {
        return DEFAULT_IDLE_SECS;
    }
    let num = |k: &str| s[k].as_f64().or_else(|| s[k].as_str().and_then(|v| v.parse().ok())).unwrap_or(0.0).max(0.0);
    let secs = (num("detectIdleTimeSeconds") + num("detectIdleTimeMinutes") * 60.0) as u64;
    secs.max(1)
}

fn run() {
    loop {
        let a = get_app();
        let limit = idle_limit(a);
        let idle = idle_secs();
        if PAUSED.load(Ordering::SeqCst) || idle < limit {
            // Sleep until the limit can be reached. A settings change is seen within 60 s.
            let wait = (limit - idle.min(limit)).clamp(1, 60);
            let (lock, cv) = &WAKE;
            let mut woken = lock.lock();
            if !*woken {
                cv.wait_for(&mut woken, Duration::from_secs(wait));
            }
            *woken = false;
            continue;
        }
        idle_period(a);
    }
}

/// `startIdleCheckShort()` and the `idleCheckShort()` loop: runs while the user is idle.
fn idle_period(a: &App) {
    crate::dlog!("idle", "user idle for {} s", idle_secs());
    a.update_known_displays(true);
    USER_IDLE.store(true, Ordering::SeqCst);
    let mut idle_block: Option<crate::app::DisplayBlock> = None;
    let mut last_idle = idle_secs();
    let mut media = MediaCheck::default();
    loop {
        thread::sleep(Duration::from_secs(1));
        let idle = idle_secs();
        let limit = idle_limit(a);
        let s = a.settings.get();
        if !DIMMED.load(Ordering::SeqCst)
            && truthy(s.get("detectIdleTimeEnabled"))
            && !truthy(s.get("disableAutoApply"))
            && idle >= limit
            && !(truthy(s.get("detectIdleCheckFullscreen")) && focused_window_fullscreen())
            && !(truthy(s.get("detectIdleMedia")) && media.playing())
        {
            DIMMED.store(true, Ordering::SeqCst);
            if let Some(b) = idle_block.take() {
                b.release();
            }
            idle_block = Some(a.block_bad_displays());
            crate::dlog!("idle", "dimming displays");
            dim_displays(a);
        }
        if idle < last_idle || idle < limit {
            crate::dlog!("idle", "user back after {last_idle} s");
            on_user_back(a, idle_block.take());
            return;
        }
        last_idle = idle;
    }
}

fn dim_displays(a: &App) {
    let ids: Vec<String> = a
        .monitors
        .lock()
        .values()
        .filter(|m| !a.should_skip_display(m["hwid"][1].as_str().unwrap_or(""), true))
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    for id in ids {
        a.update_brightness(&json!(id), 0.0, true, &json!("brightness"));
    }
    a.emit("monitors-updated", a.monitors.lock().clone());
}

/// The user is back: restore the brightness, then once more after `idleRestoreSeconds`.
fn on_user_back(a: &App, idle_block: Option<crate::app::DisplayBlock>) {
    let dimming = truthy(Some(&a.settings.get_key("detectIdleTimeEnabled")));
    let restore = |instant: bool| {
        if dimming {
            crate::dlog!("idle", "restore {:?}", a.get_known_levels());
            a.set_known_brightness();
            if !instant {
                crate::schedule::apply_event_now(a, true, false);
            }
        } else {
            let found = crate::schedule::apply_event_now(a, true, true);
            if !found && !truthy(Some(&a.settings.get_key("disableAutoApply"))) {
                a.set_known_brightness();
            }
        }
    };
    let block = a.block_bad_displays();
    restore(true);
    block.release();
    if let Some(b) = idle_block {
        b.release();
    }
    let wait = a.settings.get_key("idleRestoreSeconds").as_f64().filter(|v| *v > 0.0).unwrap_or(4.0).min(60.0);
    thread::sleep(Duration::from_secs_f64(wait));
    USER_IDLE.store(false, Ordering::SeqCst);
    DIMMED.store(false, Ordering::SeqCst);
    let block = a.block_bad_displays();
    restore(false);
    block.release();
}

/// `isFocusedWindowFullscreen()`: the active window covers its whole display.
fn focused_window_fullscreen() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == GetDesktopWindow() || fg == GetShellWindow() {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return false;
        }
        let m = info.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// `isMediaPlaying()`: a media session (a video or music player) is playing.
/// The idle loop asks each second. Keep the session manager, and ask Windows at most every 5 s.
#[derive(Default)]
struct MediaCheck {
    manager: Option<windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager>,
    checked: Option<(std::time::Instant, bool)>,
}

impl MediaCheck {
    fn playing(&mut self) -> bool {
        use windows::Media::Control::{
            GlobalSystemMediaTransportControlsSessionManager as Manager,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        };
        if let Some((at, playing)) = self.checked {
            if at.elapsed() < Duration::from_secs(5) {
                return playing;
            }
        }
        if self.manager.is_none() {
            self.manager = Manager::RequestAsync().and_then(|op| op.join()).ok();
        }
        let playing = self.manager.as_ref().is_some_and(|m| {
            let status = || -> windows::core::Result<bool> {
                Ok(m.GetCurrentSession()?.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing)
            };
            status().unwrap_or(false)
        });
        self.checked = Some((std::time::Instant::now(), playing));
        playing
    }
}
