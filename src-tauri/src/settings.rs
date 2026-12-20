//! Settings: defaults, read, debounced write. Port of the settings part of electron.js.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use crate::util::{get_version_value, new_uuid};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The settings file keeps the format of the original 1.17.2. Its upgrade code compares
/// `settingsVer` with the original's versions, so this is not the app version.
pub const SETTINGS_FORMAT_VERSION: &str = "1.17.2";
pub const APP_BUILD: &str = "rust";

/// Data folder of this app. The original app uses %APPDATA%\twinkle-tray.
pub fn config_dir() -> PathBuf {
    appdata().join("twinkle-oxide")
}

fn appdata() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// The data folder before the rename to Twinkle Oxide.
fn old_config_dir() -> PathBuf {
    appdata().join("twinkle-tray-rs")
}

/// Move the files of the old data folder (before the rename) into the new folder, once.
/// Only plain files move; a link is not followed. The old folder goes when it is empty.
fn migrate_old_config_dir(new_dir: &std::path::Path) {
    let old = old_config_dir();
    if new_dir.join("settings.json").exists() || !old.join("settings.json").exists() {
        return;
    }
    let Ok(entries) = fs::read_dir(&old) else { return };
    for e in entries.flatten() {
        let is_file = e.file_type().map(|t| t.is_file()).unwrap_or(false);
        if !is_file {
            continue;
        }
        let to = new_dir.join(e.file_name());
        if fs::rename(e.path(), &to).is_err() && fs::copy(e.path(), &to).is_ok() {
            let _ = fs::remove_file(e.path());
        }
    }
    let _ = fs::remove_dir(&old);
}

fn original_config_dir() -> PathBuf {
    appdata().join("twinkle-tray")
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn known_displays_path() -> PathBuf {
    config_dir().join("known-displays.json")
}

/// Windows 11 is build 22000 or later.
pub fn is_really_win11() -> bool {
    windows_build() >= 22000
}

pub fn windows_build() -> u32 {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows::core::w;
    let mut buf = [0u16; 32];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if r.is_ok() {
        crate::util::from_wide(&buf).parse().unwrap_or(0)
    } else {
        0
    }
}

/// `defaultSettings` from electron.js.
pub fn default_settings() -> Value {
    json!({
        "isDev": cfg!(debug_assertions),
        "settingsVer": format!("v{}", SETTINGS_FORMAT_VERSION),
        "settingsBuild": APP_BUILD,
        "userClosedIntro": false,
        "theme": "default",
        "icon": "icon",
        "updateInterval": 500,
        "openAtLogin": true,
        "brightnessAtStartup": true,
        "killWhenIdle": false,
        "remaps": {},
        "hotkeys": [],
        "hotkeyPercent": 10,
        "adjustmentTimes": [],
        "adjustmentTimeIndividualDisplays": false,
        "adjustmentTimeSpeed": "normal",
        "adjustmentTimeAnimate": false,
        "adjustmentTimeLongitude": 0,
        "adjustmentTimeLatitude": 0,
        "checkTimeAtStartup": true,
        "order": [],
        "monitorFeatures": {},
        "monitorFeaturesSettings": {},
        "hideDisplays": {},
        "hdrDisplays": {},
        "sdrAsMainSliderDisplays": {},
        "sdrAsMainSlider": false,
        "checkForUpdates": !cfg!(debug_assertions),
        "dismissedUpdate": "",
        "language": "system",
        "names": {},
        "analytics": false,
        "scrollShortcut": true,
        "scrollShortcutAmount": 2,
        "scrollFlyoutAmount": 2,
        "invertScroll": false,
        "useAcrylic": false,
        "useNativeAnimation": false,
        "sleepAction": "ps",
        "hotkeysBreakLinkedLevels": true,
        "enableSunValley": true,
        "isWin11": is_really_win11(),
        "windowsStyle": "system",
        "hideClosedLid": false,
        "getDDCBrightnessUpdates": false,
        "detectIdleTimeEnabled": false,
        "detectIdleTimeSeconds": 0,
        "detectIdleTimeMinutes": 5,
        "detectIdleCheckFullscreen": false,
        "detectIdleMedia": false,
        "idleRestoreSeconds": 0,
        "wakeRestoreSeconds": 0,
        "hardwareRestoreSeconds": 0,
        "restartOnWake": false,
        "checkVCPWaitMS": 20,
        "overrideTaskbarPosition": false,
        "overrideTaskbarGap": false,
        "disableAppleStudio": false,
        "disableHighLevel": false,
        "disableWMIC": false,
        "disableWMI": false,
        "disableWin32": false,
        "disableHDR": false,
        "autoDisabledWMI": false,
        "useWin32Event": true,
        "useElectronEvents": true,
        "useWmDisplayChangeEvent": true,
        "useScMonitorPowerEvent": true,
        "useGuidPresenceEvent": true,
        "useGuidBrightnessEvent": true,
        "recreateTray": false,
        "recreateFlyout": false,
        "defaultOverlayType": "safe",
        "disableMouseEvents": false,
        "disableThrottling": false,
        "userDDCBrightnessVCPs": {},
        "userSkipReapply": [],
        "preferredDDCCIMethod": "accurate",
        "lastDetectedDDCCIMethod": "none",
        "forceLowPowerGPU": false,
        "ddcPowerOffValue": 5,
        "disableAutoRefresh": false,
        "disableAutoApply": false,
        "disableOnLockScreen": false,
        "udpEnabled": false,
        "udpRemote": false,
        "udpPortStart": 14715,
        "udpPortActive": 14715,
        "udpKey": new_uuid(),
        "showConsole": false,
        "profiles": [],
        "uuid": new_uuid(),
        "branch": "master"
    })
}

pub struct Settings {
    /// Readers share one copy. A write copies it only while a reader still holds the old one.
    value: Mutex<Arc<Value>>,
    write_pending: Arc<AtomicBool>,
}

impl Settings {
    /// `readSettings()`
    pub fn load() -> Self {
        let dir = config_dir();
        let _ = fs::create_dir_all(&dir);
        migrate_old_config_dir(&dir);

        // First run: import the settings of the original app, if it is installed.
        if !settings_path().exists() {
            let orig = original_config_dir();
            for f in ["settings.json", "known-displays.json"] {
                let src = orig.join(f);
                if src.exists() {
                    let _ = fs::copy(&src, dir.join(f));
                }
            }
        }

        let mut settings = default_settings();
        match fs::read_to_string(settings_path()) {
            Ok(text) => {
                // Notepad and PowerShell can save the file with a UTF-8 byte order mark.
                // serde_json refuses it, and a refused file resets all settings. Ignore it.
                let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
                if let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(text) {
                    merge(&mut settings, saved);
                } else {
                    // The next save replaces a damaged file. Keep a copy for the user.
                    let _ = fs::copy(settings_path(), settings_path().with_extension("json.bak"));
                }
            }
            Err(_) => {
                let _ = fs::write(settings_path(), "{}");
            }
        }

        // Overrides
        settings["isDev"] = json!(cfg!(debug_assertions));
        settings["killWhenIdle"] = json!(false);
        // The original app sends analytics pings. This port never does.
        settings["analytics"] = json!(false);
        if settings["updateInterval"] == json!(999) {
            settings["updateInterval"] = json!(100);
        }

        // Upgrade path for older settings files is the same as the original v1.16+ code.
        let ver = settings["settingsVer"].as_str().unwrap_or("v1.17.2").to_string();
        if get_version_value(&ver) < get_version_value("v1.16.8") || ver == "v1.17.0-beta1" {
            if let Some(o) = settings.as_object_mut() {
                o.remove("hdrDisplays");
            }
        }
        if let Some(o) = settings.as_object_mut() {
            o.remove("rawSettings");
        }
        // A short UDP key (typed into the file, or imported) can be guessed: make a new one.
        if !crate::udp::is_strong_key(&settings["udpKey"]) {
            settings["udpKey"] = json!(new_uuid());
        }
        if let Some(profiles) = settings.get_mut("profiles").and_then(Value::as_array_mut) {
            for p in profiles {
                if p.get("uuid").is_none() {
                    p["uuid"] = json!(new_uuid());
                }
            }
        }

        Settings { value: Mutex::new(Arc::new(settings)), write_pending: Arc::new(AtomicBool::new(false)) }
    }

    /// A snapshot of the settings. This only counts a reference; it does not copy the JSON.
    pub fn get(&self) -> Arc<Value> {
        self.value.lock().clone()
    }

    pub fn get_key(&self, key: &str) -> Value {
        self.value.lock().get(key).cloned().unwrap_or(Value::Null)
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut Value) -> R) -> R {
        f(Arc::make_mut(&mut self.value.lock()))
    }

    /// `writeSettings()`: merge new values and save after 333 ms.
    pub fn write(self: &Arc<Self>, new_settings: Map<String, Value>) {
        {
            let mut guard = self.value.lock();
            let v = Arc::make_mut(&mut guard);
            merge(v, new_settings);
            v["settingsVer"] = json!(format!("v{}", SETTINGS_FORMAT_VERSION));
            v["settingsBuild"] = json!(APP_BUILD);
        }
        if !self.write_pending.swap(true, Ordering::SeqCst) {
            let me = self.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(333));
                me.write_pending.store(false, Ordering::SeqCst);
                me.save_now();
            });
        }
    }

    pub fn save_now(&self) {
        let text = serde_json::to_string_pretty(&**self.value.lock()).unwrap_or_else(|_| "{}".into());
        // The original app writes with tabs.
        let text = text.lines().map(|l| {
            let n = l.len() - l.trim_start_matches(' ').len();
            format!("{}{}", "\t".repeat(n / 2), &l[n..])
        }).collect::<Vec<_>>().join("\n");
        let _ = crate::util::write_atomic(&settings_path(), text);
    }

    /// `reset-settings`
    pub fn reset(self: &Arc<Self>) {
        *self.value.lock() = Arc::new(default_settings());
        let mut m = Map::new();
        m.insert("userClosedIntro".into(), json!(true));
        self.write(m);
    }
}

/// `Object.assign(target, source)`
pub fn merge(target: &mut Value, source: Map<String, Value>) {
    if let Some(t) = target.as_object_mut() {
        for (k, v) in source {
            t.insert(k, v);
        }
    }
}
