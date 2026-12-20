//! Small helpers ported from Utils.js and electron.js.

use serde_json::Value;

/// Convert a Rust string to a NUL-terminated UTF-16 buffer.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Convert a NUL-terminated UTF-16 buffer to a Rust string.
pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Write a file atomically: write a temporary file in the same folder, then rename it.
/// A crash or power loss during the write cannot leave a half-written settings file.
/// Each write has its own temporary file. Two threads that save at the same time cannot
/// rename a file that the other thread is still writing.
pub fn write_atomic(path: &std::path::Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{n}.tmp", std::process::id()));
    let result = std::fs::write(&tmp, contents).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// `vcpStr()`: format a VCP code as "0x10", "0xD6", ...
pub fn vcp_str(code: u32) -> String {
    format!("0x{:X}", code)
}

/// `minMax()` from electron.js.
pub fn min_max(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

#[derive(Clone, Copy, Debug)]
pub struct CalPoint {
    pub input: f64,
    pub output: f64,
}

/// `Utils.getCalibratedValue()`: map a value through calibration points.
/// `reverse = true` maps output -> input.
pub fn get_calibrated_value(value: f64, calibration: &[CalPoint], reverse: bool) -> f64 {
    let value = value.clamp(0.0, 100.0);
    let mut points: Vec<CalPoint> = calibration
        .iter()
        .map(|p| CalPoint { input: p.input.clamp(0.0, 100.0), output: p.output })
        .collect();
    let has_min = points.iter().any(|p| p.input == 0.0);
    let has_max = points.iter().any(|p| p.input == 100.0);
    if !has_min {
        points.insert(0, CalPoint { input: 0.0, output: 0.0 });
    }
    if !has_max {
        points.push(CalPoint { input: 100.0, output: 100.0 });
    }
    points.sort_by(|a, b| a.input.partial_cmp(&b.input).unwrap_or(std::cmp::Ordering::Equal));

    if reverse {
        for w in points.windows(2) {
            let (p1, p2) = (w[0], w[1]);
            let lo = p1.output.min(p2.output);
            let hi = p1.output.max(p2.output);
            if value >= lo && value <= hi {
                if p2.output == p1.output {
                    return (p1.input + p2.input) / 2.0;
                }
                let ratio = (value - p1.output) / (p2.output - p1.output);
                return p1.input + ratio * (p2.input - p1.input);
            }
        }
        value
    } else {
        if value == 0.0 && !points.is_empty() && points[0].input == 0.0 {
            return points[0].output;
        }
        for w in points.windows(2) {
            let (p1, p2) = (w[0], w[1]);
            if value >= p1.input && value <= p2.input {
                let ratio = (value - p1.input) / (p2.input - p1.input);
                return p1.output + ratio * (p2.output - p1.output);
            }
        }
        value
    }
}

/// `normalizeBrightness()` from electron.js.
/// `normalize = true` when receiving from the monitor backend, `false` when sending.
pub fn normalize_brightness(brightness: f64, normalize: bool, min: f64, max: f64, calibration: &[CalPoint]) -> f64 {
    let mut points = calibration.to_vec();
    if min > 0.0 {
        points.push(CalPoint { input: 0.0, output: min });
    }
    if max < 100.0 {
        points.push(CalPoint { input: 100.0, output: max });
    }
    get_calibrated_value(brightness, &points, normalize)
}

/// Read calibration points from a monitor's `calibration` JSON value.
pub fn calibration_from_value(v: Option<&Value>) -> Vec<CalPoint> {
    let mut out = Vec::new();
    if let Some(Value::Array(arr)) = v {
        for p in arr {
            if let (Some(i), Some(o)) = (p.get("input").and_then(Value::as_f64), p.get("output").and_then(Value::as_f64)) {
                out.push(CalPoint { input: i, output: o });
            }
        }
    }
    out
}

/// JavaScript-like truthiness for a JSON value.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `Utils.getVersionValue()`: "v1.2.3" -> 100020003
pub fn get_version_value(version: &str) -> i64 {
    let v = version.split('-').next().unwrap_or("").replace('v', "");
    let mut parts = v.split('.').map(|p| p.parse::<i64>().unwrap_or(0));
    let a = parts.next().unwrap_or(0);
    let b = parts.next().unwrap_or(0);
    let c = parts.next().unwrap_or(0);
    a * 10000 * 10000 + b * 10000 + c
}

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Parse JSON text from a file.
/// Notepad and PowerShell can save a file with a UTF-8 byte order mark. serde_json refuses it,
/// so the mark is removed first.
pub fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(text.trim_start_matches('\u{FEFF}')).ok()
}

/// Read and parse a JSON file. `None` when the file is missing or damaged.
pub fn read_json(path: &std::path::Path) -> Option<Value> {
    parse_json(&std::fs::read_to_string(path).ok()?)
}

/// The `hwid` parts of a display (the device path split at "#").
pub fn hwid_parts(m: &Value) -> Vec<String> {
    m["hwid"]
        .as_array()
        .map(|l| l.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// The device path of a display: its `hwid` parts joined with "#".
pub fn hwid_str(m: &serde_json::Value) -> String {
    m["hwid"]
        .as_array()
        .map(|l| l.iter().filter_map(serde_json::Value::as_str).collect::<Vec<_>>().join("#"))
        .unwrap_or_default()
}

/// Print one debug line with a tag: `dlog!("idle", "user idle for {s} s")`.
/// Release builds have no console, so the line is not printed there.
#[macro_export]
macro_rules! dlog {
    ($tag:literal, $($t:tt)*) => {
        if cfg!(debug_assertions) {
            eprintln!(concat!("[", $tag, "] {}"), format!($($t)*));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_identity() {
        assert_eq!(normalize_brightness(40.0, true, 0.0, 100.0, &[]), 40.0);
        assert_eq!(normalize_brightness(40.0, false, 0.0, 100.0, &[]), 40.0);
    }

    #[test]
    fn calibration_min_max() {
        // Sending 50% with a 20..80 remap gives 50 raw.
        assert_eq!(normalize_brightness(50.0, false, 20.0, 80.0, &[]), 50.0);
        assert_eq!(normalize_brightness(0.0, false, 20.0, 80.0, &[]), 20.0);
        assert_eq!(normalize_brightness(100.0, false, 20.0, 80.0, &[]), 80.0);
        // Receiving raw 20 gives 0%.
        assert_eq!(normalize_brightness(20.0, true, 20.0, 80.0, &[]), 0.0);
    }

    #[test]
    fn vcp_strings() {
        assert_eq!(vcp_str(0x10), "0x10");
        assert_eq!(vcp_str(0xD6), "0xD6");
    }

    #[test]
    fn atomic_writes_from_many_threads_leave_one_whole_file() {
        let dir = std::env::temp_dir().join(format!("tt-write-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let texts: Vec<String> = (0..8).map(|i| i.to_string().repeat(200_000)).collect();
        std::thread::scope(|s| {
            for t in &texts {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..5 {
                        let _ = write_atomic(path, t);
                    }
                });
            }
        });
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(texts.contains(&saved), "the file holds a mix of two writes");
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1, "temporary files stay: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_with_bom() {
        assert_eq!(parse_json("\u{FEFF}{\"a\":1}"), Some(serde_json::json!({ "a": 1 })));
        assert_eq!(parse_json("{\"a\":1}"), Some(serde_json::json!({ "a": 1 })));
        assert_eq!(parse_json("{damaged"), None);
    }

    #[test]
    fn hwid_parts_and_str() {
        let m = serde_json::json!({ "hwid": ["\\\\?\\DISPLAY", "ACR0408", "UID4357"] });
        assert_eq!(hwid_parts(&m), ["\\\\?\\DISPLAY", "ACR0408", "UID4357"]);
        assert_eq!(hwid_str(&m), "\\\\?\\DISPLAY#ACR0408#UID4357");
        assert!(hwid_parts(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn version_value() {
        assert_eq!(get_version_value("v1.17.2"), 100170002);
        assert!(get_version_value("v1.16.0") > get_version_value("v1.15.9"));
    }
}
