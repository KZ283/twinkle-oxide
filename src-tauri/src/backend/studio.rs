//! Apple Studio Display brightness. Port of getStudioDisplay() and setStudioDisplayBrightness()
//! of Monitors.js and of the `studio-display-control` module (MIT, Justin Ridgewell).
//!
//! The display has a USB HID interface (number 7). Feature report 1 holds the brightness in
//! nits (400 to 60000) as a little-endian u16 at byte 1. The original used libusb; this port
//! uses the HID API of Windows, so no driver change and no extra crate is necessary.

use std::ffi::c_void;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid, HidD_GetPreparsedData,
    HidD_GetSerialNumberString, HidD_SetFeature, HidP_GetCaps, HIDD_ATTRIBUTES, HIDP_CAPS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

use crate::util::{from_wide, wide};

const BRIGHTNESS_MIN: f64 = 400.0;
const BRIGHTNESS_MAX: f64 = 60000.0;
const BRIGHTNESS_RANGE: f64 = BRIGHTNESS_MAX - BRIGHTNESS_MIN;
const SD_VENDOR_ID: u16 = 0x05ac;
const SD_PRODUCT_ID: u16 = 0x1114;
const SD_REPORT_ID: u8 = 0x01;
/// The report length of `studio-display-control` (report id + 6 bytes).
const REPORT_LEN: usize = 7;
/// A HID feature report is at most this long. A larger value from the device is refused.
const MAX_REPORT_LEN: usize = 64;
const MAX_DEVICES: u32 = 512;

/// One Studio Display: the device path of its brightness interface and its serial number.
#[derive(Clone, Debug)]
pub struct StudioDisplay {
    pub path: String,
    pub serial: String,
}

/// `percentToNits()`. The original writes the value with `writeUInt16LE`, which drops the
/// fraction.
pub fn percent_to_nits(percent: f64) -> u16 {
    (BRIGHTNESS_MIN + BRIGHTNESS_RANGE * (percent.clamp(0.0, 100.0) / 100.0)) as u16
}

/// `nitsToPercent()`
pub fn nits_to_percent(nits: u16) -> f64 {
    (nits as f64 - BRIGHTNESS_MIN) / BRIGHTNESS_RANGE * 100.0
}

/// True for the device path of interface 7 of a Studio Display.
fn is_brightness_interface(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.contains("vid_05ac&pid_1114") && p.contains("&mi_07")
}

struct Device(HANDLE);

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(path: &str) -> Option<Device> {
    let w = wide(path);
    unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()
        .map(Device)
    }
}

impl Device {
    fn is_studio_display(&self) -> bool {
        let mut attrs = HIDD_ATTRIBUTES { Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
        let ok: bool = unsafe { HidD_GetAttributes(self.0, &mut attrs) };
        ok && attrs.VendorID == SD_VENDOR_ID && attrs.ProductID == SD_PRODUCT_ID
    }

    fn serial(&self) -> String {
        let mut buf = [0u16; 128];
        let ok: bool = unsafe { HidD_GetSerialNumberString(self.0, buf.as_mut_ptr() as *mut c_void, (buf.len() * 2) as u32) };
        if ok {
            from_wide(&buf)
        } else {
            String::new()
        }
    }

    /// The feature report length from the device, or the length of the original module.
    fn report_len(&self) -> usize {
        unsafe {
            let mut data = PHIDP_PREPARSED_DATA::default();
            let ok: bool = HidD_GetPreparsedData(self.0, &mut data);
            if !ok {
                return REPORT_LEN;
            }
            let mut caps = HIDP_CAPS::default();
            let status = HidP_GetCaps(data, &mut caps);
            let _ = HidD_FreePreparsedData(data);
            let len = caps.FeatureReportByteLength as usize;
            if status.is_ok() && (REPORT_LEN..=MAX_REPORT_LEN).contains(&len) {
                len
            } else {
                REPORT_LEN
            }
        }
    }

    fn get_brightness(&self) -> Option<f64> {
        let mut buf = vec![0u8; self.report_len()];
        buf[0] = SD_REPORT_ID;
        let ok: bool = unsafe { HidD_GetFeature(self.0, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
        ok.then(|| nits_to_percent(u16::from_le_bytes([buf[1], buf[2]])))
    }

    fn set_brightness(&self, percent: f64) -> bool {
        let mut buf = vec![0u8; self.report_len()];
        buf[0] = SD_REPORT_ID;
        buf[1..3].copy_from_slice(&percent_to_nits(percent).to_le_bytes());
        unsafe { HidD_SetFeature(self.0, buf.as_ptr() as *const c_void, buf.len() as u32) }
    }
}

/// The device paths of all present HID interfaces that belong to a Studio Display.
fn interface_paths() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let guid: GUID = HidD_GetHidGuid();
        let Ok(set) = SetupDiGetClassDevsW(Some(&guid), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) else {
            return out;
        };
        for index in 0..MAX_DEVICES {
            let mut iface = SP_DEVICE_INTERFACE_DATA { cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(set, None, &guid, index, &mut iface).is_err() {
                break;
            }
            let mut needed = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &iface, None, 0, Some(&mut needed), None);
            if !(8..=4096).contains(&needed) {
                continue;
            }
            // u64 storage keeps the struct aligned.
            let mut storage = vec![0u64; (needed as usize).div_ceil(8)];
            let detail = storage.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &iface, Some(detail), needed, None, None).is_err() {
                continue;
            }
            let chars = (needed as usize - 4) / 2;
            let slice = std::slice::from_raw_parts((*detail).DevicePath.as_ptr(), chars);
            let path = from_wide(slice);
            if is_brightness_interface(&path) {
                out.push(path);
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// `sdctl.getDisplays()` with the serial numbers.
pub fn list() -> Vec<StudioDisplay> {
    interface_paths()
        .into_iter()
        .filter_map(|path| {
            let dev = open(&path)?;
            dev.is_studio_display().then(|| StudioDisplay { serial: dev.serial(), path: path.clone() })
        })
        .collect()
}

/// The brightness in percent, or None when the display does not answer.
pub fn get_brightness(d: &StudioDisplay) -> Option<f64> {
    open(&d.path)?.get_brightness()
}

/// Set the brightness in percent (0–100).
pub fn set_brightness(d: &StudioDisplay, percent: f64) -> bool {
    open(&d.path).is_some_and(|dev| dev.set_brightness(percent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nits_match_the_original_module() {
        assert_eq!(percent_to_nits(0.0), 400);
        assert_eq!(percent_to_nits(100.0), 60000);
        assert_eq!(percent_to_nits(50.0), 30200);
        assert_eq!(percent_to_nits(33.3), 20246); // 400 + 59600 * 0.333 = 20246.8, fraction dropped
        assert!((nits_to_percent(30200) - 50.0).abs() < 1e-9);
        assert_eq!(nits_to_percent(400), 0.0);
    }

    /// Hardware check: `cargo test --lib studio -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn scan_runs_on_this_pc() {
        let start = std::time::Instant::now();
        let found = list();
        println!("Studio Displays: {}, scan time: {:?}", found.len(), start.elapsed());
        for d in &found {
            println!("brightness: {:?}", get_brightness(d));
        }
    }

    #[test]
    fn only_interface_7_of_the_studio_display_matches() {
        assert!(is_brightness_interface(r"\\?\hid#vid_05ac&pid_1114&mi_07#8&1b2c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"));
        assert!(!is_brightness_interface(r"\\?\hid#vid_05ac&pid_1114&mi_02#8&1b2c&0&0000#{4d1e55b2}"));
        assert!(!is_brightness_interface(r"\\?\hid#vid_046d&pid_c52b&mi_07#7&2a&0&0000#{4d1e55b2}"));
    }
}
