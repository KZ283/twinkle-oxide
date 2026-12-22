//! Main process logic. Port of electron.js (monitor refresh, brightness updates, IPC).

use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter};

use crate::backend::{Cmd, MonitorThread, Monitors};
use crate::settings::{known_displays_path, Settings};
use crate::util::{calibration_from_value, min_max, normalize_brightness, truthy};
use crate::{localization, panel, startup, theme, tray};

static APP: OnceLock<Arc<App>> = OnceLock::new();

pub fn app() -> &'static Arc<App> {
    APP.get().expect("app not initialized")
}

pub fn try_app() -> Option<&'static Arc<App>> {
    APP.get()
}

pub struct App {
    pub handle: AppHandle,
    pub settings: Arc<Settings>,
    pub monitors: Mutex<Monitors>,
    pub thread: MonitorThread,
    pub thread_ready: AtomicBool,
    pub is_refreshing: AtomicBool,
    paused_updates_until: Mutex<Option<Instant>>,
    last_eager_update: Mutex<Option<Instant>>,
    last_brightness_times: Mutex<HashMap<String, Instant>>,
    brightness_queue: Mutex<Vec<QueuedBrightness>>,
    brightness_timeout: AtomicBool,
    ignore_brightness_event_until: Mutex<Option<Instant>>,
    pub last_theme: Mutex<Value>,
    pub localization: Mutex<Value>,
    known_displays: Mutex<Option<Map<String, Value>>>,
    known_write: Mutex<KnownWrite>,
    recently_interacted_until: Mutex<Option<Instant>>,
    monitor_rules: Value,
    /// `displaysMayBeIdleBlocks`: while a display event is handled, skip the displays in the
    /// skip-reapply rules.
    display_blocks: std::sync::atomic::AtomicUsize,
}

/// A block from `block_bad_displays()`. Call `release()` when the event work is done.
pub struct DisplayBlock(());

impl DisplayBlock {
    /// `block.release()`: end the block 800 ms later, as the original does.
    pub fn release(self) {
        self.release_after(Duration::ZERO);
    }

    /// `release()` after `delay`, in one thread.
    pub fn release_after(self, delay: Duration) {
        thread::spawn(move || {
            thread::sleep(delay + Duration::from_millis(800));
            app().display_blocks.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// The debounce state of the known-displays file.
struct KnownWrite {
    deadline: Option<Instant>,
    timer_running: bool,
}

#[derive(Clone)]
struct QueuedBrightness {
    id: Value,
    level: f64,
    use_cap: bool,
    vcp: Value,
}

impl App {
    pub fn init(handle: AppHandle) -> Arc<App> {
        let settings = Arc::new(Settings::load());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread = MonitorThread::start(ready_tx);
        let monitor_rules: Value =
            serde_json::from_str(include_str!("../assets/monitor-rules.json")).unwrap_or(json!({}));

        let app = Arc::new(App {
            handle,
            settings,
            monitors: Mutex::new(Monitors::new()),
            thread,
            thread_ready: AtomicBool::new(false),
            is_refreshing: AtomicBool::new(true),
            paused_updates_until: Mutex::new(None),
            last_eager_update: Mutex::new(None),
            last_brightness_times: Mutex::new(HashMap::new()),
            brightness_queue: Mutex::new(Vec::new()),
            brightness_timeout: AtomicBool::new(false),
            ignore_brightness_event_until: Mutex::new(None),
            last_theme: Mutex::new(Value::Bool(false)),
            localization: Mutex::new(json!({ "detected": "en", "default": {}, "desired": {}, "all": [], "languages": [] })),
            known_displays: Mutex::new(None),
            known_write: Mutex::new(KnownWrite { deadline: None, timer_running: false }),
            recently_interacted_until: Mutex::new(None),
            display_blocks: std::sync::atomic::AtomicUsize::new(0),
            monitor_rules,
        });
        let _ = APP.set(app.clone());

        // Startup sequence (app.on("ready") in electron.js)
        localization::get_all_languages(&app);
        app.get_theme_registry();
        localization::get_localization(&app);
        app.process_settings(&Map::new(), false);

        let a = app.clone();
        thread::spawn(move || {
            if ready_rx.recv().is_err() {
                return;
            }
            a.thread_ready.store(true, Ordering::SeqCst);
            a.send_settings_to_thread();
            let single = localization::t(&a, "GENERIC_DISPLAY_SINGLE");
            a.thread.send(Cmd::Localization { generic_display_single: single });
            a.set_is_refreshing(false);
            a.refresh_monitors(true, true);
            if truthy(Some(&a.settings.get_key("brightnessAtStartup"))) {
                a.set_known_brightness();
            }
            crate::schedule::check_at_startup(&a);
            // Let the panel page finish its first render, then trim it while it is hidden.
            thread::sleep(Duration::from_secs(5));
            panel::trim_if_hidden(&a);
        });
        app
    }

    // ------------------------------------------------------------ messaging

    /// `sendToAllWindows()`
    pub fn emit(&self, event: &str, payload: impl serde::Serialize + Clone) {
        let _ = self.handle.emit(event, payload);
    }

    /// Send an event to one window only.
    pub fn emit_to(&self, label: &str, event: &str, payload: impl serde::Serialize + Clone) {
        let _ = self.handle.emit_to(label, event, payload);
    }

    pub fn set_is_refreshing(&self, v: bool) {
        self.is_refreshing.store(v, Ordering::SeqCst);
        self.emit("isRefreshing", v);
    }

    fn send_settings_to_thread(&self) {
        if !self.thread_ready.load(Ordering::SeqCst) {
            return;
        }
        self.thread.send(Cmd::Settings((*self.settings.get()).clone()));
        self.thread.send(Cmd::DdcBrightnessVcps(self.get_ddc_brightness_vcps()));
    }

    /// `getDDCBrightnessVCPs()`
    fn get_ddc_brightness_vcps(&self) -> Map<String, Value> {
        let mut ids = self.monitor_rules.get("ddcBrightnessCodes").and_then(Value::as_object).cloned().unwrap_or_default();
        if let Some(user) = self.settings.get_key("userDDCBrightnessVCPs").as_object() {
            for (k, v) in user {
                ids.insert(k.clone(), v.clone());
            }
        }
        for v in ids.values_mut() {
            let n = match v {
                Value::Number(n) => n.as_f64().map(|f| f as u64),
                Value::String(s) => crate::backend::parse_int_js(s).map(|x| x as u64),
                _ => None,
            };
            // A VCP code is one byte. Refuse larger codes; do not cut them to 8 bits.
            *v = n.filter(|x| *x <= 0xFF).map(|x| json!(x)).unwrap_or(Value::Null);
        }
        ids
    }

    // ------------------------------------------------------------ settings

    /// `getSettings()`
    pub fn send_settings(&self) {
        let full = self.settings.get();
        self.emit_to(crate::settings_window::SETTINGS_LABEL, "settings-updated", &*full);
        let mut s = (*full).clone();
        // Only the settings window shows the UDP key. The other windows do not get the secrets.
        if let Some(m) = s.as_object_mut() {
            m.remove("udpKey");
            m.remove("uuid");
        }
        self.emit_to(crate::panel::PANEL_LABEL, "settings-updated", &s);
        self.emit_to(crate::intro::INTRO_LABEL, "settings-updated", &s);
    }

    /// `writeSettings()`
    pub fn write_settings(&self, new_settings: Map<String, Value>, process_after: bool, send_update: bool) {
        self.settings.write(new_settings.clone());
        if process_after {
            self.process_settings(&new_settings, send_update);
        }
    }

    /// `processSettings()`
    pub fn process_settings(&self, new: &Map<String, Value>, send_update: bool) {
        let mut rebuild_tray = false;
        let mut restart_panel = false;
        let mut should_refresh = false;

        if new.contains_key("theme") || new.contains_key("useAcrylic") {
            let t = self.last_theme.lock().clone();
            self.emit("theme-settings", t);
        }
        startup::update_startup_option(truthy(Some(&self.settings.get_key("openAtLogin"))));
        {
            let mut mons = self.monitors.lock();
            self.apply_order(&mut mons);
            self.apply_remaps(&mut mons);
        }

        if new.contains_key("language") {
            localization::get_localization(self);
            rebuild_tray = true;
        }
        if let Some(Value::Object(mf)) = new.get("monitorFeatures") {
            should_refresh = true;
            let nfs = new.get("monitorFeaturesSettings").cloned();
            self.settings.with(|s| {
                if !s["monitorFeaturesSettings"].is_object() {
                    s["monitorFeaturesSettings"] = json!({});
                }
                for (monitor_id, vcps) in mf {
                    let Some(vcps) = vcps.as_object() else { continue };
                    for vcp in vcps.keys() {
                        let in_new = nfs.as_ref().and_then(|n| n.get(monitor_id)).and_then(|m| m.get(vcp)).is_some();
                        let in_old = s["monitorFeaturesSettings"].get(monitor_id).and_then(|m| m.get(vcp)).is_some();
                        if !in_new && !in_old {
                            if s["monitorFeaturesSettings"].get(monitor_id).is_none() {
                                s["monitorFeaturesSettings"][monitor_id] = json!({});
                            }
                            s["monitorFeaturesSettings"][monitor_id][vcp] = json!({
                                "icon": "e897", "iconType": "windows", "iconText": "", "iconPath": "",
                                "min": 0, "max": 100, "maxVisual": 100, "linked": false
                            });
                        }
                    }
                }
            });
        }
        if truthy(new.get("preferredDDCCIMethod")) && self.thread_ready.load(Ordering::SeqCst) {
            self.thread.send(Cmd::FlushVcp);
            let a = app().clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(500));
                a.refresh_monitors(true, false);
            });
        }
        if new.contains_key("order") {
            restart_panel = true;
        }
        if new.contains_key("detectIdleTimeEnabled") || new.contains_key("adjustmentTimes") {
            rebuild_tray = true;
        }
        if let Some(style) = new.get("windowsStyle").and_then(Value::as_str) {
            let v = match style {
                "win11" => true,
                "win10" => false,
                _ => crate::settings::is_really_win11(),
            };
            self.settings.with(|s| s["isWin11"] = json!(v));
            restart_panel = true;
        }
        if let Some(acr) = new.get("useAcrylic") {
            if let Some(t) = self.last_theme.lock().as_object_mut() {
                t.insert("UseAcrylic".into(), acr.clone());
            }
            restart_panel = true;
        }
        if new.contains_key("icon") {
            tray::update_icon(self);
        }
        if new.contains_key("adjustmentTimes")
            || new.contains_key("adjustmentTimeLatitude")
            || new.contains_key("adjustmentTimeLongitude")
            || new.contains_key("adjustmentTimeAnimate")
        {
            crate::schedule::settings_changed();
        }
        if new.keys().any(|k| k.starts_with("detectIdle")) {
            crate::idle::settings_changed();
        }
        if ["udpEnabled", "udpRemote", "udpPortStart"].iter().any(|k| new.contains_key(*k)) {
            let a = app().clone();
            thread::spawn(move || crate::udp::apply(&a));
        }
        crate::updates::settings_changed(self, new);
        if new.contains_key("hotkeys") {
            crate::hotkeys::apply();
        }
        if new.contains_key("profiles") || new.contains_key("isDev") {
            rebuild_tray = true;
        }
        if rebuild_tray {
            tray::set_menu(self);
        }
        if restart_panel {
            panel::restart_panel(self);
        }

        self.send_settings_to_thread();
        if send_update {
            self.send_settings();
        }
        if should_refresh {
            let a = app().clone();
            thread::spawn(move || {
                a.refresh_monitors(true, true);
            });
        }
    }

    // ------------------------------------------------------------ theme

    /// `getThemeRegistry()`
    pub fn get_theme_registry(&self) {
        let t = theme::get_theme_registry(&self.settings.get());
        *self.last_theme.lock() = t.clone();
        self.emit("theme-settings", t);
        tray::update_icon(self);
    }

    pub fn send_accent(&self) {
        self.emit("update-colors", theme::get_accent_colors());
    }

    // ------------------------------------------------------------ monitors

    /// `applyOrder()`
    fn apply_order(&self, mons: &mut Monitors) {
        let order = self.settings.get_key("order");
        let Some(order) = order.as_array() else { return };
        for m in mons.values_mut() {
            for o in order {
                if o.get("id").is_some() && o.get("id") == m.get("id") {
                    m["order"] = o.get("order").cloned().unwrap_or(Value::Null);
                }
            }
        }
    }

    /// `applyRemaps()`
    fn apply_remaps(&self, mons: &mut Monitors) {
        let remaps = self.settings.get_key("remaps");
        let Some(remaps) = remaps.as_object() else { return };
        for m in mons.values_mut() {
            let name = m.get("name").and_then(Value::as_str).map(String::from);
            let id = m.get("id").and_then(Value::as_str).map(String::from);
            for (remap_name, remap) in remaps {
                if Some(remap_name) == name.as_ref() || Some(remap_name) == id.as_ref() {
                    m["min"] = remap.get("min").cloned().unwrap_or(json!(0));
                    m["max"] = remap.get("max").cloned().unwrap_or(json!(100));
                    m["calibration"] = remap.get("calibration").cloned().unwrap_or(Value::Null);
                    if Some(remap_name) == id.as_ref() {
                        break;
                    }
                }
            }
        }
    }

    /// `refreshMonitors()`. Blocks: call it from a background thread.
    pub fn refresh_monitors(&self, full: bool, bypass_rate_limit: bool) -> Monitors {
        if !self.thread_ready.load(Ordering::SeqCst) || self.updates_paused() {
            return self.monitors.lock().clone();
        }
        if self.is_refreshing.load(Ordering::SeqCst) {
            return self.monitors.lock().clone();
        }
        if !full && !bypass_rate_limit {
            if let Some(t) = *self.last_eager_update.lock() {
                if t.elapsed() < Duration::from_secs(5) {
                    return self.monitors.lock().clone();
                }
            }
        }
        self.set_is_refreshing(true);

        let old = self.monitors.lock().clone();
        let new = self.thread.refresh(full);
        if let Some(mut new) = new {
            *self.last_eager_update.lock() = Some(Instant::now());
            self.apply_order(&mut new);
            self.apply_remaps(&mut new);

            let settings = self.settings.get();
            for m in new.values_mut() {
                let b = m.get("brightness").and_then(Value::as_f64).unwrap_or(50.0);
                let min = m.get("min").and_then(Value::as_f64).unwrap_or(0.0);
                let max = m.get("max").and_then(Value::as_f64).unwrap_or(100.0);
                let cal = calibration_from_value(m.get("calibration"));
                m["brightness"] = json!(normalize_brightness(b, true, min, max, &cal));

                let key = m.get("key").and_then(Value::as_str).unwrap_or("").to_string();
                if truthy(settings["sdrAsMainSliderDisplays"].get(&key)) && m.get("hdr").and_then(Value::as_str) == Some("active") {
                    m["brightness"] = m.get("sdrLevel").cloned().unwrap_or(Value::Null);
                }

                let hwid1 = m["hwid"][1].as_str().unwrap_or("").to_string();
                if let Some(fs) = settings["monitorFeaturesSettings"].get(&hwid1).and_then(Value::as_object).cloned() {
                    if let Some(features) = m.get_mut("features").and_then(Value::as_object_mut) {
                        for (vcp, val) in features.iter_mut() {
                            let Some(f) = fs.get(vcp) else { continue };
                            let fmin = f.get("min").and_then(Value::as_f64).unwrap_or(-1.0);
                            let fmax = f.get("max").and_then(Value::as_f64).unwrap_or(101.0);
                            if fmin >= 0.0 && fmax <= 100.0 {
                                if let Some(arr) = val.as_array_mut() {
                                    if let Some(v0) = arr.first().and_then(Value::as_f64) {
                                        arr[0] = json!(normalize_brightness(v0, true, fmin, fmax, &[]));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let changed = new != old;
            *self.monitors.lock() = new.clone();
            if changed {
                tray::set_tray_percent(self);
                self.emit("monitors-updated", new);
            }
        }
        self.set_is_refreshing(false);
        self.monitors.lock().clone()
    }

    /// Refresh on a background thread.
    pub fn refresh_monitors_async(&self, full: bool, bypass_rate_limit: bool) {
        let a = app().clone();
        thread::spawn(move || {
            a.refresh_monitors(full, bypass_rate_limit);
        });
    }

    /// `tryEagerUpdate()`
    pub fn try_eager_update(&self, force_refresh: bool) {
        let ok = match *self.last_eager_update.lock() {
            Some(t) => t.elapsed() > Duration::from_secs(5),
            None => true,
        };
        if ok {
            *self.last_eager_update.lock() = Some(Instant::now());
            self.refresh_monitors_async(force_refresh, true);
        }
    }

    /// The overlay type of the active profile ("normal" means: use the default).
    pub fn profile_overlay_type(&self) -> Option<String> {
        crate::profiles::current_overlay_type()
    }

    /// `currentProfile?.setBrightness`: an active profile owns the brightness.
    pub fn profile_sets_brightness(&self) -> bool {
        crate::profiles::current_sets_brightness()
    }

    /// True when the monitors were read within `d` (`lastRefreshMonitors` in electron.js).
    pub fn refreshed_within(&self, d: Duration) -> bool {
        matches!(*self.last_eager_update.lock(), Some(t) if t.elapsed() < d)
    }

    /// `pauseMonitorUpdates()`
    pub fn pause_monitor_updates(&self) {
        let interval = self.update_interval();
        *self.paused_updates_until.lock() = Some(Instant::now() + Duration::from_millis(interval * 2));
    }

    fn updates_paused(&self) -> bool {
        matches!(*self.paused_updates_until.lock(), Some(t) if Instant::now() < t)
    }

    /// `blockBadDisplays()`
    pub fn block_bad_displays(&self) -> DisplayBlock {
        self.display_blocks.fetch_add(1, Ordering::SeqCst);
        DisplayBlock(())
    }

    /// `shouldSkipDisplay()`: true for a display in the skip-reapply rules while an event runs.
    pub fn should_skip_display(&self, hwid1: &str, skip_event_check: bool) -> bool {
        if self.display_blocks.load(Ordering::SeqCst) == 0 && !skip_event_check {
            return false;
        }
        let in_list = |v: &Value| v.as_array().is_some_and(|l| l.iter().any(|x| x.as_str() == Some(hwid1)));
        in_list(&self.monitor_rules["skipReapply"]) || in_list(&self.settings.get_key("userSkipReapply"))
    }

    /// `hasRecentlyInteracted`
    pub fn recently_interacted(&self) -> bool {
        matches!(*self.recently_interacted_until.lock(), Some(t) if Instant::now() < t)
    }

    /// `setRecentlyInteracted(false)`
    pub fn clear_recently_interacted(&self) {
        *self.recently_interacted_until.lock() = None;
    }

    /// True for 500 ms after the app itself set a WMI brightness (`ignoreBrightnessEvent`).
    pub fn brightness_event_ignored(&self) -> bool {
        matches!(*self.ignore_brightness_event_until.lock(), Some(t) if Instant::now() < t)
    }

    pub fn set_recently_interacted(&self) {
        *self.recently_interacted_until.lock() = Some(Instant::now() + Duration::from_secs(5));
    }

    // ------------------------------------------------------------ brightness

    fn update_interval(&self) -> u64 {
        // Clamp: the settings file is not checked like IPC input, and a huge value would overflow.
        self.settings.get_key("updateInterval").as_f64().unwrap_or(500.0).clamp(100.0, 2000.0) as u64
    }

    /// `updateBrightnessThrottle()`
    pub fn update_brightness_throttle(&self, id: Value, level: f64, use_cap: bool, send_update: bool, vcp: Value) {
        let id_key = match &id {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        {
            let mut q = self.brightness_queue.lock();
            let item = QueuedBrightness { id: id.clone(), level, use_cap, vcp: vcp.clone() };
            match q.iter().position(|i| i.id == id && i.vcp == vcp) {
                Some(p) => q[p] = item,
                None => q.push(item),
            }
        }
        let interval = self.update_interval();
        let now = Instant::now();
        let mut times = self.last_brightness_times.lock();
        // The IDs come from the web views: keep the map small, whatever they send.
        if times.len() > 64 {
            times.retain(|_, t| now.duration_since(*t) < Duration::from_millis(interval));
        }
        let due =times.get(&id_key).map(|t| now >= *t + Duration::from_millis(interval)).unwrap_or(true);
        if due {
            times.insert(id_key, now);
            drop(times);
            // This item goes now, so take it out of the queue.
            self.brightness_queue.lock().retain(|i| !(i.id == id && i.vcp == vcp));
            self.update_brightness(&id, level, use_cap, &vcp);
            if send_update {
                self.emit("monitors-updated", self.monitors.lock().clone());
            }
        } else if !self.brightness_timeout.swap(true, Ordering::SeqCst) {
            times.insert(id_key, now);
            drop(times);
            let a = app().clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(interval));
                let items: Vec<QueuedBrightness> = a.brightness_queue.lock().drain(..).collect();
                for b in items {
                    a.update_brightness(&b.id, b.level, b.use_cap, &b.vcp);
                }
                a.brightness_timeout.store(false, Ordering::SeqCst);
                if send_update {
                    a.emit("monitors-updated", a.monitors.lock().clone());
                }
            });
        }
    }

    /// `updateBrightness()`
    pub fn update_brightness(&self, index: &Value, new_level: f64, use_cap: bool, vcp_value: &Value) {
        let mut level = new_level;
        let mut use_cap = use_cap;
        let mut vcp: String = match vcp_value {
            Value::String(s) if s == "brightness" => "brightness".into(),
            Value::String(s) if s == "sdr" => "sdr".into(),
            Value::String(s) => match crate::backend::parse_int_js(s) {
                Some(c) => format!("0x{:x}", c),
                None => "brightness".into(),
            },
            Value::Number(n) => format!("0x{:x}", n.as_f64().unwrap_or(16.0) as u32),
            _ => "brightness".into(),
        };

        let settings = self.settings.get();
        let mut mons = self.monitors.lock();

        let key = match index {
            Value::String(s) if s.parse::<f64>().is_err() => mons
                .iter()
                .find(|(_, m)| m.get("id").and_then(Value::as_str).map(|i| i.starts_with(s.as_str())).unwrap_or(false))
                .map(|(k, _)| k.clone()),
            other => {
                let i = other.as_f64().or_else(|| other.as_str().and_then(|s| s.parse().ok())).unwrap_or(-1.0);
                if i < 0.0 {
                    None
                } else {
                    mons.keys().nth(i as usize).cloned()
                }
            }
        };
        let Some(key) = key else { return };
        let Some(monitor) = mons.get_mut(&key) else { return };
        if self.should_skip_display(monitor["hwid"][1].as_str().unwrap_or(""), false) {
            return;
        }

        let mkey = monitor.get("key").and_then(Value::as_str).unwrap_or("").to_string();
        if truthy(settings["hideDisplays"].get(&mkey)) && settings["hideDisplays"][&mkey] == json!(true) {
            return;
        }
        let sdr_main = truthy(settings["sdrAsMainSliderDisplays"].get(&mkey));
        if vcp == "brightness" && monitor.get("hdr").and_then(Value::as_str) == Some("active") && sdr_main {
            vcp = "sdr".into();
            use_cap = false;
        }

        let min = if use_cap { monitor.get("min").and_then(Value::as_f64).unwrap_or(0.0) } else { 0.0 };
        let max = if use_cap { monitor.get("max").and_then(Value::as_f64).unwrap_or(100.0) } else { 100.0 };
        let cal = if use_cap { calibration_from_value(monitor.get("calibration")) } else { vec![] };
        let normalized = normalize_brightness(level, false, min, max, &cal);
        let id = monitor.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let mtype = monitor.get("type").and_then(Value::as_str).unwrap_or("none").to_string();
        let hwid = crate::util::hwid_parts(monitor);
        let mut linked: Vec<(String, f64)> = Vec::new();

        if vcp == "sdr" {
            self.thread.send(Cmd::Sdr { id: id.clone(), brightness: level });
            monitor["sdrLevel"] = json!(level);
            if sdr_main {
                monitor["brightness"] = json!(level);
                monitor["brightnessRaw"] = json!(normalized);
            }
        } else if mtype == "ddcci" {
            if vcp == "brightness" {
                monitor["brightness"] = json!(level);
                monitor["brightnessRaw"] = json!(normalized);
                let bmax = monitor.get("brightnessMax").and_then(Value::as_f64).filter(|v| *v != 0.0).unwrap_or(100.0);
                self.thread.send(Cmd::Brightness { id: Some(id.clone()), brightness: normalized * (bmax / 100.0) });
                if sdr_main && monitor.get("hdr").and_then(Value::as_str) == Some("active") {
                    monitor["brightness"] = monitor.get("sdrLevel").cloned().unwrap_or(Value::Null);
                }
                // Linked DDC/CI features
                let hwid1 = hwid.get(1).cloned().unwrap_or_default();
                if let Some(fs) = settings["monitorFeaturesSettings"].get(&hwid1).and_then(Value::as_object) {
                    if let Some(features) = monitor.get("features").and_then(Value::as_object) {
                        for f in features.keys() {
                            if truthy(fs.get(f).and_then(|x| x.get("linked"))) && truthy(settings["monitorFeatures"].get(&hwid1).and_then(|x| x.get(f))) {
                                let max_vis = fs[f].get("maxVisual").and_then(Value::as_f64).unwrap_or(100.0);
                                let processed = new_level.min(max_vis);
                                let capped = normalize_brightness(processed, true, 0.0, max_vis, &[]).trunc();
                                linked.push((f.clone(), capped));
                            }
                        }
                    }
                }
            } else {
                let code = u32::from_str_radix(vcp.trim_start_matches("0x"), 16).unwrap_or(0);
                let vcp_string = crate::util::vcp_str(code);
                let hwid1 = hwid.get(1).cloned().unwrap_or_default();
                if let Some(f) = settings["monitorFeaturesSettings"].get(&hwid1).and_then(|m| m.get(&vcp)) {
                    let fmin = f.get("min").and_then(Value::as_f64).unwrap_or(-1.0);
                    let fmax = f.get("max").and_then(Value::as_f64).unwrap_or(101.0);
                    if fmin >= 0.0 && fmax <= 100.0 {
                        level = normalize_brightness(level, false, fmin, fmax, &[]);
                    }
                }
                if let Some(arr) = monitor.get_mut("features").and_then(|f| f.get_mut(&vcp_string)).and_then(Value::as_array_mut) {
                    if !arr.is_empty() {
                        arr[0] = json!(level.trunc() as i64);
                    }
                }
                self.thread.send(Cmd::Vcp { monitor: hwid.join("#"), code, value: level.trunc() });
            }
        } else if mtype == "studio-display" && vcp == "brightness" {
            // Only the brightness: a contrast or volume level must not change it.
            monitor["brightness"] = json!(level);
            monitor["brightnessRaw"] = json!(normalized);
            self.thread.send(Cmd::Brightness { id: Some(id.clone()), brightness: normalized });
        } else if mtype == "wmi" && vcp == "brightness" {
            *self.ignore_brightness_event_until.lock() = Some(Instant::now() + Duration::from_millis(500));
            monitor["brightness"] = json!(level);
            monitor["brightnessRaw"] = json!(normalized);
            self.thread.send(Cmd::Brightness { id: None, brightness: normalized });
        }
        drop(mons);

        for (vcp, capped) in linked {
            self.update_brightness_throttle(json!(id), capped, use_cap, false, json!(vcp));
        }

        tray::set_tray_percent(self);
        self.update_known_displays(false);
    }

    /// `updateAllBrightness()`
    pub fn update_all_brightness(&self, brightness: f64, mode: &str) {
        let settings = self.settings.get();
        let linked_active = truthy(settings.get("linkedLevelsActive"));
        let mut linked_val: Option<f64> = None;
        let ids: Vec<(Value, f64)> = {
            let mut mons = self.monitors.lock();
            for m in mons.values_mut() {
                if m.get("type").and_then(Value::as_str) == Some("none") {
                    continue;
                }
                let key = m.get("key").and_then(Value::as_str).unwrap_or("").to_string();
                let sdr_main = truthy(settings["sdrAsMainSliderDisplays"].get(&key));
                if sdr_main && m.get("hdr").and_then(Value::as_str) == Some("active") {
                    m["brightness"] = m.get("sdrLevel").cloned().unwrap_or(Value::Null);
                }
                let cur = m.get("brightness").and_then(Value::as_f64).unwrap_or(50.0);
                let mut adj = min_max(if mode == "set" { brightness } else { brightness + cur }, 0.0, 100.0);
                if linked_active {
                    match linked_val {
                        Some(v) => adj = v,
                        None => linked_val = Some(adj),
                    }
                }
                m["brightness"] = json!(adj);
                if sdr_main {
                    m["sdrLevel"] = json!(adj);
                }
            }
            mons.values().map(|m| (m["id"].clone(), m.get("brightness").and_then(Value::as_f64).unwrap_or(50.0))).collect()
        };
        self.emit("monitors-updated", self.monitors.lock().clone());
        for (id, b) in ids {
            self.update_brightness_throttle(id, b, true, false, json!("brightness"));
        }
    }

    // ------------------------------------------------------------ known displays

    fn get_known_displays(&self, use_current: bool) -> Map<String, Value> {
        let mut kd = self.known_displays.lock();
        if kd.is_none() {
            let loaded = crate::util::read_json(&known_displays_path())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            *kd = Some(loaded);
        }
        let mut known = kd.clone().unwrap_or_default();
        if use_current {
            for (k, v) in self.monitors.lock().iter() {
                known.insert(k.clone(), v.clone());
            }
        }
        known
    }

    fn write_known_displays(&self) {
        let known = self.get_known_displays(true);
        *self.known_displays.lock() = Some(known.clone());
        if let Ok(t) = serde_json::to_string(&known) {
            let _ = crate::util::write_atomic(&known_displays_path(), t);
        }
    }

    /// `updateKnownDisplays()`: save 3 s after the last change.
    /// One timer thread at most: a slider drag moves the deadline and does not start new threads.
    pub fn update_known_displays(&self, immediate: bool) {
        // Skip while the user is idle: the dimmed levels are not the levels to keep.
        if crate::idle::is_user_idle() {
            return;
        }
        if immediate {
            self.known_write.lock().deadline = None;
            self.write_known_displays();
            return;
        }
        {
            let mut w = self.known_write.lock();
            w.deadline = Some(Instant::now() + Duration::from_secs(3));
            if w.timer_running {
                return;
            }
            w.timer_running = true;
        }
        let a = app().clone();
        thread::spawn(move || loop {
            let wait = {
                let mut w = a.known_write.lock();
                match w.deadline {
                    Some(t) if Instant::now() < t => t - Instant::now(),
                    Some(_) => {
                        w.deadline = None;
                        w.timer_running = false;
                        Duration::ZERO
                    }
                    None => {
                        w.timer_running = false;
                        return;
                    }
                }
            };
            if wait.is_zero() {
                a.write_known_displays();
                return;
            }
            thread::sleep(wait);
        });
    }

    /// `setKnownBrightness()`
    pub fn set_known_brightness(&self) {
        let known = self.get_known_displays(false);
        self.apply_profile(known);
    }

    /// The known levels by monitor key (for debug logs).
    pub fn get_known_levels(&self) -> Vec<(String, Value)> {
        self.get_known_displays(false).iter().map(|(k, v)| (k.clone(), v["brightness"].clone())).collect()
    }

    /// The monitors and levels that `set_known_brightness` would apply now.
    pub fn known_displays_snapshot(&self) -> Map<String, Value> {
        self.update_known_displays(true);
        self.get_known_displays(false)
    }

    /// `applyProfile()` without a transition: set each display of `known` to its level.
    pub fn apply_profile(&self, mut known: Map<String, Value>) {
        self.apply_order(&mut known);
        self.apply_remaps(&mut known);
        let settings = self.settings.get();
        for m in known.values() {
            let t = m.get("type").and_then(Value::as_str).unwrap_or("none");
            if self.should_skip_display(m["hwid"][1].as_str().unwrap_or(""), false) {
                continue;
            }
            if t == "wmi" || t == "studio-display" || (t == "ddcci" && truthy(m.get("brightnessType"))) {
                let key = m.get("key").and_then(Value::as_str).unwrap_or("");
                let mut b = m.get("brightness").and_then(Value::as_f64).unwrap_or(50.0);
                if truthy(settings["sdrAsMainSliderDisplays"].get(key)) && m.get("hdr").and_then(Value::as_str) == Some("active") {
                    b = m.get("sdrLevel").and_then(Value::as_f64).unwrap_or(b);
                }
                self.update_brightness(&m["id"], b, true, &json!("brightness"));
            }
        }
        self.emit("monitors-updated", self.monitors.lock().clone());
    }

    // ------------------------------------------------------------ power

    /// `sleepDisplays()`
    pub fn sleep_displays(&self, mode: String, delay_ms: u64) {
        let a = app().clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(delay_ms));
            if mode == "ddcci" || mode == "ps_ddcci" {
                let ids: Vec<String> = a.monitors.lock().values().map(crate::util::hwid_str).collect();
                for id in ids {
                    a.turn_off_display_ddc(&id, false);
                }
            }
            if mode == "ps" || mode == "ps_ddcci" {
                use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND};
                unsafe {
                    let _ = PostMessageW(Some(HWND(0xFFFF as *mut _)), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2));
                }
            }
        });
    }

    /// `turnOffDisplayDDC()`
    pub fn turn_off_display_ddc(&self, hwid: &str, toggle: bool) {
        let off_val = self.settings.get_key("ddcPowerOffValue").as_f64().unwrap_or(5.0) as u32;
        if toggle {
            let cur = self.thread.get_vcp(hwid, 0xD6);
            let cur_v = cur.get(0).and_then(Value::as_f64).or_else(|| cur.as_f64()).unwrap_or(0.0);
            if cur_v > 1.0 {
                self.thread.send(Cmd::Vcp { monitor: hwid.into(), code: 0xD6, value: 1.0 });
                return;
            }
        }
        if off_val == 4 || off_val == 6 {
            self.thread.send(Cmd::Vcp { monitor: hwid.into(), code: 0xD6, value: 4.0 });
        }
        if off_val == 5 || off_val == 6 {
            self.thread.send(Cmd::Vcp { monitor: hwid.into(), code: 0xD6, value: 5.0 });
        }
    }

    pub fn quit(&self) {
        self.settings.save_now();
        if self.known_write.lock().deadline.is_some() {
            self.update_known_displays(true);
        }
        crate::scroll::stop();
        self.handle.exit(0);
    }
}

/// Open a file in Notepad, as the original does (`notepad.exe "<path>"`).
/// The path goes in as one quoted parameter, not into a command line string.
pub fn open_in_notepad(path: &std::path::Path) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let p = path.to_string_lossy();
    // Windows paths cannot hold a quote, so the quoting cannot break.
    if p.contains('"') {
        return;
    }
    // The full path: a bare name lets ShellExecute search the current folder first.
    let mut dir = [0u16; 260];
    let len = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut dir)) } as usize;
    if len == 0 || len >= dir.len() {
        return;
    }
    let exe = crate::util::wide(&format!("{}\\notepad.exe", String::from_utf16_lossy(&dir[..len])));
    let params = crate::util::wide(&format!("\"{p}\""));
    let op = crate::util::wide("open");
    unsafe {
        ShellExecuteW(None, PCWSTR(op.as_ptr()), PCWSTR(exe.as_ptr()), PCWSTR(params.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

impl App {
    /// `save-report`: write the monitor list and the settings to a text file next to the
    /// settings file. The secret keys are left out. Returns the file path.
    pub fn save_report(&self) -> Option<std::path::PathBuf> {
        let mut settings = (*self.settings.get()).clone();
        if let Some(o) = settings.as_object_mut() {
            for k in ["uuid", "udpKey"] {
                o.remove(k);
            }
        }
        let report = json!({
            "app": format!("Twinkle Oxide {}", env!("CARGO_PKG_VERSION")),
            "monitors": self.monitors.lock().clone(),
            "settings": settings,
        });
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
        let path = crate::settings::settings_path().parent()?.join(format!("tt-report-{ms}.txt"));
        let text = serde_json::to_string_pretty(&report).ok()?;
        crate::util::write_atomic(&path, text).ok()?;
        Some(path)
    }
}

/// Open a file or URL with the shell.
pub fn shell_open(target: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let t = crate::util::wide(target);
    let op = crate::util::wide("open");
    unsafe {
        ShellExecuteW(None, PCWSTR(op.as_ptr()), PCWSTR(t.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

// ---------------------------------------------------------------- IPC input checks
//
// The web views are local and run under a strict CSP, but the IPC boundary still treats
// all input as untrusted: every value is type-checked and range-checked here, before it
// can reach a setting, a file or a monitor.

/// A finite number in [min, max], or None.
fn ipc_num(v: Option<&Value>, min: f64, max: f64) -> Option<f64> {
    let n = match v? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (n.is_finite() && n >= min && n <= max).then_some(n)
}

/// A monitor id or hwid string with a sane length and no control characters.
fn ipc_monitor_id(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    (!s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)).then(|| s.to_string())
}

/// A VCP code: an integer 0..=255, as a number or as a "0x.." / decimal string.
fn ipc_vcp_code(v: Option<&Value>) -> Option<u32> {
    let code = match v? {
        Value::Number(n) => {
            let f = n.as_f64()?;
            (f.fract() == 0.0).then_some(f as i64)?
        }
        Value::String(s) => crate::backend::parse_int_js(s)? as i64,
        _ => return None,
    };
    (0..=0xFF).contains(&code).then_some(code as u32)
}

/// Setting keys that the UI may write but that have no default value (all are booleans).
const EXTRA_SETTING_KEYS: &[&str] = &[
    "linkedLevelsActive", "disableThemeChanges", "disablePowerNotifications", "reloadTray",
    "reloadFlyout", "useTaskbarRegistry",
];
/// Setting keys that only the app itself writes. The UDP options are here so that the panel
/// cannot switch on remote commands. Only the settings window may change them (see below).
/// The UDP key and the active port are never written from a web view.
const PROTECTED_SETTING_KEYS: &[&str] = &[
    "uuid", "udpKey", "settingsVer", "settingsBuild", "analytics", "udpEnabled", "udpRemote",
    "udpPortStart", "udpPortActive", "isWin11", "lastDetectedDDCCIMethod", "autoDisabledWMI",
];
/// Protected keys that the settings window (and only it) may change: the UDP server options.
const SETTINGS_WINDOW_KEYS: &[&str] = &["udpEnabled", "udpRemote", "udpPortStart"];
/// Numeric settings and their allowed range.
const SETTING_RANGES: &[(&str, f64, f64)] = &[
    ("updateInterval", 100.0, 2000.0),
    ("hotkeyPercent", 1.0, 100.0),
    ("scrollShortcutAmount", 1.0, 100.0),
    ("scrollFlyoutAmount", 1.0, 10.0),
    ("checkVCPWaitMS", 0.0, 200.0),
    ("detectIdleTimeMinutes", 0.0, 600.0),
    ("detectIdleTimeSeconds", 0.0, 600.0),
    ("idleRestoreSeconds", 0.0, 60.0),
    ("wakeRestoreSeconds", 0.0, 60.0),
    ("hardwareRestoreSeconds", 0.0, 60.0),
    ("adjustmentTimeLatitude", -90.0, 90.0),
    ("adjustmentTimeLongitude", -180.0, 180.0),
    ("ddcPowerOffValue", 4.0, 6.0),
    ("udpPortStart", 1.0, 65535.0),
    ("overrideTaskbarGap", 0.0, 500.0),
];
/// String settings that take one of a fixed set of values.
const SETTING_CHOICES: &[(&str, &[&str])] = &[
    ("theme", &["default", "dark", "light"]),
    ("windowsStyle", &["system", "win10", "win11"]),
    ("icon", &["icon", "mdl2", "fluent"]),
    ("sleepAction", &["none", "ps", "ddcci", "ps_ddcci"]),
    ("defaultOverlayType", &["disabled", "safe", "aggressive"]),
    ("adjustmentTimeSpeed", &["slowest", "slow", "normal", "faster", "fastest", "instant"]),
    ("preferredDDCCIMethod", &["auto", "fast", "accurate", "no-validation", "legacy"]),
    ("branch", &["master", "beta"]),
];
/// The most bytes one settings message may hold (the whole settings file is about 4 KB).
const MAX_SETTINGS_MESSAGE: usize = 256 * 1024;
/// The longest plain string setting.
const MAX_SETTING_STRING: usize = 256;

/// Only setting keys that the app knows, with the JSON type of their default.
/// Unknown keys, protected keys and values of the wrong type from a web view are dropped.
/// Number fields from `<input type="number">` arrive as strings: they become numbers here.
fn filter_settings(new: Map<String, Value>, from_settings_window: bool) -> Map<String, Value> {
    // Only the keys and the types count here, so make the defaults once.
    static DEFAULTS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    let defaults = DEFAULTS.get_or_init(crate::settings::default_settings);
    new.into_iter()
        .filter_map(|(k, v)| {
            let window_key = from_settings_window && SETTINGS_WINDOW_KEYS.contains(&k.as_str());
            if PROTECTED_SETTING_KEYS.contains(&k.as_str()) && !window_key {
                return None;
            }
            if EXTRA_SETTING_KEYS.contains(&k.as_str()) {
                return v.is_boolean().then_some((k, v));
            }
            let d = defaults.get(&k)?;
            let mut v = v;
            if d.is_number() {
                if let Value::String(s) = &v {
                    let n: f64 = s.trim().parse().ok()?;
                    v = serde_json::Number::from_f64(n).map(Value::Number)?;
                }
            }
            // `false` and null mean "not set" (for example `overrideTaskbarGap`).
            let unset = v.is_null() || v == Value::Bool(false);
            if let Some((_, min, max)) = SETTING_RANGES.iter().find(|(name, ..)| *name == k) {
                if !unset {
                    ipc_num(Some(&v), *min, *max)?;
                }
            }
            if k == "language" && !crate::localization::is_language_setting(v.as_str()?) {
                return None;
            }
            if let Some((_, choices)) = SETTING_CHOICES.iter().find(|(name, _)| *name == k) {
                if !choices.contains(&v.as_str()?) {
                    return None;
                }
            }
            if v.as_str().is_some_and(|s| s.len() > MAX_SETTING_STRING) {
                return None;
            }
            // The original uses `false` and null as "not set", so those defaults accept any type.
            let type_ok = d.is_null() || *d == Value::Bool(false) || json_kind(d) == json_kind(&v);
            type_ok.then_some((k, v))
        })
        .collect()
}

fn json_kind(v: &Value) -> u8 {
    match v {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Number(_) => 2,
        Value::String(_) => 3,
        Value::Array(_) => 4,
        Value::Object(_) => 5,
    }
}

/// Channels that only one window may send. Other channels are open to all app windows.
fn channel_allowed(label: &str, channel: &str) -> bool {
    const PANEL_ONLY: &[&str] = &[
        "panel-height", "panel-hidden", "blur-panel", "show-acrylic", "mica-wallpaper-data",
        "mica-wallpaper-same", "sleep-displays", "sleep-display",
    ];
    const SETTINGS_ONLY: &[&str] = &[
        "windowMinimize", "windowToggleMaximize", "windowClose", "windowStartDrag", "settings-ready",
        "reset-settings", "open-settings-file", "save-report",
        "flush-vcp-cache", "get-window-history", "app-info", "check-for-updates",
    ];
    // The intro window may send only its own channels.
    const INTRO_CHANNELS: &[&str] = &["intro-ready", "close-intro", "request-localization", "log"];
    if label == crate::intro::INTRO_LABEL {
        return INTRO_CHANNELS.contains(&channel);
    }
    if channel == "intro-ready" || channel == "close-intro" {
        return false;
    }
    if PANEL_ONLY.contains(&channel) {
        label == panel::PANEL_LABEL
    } else if SETTINGS_ONLY.contains(&channel) {
        label == crate::settings_window::SETTINGS_LABEL
    } else {
        true
    }
}

/// The single IPC entry point. `window.ttIpc.send(channel, data)` in the web UI calls this.
/// It runs on a worker thread (async), so a slow handler does not block the UI thread.
/// Tauri gives the calling window, so a channel can be limited to the window that needs it.
#[tauri::command(async)]
pub fn ipc_send(webview_window: tauri::WebviewWindow, channel: String, data: Option<Value>) {
    let a = app().clone();
    let data = data.unwrap_or(Value::Null);
    if channel.len() > 64 || !channel_allowed(webview_window.label(), &channel) {
        return;
    }
    #[cfg(debug_assertions)]
    if channel != "log" && channel != "mica-wallpaper-data" {
        eprintln!("[ipc] {channel} {}", data.to_string().chars().take(120).collect::<String>());
    }
    match channel.as_str() {
        "request-localization" => a.emit("localization-updated", a.localization.lock().clone()),
        "send-settings" => {
            if data.to_string().len() > MAX_SETTINGS_MESSAGE {
                return;
            }
            let new = data.get("newSettings").and_then(Value::as_object).cloned().unwrap_or_default();
            let new = filter_settings(new, webview_window.label() == crate::settings_window::SETTINGS_LABEL);
            if new.is_empty() {
                return;
            }
            let send_update = data.get("sendUpdate").and_then(Value::as_bool).unwrap_or(true);
            a.write_settings(new, true, send_update);
        }
        "request-settings" => {
            a.send_settings();
            a.get_theme_registry();
        }
        "reset-settings" => {
            *a.known_displays.lock() = Some(Map::new());
            let _ = fs::write(known_displays_path(), "{}");
            a.settings.reset();
            a.process_settings(&Map::new(), true);
            // A reset changes every key: the UDP server and the hotkeys must follow it too.
            crate::hotkeys::apply();
            let a = a.clone();
            thread::spawn(move || crate::udp::apply(&a));
        }
        "open-settings" => crate::settings_window::open(&a),
        "open-settings-file" => {
            a.settings.save_now();
            open_in_notepad(&crate::settings::settings_path());
        }
        "settings-ready" => crate::settings_window::on_ready(&a),
        // Updates: a check only. No channel takes a URL or a file from a web view.
        "check-for-updates" => crate::updates::check(&a, true),
        "request-update" => crate::updates::resend(&a),
        "ignore-update" => crate::updates::dismiss(&a),
        "open-update-page" => crate::updates::open_release_page(),
        "intro-ready" => crate::intro::on_ready(&a),
        "close-intro" => crate::intro::close(&a),
        "windowMinimize" | "windowToggleMaximize" | "windowClose" | "windowStartDrag" => {
            crate::settings_window::window_command(&webview_window, &channel)
        }
        "app-info" => a.emit_to(
            crate::settings_window::SETTINGS_LABEL,
            "app-info",
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "settingsPath": crate::settings::settings_path().to_string_lossy(),
            }),
        ),
        "get-window-history" => {
            a.emit_to(crate::settings_window::SETTINGS_LABEL, "window-history", crate::profiles::window_history())
        }
        "save-report" => {
            if let Some(path) = a.save_report() {
                open_in_notepad(&path);
            }
        }
        "request-colors" => {
            a.send_accent();
            a.get_theme_registry();
        }
        "update-brightness" => {
            let Some(level) = ipc_num(data.get("level"), 0.0, 100.0) else { return };
            let index = match data.get("index") {
                Some(Value::Number(n)) if n.as_u64().is_some_and(|i| i < 64) => Value::Number(n.clone()),
                v => match ipc_monitor_id(v) {
                    Some(id) => Value::String(id),
                    None => return,
                },
            };
            a.set_recently_interacted();
            a.update_brightness(&index, level, true, &json!("brightness"));
        }
        "request-monitors" => a.emit("monitors-updated", a.monitors.lock().clone()),
        "full-refresh" => {
            let force = truthy(Some(&data));
            let a2 = a.clone();
            thread::spawn(move || {
                a2.refresh_monitors(true, false);
                if force {
                    a2.emit("monitors-updated", a2.monitors.lock().clone());
                }
            });
        }
        "flush-vcp-cache" => a.thread.send(Cmd::FlushVcp),
        "get-refreshing" => a.emit("isRefreshing", a.is_refreshing.load(Ordering::SeqCst)),
        "log" => {
            // Strip control characters, so a web view cannot forge log lines.
            // Release builds have no console, so only debug builds print.
            if cfg!(debug_assertions) {
                let text: String = data.to_string().chars().filter(|c| !c.is_control()).take(500).collect();
                crate::dlog!("panel", "{text}");
            }
        }
        "pause-updates" => a.pause_monitor_updates(),
        "open-url" => match data.as_str() {
            Some("privacy-policy") => shell_open("https://twinkletray.com/privacy-policy.html"),
            Some("troubleshooting-features") => shell_open("https://github.com/xanderfrangos/twinkle-tray/wiki/Display-Detection-&-Support-Issues#disabling-monitor-detection-methods-available-in-v1140"),
            _ => {}
        },
        "panel-height" => {
            if let Some(h) = ipc_num(Some(&data), 0.0, 4000.0) {
                panel::on_panel_height(&a, h);
            }
        }
        "panel-hidden" => panel::on_panel_hidden(&a),
        "blur-panel" => panel::show_panel(&a, false),
        "show-acrylic" => a.emit("set-acrylic-show", ()),
        "sleep-displays" => {
            let mode = a.settings.get_key("sleepAction").as_str().unwrap_or("ps").to_string();
            a.sleep_displays(mode, 1000);
        }
        "sleep-display" => {
            let Some(hwid) = ipc_monitor_id(Some(&data)) else { return };
            // Only a display that the app knows may get the power command.
            let known = a.monitors.lock().values().any(|m| {
                crate::util::hwid_str(m) == hwid
            });
            if known {
                a.turn_off_display_ddc(&hwid, true);
            }
        }
        "set-vcp" => {
            let (Some(monitor), Some(code), Some(value)) =
                (ipc_monitor_id(data.get("monitor")), ipc_vcp_code(data.get("code")), ipc_num(data.get("value"), 0.0, 65535.0))
            else {
                return;
            };
            a.set_recently_interacted();
            a.update_brightness_throttle(json!(monitor), value, false, true, json!(code));
        }
        "set-sdr-brightness" => {
            let (Some(monitor), Some(value)) = (ipc_monitor_id(data.get("monitor")), ipc_num(data.get("value"), 0.0, 100.0)) else {
                return;
            };
            a.set_recently_interacted();
            a.update_brightness_throttle(json!(monitor), value, false, true, json!("sdr"));
        }
        "get-mica-wallpaper" => panel::send_mica_wallpaper(&a),
        "mica-wallpaper-data" => {
            // Only a JPEG data URL of sane size (the panel makes a ~500 px wide JPEG).
            if let Some(s) = data.as_str().filter(|s| s.len() <= 8 * 1024 * 1024 && s.starts_with("data:image/jpeg;base64,")) {
                panel::on_mica_wallpaper_data(&a, s);
            } else {
                panel::on_mica_wallpaper_data(&a, "");
            }
        }
        "mica-wallpaper-same" => panel::on_mica_wallpaper_same(&a),
        // Unknown channels are ignored.
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_must_be_finite_and_in_range() {
        assert_eq!(ipc_num(Some(&json!(50)), 0.0, 100.0), Some(50.0));
        assert_eq!(ipc_num(Some(&json!("42")), 0.0, 100.0), Some(42.0));
        assert_eq!(ipc_num(Some(&json!(101)), 0.0, 100.0), None);
        assert_eq!(ipc_num(Some(&json!(-1)), 0.0, 100.0), None);
        assert_eq!(ipc_num(Some(&json!("NaN")), 0.0, 100.0), None);
        assert_eq!(ipc_num(Some(&json!(true)), 0.0, 100.0), None);
        assert_eq!(ipc_num(None, 0.0, 100.0), None);
    }

    #[test]
    fn vcp_codes_are_bytes() {
        assert_eq!(ipc_vcp_code(Some(&json!(0x12))), Some(0x12));
        assert_eq!(ipc_vcp_code(Some(&json!("0xD6"))), Some(0xD6));
        assert_eq!(ipc_vcp_code(Some(&json!(256))), None);
        assert_eq!(ipc_vcp_code(Some(&json!(-1))), None);
        assert_eq!(ipc_vcp_code(Some(&json!(1.5))), None);
    }

    #[test]
    fn monitor_ids_reject_control_characters() {
        let id = r"\\?\DISPLAY#ACR0408#5&2e7612e0&0&UID4357";
        assert_eq!(ipc_monitor_id(Some(&json!(id))).as_deref(), Some(id));
        assert_eq!(ipc_monitor_id(Some(&json!("a\nb"))), None);
        assert_eq!(ipc_monitor_id(Some(&json!(""))), None);
        assert_eq!(ipc_monitor_id(Some(&json!("x".repeat(600)))), None);
    }

    #[test]
    fn settings_filter_drops_unknown_protected_and_mistyped_keys() {
        let input = json!({
            "theme": "dark",
            "linkedLevelsActive": true,
            "overrideTaskbarPosition": "TOP",
            "uuid": "attacker",
            "analytics": true,
            "bogus": 1,
            "updateInterval": "fast",
            "linkedLevelsActive2": true
        });
        let out = filter_settings(input.as_object().unwrap().clone(), false);
        let keys: Vec<&str> = out.keys().map(String::as_str).collect();
        assert_eq!(keys, ["theme", "linkedLevelsActive", "overrideTaskbarPosition"]);
    }

    #[test]
    fn settings_filter_checks_ranges_choices_and_number_strings() {
        let input = json!({
            "adjustmentTimeLatitude": "45.5",
            "adjustmentTimeLongitude": "200",
            "updateInterval": 999999,
            "checkVCPWaitMS": "abc",
            "theme": "evil",
            "sleepAction": "ps_ddcci",
            "udpEnabled": true,
            "language": "x".repeat(300),
            "disableThemeChanges": true,
            "reloadTray": "yes"
        });
        let out = filter_settings(input.as_object().unwrap().clone(), false);
        assert_eq!(out.get("adjustmentTimeLatitude"), Some(&json!(45.5)));
        assert_eq!(out.get("sleepAction"), Some(&json!("ps_ddcci")));
        assert_eq!(out.get("disableThemeChanges"), Some(&json!(true)));
        assert_eq!(out.len(), 3, "{out:?}");
    }

    #[test]
    fn only_the_settings_window_changes_the_udp_options() {
        let input = json!({ "udpEnabled": true, "udpRemote": true, "udpPortStart": 70000, "udpKey": "x", "udpPortActive": 1 });
        assert!(filter_settings(input.as_object().unwrap().clone(), false).is_empty());
        let out = filter_settings(input.as_object().unwrap().clone(), true);
        let keys: Vec<&str> = out.keys().map(String::as_str).collect();
        assert_eq!(keys, ["udpEnabled", "udpRemote"], "the port is out of range, the key and active port stay protected");
        let out = filter_settings(json!({ "udpPortStart": "14800" }).as_object().unwrap().clone(), true);
        assert_eq!(out.get("udpPortStart"), Some(&json!(14800.0)));
    }

    #[test]
    fn channels_are_limited_to_their_window() {
        assert!(channel_allowed("panel", "panel-height"));
        assert!(!channel_allowed("settings", "panel-height"));
        assert!(!channel_allowed("settings", "sleep-displays"));
        assert!(channel_allowed("settings", "windowClose"));
        assert!(!channel_allowed("panel", "windowClose"));
        assert!(channel_allowed("intro", "close-intro"));
        assert!(!channel_allowed("intro", "send-settings"));
        assert!(!channel_allowed("intro", "sleep-displays"));
        assert!(!channel_allowed("panel", "close-intro"));
        assert!(!channel_allowed("settings", "intro-ready"));
        assert!(!channel_allowed("panel", "reset-settings"));
        assert!(!channel_allowed("intro", "save-report"));
        assert!(channel_allowed("settings", "send-settings"));
        assert!(channel_allowed("panel", "send-settings"));
    }
}
