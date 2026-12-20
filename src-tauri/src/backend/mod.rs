//! Monitor backend. A port of `Monitors.js`, which the original app runs as a child process.
//! Here it runs on a dedicated worker thread and receives commands through a channel.

pub mod ddc;
pub mod displayconfig;
pub mod studio;
pub mod wmi_mon;

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::util::{truthy, vcp_str};
use ddc::{parse_capabilities_string, Ddc};
use wmi_mon::Wmi;

pub type Monitors = Map<String, Value>;

pub enum Cmd {
    Refresh { full: bool, clear_cache: bool, reply: Sender<Option<Monitors>> },
    Brightness { id: Option<String>, brightness: f64 },
    Sdr { id: String, brightness: f64 },
    Vcp { monitor: String, code: u32, value: f64 },
    GetVcp { monitor: String, code: u32, reply: Sender<Value> },
    Settings(Value),
    DdcBrightnessVcps(Map<String, Value>),
    Localization { generic_display_single: String },
    FlushVcp,
}

#[derive(Clone)]
pub struct MonitorThread {
    tx: Sender<Cmd>,
}

impl MonitorThread {
    /// Start the worker. `ready` receives one message when the worker can take commands.
    pub fn start(ready: Sender<()>) -> Self {
        let (tx, rx) = channel::<Cmd>();
        thread::Builder::new()
            .name("monitors".into())
            .spawn(move || {
                let mut w = Worker::new();
                let _ = ready.send(());
                w.run(rx);
            })
            .expect("could not start the monitor thread");
        MonitorThread { tx }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    /// `refreshMonitorsJob()`: blocks until the worker replies (60 s limit, like the original).
    pub fn refresh(&self, full: bool) -> Option<Monitors> {
        let (reply, rx) = channel();
        self.send(Cmd::Refresh { full, clear_cache: false, reply });
        rx.recv_timeout(Duration::from_secs(60)).ok().flatten()
    }

    /// `getVCP()` from electron.js.
    pub fn get_vcp(&self, monitor: &str, code: u32) -> Value {
        let (reply, rx) = channel();
        self.send(Cmd::GetVcp { monitor: monitor.to_string(), code, reply });
        rx.recv_timeout(Duration::from_secs(10)).unwrap_or(Value::Bool(false))
    }
}

/// `parseInt()` for VCP keys such as "0x12" or "18".
pub fn parse_int_js(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(h, 16).ok()
    } else {
        t.parse::<f64>().ok().map(|f| f as u32)
    }
}

fn wait(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

/// `updateDisplay()`: create a monitor with defaults, then merge `info` into it.
pub fn update_display(monitors: &mut Monitors, key: &str, info: Value) {
    let entry = monitors.entry(key.to_string()).or_insert_with(|| {
        json!({
            "id": null, "key": null, "num": null,
            "brightness": 50, "brightnessMax": 100, "brightnessRaw": 50,
            "type": "none", "connector": "unknown",
            "min": 0, "max": 100, "hwid": [], "name": null, "serial": null
        })
    });
    if let (Some(dst), Value::Object(src)) = (entry.as_object_mut(), info) {
        for (k, v) in src {
            dst.insert(k, v);
        }
    }
}

struct Worker {
    monitors: Option<Monitors>,
    monitors_win32: Monitors,
    vcp_cache: HashMap<String, Map<String, Value>>,
    monitor_reports: HashMap<String, Map<String, Value>>,
    monitor_reports_raw: HashMap<String, String>,
    settings: Value,
    ddc_brightness_vcps: Map<String, Value>,
    generic_display_single: String,
    ddc: Ddc,
    ddc_ready: bool,
    /// `isFastFine`: the result of the DDC/CI method test, or None before the test.
    fast_fine: Option<bool>,
    wmi: Option<Wmi>,
    wmi_failed: bool,
    win32_failed: bool,
    /// `monitorsAppleStudio`: the Studio Displays of the last listing, by monitor key.
    studio: HashMap<String, studio::StudioDisplay>,
}

impl Worker {
    fn new() -> Self {
        Worker {
            monitors: None,
            monitors_win32: Map::new(),
            vcp_cache: HashMap::new(),
            monitor_reports: HashMap::new(),
            monitor_reports_raw: HashMap::new(),
            settings: json!({ "order": [] }),
            ddc_brightness_vcps: Map::new(),
            generic_display_single: "Display".into(),
            ddc: Ddc::default(),
            ddc_ready: false,
            fast_fine: None,
            wmi: None,
            wmi_failed: false,
            win32_failed: false,
            studio: HashMap::new(),
        }
    }

    fn setting(&self, key: &str) -> Option<&Value> {
        self.settings.get(key)
    }

    fn setting_bool(&self, key: &str) -> bool {
        truthy(self.setting(key))
    }

    fn wmi(&mut self) -> Option<&Wmi> {
        if self.wmi_failed || self.setting_bool("disableWMI") {
            return None;
        }
        if self.wmi.is_none() {
            let w = Wmi::connect();
            if w.failed {
                self.wmi_failed = true;
                return None;
            }
            self.wmi = Some(w);
        }
        self.wmi.as_ref()
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
        loop {
            // Block until a command comes. An idle worker uses no CPU.
            let Ok(first) = rx.recv() else { return };
            // Take all waiting commands. Keep only the newest value for each
            // brightness/VCP target, so fast slider moves do not build a backlog.
            let mut batch = vec![first];
            while let Ok(c) = rx.try_recv() {
                batch.push(c);
            }
            let mut latest: HashMap<String, usize> = HashMap::new();
            for (i, c) in batch.iter().enumerate() {
                let k = match c {
                    Cmd::Brightness { id, .. } => Some(format!("b:{}", id.clone().unwrap_or_default())),
                    Cmd::Sdr { id, .. } => Some(format!("s:{}", id)),
                    Cmd::Vcp { monitor, code, .. } => Some(format!("v:{}:{}", monitor, code)),
                    _ => None,
                };
                if let Some(k) = k {
                    latest.insert(k, i);
                }
            }
            for (i, c) in batch.into_iter().enumerate() {
                let keep = match &c {
                    Cmd::Brightness { id, .. } => latest.get(&format!("b:{}", id.clone().unwrap_or_default())) == Some(&i),
                    Cmd::Sdr { id, .. } => latest.get(&format!("s:{}", id)) == Some(&i),
                    Cmd::Vcp { monitor, code, .. } => latest.get(&format!("v:{}:{}", monitor, code)) == Some(&i),
                    _ => true,
                };
                if keep {
                    self.handle(c);
                }
            }
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Refresh { full, clear_cache, reply } => {
                if clear_cache {
                    self.vcp_cache.clear();
                    self.monitor_reports.clear();
                    self.monitor_reports_raw.clear();
                }
                let r = self.refresh_monitors(full);
                let _ = reply.send(Some(r));
            }
            Cmd::Brightness { id, brightness } => self.set_brightness(brightness, id.as_deref()),
            Cmd::Sdr { id, brightness } => {
                if !self.setting_bool("disableHDR") {
                    displayconfig::set_sdr_white_level(&id, brightness * 0.01 * 400.0 + 80.0);
                }
            }
            Cmd::Vcp { monitor, code, value } => self.set_vcp(&monitor, code, value),
            Cmd::GetVcp { monitor, code, reply } => {
                self.ensure_ddc();
                let v = self.check_vcp(&monitor, code, false);
                let _ = reply.send(v);
            }
            Cmd::Settings(s) => {
                if truthy(s.get("disableWMI")) {
                    self.wmi_failed = true;
                }
                if truthy(s.get("disableWin32")) {
                    self.win32_failed = true;
                }
                self.settings = s;
            }
            Cmd::DdcBrightnessVcps(v) => {
                self.ddc_brightness_vcps = v;
                let vcps = self.ddc_brightness_vcps.clone();
                if let Some(mons) = self.monitors.as_mut() {
                    for m in mons.values_mut() {
                        if m.get("type").and_then(Value::as_str) != Some("ddcci") {
                            continue;
                        }
                        let hwid1 = m.get("hwid").and_then(|h| h.get(1)).and_then(Value::as_str).unwrap_or("").to_string();
                        let code = vcps.get(&hwid1).and_then(Value::as_u64).filter(|c| *c <= 0xFF).unwrap_or(0x10);
                        m["brightnessType"] = json!(code);
                    }
                }
            }
            Cmd::Localization { generic_display_single } => self.generic_display_single = generic_display_single,
            Cmd::FlushVcp => {
                self.vcp_cache.clear();
                self.monitor_reports.clear();
                self.monitor_reports_raw.clear();
                self.ddc.clear_cache();
            }
        }
    }

    /// `determineDDCCIMethod()`. With "auto", the first call runs the method test.
    fn determine_ddcci_method(&mut self) -> String {
        let saved = self.setting("preferredDDCCIMethod").and_then(Value::as_str).unwrap_or("").to_string();
        if ["fast", "accurate", "no-validation", "legacy"].contains(&saved.as_str()) {
            return saved;
        }
        let fast_fine = match self.fast_fine {
            Some(v) => v,
            None => {
                let v = self.test_ddcci_methods();
                self.fast_fine = Some(v);
                if let Some(a) = crate::app::try_app() {
                    // The original keeps the result in memory only.
                    a.settings.with(|s| s["lastDetectedDDCCIMethod"] = json!(if v { "fast" } else { "accurate" }));
                }
                v
            }
        };
        if fast_fine { "fast" } else { "accurate" }.to_string()
    }

    /// `testDDCCIMethods()`: true when the "fast" method finds the same displays and features
    /// as the "accurate" method.
    fn test_ddcci_methods(&mut self) -> bool {
        /// Display count, features of each DDC/CI display, and the time in ms.
        type TestRun = (usize, Vec<(String, Map<String, Value>)>, u128);
        let run = |w: &mut Worker, method: &str| -> TestRun {
            let start = std::time::Instant::now();
            w.ddc.refresh(method, false, false);
            let ids: Vec<String> =
                w.ddc.monitors().iter().filter(|m| m.ddcci_supported).map(|m| m.device_key.clone()).collect();
            let count = w.ddc.monitors().len();
            let features = ids.into_iter().map(|id| {
                let f = w.check_monitor_features(&id, true, method);
                (id, f)
            }).collect();
            (count, features, start.elapsed().as_millis())
        };
        let clear = |w: &mut Worker| {
            w.vcp_cache.clear();
            w.monitor_reports.clear();
            w.monitor_reports_raw.clear();
            w.ddc.clear_cache();
        };
        let (acc_count, acc, acc_ms) = run(self, "accurate");
        wait(50);
        clear(self);
        let (fast_count, fast, fast_ms) = run(self, "fast");
        let mut fine = acc_count == fast_count;
        for (id, f) in &acc {
            match fast.iter().find(|(fid, _)| fid == id) {
                None => fine = false,
                // The original logs a feature difference, but it does not fail the test.
                Some((_, ff)) if ff != f => {
                    crate::dlog!("monitors", "DDC/CI test: the features of one display differ");
                }
                _ => {}
            }
        }
        crate::dlog!("monitors", "DDC/CI test: accurate {acc_ms} ms, fast {fast_ms} ms, fast is fine: {fine}");
        wait(50);
        clear(self);
        self.ddc_ready = false;
        fine
    }

    fn ensure_ddc(&mut self) {
        if !self.ddc_ready {
            let method = self.determine_ddcci_method();
            let hl = !self.setting_bool("disableHighLevel");
            self.ddc.refresh(&method, true, hl);
            self.ddc_ready = true;
        }
    }

    // ---------------------------------------------------------------- refresh

    fn refresh_monitors(&mut self, full: bool) -> Monitors {
        if self.monitors.is_none() || full {
            let found = self.get_all_monitors();
            self.monitors = Some(found);
        } else {
            let mut monitors = self.monitors.take().unwrap_or_default();

            // DDC/CI
            if self.setting_bool("getDDCBrightnessUpdates") {
                self.ensure_ddc();
                let keys: Vec<String> = monitors.keys().cloned().collect();
                for k in keys {
                    let Some(slot) = monitors.get_mut(&k) else { continue };
                    if slot.get("type").and_then(Value::as_str) == Some("ddcci") && truthy(slot.get("brightnessType")) {
                        // Take the value out and put it back at the same place (no clone, same key order).
                        let m = std::mem::take(slot);
                        let updated = self.get_brightness_ddc(m);
                        if let Some(slot) = monitors.get_mut(&k) {
                            *slot = updated;
                        }
                    }
                }
            }

            // WMI
            self.apply_wmi_brightness(&mut monitors);

            // Apple Studio displays. A partial refresh reads only the displays that the last full
            // refresh found, so a PC without one does no device scan here.
            if !self.studio.is_empty() {
                self.get_studio_displays(&mut monitors);
            }

            // HDR
            if !self.setting_bool("disableHDR") {
                get_hdr_displays(&mut monitors);
            }

            self.hide_internal(&mut monitors);
            self.monitors = Some(monitors);
        }
        self.monitors.clone().unwrap_or_default()
    }

    fn apply_wmi_brightness(&mut self, monitors: &mut Monitors) {
        let hide_closed_lid = self.setting_bool("hideClosedLid");
        let win32_keys: Vec<String> = self.monitors_win32.keys().cloned().collect();
        let Some(info) = self.get_brightness_wmi() else { return };
        let key = info["hwid"][2].as_str().unwrap_or("").to_string();
        update_display(monitors, &key, info);
        if hide_closed_lid && !win32_keys.contains(&key) {
            update_display(monitors, &key, json!({ "type": "none" }));
        }
    }

    fn hide_internal(&self, monitors: &mut Monitors) {
        if !self.setting_bool("hideClosedLid") {
            return;
        }
        let wmi_key = monitors
            .values()
            .find(|m| m.get("type").and_then(Value::as_str) == Some("wmi"))
            .and_then(|m| m["hwid"][2].as_str().map(|s| s.to_string()));
        if let Some(k) = wmi_key {
            if !self.monitors_win32.contains_key(&k) {
                update_display(monitors, &k, json!({ "type": "none" }));
            }
        }
    }

    /// `getAllMonitors()`
    fn get_all_monitors(&mut self) -> Monitors {
        let mut found = Monitors::new();

        // List via WMI
        let wmi_list = self.wmi().map(|w| w.get_monitors()).unwrap_or_default();
        for m in wmi_list {
            if m.hwid.len() < 3 {
                continue;
            }
            let mut info = json!({
                "id": format!("\\\\?\\{}#{}#{}", m.hwid[0], m.hwid[1], m.hwid[2]),
                "key": m.hwid[2],
                "hwid": m.hwid,
                "serial": m.serial,
            });
            if let Some(n) = m.name {
                info["name"] = json!(n);
            }
            update_display(&mut found, &m.hwid[2], info);
        }

        // List via Win32 (more details)
        if !self.win32_failed {
            self.monitors_win32 = get_monitors_win32();
            for (k, v) in self.monitors_win32.clone() {
                update_display(&mut found, &k, v);
            }
        }

        // List Apple Studio displays
        self.get_studio_displays(&mut found);

        // DDC/CI brightness + features
        let method = self.determine_ddcci_method();
        let features_list = self.get_features_ddc(&method);
        for (hwid2, monitor) in features_list {
            let id = monitor["id"].as_str().unwrap_or("").to_string();
            let brightness_type = self.determine_brightness_vcp_code(&id);            let ddcci_supported = truthy(monitor.get("ddcciSupported"));
            let hl = monitor["highLevelSupported"].clone();
            let hl_brightness = truthy(hl.get("brightness"));
            let mut features = monitor["features"].as_object().cloned().unwrap_or_default();

            let mut info = json!({
                "id": id,
                "key": hwid2,
                "hwid": monitor["hwid"],
                "path": monitor["path"],
                "ddcciSupported": ddcci_supported,
                "highLevelSupported": hl,
                "features": features,
                "vcpCodes": monitor["vcpCodes"],
                "type": if (ddcci_supported || hl_brightness) && brightness_type.is_some() { "ddcci" } else { "none" },
                "min": 0,
                "max": 100,
                "brightnessType": brightness_type.map(|c| json!(c)).unwrap_or(json!(false)),
                // features[brightnessType] uses a numeric key in the original, so this is always [50, 100].
                "brightnessValues": [50, 100],
            });

            let bt = brightness_type.unwrap_or(0);
            let brightness = if !self.setting_bool("disableHighLevel") && hl_brightness && !(bt > 0x10) {
                self.ddc.get_high_level_brightness(&id).unwrap_or(Value::Bool(false))
            } else {
                self.check_vcp(&id, bt, false)
            };
            if truthy(Some(&brightness)) {
                info["brightnessValues"] = brightness.clone();
                features.insert(vcp_str(bt), brightness);
                info["features"] = Value::Object(features);
            }
            info["brightnessRaw"] = info["brightnessValues"][0].clone();
            info["brightnessMax"] = info["brightnessValues"][1].clone();
            self.apply_remap(&mut info);
            // normalizeBrightness() is disabled in Monitors.js: it returns the raw value.
            info["brightness"] = info["brightnessRaw"].clone();
            update_display(&mut found, &hwid2, info);
        }

        // WMI brightness
        self.apply_wmi_brightness(&mut found);

        // HDR
        if !self.setting_bool("disableHDR") {
            get_hdr_displays(&mut found);
        }

        self.hide_internal(&mut found);

        // Finally, fix names/num
        for (idx, m) in found.values_mut().enumerate() {
            if !truthy(m.get("name")) {
                m["name"] = json!(format!("{} {}", self.generic_display_single, idx + 1));
            }
            m["num"] = json!(idx);
        }
        found
    }

    /// `getStudioDisplay()`: add each Apple Studio Display with its brightness.
    fn get_studio_displays(&mut self, monitors: &mut Monitors) {
        if self.setting_bool("disableAppleStudio") {
            self.studio.clear();
            return;
        }
        self.studio.clear();
        for (count, d) in studio::list().into_iter().enumerate() {
            let hwid = [r"\\?\DISPLAY".to_string(), "APPAE3A".to_string(), format!("APLSTD-{}-NUM{}", d.serial, count)];
            let mut info = json!({
                "name": "Apple Studio Display",
                "type": "studio-display",
                "key": hwid[2],
                // The original adds the prefix again, so the id starts with two of them.
                "id": format!(r"\\?\{}#{}#{}", hwid[0], hwid[1], hwid[2]),
                "hwid": hwid,
                "serial": d.serial,
            });
            if let Some(b) = studio::get_brightness(&d) {
                info["brightness"] = json!(b);
            }
            update_display(monitors, &hwid[2], info);
            self.studio.insert(hwid[2].clone(), d);
        }
    }

    /// `getFeaturesDDC()`
    fn get_features_ddc(&mut self, method: &str) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let hl = !self.setting_bool("disableHighLevel");
        self.ddc.refresh(method, true, hl);
        for m in self.ddc.monitors() {
            crate::dlog!("monitors", "DDC/CI: {} handle ok: {}, supported: {}", m.full_name, m.handle_is_valid, m.ddcci_supported);
        }
        // Sometimes the handles returned are NULL, so we should try again.
        if self.ddc.monitors().iter().any(|m| !m.handle_is_valid) {
            wait(200);
            self.ddc.refresh(method, true, hl);
        }
        self.ddc_ready = true;

        let list: Vec<(String, String, bool, bool, bool, Option<String>)> = self
            .ddc
            .monitors()
            .iter()
            .map(|m| (m.device_key.clone(), m.full_name.clone(), m.ddcci_supported, m.hl_brightness_supported, m.hl_contrast_supported, m.capabilities_raw.clone()))
            .collect();

        for (id, full_name, ddcci_supported, hl_b, hl_c, caps) in list {
            let hwid: Vec<String> = id.split('#').map(|s| s.to_string()).collect();
            if hwid.len() < 3 {
                continue;
            }
            if let Some(c) = caps {
                if !self.monitor_reports.contains_key(&id) {
                    if let Some(r) = parse_capabilities_string(&c) {
                        self.monitor_reports.insert(id.clone(), r);
                    }
                    self.monitor_reports_raw.insert(id.clone(), c);
                }
            }
            let mut features = Map::new();
            if ddcci_supported {
                wait(10);
                features = self.check_monitor_features(&id, false, method);
            }
            out.push((
                hwid[2].clone(),
                json!({
                    "id": format!("{}#{}#{}", hwid[0], hwid[1], hwid[2]),
                    "hwid": hwid,
                    "features": features,
                    "ddcciSupported": ddcci_supported,
                    "highLevelSupported": { "brightness": hl_b, "contrast": hl_c },
                    "path": full_name,
                    "vcpCodes": self.monitor_reports.get(&id).cloned().unwrap_or_default(),
                }),
            ));
        }
        out
    }

    /// `checkMonitorFeatures()`
    fn check_monitor_features(&mut self, monitor: &str, skip_cache: bool, method: &str) -> Map<String, Value> {
        let mut features = Map::new();
        let hwid: Vec<&str> = monitor.split('#').collect();
        let hwid1 = hwid.get(1).copied().unwrap_or("").to_string();

        if method == "accurate" && !self.monitor_reports.contains_key(monitor) {
            if let Some(raw) = self.ddc.get_capabilities_raw(monitor) {
                self.monitor_reports_raw.insert(monitor.to_string(), raw.clone());
                if let Some(r) = parse_capabilities_string(&raw) {
                    if !r.is_empty() {
                        self.monitor_reports.insert(monitor.to_string(), r);
                    }
                }
            }
        }

        // Custom DDC/CI features
        if let Some(sf) = self.settings.get("monitorFeatures").and_then(|m| m.get(&hwid1)).and_then(Value::as_object).cloned() {
            let custom_brightness = self.ddc_brightness_vcps.get(&hwid1).and_then(Value::as_u64);
            for (vcp, enabled) in sf {
                let code = parse_int_js(&vcp).unwrap_or(0);
                if custom_brightness.is_some() && custom_brightness == Some(code as u64) {
                    continue;
                }
                if truthy(Some(&enabled)) {
                    let v = self.check_vcp_if_enabled(monitor, code, skip_cache);
                    features.insert(vcp_str(code), v);
                }
            }
        }

        for code in [0x10u32, 0x13, 0x12, 0xD6, 0x60, 0x62] {
            let v = self.check_vcp_if_enabled(monitor, code, skip_cache);
            features.insert(vcp_str(code), v);
        }
        features
    }

    /// `determineBrightnessVCPCode()`
    fn determine_brightness_vcp_code(&mut self, monitor: &str) -> Option<u32> {
        let hwid1 = monitor.split('#').nth(1).unwrap_or("").to_string();
        if let Some(c) = self.ddc_brightness_vcps.get(&hwid1).and_then(Value::as_u64) {
            return Some(c as u32);
        }
        [0x10u32, 0x13, 0x6B, 0x12].into_iter().find(|&code| self.check_if_vcp_supported(monitor, code))
    }

    fn report_state(&self, monitor: &str, vcp: &str) -> (bool, bool) {
        let report = self.monitor_reports.get(monitor);
        let is_in_report = report.map(|r| truthy(r.get(vcp))).unwrap_or(false);
        let has_report = report.map(|r| !r.is_empty()).unwrap_or(false);
        (has_report, is_in_report)
    }

    /// `checkVCPIfEnabled()`
    fn check_vcp_if_enabled(&mut self, monitor: &str, code: u32, skip_cache: bool) -> Value {
        if code == 0 {
            return Value::Bool(false);
        }
        let vs = vcp_str(code);
        let hwid1 = monitor.split('#').nth(1).unwrap_or("");
        let user_enabled = truthy(self.settings.get("monitorFeatures").and_then(|m| m.get(hwid1)).and_then(|m| m.get(&vs)));
        let (has_report, in_report) = self.report_state(monitor, &vs);
        if has_report && !in_report {
            return Value::Bool(false);
        }
        if !skip_cache || !user_enabled {
            if let Some(v) = self.vcp_cache.get(monitor).and_then(|c| c.get(&format!("vcp_{}", vs))) {
                if truthy(Some(v)) {
                    return v.clone();
                }
            }
        }
        self.check_vcp(monitor, code, false)
    }

    /// `checkIfVCPSupported()`
    fn check_if_vcp_supported(&mut self, monitor: &str, code: u32) -> bool {
        let vs = vcp_str(code);
        let (has_report, in_report) = self.report_state(monitor, &vs);
        if has_report && !in_report {
            return false;
        }
        if self.vcp_cache.get(monitor).and_then(|c| c.get(&format!("vcp_{}", vs))).map(|v| truthy(Some(v))).unwrap_or(false) {
            return true;
        }
        truthy(Some(&self.check_vcp_if_enabled(monitor, code, false)))
    }

    /// `checkVCP()`
    fn check_vcp(&mut self, monitor: &str, code: u32, skip_cache_write: bool) -> Value {
        if code == 0 {
            return Value::Bool(false);
        }
        let vs = vcp_str(code);
        match self.ddc.get_vcp(monitor, code as u8) {
            Ok(r) => {
                if code == 96 {
                    return self.ddc.get_monitor_inputs(monitor, r[0]).unwrap_or(Value::Bool(false));
                }
                let result = json!(r);
                if !skip_cache_write {
                    self.vcp_cache.entry(monitor.to_string()).or_default().insert(format!("vcp_{}", vs), result.clone());
                }
                let ms = self.setting("checkVCPWaitMS").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(20);
                // The next DDC/CI command waits for this gap; the reply does not.
                self.ddc.rest(ms);
                result
            }
            Err(_) => self
                .vcp_cache
                .get(monitor)
                .and_then(|c| c.get(&format!("vcp_{}", vs)))
                .cloned()
                .filter(|v| truthy(Some(v)))
                .unwrap_or(Value::Bool(false)),
        }
    }

    /// `setVCP()`
    fn set_vcp(&mut self, monitor: &str, code: u32, value: f64) {
        self.ensure_ddc();
        let vs = vcp_str(code);
        if self.ddc.set_vcp(monitor, code as u8, value as u32).is_err() {
            return;
        }
        if let Some(c) = self.vcp_cache.get_mut(monitor).and_then(|c| c.get_mut(&format!("vcp_{}", vs))) {
            if let Some(arr) = c.as_array_mut() {
                if !arr.is_empty() {
                    arr[0] = json!(value);
                }
            }
        }
        let hwid2 = monitor.split('#').nth(2).unwrap_or("").to_string();
        if let Some(m) = self.monitors.as_mut().and_then(|m| m.get_mut(&hwid2)) {
            if let Some(arr) = m.get_mut("features").and_then(|f| f.get_mut(&vs)).and_then(Value::as_array_mut) {
                if !arr.is_empty() {
                    arr[0] = json!(value as i64);
                }
            }
        }
    }

    /// `setBrightness()`
    fn set_brightness(&mut self, brightness: f64, id: Option<&str>) {
        match id {
            Some(id) => {
                // Apple Studio displays: the brightness goes over USB HID, not DDC/CI.
                let studio_key = self.monitors.as_ref().and_then(|ms| {
                    ms.iter()
                        .find(|(_, m)| m["type"] == "studio-display" && m["id"].as_str().is_some_and(|i| i.contains(id)))
                        .map(|(k, _)| k.clone())
                });
                if let Some(key) = studio_key {
                    if let Some(d) = self.studio.get(&key) {
                        studio::set_brightness(d, brightness.clamp(0.0, 100.0));
                    }
                    if let Some(mm) = self.monitors.as_mut().and_then(|ms| ms.get_mut(&key)) {
                        mm["brightness"] = json!(brightness);
                        mm["brightnessRaw"] = json!(brightness as i64);
                    }
                    return;
                }
                self.ensure_ddc();
                let disable_hl = self.setting_bool("disableHighLevel");
                let Some(key) = self.monitors.as_ref().and_then(|ms| {
                    ms.iter().find(|(_, m)| m.get("id").and_then(Value::as_str).map(|i| i.contains(id)).unwrap_or(false)).map(|(k, _)| k.clone())
                }) else {
                    return;
                };
                // Read only the 3 fields that are necessary. A clone of the monitor also copied
                // its features and its parsed capabilities on each slider step.
                let (path, has_custom_vcp, hl_brightness, bt) = {
                    let m = &self.monitors.as_ref().unwrap()[&key];
                    let hwid: Vec<&str> = m["hwid"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                    (
                        hwid.join("#"),
                        hwid.get(1).is_some_and(|h| self.ddc_brightness_vcps.contains_key(*h)),
                        truthy(m.get("highLevelSupported").and_then(|h| h.get("brightness"))),
                        m.get("brightnessType").and_then(Value::as_u64).unwrap_or(0x10) as u32,
                    )
                };
                if !disable_hl && hl_brightness && !has_custom_vcp {
                    self.ddc.set_high_level_brightness(&path, brightness as u32);
                } else {
                    self.set_vcp(&path, bt, brightness);
                }
                let raw = brightness as i64;
                if let Some(mm) = self.monitors.as_mut().and_then(|ms| ms.get_mut(&key)) {
                    let max = mm.get("brightnessMax").and_then(Value::as_f64).filter(|v| *v != 0.0).unwrap_or(100.0);
                    mm["brightness"] = json!(raw as f64 * (100.0 / max));
                    mm["brightnessRaw"] = json!(raw);
                    if let Some(arr) = mm.get_mut("brightnessValues").and_then(Value::as_array_mut) {
                        if !arr.is_empty() {
                            arr[0] = json!(raw);
                        }
                    }
                }
            }
            None => {
                let level = brightness.round().clamp(0.0, 100.0) as u8;
                if let Some(w) = self.wmi() {
                    w.set_brightness(level);
                }
                if let Some(mm) = self.monitors.as_mut().and_then(|ms| ms.values_mut().find(|m| m.get("type").and_then(Value::as_str) == Some("wmi"))) {
                    mm["brightness"] = json!(brightness);
                    mm["brightnessRaw"] = json!(brightness);
                }
            }
        }
    }

    /// `getBrightnessDDC()`
    fn get_brightness_ddc(&mut self, mut monitor: Value) -> Value {
        let path = crate::util::hwid_str(&monitor);
        let bt = monitor.get("brightnessType").and_then(Value::as_u64).unwrap_or(0) as u32;
        if bt == 0 {
            return monitor;
        }
        let mut values = self.check_vcp(&path, bt, false);
        if !truthy(Some(&values)) {
            if monitor.get("brightnessRaw").is_some() && monitor.get("brightnessMax").is_some() {
                values = json!([monitor["brightnessRaw"], monitor["brightnessMax"]]);
            } else {
                values = json!([50, 100]);
            }
        }
        let v0 = values[0].as_f64().unwrap_or(50.0);
        let v1 = values[1].as_f64().filter(|v| *v != 0.0).unwrap_or(100.0);
        monitor["brightness"] = json!(v0 * (100.0 / v1));
        monitor["brightnessMax"] = json!(v1);
        monitor["brightnessRaw"] = json!(v0);
        self.apply_remap(&mut monitor);

        // Custom DDC/CI features
        let hwid1 = monitor["hwid"][1].as_str().unwrap_or("").to_string();
        if let Some(sf) = self.settings.get("monitorFeatures").and_then(|m| m.get(&hwid1)).and_then(Value::as_object).cloned() {
            let id = monitor["id"].as_str().unwrap_or("").to_string();
            for (vcp, enabled) in sf {
                let code = parse_int_js(&vcp).unwrap_or(0);
                if code == bt || !truthy(Some(&enabled)) {
                    continue;
                }
                let v = self.check_vcp(&id, code, false);
                if let Some(f) = monitor.get_mut("features").and_then(Value::as_object_mut) {
                    f.insert(vcp_str(code), v);
                }
            }
        }
        monitor
    }

    /// `getBrightnessWMI()`
    fn get_brightness_wmi(&mut self) -> Option<Value> {
        let (hwid, b) = self.wmi()?.get_brightness()?;
        if hwid.len() < 3 {
            return None;
        }
        let mut info = json!({
            "id": format!("\\\\?\\{}#{}#{}", hwid[0], hwid[1], hwid[2]),
            "brightness": b,
            "hwid": hwid,
            "min": 0,
            "max": 100,
            "type": "wmi",
        });
        self.apply_remap(&mut info);
        info["brightnessRaw"] = json!(b);
        Some(info)
    }

    /// `applyRemap()`
    fn apply_remap(&self, monitor: &mut Value) {
        if let Some(remaps) = self.settings.get("remaps").and_then(Value::as_object) {
            let name = monitor.get("name").and_then(Value::as_str).map(String::from);
            let id = monitor.get("id").and_then(Value::as_str).map(String::from);
            for (remap_name, remap) in remaps {
                if Some(remap_name) == name.as_ref() || Some(remap_name) == id.as_ref() {
                    monitor["min"] = remap.get("min").cloned().unwrap_or(json!(0));
                    monitor["max"] = remap.get("max").cloned().unwrap_or(json!(100));
                    if Some(remap_name) == id.as_ref() {
                        return;
                    }
                }
            }
        }
        if monitor.get("min").is_none() {
            monitor["min"] = json!(0);
        }
        if monitor.get("max").is_none() {
            monitor["max"] = json!(100);
        }
    }
}

/// `getMonitorsWin32()`
fn get_monitors_win32() -> Monitors {
    let mut found = Monitors::new();
    for p in displayconfig::get_display_paths() {
        let mut hwid: Vec<String> = p.device_path.split('#').map(|s| s.to_string()).collect();
        if hwid.len() < 3 {
            continue;
        }
        hwid[2] = hwid[2].split('_').next().unwrap_or("").to_string();
        let mut info = json!({
            "id": format!("{}#{}#{}", hwid[0], hwid[1], hwid[2]),
            "key": hwid[2],
            "connector": displayconfig::output_technology_name(p.output_technology),
            "hwid": hwid,
            "sourceID": p.source_id,
            "scaling": displayconfig::scaling_name(p.scaling),
            "bounds": p.source_mode,
        });
        if !p.friendly_name.is_empty() {
            info["name"] = json!(p.friendly_name);
        }
        found.insert(hwid[2].clone(), info);
    }
    found
}

/// `getHDRDisplays()`
fn get_hdr_displays(monitors: &mut Monitors) {
    for d in displayconfig::get_hdr_displays() {
        let hwid: Vec<String> = d.path.split('#').map(|s| s.to_string()).collect();
        if hwid.len() < 3 {
            continue;
        }
        let mut info = json!({
            "key": hwid[2],
            "id": d.path,
            "hwid": hwid,
            "sdrNits": d.nits,
            "sdrLevel": ((d.nits - 80.0) / 4.0) as i64,
            "hdr": if d.hdr_active { "active" } else if d.hdr_supported { "supported" } else { "unsupported" },
        });
        if !d.name.is_empty() {
            info["name"] = json!(d.name);
        }
        update_display(monitors, &hwid[2], info);
    }
}
