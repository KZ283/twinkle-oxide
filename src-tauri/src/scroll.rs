//! Scroll on the tray icon to change the brightness. Port of enableMouseEvents(),
//! pauseMouseEvents() and willPauseMouseEvents() of electron.js.
//!
//! A low-level mouse hook sees the wheel over the tray icon. The hook runs only while the
//! cursor was over the icon in the last 10 s, as in the original. Each mouse event passes
//! through it, so the hook does no work except a bounds check.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KillTimer, PostThreadMessageW, SetTimer, SetWindowsHookExW,
    UnhookWindowsHookEx, MSG, MSLLHOOKSTRUCT, WH_MOUSE_LL, WM_MOUSEWHEEL, WM_QUIT, WM_TIMER,
};

use crate::app::app as get_app;
use crate::util::truthy;

/// `willPauseMouseEvents()`: the hook stops this long after the last use.
const HOOK_LIFETIME: Duration = Duration::from_secs(10);
const WHEEL_DELTA: i32 = 120;

/// The tray icon bounds in physical pixels.
static BOUNDS: Mutex<RECT> = Mutex::new(RECT { left: 0, top: 0, right: 0, bottom: 0 });
/// The time to stop the hook.
static DEADLINE: Mutex<Option<Instant>> = Mutex::new(None);
/// The hook thread id, or 0 when no hook runs.
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static WORKER: OnceLock<Sender<i32>> = OnceLock::new();

/// The cursor moved over the tray icon (`tray.on('mouse-move')`).
pub fn on_tray_move(left: i32, top: i32, width: i32, height: i32) {
    let a = get_app();
    let s = a.settings.get();
    if !truthy(s.get("scrollShortcut")) || truthy(s.get("disableMouseEvents")) {
        return;
    }
    *BOUNDS.lock() = RECT { left, top, right: left + width, bottom: top + height };
    if cfg!(debug_assertions) {
        eprintln!("[scroll] tray move {left},{top} {width}x{height}");
    }
    resume();
}

/// `pauseMouseEvents(false)` and `willPauseMouseEvents()`: run the hook for 10 s more.
pub fn resume() {
    *DEADLINE.lock() = Some(Instant::now() + HOOK_LIFETIME);
    if HOOK_THREAD.load(Ordering::SeqCst) != 0 {
        return;
    }
    WORKER.get_or_init(|| {
        let (tx, rx) = channel::<i32>();
        thread::Builder::new()
            .name("tray-scroll".into())
            .spawn(move || {
                for steps in rx {
                    on_scroll(steps);
                }
            })
            .expect("could not start the tray scroll thread");
        tx
    });
    // A placeholder id stops a second start while the thread starts.
    if HOOK_THREAD.compare_exchange(0, u32::MAX, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    thread::Builder::new()
        .name("mouse-hook".into())
        .spawn(run_hook)
        .expect("could not start the mouse hook thread");
}

fn run_hook() {
    unsafe {
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
        let module = GetModuleHandleW(None).ok();
        let hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), module.map(Into::into), 0) {
            Ok(h) => h,
            Err(_) => {
                HOOK_THREAD.store(0, Ordering::SeqCst);
                return;
            }
        };
        let timer = SetTimer(None, 0, 1000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_TIMER && DEADLINE.lock().is_none_or(|d| Instant::now() >= d) {
                break;
            }
            DispatchMessageW(&msg);
        }
        let _ = KillTimer(None, timer);
        let _ = UnhookWindowsHookEx(hook);
        HOOK_THREAD.store(0, Ordering::SeqCst);
    }
}

/// Stop the hook now (at exit).
pub fn stop() {
    let id = HOOK_THREAD.load(Ordering::SeqCst);
    if id != 0 && id != u32::MAX {
        unsafe {
            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && wparam.0 as u32 == WM_MOUSEWHEEL {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let POINT { x, y } = info.pt;
        let b = *BOUNDS.lock();
        if x >= b.left && x <= b.right && y >= b.top && y <= b.bottom {
            // The high word of mouseData is the signed wheel distance.
            let delta = (info.mouseData >> 16) as u16 as i16 as i32;
            if let Some(tx) = WORKER.get() {
                let _ = tx.send(delta);
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// The wheel turned over the tray icon.
fn on_scroll(raw_delta: i32) {
    let a = get_app();
    let s = a.settings.get();
    if !truthy(s.get("scrollShortcut")) {
        return;
    }
    let steps = (raw_delta as f64 / WHEEL_DELTA as f64).round();
    let steps = if truthy(s.get("invertScroll")) { -steps } else { steps };
    let per_step = s["scrollShortcutAmount"].as_f64().unwrap_or(2.0).clamp(1.0, 100.0);
    let amount = steps * per_step;
    if amount == 0.0 {
        return;
    }
    if cfg!(debug_assertions) {
        eprintln!("[scroll] {amount:+}");
    }
    a.set_recently_interacted();
    a.update_all_brightness(amount, "offset");
    if !crate::panel::is_visible() {
        crate::panel::overlay_start(a);
    }
    a.pause_monitor_updates();
    resume();
}
