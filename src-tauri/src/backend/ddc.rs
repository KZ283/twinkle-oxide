//! DDC/CI access through dxva2.dll.
//! This replaces the native `@hensm/ddcci` module (ddcci.node) of the original app.

use std::cell::Cell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use windows::core::BOOL;
use windows::Win32::Devices::Display::{
    CapabilitiesRequestAndCapabilitiesReply, DestroyPhysicalMonitors, GetCapabilitiesStringLength,
    GetMonitorBrightness, GetMonitorContrast, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, SetMonitorBrightness,
    SetVCPFeature, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::{HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME;
use windows::core::PCWSTR;

use crate::util::{from_wide, wide};

const DISPLAY_DEVICE_ACTIVE: u32 = 0x1;

/// One physical monitor with an open DDC/CI handle.
pub struct PhysicalMonitor {
    /// "\\?\DISPLAY#ACR0408#5&2e7612e0&0&UID4357"
    pub device_key: String,
    /// "\\.\DISPLAY2\Monitor0"
    pub full_name: String,
    handle: PHYSICAL_MONITOR,
    pub ddcci_supported: bool,
    pub hl_brightness_supported: bool,
    pub hl_contrast_supported: bool,
    pub handle_is_valid: bool,
    pub capabilities_raw: Option<String>,
}

// The handles are only used from the monitor worker thread.
unsafe impl Send for PhysicalMonitor {}

impl PhysicalMonitor {
    fn h(&self) -> HANDLE {
        self.handle.hPhysicalMonitor
    }
}

#[derive(Default)]
pub struct Ddc {
    monitors: Vec<PhysicalMonitor>,
    /// Capabilities strings from earlier refreshes ("usePreviousResults").
    caps_cache: HashMap<String, String>,
    /// No DDC/CI command before this time (`checkVCPWaitMS` after a read). See `rest()`.
    quiet_until: Cell<Option<Instant>>,
}

impl Drop for Ddc {
    fn drop(&mut self) {
        self.destroy_handles();
    }
}

unsafe extern "system" fn enum_monitor_proc(hmon: HMONITOR, _hdc: HDC, _rect: *mut RECT, data: LPARAM) -> BOOL {
    let list = &mut *(data.0 as *mut Vec<HMONITOR>);
    list.push(hmon);
    BOOL(1)
}

fn enum_hmonitors() -> Vec<HMONITOR> {
    let mut list: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_monitor_proc), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// Device interface names of the active monitors on one display adapter output.
fn monitor_devices_for(adapter: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let adapter_w = wide(adapter);
    let mut i = 0u32;
    loop {
        let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let ok = unsafe { EnumDisplayDevicesW(PCWSTR(adapter_w.as_ptr()), i, &mut dd, EDD_GET_DEVICE_INTERFACE_NAME) };
        if !ok.as_bool() {
            break;
        }
        if dd.StateFlags.0 & DISPLAY_DEVICE_ACTIVE != 0 {
            let id = from_wide(&dd.DeviceID);
            let key = id.split('#').take(3).collect::<Vec<_>>().join("#");
            out.push((key, from_wide(&dd.DeviceName)));
        }
        i += 1;
    }
    out
}

impl Ddc {
    fn destroy_handles(&mut self) {
        let handles: Vec<PHYSICAL_MONITOR> = self.monitors.drain(..).map(|m| m.handle).collect();
        if !handles.is_empty() {
            unsafe {
                let _ = DestroyPhysicalMonitors(&handles);
            }
        }
    }

    /// `ddcci._clearDisplayCache()`
    pub fn clear_cache(&mut self) {
        self.caps_cache.clear();
    }

    /// Keep the bus quiet for `ms` after a read (`checkVCPWaitMS`). The original sleeps here.
    /// This port waits only when the next DDC/CI command comes (`pace()`), so the monitor
    /// gets the same gap, but a reply or a WMI/HDR step does not wait for it.
    pub fn rest(&self, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        if self.quiet_until.get().is_none_or(|t| t < until) {
            self.quiet_until.set(Some(until));
        }
    }

    /// Wait for the end of the quiet time of `rest()`. Call before each DDC/CI command.
    fn pace(&self) {
        if let Some(t) = self.quiet_until.take() {
            let left = t.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                std::thread::sleep(left);
            }
        }
    }

    /// `ddcci.refresh(method, usePreviousResults, checkHighLevel)`
    pub fn refresh(&mut self, method: &str, use_previous: bool, check_high_level: bool) {
        self.pace();
        self.destroy_handles();
        if !use_previous {
            self.caps_cache.clear();
        }
        for hmon in enum_hmonitors() {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            let ok = unsafe { GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) };
            if !ok.as_bool() {
                continue;
            }
            let adapter = from_wide(&info.szDevice);
            let devices = monitor_devices_for(&adapter);

            let mut count = 0u32;
            if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.is_err() || count == 0 {
                continue;
            }
            let mut phys = vec![PHYSICAL_MONITOR::default(); count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut phys) }.is_err() {
                continue;
            }
            for (idx, pm) in phys.into_iter().enumerate() {
                let (device_key, full_name) = match devices.get(idx) {
                    Some(d) => d.clone(),
                    None => (format!("{}#unknown#{}", adapter, idx), format!("{}\\Monitor{}", adapter, idx)),
                };
                let hpm = pm.hPhysicalMonitor; // copy out of the packed struct
                let handle_is_valid = physical_handle_ok(hpm);
                let mut mon = PhysicalMonitor {
                    device_key,
                    full_name,
                    handle: pm,
                    ddcci_supported: false,
                    hl_brightness_supported: false,
                    hl_contrast_supported: false,
                    handle_is_valid,
                    capabilities_raw: None,
                };
                if handle_is_valid {
                    self.probe(&mut mon, method, check_high_level);
                }
                self.monitors.push(mon);
            }
        }
    }

    /// Test DDC/CI support of one monitor.
    /// "accurate" reads the capabilities string. "fast" and the others read VCP 0x10.
    fn probe(&mut self, mon: &mut PhysicalMonitor, method: &str, check_high_level: bool) {
        if method == "accurate" {
            if let Some(c) = self.caps_cache.get(&mon.device_key) {
                mon.capabilities_raw = Some(c.clone());
            } else if let Some(c) = read_capabilities(mon.h()) {
                self.caps_cache.insert(mon.device_key.clone(), c.clone());
                mon.capabilities_raw = Some(c);
            }
        }
        mon.ddcci_supported = mon.capabilities_raw.is_some() || method == "no-validation" || get_vcp_raw(mon.h(), 0x10).is_some();
        if check_high_level {
            let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
            mon.hl_brightness_supported = unsafe { GetMonitorBrightness(mon.h(), &mut min, &mut cur, &mut max) } != 0;
            let (mut cmin, mut ccur, mut cmax) = (0u32, 0u32, 0u32);
            mon.hl_contrast_supported = unsafe { GetMonitorContrast(mon.h(), &mut cmin, &mut ccur, &mut cmax) } != 0;
        }
    }

    pub fn monitors(&self) -> &[PhysicalMonitor] {
        &self.monitors
    }

    fn find(&self, id: &str) -> Option<&PhysicalMonitor> {
        // Accept "\\?\DISPLAY#ACR0408#UID" or the full name "\\.\DISPLAY2\Monitor0".
        self.monitors.iter().find(|m| m.device_key == id || m.full_name == id || id.starts_with(&m.device_key))
    }

    /// `ddcci._getVCP(monitor, code)` -> [current, max]
    pub fn get_vcp(&self, id: &str, code: u8) -> Result<[u32; 2], String> {
        let m = self.find(id).ok_or_else(|| format!("Monitor not found: {}", id))?;
        self.pace();
        get_vcp_raw(m.h(), code).ok_or_else(|| "Failed to get VCP code value. The monitor does not support this VCP code or the I2C bus failed.".to_string())
    }

    /// `ddcci._setVCP(monitor, code, value)`
    pub fn set_vcp(&self, id: &str, code: u8, value: u32) -> Result<(), String> {
        let m = self.find(id).ok_or_else(|| format!("Monitor not found: {}", id))?;
        self.pace();
        if unsafe { SetVCPFeature(m.h(), code, value) } != 0 {
            Ok(())
        } else {
            Err("Failed to set VCP code value".into())
        }
    }

    /// `ddcci._getHighLevelBrightness(monitor)` -> [current, max, min]
    pub fn get_high_level_brightness(&self, id: &str) -> Option<Value> {
        let m = self.find(id)?;
        self.pace();
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        if unsafe { GetMonitorBrightness(m.h(), &mut min, &mut cur, &mut max) } != 0 {
            Some(json!([cur, max, min]))
        } else {
            None
        }
    }

    /// `ddcci._setHighLevelBrightness(monitor, value)`
    pub fn set_high_level_brightness(&self, id: &str, value: u32) -> bool {
        match self.find(id) {
            Some(m) => {
                self.pace();
                unsafe { SetMonitorBrightness(m.h(), value) != 0 }
            }
            None => false,
        }
    }

    /// `ddcci.getCapabilitiesRaw(monitor)`
    pub fn get_capabilities_raw(&mut self, id: &str) -> Option<String> {
        let (key, h) = {
            let m = self.find(id)?;
            if let Some(c) = &m.capabilities_raw {
                return Some(c.clone());
            }
            // The "fast" method does not read the string in `refresh()`. Without this cache
            // look-up, each full refresh read it again over I2C (about 2 s on the test PC).
            if let Some(c) = self.caps_cache.get(&m.device_key) {
                return Some(c.clone());
            }
            (m.device_key.clone(), m.h())
        };
        self.pace();
        let caps = read_capabilities(h)?;
        self.caps_cache.insert(key, caps.clone());
        Some(caps)
    }

    /// `ddcci.getMonitorInputs(monitor)` -> [current, [possible inputs]].
    /// `vcp60` is the VCP 0x60 value that the caller has just read, so the bus is not read twice.
    pub fn get_monitor_inputs(&mut self, id: &str, vcp60: u32) -> Option<Value> {
        let cur = vcp60 & 0xFF;
        let list = self
            .get_capabilities_raw(id)
            .and_then(|c| parse_capabilities_string(&c))
            .and_then(|m| m.get("0x60").cloned())
            .unwrap_or_else(|| json!([]));
        Some(json!([cur, list]))
    }
}

/// Physical monitor handles are small numbers that dxva2 counts from 0 in each process, so 0
/// is a valid handle. Only INVALID_HANDLE_VALUE (-1) is invalid. `HANDLE::is_invalid()` also
/// rejects 0: with it, the first monitor of the process lost DDC/CI.
fn physical_handle_ok(h: HANDLE) -> bool {
    h.0 as isize != -1
}

fn get_vcp_raw(h: HANDLE, code: u8) -> Option<[u32; 2]> {
    let (mut cur, mut max) = (0u32, 0u32);
    let ok = unsafe { GetVCPFeatureAndVCPFeatureReply(h, code, None, &mut cur, Some(&mut max)) };
    if ok != 0 {
        Some([cur, max])
    } else {
        None
    }
}

fn read_capabilities(h: HANDLE) -> Option<String> {
    let mut len = 0u32;
    // MCCS strings are a few hundred bytes. A larger length is a driver or monitor fault.
    if unsafe { GetCapabilitiesStringLength(h, &mut len) } == 0 || len == 0 || len > 64 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if unsafe { CapabilitiesRequestAndCapabilitiesReply(h, &mut buf) } == 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).to_string())
}

/// `parseCapabilitiesString()` from @hensm/ddcci index.js.
/// Returns { "0x10": [], "0x60": [17, 18, 15], ... }
///
/// The same steps as the JavaScript, but on bytes and without a new string for each code.
/// MCCS capability strings are ASCII. A non-ASCII byte counts as one character, as Latin-1.
pub fn parse_capabilities_string(report: &str) -> Option<Map<String, Value>> {
    let start = report.find("vcp(")?;
    if start == 0 {
        return None;
    }
    let bytes = report.as_bytes();
    // Copy the VCP list up to its closing bracket. Drop NUL and space, as replaceAll() does.
    let mut layers = 1;
    let mut output: Vec<u8> = Vec::with_capacity(bytes.len() - start);
    let mut position = start + 4;
    while layers > 0 && position + 1 < bytes.len() {
        let ch = bytes[position];
        if ch == b'(' {
            layers += 1;
        } else if ch == b')' {
            layers -= 1;
            if layers <= 0 {
                break;
            }
        }
        if ch != 0 && ch != b' ' {
            output.push(ch);
        }
        position += 1;
    }
    // trim(): only tabs and line ends can be left at the ends.
    let output = output.trim_ascii();
    let at = |i: usize| output.get(i).copied().unwrap_or(0);
    let hex = |b: u8| (b as char).to_digit(16);

    let mut code_list = Map::new();
    let mut pos = 0usize;
    while pos < output.len() {
        let cur = output[pos];
        pos += 1;
        if cur != b'(' {
            let next = at(pos);
            let mut values: Vec<Value> = Vec::new();
            pos += 1;
            if at(pos) == b'(' {
                pos += 1;
                let mut depth = 0;
                while at(pos) != b')' && depth == 0 && pos < output.len() {
                    if at(pos) == b'(' {
                        pos += 1;
                        depth += 1;
                        while depth > 0 && pos < output.len() {
                            if at(pos) == b'(' {
                                depth += 1;
                            } else if at(pos) == b')' {
                                depth -= 1;
                            }
                            pos += 1;
                        }
                    } else {
                        // parseInt(`${a}${b}`, 16): two digits, or one digit when only the first is hex.
                        // The JS key for a missing char is "undefined", which parseInt also reads as NaN.
                        match (hex(at(pos)), hex(at(pos + 1))) {
                            (Some(h), Some(l)) if pos + 1 < output.len() => values.push(Value::from(h * 16 + l)),
                            (Some(h), _) => values.push(Value::from(h)),
                            _ => {}
                        }
                        pos += 2;
                    }
                }
                pos += 1;
            }
            let mut key = String::with_capacity(4);
            key.push_str("0x");
            key.push((cur as char).to_ascii_uppercase());
            if next != 0 {
                key.push((next as char).to_ascii_uppercase());
            } else {
                // `${cur}${undefined}` in the original.
                key.push_str("UNDEFINED");
            }
            code_list.insert(key, Value::Array(values));
        }
    }
    Some(code_list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_zero_is_a_valid_physical_monitor() {
        assert!(physical_handle_ok(HANDLE(std::ptr::null_mut())));
        assert!(physical_handle_ok(HANDLE(3 as *mut _)));
        assert!(!physical_handle_ok(HANDLE(-1isize as *mut _)));
    }

    #[test]
    fn pace_waits_only_for_the_rest_of_the_gap() {
        let d = Ddc::default();
        d.rest(40);
        let t = Instant::now();
        d.pace();
        assert!(t.elapsed() >= Duration::from_millis(30), "the next command waits for the gap");
        let t = Instant::now();
        d.pace();
        assert!(t.elapsed() < Duration::from_millis(10), "no second wait");
        d.rest(1);
        std::thread::sleep(Duration::from_millis(5));
        let t = Instant::now();
        d.pace();
        assert!(t.elapsed() < Duration::from_millis(10), "a gap that is over costs nothing");
    }

    #[test]
    fn parses_capabilities() {
        let caps = "(prot(monitor)type(LCD)model(XV272U)cmds(01 02 03 07 0C E3 F3)vcp(02 04 10 12 14(05 06 08 0B) 60(11 12 0F) 62 D6(01 04 05))mccs_ver(2.2))";
        let m = parse_capabilities_string(caps).unwrap();
        assert_eq!(m["0x10"], json!([]));
        assert_eq!(m["0x14"], json!([5, 6, 8, 11]));
        assert_eq!(m["0x60"], json!([17, 18, 15]));
        assert_eq!(m["0xD6"], json!([1, 4, 5]));
    }

    /// The fixture holds the output of the original parser (@hensm/ddcci) for the same input.
    #[test]
    fn capabilities_match_the_original_parser() {
        let expected: Value = serde_json::from_str(include_str!("../../../bench/capabilities.expected.json")).unwrap();
        let sample = parse_capabilities_string(include_str!("../../../bench/capabilities.txt")).unwrap();
        assert_eq!(Value::Object(sample), expected["sample"]);
        let odd = parse_capabilities_string("(vcp(10 14(05 0A 1) 60(0F 1)3)").unwrap();
        assert_eq!(Value::Object(odd), expected["odd"]);
    }
}
