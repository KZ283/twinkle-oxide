//! WMI access for internal (laptop) displays.
//! Replaces the native `wmi-bridge` module and the WMIC fallback of the original app.

use serde::{Deserialize, Serialize};
use wmi::{COMLibrary, WMIConnection};

#[allow(non_snake_case, non_camel_case_types)]
#[derive(Deserialize, Debug)]
struct WmiMonitorID {
    InstanceName: Option<String>,
    UserFriendlyName: Option<Vec<u16>>,
    SerialNumberID: Option<Vec<u16>>,
}

#[allow(non_snake_case, non_camel_case_types)]
#[derive(Deserialize, Debug)]
struct WmiMonitorBrightness {
    InstanceName: Option<String>,
    CurrentBrightness: u8,
}

#[allow(non_snake_case, non_camel_case_types)]
#[derive(Deserialize, Debug)]
struct WmiMonitorBrightnessMethods {
    __Path: String,
}

#[allow(non_snake_case)]
#[derive(Serialize)]
struct SetBrightnessIn {
    Timeout: u32,
    Brightness: u8,
}

pub struct WmiMonitorInfo {
    pub hwid: Vec<String>,
    pub name: Option<String>,
    pub serial: Option<String>,
}

pub struct Wmi {
    con: Option<WMIConnection>,
    pub failed: bool,
}

/// `parseWMIString()`: decode a WMI uint16 character array.
fn parse_wmi_chars(v: &Option<Vec<u16>>) -> Option<String> {
    let v = v.as_ref()?;
    let s: String = v
        .iter()
        .map(|&c| if c == 0 { ' ' } else { char::from_u32(c as u32).unwrap_or(' ') })
        .collect();
    Some(s.trim().to_string())
}

/// `readInstanceName()`: "DISPLAY\ACR0408\5&2e7612e0&0&UID4357_0" -> ["DISPLAY", "ACR0408", "5&2e7612e0&0&UID4357"]
pub fn read_instance_name(ins: &str) -> Vec<String> {
    let mut hwid: Vec<String> = ins.replace("&amp;", "&").split('\\').map(|s| s.to_string()).collect();
    if hwid.len() > 2 {
        hwid[2] = hwid[2].split('_').next().unwrap_or("").to_string();
    }
    hwid
}

impl Wmi {
    /// Connect to the `ROOT\WMI` namespace. `failed` is true when the connection fails.
    pub fn connect() -> Self {
        let con = COMLibrary::new()
            .ok()
            .and_then(|com| WMIConnection::with_namespace_path("ROOT\\WMI", com).ok());
        let failed = con.is_none();
        Wmi { con, failed }
    }

    pub fn get_monitors(&self) -> Vec<WmiMonitorInfo> {
        let Some(con) = &self.con else { return vec![] };
        let list: Vec<WmiMonitorID> = con.raw_query("SELECT * FROM WmiMonitorID").unwrap_or_default();
        list.into_iter()
            .filter_map(|m| {
                let ins = m.InstanceName.clone()?;
                let name = parse_wmi_chars(&m.UserFriendlyName).filter(|n| !n.is_empty());
                Some(WmiMonitorInfo { hwid: read_instance_name(&ins), name, serial: parse_wmi_chars(&m.SerialNumberID) })
            })
            .collect()
    }

    /// Brightness of the first internal display: (hwid, brightness).
    pub fn get_brightness(&self) -> Option<(Vec<String>, u8)> {
        let con = self.con.as_ref()?;
        let list: Vec<WmiMonitorBrightness> = con.raw_query("SELECT * FROM WmiMonitorBrightness").ok()?;
        let m = list.into_iter().next()?;
        Some((read_instance_name(&m.InstanceName?), m.CurrentBrightness))
    }

    pub fn set_brightness(&self, level: u8) -> bool {
        let Some(con) = &self.con else { return false };
        let methods: Vec<WmiMonitorBrightnessMethods> = match con.raw_query("SELECT * FROM WmiMonitorBrightnessMethods") {
            Ok(m) => m,
            Err(_) => return false,
        };
        let mut ok = false;
        for m in methods {
            let r: Result<(), _> = con.exec_instance_method::<WmiMonitorBrightnessMethods, ()>(
                &m.__Path,
                "WmiSetBrightness",
                SetBrightnessIn { Timeout: 0, Brightness: level },
            );
            ok |= r.is_ok();
        }
        ok
    }
}
