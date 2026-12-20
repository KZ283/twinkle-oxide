//! QueryDisplayConfig access.
//! Replaces the native `win32-displayconfig` and `windows-hdr` modules of the original app.

use serde_json::{json, Value};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID};

use crate::util::from_wide;

/// One active display path.
pub struct DisplayPath {
    pub adapter_id: LUID,
    pub target_id: u32,
    pub source_id: u32,
    /// "\\?\DISPLAY#ACR0408#5&2e7612e0&0&UID4357#{e6f07b5f-...}"
    pub device_path: String,
    pub friendly_name: String,
    pub output_technology: i32,
    pub scaling: i32,
    pub source_mode: Option<Value>,
}

fn query_active_paths() -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    for _ in 0..3 {
        let (mut np, mut nm) = (0u32, 0u32);
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) } != ERROR_SUCCESS {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        let r = unsafe { QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) };
        if r == ERROR_SUCCESS {
            paths.truncate(np as usize);
            modes.truncate(nm as usize);
            return Some((paths, modes));
        }
        // ERROR_INSUFFICIENT_BUFFER: the topology changed. Try again.
    }
    None
}

fn header(kind: DISPLAYCONFIG_DEVICE_INFO_TYPE, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size as u32, adapterId: adapter, id }
}

/// All active display paths with their target names.
pub fn get_display_paths() -> Vec<DisplayPath> {
    let mut out = Vec::new();
    let Some((paths, modes)) = query_active_paths() else { return out };
    for p in paths {
        let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(),
                p.targetInfo.adapterId,
                p.targetInfo.id,
            ),
            ..Default::default()
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
            continue;
        }
        let device_path = from_wide(&name.monitorDevicePath);
        if device_path.is_empty() {
            continue;
        }
        let mode_idx = unsafe { p.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let source_mode = modes.get(mode_idx).and_then(|m| {
            if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                let sm = unsafe { m.Anonymous.sourceMode };
                Some(json!({
                    "width": sm.width,
                    "height": sm.height,
                    "pixelFormat": sm.pixelFormat.0 * 8,
                    "position": { "x": sm.position.x, "y": sm.position.y }
                }))
            } else {
                None
            }
        });
        out.push(DisplayPath {
            adapter_id: p.targetInfo.adapterId,
            target_id: p.targetInfo.id,
            source_id: p.sourceInfo.id,
            device_path,
            friendly_name: from_wide(&name.monitorFriendlyDeviceName),
            output_technology: name.outputTechnology.0,
            scaling: p.targetInfo.scaling.0,
            source_mode,
        });
    }
    out
}

/// Names used by the `win32-displayconfig` package.
pub fn output_technology_name(v: i32) -> &'static str {
    match v {
        -1 => "other",
        0 => "hd15",
        1 => "svideo",
        2 => "composite_video",
        3 => "component_video",
        4 => "dvi",
        5 => "hdmi",
        6 => "lvds",
        8 => "d_jpn",
        9 => "sdi",
        10 => "displayport_external",
        11 => "displayport_embedded",
        12 => "udi_external",
        13 => "udi_embedded",
        14 => "sdtvdongle",
        15 => "miracast",
        16 => "indirect_wired",
        17 => "indirect_virtual",
        x if x == 0x80000000u32 as i32 => "internal",
        _ => "unknown",
    }
}

pub fn scaling_name(v: i32) -> &'static str {
    match v {
        1 => "identity",
        2 => "centered",
        3 => "stretched",
        4 => "aspectRatioCenteredMax",
        5 => "custom",
        128 => "preferred",
        _ => "identity",
    }
}

/// HDR state of one display, like `windows-hdr` getDisplays().
pub struct HdrDisplay {
    pub path: String,
    pub name: String,
    pub nits: f64,
    pub hdr_supported: bool,
    pub hdr_active: bool,
}

/// (HDR supported, HDR on) from the DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO bits:
/// 0x1 advancedColorSupported, 0x2 advancedColorEnabled, 0x4 wideColorEnforced.
///
/// Windows 11 Auto Color Management turns on "advanced color" in SDR mode too, and then sets
/// wideColorEnforced. So "enabled" alone does not mean HDR: the display is in HDR mode only
/// when advanced color is on and wide color is not enforced.
fn hdr_state(bits: u32) -> (bool, bool) {
    let supported = bits & 0x1 != 0;
    let enabled = bits & 0x2 != 0 && bits & 0x4 == 0;
    (supported, enabled)
}

pub fn get_hdr_displays() -> Vec<HdrDisplay> {
    let mut out = Vec::new();
    for p in get_display_paths() {
        let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                std::mem::size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(),
                p.adapter_id,
                p.target_id,
            ),
            ..Default::default()
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut color.header) } != 0 {
            continue;
        }
        let bits = unsafe { color.Anonymous.value };
        let (supported, enabled) = hdr_state(bits);

        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
                p.adapter_id,
                p.target_id,
            ),
            ..Default::default()
        };
        let nits = if unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0 {
            white.SDRWhiteLevel as f64 * 80.0 / 1000.0
        } else {
            80.0
        };
        // Strip the interface GUID: "\\?\DISPLAY#ACR0408#7&...&UID4357"
        let path = p.device_path.split('#').take(3).collect::<Vec<_>>().join("#");
        out.push(HdrDisplay { path, name: p.friendly_name, nits, hdr_supported: supported, hdr_active: enabled });
    }
    out
}

/// Undocumented DISPLAYCONFIG_DEVICE_INFO_SET_SDR_WHITE_LEVEL (0xFFFFFFEE).
#[repr(C)]
struct SetSdrWhiteLevel {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    sdr_white_level: u32,
    final_value: u8,
}

/// `hdr.setSDRBrightness(id, nits)`. `id` is the monitor id ("\\?\DISPLAY#ACR0408#UID").
pub fn set_sdr_white_level(id: &str, nits: f64) -> bool {
    let id_lc = id.to_lowercase();
    for p in get_display_paths() {
        if !p.device_path.to_lowercase().starts_with(&id_lc) {
            continue;
        }
        let packet = SetSdrWhiteLevel {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_TYPE(0xFFFFFFEEu32 as i32),
                std::mem::size_of::<SetSdrWhiteLevel>(),
                p.adapter_id,
                p.target_id,
            ),
            sdr_white_level: (nits.clamp(80.0, 480.0) * 1000.0 / 80.0) as u32,
            final_value: 1,
        };
        return unsafe { DisplayConfigSetDeviceInfo(&packet.header) } == 0;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::hdr_state;

    #[test]
    fn hdr_state_ignores_auto_color_management() {
        // Values read from a real display: HDR on, and HDR off with Auto Color Management.
        assert_eq!(hdr_state(0x3), (true, true));
        assert_eq!(hdr_state(0x7), (true, false));
        assert_eq!(hdr_state(0x1), (true, false));
        assert_eq!(hdr_state(0x0), (false, false));
    }
}
