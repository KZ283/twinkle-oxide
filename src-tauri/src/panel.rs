//! The flyout window. Port of repositionPanel(), showPanel(), startHidePanel(),
//! toggleTray() and the Mica wallpaper functions of electron.js.

use std::fs;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use parking_lot::Mutex;
use serde_json::json;
use tauri::{Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, HWND_NOTOPMOST,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WS_EX_NOACTIVATE,
};

use crate::app::{app as get_app, App};
use crate::theme::get_taskbar_registry;
use crate::util::truthy;

pub const PANEL_LABEL: &str = "panel";

struct PanelState {
    /// Size in DIP, as `panelSize` in electron.js.
    width: f64,
    height: f64,
    visible: bool,
    /// Bumped on each show. A pending hide checks it, so a fast re-show cancels the hide.
    show_gen: u64,
}

static PANEL: Mutex<PanelState> = Mutex::new(PanelState { width: 380.0, height: 300.0, visible: false, show_gen: 0 });

struct MicaState {
    wallpaper: String,
    time: Option<SystemTime>,
    file_size: u64,
    busy: bool,
}

static MICA: Mutex<MicaState> = Mutex::new(MicaState {
    wallpaper: String::new(),
    time: None,
    file_size: 0,
    busy: false,
});

const EMPTY_GIF: &str = "data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs%3D";

fn panel_window(app: &App) -> Option<WebviewWindow> {
    app.handle.get_webview_window(PANEL_LABEL)
}

/// The primary display, in physical pixels, and its scale factor.
struct Display {
    bounds: (i32, i32, i32, i32), // x, y, width, height
    work: (i32, i32, i32, i32),
    scale: f64,
}

fn primary_display() -> Display {
    display_info(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

fn display_info(hmon: HMONITOR) -> Display {
    unsafe {
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(hmon, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let r = info.rcMonitor;
        let w = info.rcWork;
        Display {
            bounds: (r.left, r.top, r.right - r.left, r.bottom - r.top),
            work: (w.left, w.top, w.right - w.left, w.bottom - w.top),
            scale: dx as f64 / 96.0,
        }
    }
}

/// `repositionPanel()`
pub fn reposition_panel(app: &App) {
    let Some(win) = panel_window(app) else { return };
    let d = primary_display();
    let settings = app.settings.get();
    let tb = get_taskbar_registry();

    let (bx, by, bw, bh) = d.bounds;
    let (wx, wy, ww, wh) = d.work;
    let (mut position, mut gap) = if bx < wx {
        ("LEFT", bw - ww)
    } else if by < wy {
        ("TOP", bh - wh)
    } else if bw > ww {
        ("RIGHT", bw - ww)
    } else {
        ("BOTTOM", bh - wh)
    };
    if tb.auto_hide {
        position = tb.position.unwrap_or(position);
        if position == "TOP" || position == "BOTTOM" {
            gap = (tb.height as f64 * d.scale).round() as i32;
        }
    }
    if let Some(o) = settings["overrideTaskbarPosition"].as_str() {
        let o = o.to_uppercase();
        position = match o.as_str() {
            "BOTTOM" => "BOTTOM",
            "TOP" => "TOP",
            "LEFT" => "LEFT",
            "RIGHT" => "RIGHT",
            _ => position,
        };
    }
    if let Some(g) = settings["overrideTaskbarGap"].as_f64() {
        gap = (g * d.scale).round() as i32;
    }
    app.emit("taskbar", json!({ "position": position, "gap": (gap as f64 / d.scale).round() }));

    let (w, h) = {
        let p = PANEL.lock();
        ((p.width * d.scale).round() as i32, (p.height * d.scale).round() as i32)
    };
    let (x, y) = match position {
        "LEFT" => (bx + gap, by + wh - h),
        "TOP" => (bx + ww - w, by + gap),
        "BOTTOM" if tb.auto_hide => (bx + ww - w, by + wh - h - gap),
        _ => (bx + ww - w, by + bh - h - gap),
    };
    let _ = win.set_size(PhysicalSize::new(w as u32, h as u32));
    let _ = win.set_position(PhysicalPosition::new(x, y));
    let lx = (x as f64 / d.scale).round();
    let ly = (y as f64 / d.scale).round();
    app.emit("panel-position", json!([lx, ly]));
}

/// `ipcMain.on('panel-height')`
pub fn on_panel_height(app: &App, height: f64) {
    let win11 = truthy(Some(&app.settings.get_key("isWin11")));
    let visible = {
        let mut p = PANEL.lock();
        p.height = height + if win11 { 24.0 } else { 0.0 };
        p.width = 356.0 + if win11 { 24.0 } else { 0.0 };
        p.visible
    };
    if visible {
        reposition_panel(app);
    }
}

/// `ipcMain.on('panel-hidden')`
pub fn on_panel_hidden(app: &App) {
    app.emit("display-mode", "normal");
}

// ---------------------------------------------------------------- hotkey overlay

struct OverlayState {
    active: bool,
    /// Bumped on each start. A pending hide checks it, so a new key press extends the overlay.
    gen: u64,
    /// When the overlay hides. Each key press moves it; one timer thread waits for it.
    hide_at: Option<Instant>,
}

static OVERLAY: Mutex<OverlayState> = Mutex::new(OverlayState { active: false, gen: 0, hide_at: None });

/// How long the overlay stays after the last change (`hotkeyOverlayStart(3000)`).
const OVERLAY_MS: u64 = 3000;
/// While the overlay shows, put it back on top this often. A fullscreen or borderless game
/// that makes itself topmost cannot cover it for more than this time.
const OVERLAY_TOPMOST_MS: u64 = 250;

fn panel_hwnd(win: &WebviewWindow) -> Option<HWND> {
    win.hwnd().ok().map(|h| HWND(h.0 as _))
}

/// `currentOverlayType()`: "disabled", "safe" or "aggressive".
pub fn current_overlay_type(app: &App) -> String {
    if let Some(t) = app.profile_overlay_type() {
        return t;
    }
    app.settings.get_key("defaultOverlayType").as_str().unwrap_or("safe").to_string()
}

/// `hotkeyOverlayStart()`: show the brightness overlay, or keep it open 3 s longer.
pub fn overlay_start(app: &App) {
    if current_overlay_type(app) == "disabled" || is_visible() {
        return;
    }
    let (first, gen) = {
        let mut o = OVERLAY.lock();
        o.gen += 1;
        let first = !o.active;
        o.active = true;
        o.hide_at = Some(Instant::now() + Duration::from_millis(OVERLAY_MS));
        (first, o.gen)
    };
    if !first {
        return; // The running timer sees the new hide time.
    }
    overlay_show(app, gen);
    // One timer thread for each overlay, not one for each wheel tick or key press.
    thread::spawn(|| loop {
        let wait = {
            let o = OVERLAY.lock();
            match o.hide_at {
                Some(t) if o.active => t.saturating_duration_since(Instant::now()),
                _ => return,
            }
        };
        if wait.is_zero() {
            overlay_hide(get_app());
            return;
        }
        thread::sleep(wait);
    });
}

/// `hotkeyOverlayShow()`. The panel shows in its overlay mode at the bottom center of the
/// display with the active window, on top of other windows, and it never takes the focus:
/// a fullscreen game keeps the focus and is not minimized.
fn overlay_show(app: &App, gen: u64) {
    let Some(win) = panel_window(app) else { return };
    let Some(hwnd) = panel_hwnd(&win) else { return };
    set_memory_target(&win, false);
    app.emit("display-mode", "overlay");
    app.emit("request-height", ());
    app.emit("tray-clicked", ());

    let settings = app.settings.get();
    let mut count = {
        let mons = app.monitors.lock();
        mons.values()
            .filter(|m| matches!(m.get("type").and_then(|t| t.as_str()), Some("ddcci" | "studio-display" | "wmi")))
            .filter(|m| {
                let key = m.get("key").and_then(|k| k.as_str()).unwrap_or("");
                settings["hideDisplays"].get(key).and_then(|v| v.as_bool()) != Some(true)
            })
            .count()
    };
    if count > 0 && truthy(settings.get("linkedLevelsActive")) {
        count = 1;
    }
    let count = count.max(1) as f64;
    let d = display_info(unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) });
    let s = d.scale;
    let (bx, by, _, _) = d.bounds;
    let (wx, wy, ww, wh) = d.work;
    let px = |v: f64| (v * s).round() as i32;
    let (x, y, w, h) = if truthy(settings.get("isWin11")) {
        let tb = get_taskbar_registry();
        let mut gap = if tb.auto_hide { px(tb.height as f64) } else { 0 };
        if let Some(g) = settings["overrideTaskbarGap"].as_f64() {
            gap = px(g);
        }
        let (w, h) = (px(216.0), px(14.0 + 36.0 + 28.0 * count));
        (wx + (ww - w) / 2, wy + wh - h - gap, w, h)
    } else {
        let left_gap = if wx > bx { wx - bx } else { 0 };
        (bx + px(50.0) + left_gap, by + px(60.0), px(26.0 + 40.0 * count), px(138.0))
    };
    let raw = hwnd.0 as isize;
    thread::spawn(move || {
        // Give the page one frame to switch to the overlay layout before it shows.
        thread::sleep(Duration::from_millis(50));
        if OVERLAY.lock().gen < gen || !OVERLAY.lock().active {
            return;
        }
        let hwnd = HWND(raw as _);
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        // Stay on top while the overlay shows. 12 cheap calls in 3 s, then the thread ends.
        loop {
            thread::sleep(Duration::from_millis(OVERLAY_TOPMOST_MS));
            if !OVERLAY.lock().active {
                break;
            }
            unsafe {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
            }
        }
    });
}

/// Take the no-activate style off the panel, so a normal panel can take the focus.
fn restore_activation(win: &WebviewWindow) {
    if let Some(hwnd) = panel_hwnd(win) {
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_NOACTIVATE.0 as isize));
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
        }
    }
}

/// `hotkeyOverlayHide()`
fn overlay_hide(app: &App) {
    {
        let mut o = OVERLAY.lock();
        if !o.active {
            return;
        }
        o.active = false;
    }
    let Some(win) = panel_window(app) else { return };
    restore_activation(&win);
    if is_visible() {
        return; // A tray click opened the panel: it owns the window now.
    }
    app.emit("panelBlur", ());
    app.emit("display-mode", "normal");
    let _ = win.hide();
    set_memory_target(&win, true);
}

/// End the overlay at once, because the normal panel opens.
fn end_overlay(win: &WebviewWindow) {
    {
        let mut o = OVERLAY.lock();
        if !o.active {
            return;
        }
        o.active = false;
        o.gen += 1;
    }
    restore_activation(win);
}

/// `showPanel(show)`
pub fn show_panel(app: &App, show: bool) {
    let Some(win) = panel_window(app) else { return };
    if show {
        end_overlay(&win);
        {
            let mut p = PANEL.lock();
            p.visible = true;
            p.show_gen += 1;
        }
        set_memory_target(&win, false);
        reposition_panel(app);
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_always_on_top(true);
        let _ = win.set_focus();
        let pos = win.outer_position().ok();
        if let (Some(pos), Ok(scale)) = (pos, win.scale_factor()) {
            app.emit("panel-position", json!([(pos.x as f64 / scale).round(), (pos.y as f64 / scale).round()]));
        }
        app.emit("playPanelAnimation", ());
    } else {
        let gen = {
            let mut p = PANEL.lock();
            if !p.visible {
                return;
            }
            p.visible = false;
            p.show_gen
        };
        let _ = win.set_always_on_top(false);
        // mainWindow "blur" in the original. Escape and blur-panel come here too.
        app.emit("panelBlur", ());
        app.emit("display-mode", "normal");
        app.emit("closePanelAnimation", ());
        // startHidePanel(): hide after 100 ms.
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            let a = get_app();
            if PANEL.lock().show_gen != gen {
                return;
            }
            if let Some(w) = panel_window(a) {
                let _ = w.hide();
                set_memory_target(&w, true);
            }
        });
    }
}

/// Put the panel web view to rest (`low`) or wake it. At rest it is not visible to WebView2 and
/// gets the low memory target, so WebView2 frees caches and trims its processes.
fn set_memory_target(win: &WebviewWindow, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows::core::Interface;
    let _ = win.with_webview(move |wv| unsafe {
        let controller = wv.controller();
        // A not-visible web view stops rendering and slows its timers, as a minimized
        // Electron window does for the original.
        let _ = controller.SetIsVisible(!low);
        let Ok(core) = controller.CoreWebView2() else { return };
        // ICoreWebView2_19 needs WebView2 Runtime 114+. Older runtimes skip this step.
        if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
            let level = if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL };
            let _ = c19.SetMemoryUsageTargetLevel(level);
        }
    });
}

/// After start, the panel is hidden: give it the low memory target.
pub fn trim_if_hidden(app: &App) {
    if !is_visible() {
        if let Some(w) = panel_window(app) {
            set_memory_target(&w, true);
        }
    }
}

pub fn is_visible() -> bool {
    PANEL.lock().visible
}

/// `toggleTray(doRefresh)`. A tray click always shows the panel.
pub fn toggle_tray(app: &App, do_refresh: bool) {
    if do_refresh {
        app.try_eager_update(false);
        app.get_theme_registry();
        app.send_settings();
        app.send_accent();
    }
    send_mica(app, true);
    // The original checks on each refresh; the day limit makes this cheap.
    crate::updates::check(app, false);
    app.emit("display-mode", "normal");
    show_panel(app, true);
    app.emit("request-height", ());
    app.emit("tray-clicked", ());
}

/// `restartPanel()`: reload the web view.
pub fn restart_panel(app: &App) {
    if let Some(win) = panel_window(app) {
        let _ = win.eval("location.reload()");
    }
}

// ---------------------------------------------------------------- Mica

fn wallpaper_path() -> std::path::PathBuf {
    let appdata = std::env::var("APPDATA").unwrap_or_default();
    std::path::Path::new(&appdata).join(r"Microsoft\Windows\Themes\TranscodedWallpaper")
}

fn screen_size() -> serde_json::Value {
    let d = primary_display();
    json!({
        "width": (d.work.2 as f64 / d.scale).round(),
        "height": (d.work.3 as f64 / d.scale).round(),
        "scale": d.scale,
    })
}

fn current_wallpaper() -> String {
    let m = MICA.lock();
    if m.wallpaper.is_empty() { EMPTY_GIF.to_string() } else { m.wallpaper.clone() }
}

/// `checkMicaWallpaper()`: send the blurred wallpaper to all windows.
pub fn send_mica_wallpaper(app: &App) {
    send_mica(app, false);
}

/// Send the blurred wallpaper. A tray click sends it only to the panel: the other windows
/// get it again only when it changes.
fn send_mica(app: &App, only_panel: bool) {
    let size = screen_size();
    let send = |size: serde_json::Value| {
        let payload = json!({ "path": current_wallpaper(), "size": size });
        if only_panel {
            app.emit_to(PANEL_LABEL, "mica-wallpaper", payload);
        } else {
            app.emit("mica-wallpaper", payload);
        }
    };
    if MICA.lock().busy {
        send(size);
        return;
    }
    let path = wallpaper_path();
    if let Ok(meta) = fs::metadata(&path) {
        let mtime = meta.modified().ok();
        let fsize = meta.len();
        let changed = {
            let mut m = MICA.lock();
            if mtime.is_some() && (mtime != m.time || fsize != m.file_size) {
                m.busy = true;
                m.time = mtime;
                m.file_size = fsize;
                true
            } else {
                false
            }
        };
        if changed {
            // Read and encode the file (several MB) away from the tray event thread.
            let a = crate::app::app().clone();
            let size = size.clone();
            let key = format!("{}-{fsize}", mtime.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis()));
            std::thread::spawn(move || match fs::read(&path) {
                Ok(bytes) => {
                    let mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png" } else { "image/jpeg" };
                    let data = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
                    // Only the panel makes the blurred image. Do not copy megabytes to other windows.
                    a.emit_to(PANEL_LABEL, "mica-wallpaper-create", json!({ "path": data, "key": key, "size": size }));
                }
                Err(_) => MICA.lock().busy = false,
            });
        }
    }
    send(size);
}

/// `ipcMain.on('mica-wallpaper-data')`: the panel sends the blurred image as a data URL.
pub fn on_mica_wallpaper_data(app: &App, data: &str) {
    {
        let mut m = MICA.lock();
        if data.starts_with("data:image") {
            m.wallpaper = data.to_string();
        }
        m.busy = false;
    }
    app.emit("mica-wallpaper", json!({ "path": current_wallpaper(), "size": screen_size() }));
}

pub fn on_mica_wallpaper_same(app: &App) {
    app.emit_to(PANEL_LABEL, "mica-wallpaper", json!({ "path": current_wallpaper(), "size": screen_size() }));
}
