//! Theme and accent colors. Port of getThemeRegistry() and getAccentColors() in electron.js.

use serde_json::{json, Map, Value};
use windows::core::{w, PCWSTR};
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD};

fn reg_dword(subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = 4u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut size)) };
    if r.is_ok() {
        Some(data)
    } else {
        None
    }
}

fn reg_binary(subkey: PCWSTR, value: PCWSTR) -> Option<Vec<u8>> {
    let mut size = 0u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_BINARY, None, None, Some(&mut size)) };
    if r.is_err() || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, subkey, value, RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) };
    if r.is_ok() {
        buf.truncate(size as usize);
        Some(buf)
    } else {
        None
    }
}

/// Windows personalization values, as sent to the windows in `theme-settings`.
pub fn get_theme_registry(settings: &Value) -> Value {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let mut t = Map::new();
    let mut put = |name: &str, v: Option<u32>| {
        t.insert(name.to_string(), v.map(|x| json!(x)).unwrap_or(Value::Null));
    };
    put("AppsUseLightTheme", reg_dword(key, w!("AppsUseLightTheme")));
    put("EnableTransparency", reg_dword(key, w!("EnableTransparency")));
    put("SystemUsesLightTheme", reg_dword(key, w!("SystemUsesLightTheme")));
    put("ColorPrevalence", reg_dword(key, w!("ColorPrevalence")));
    t.insert("UseAcrylic".into(), settings.get("useAcrylic").cloned().unwrap_or(json!(false)));

    let theme = settings.get("theme").and_then(Value::as_str).unwrap_or("default");
    if crate::util::truthy(t.get("ColorPrevalence")) && (theme == "dark" || theme == "light") {
        t.insert("ColorPrevalence".into(), json!(false));
    }
    Value::Object(t)
}

/// Taskbar values from StuckRects3, for an auto-hide taskbar.
pub struct TaskbarRegistry {
    pub position: Option<&'static str>,
    pub height: u32,
    pub auto_hide: bool,
}

pub fn get_taskbar_registry() -> TaskbarRegistry {
    let data = reg_binary(w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StuckRects3"), w!("Settings"));
    match data {
        Some(d) if d.len() > 20 => TaskbarRegistry {
            position: match d[12] {
                0 => Some("LEFT"),
                1 => Some("TOP"),
                2 => Some("RIGHT"),
                3 => Some("BOTTOM"),
                _ => None,
            },
            height: d[20] as u32,
            auto_hide: d[8] & 1 != 0,
        },
        _ => TaskbarRegistry { position: None, height: 0, auto_hide: false },
    }
}

// ------------------------------------------------------------------ colors

#[derive(Clone, Copy, Debug)]
struct Hsl {
    h: f64,
    s: f64,
    l: f64,
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> Hsl {
    // Same math as the `color-convert` package.
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let min = r.min(g).min(b);
    let max = r.max(g).max(b);
    let delta = max - min;
    let mut h = if max == min {
        0.0
    } else if r == max {
        (g - b) / delta
    } else if g == max {
        2.0 + (b - r) / delta
    } else {
        4.0 + (r - g) / delta
    };
    h = (h * 60.0).min(360.0);
    if h < 0.0 {
        h += 360.0;
    }
    let l = (min + max) / 2.0;
    let s = if max == min {
        0.0
    } else if l <= 0.5 {
        delta / (max + min)
    } else {
        delta / (2.0 - max - min)
    };
    Hsl { h, s: s * 100.0, l: l * 100.0 }
}

fn hsl_to_rgb(c: Hsl) -> (f64, f64, f64) {
    let h = c.h / 360.0;
    let s = c.s / 100.0;
    let l = c.l / 100.0;
    if s == 0.0 {
        let v = l * 255.0;
        return (v, v, v);
    }
    let t2 = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let t1 = 2.0 * l - t2;
    let mut out = [0.0; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let mut t3 = h + 1.0 / 3.0 * -(i as f64 - 1.0);
        if t3 < 0.0 {
            t3 += 1.0;
        }
        if t3 > 1.0 {
            t3 -= 1.0;
        }
        let val = if 6.0 * t3 < 1.0 {
            t1 + (t2 - t1) * 6.0 * t3
        } else if 2.0 * t3 < 1.0 {
            t2
        } else if 3.0 * t3 < 2.0 {
            t1 + (t2 - t1) * (2.0 / 3.0 - t3) * 6.0
        } else {
            t1
        };
        *o = val * 255.0;
    }
    (out[0], out[1], out[2])
}

fn hsl_hex(c: Hsl) -> String {
    let (r, g, b) = hsl_to_rgb(c);
    format!("#{:02X}{:02X}{:02X}", r.round() as u8, g.round() as u8, b.round() as u8)
}

fn hsl_rgb_string(c: Hsl) -> String {
    let (r, g, b) = hsl_to_rgb(c);
    format!("rgb({}, {}, {})", r.round() as u8, g.round() as u8, b.round() as u8)
}

fn match_lumi(c: Hsl, level: f64) -> Hsl {
    Hsl { l: level * 100.0, ..c }
}

fn desaturate(c: Hsl, ratio: f64) -> Hsl {
    Hsl { s: c.s - c.s * ratio, ..c }
}

fn color_json(c: windows::UI::Color) -> Value {
    let a = if c.A < 254 { format!("{:02x}", c.A) } else { String::new() };
    json!({
        "r": c.R, "g": c.G, "b": c.B, "a": c.A,
        "hex": format!("#{:02x}{:02x}{:02x}{}", c.R, c.G, c.B, a)
    })
}

/// `getAccentColors()`
pub fn get_accent_colors() -> Value {
    let ui = UISettings::new().ok();
    let get = |t: UIColorType| ui.as_ref().and_then(|u| u.GetColorValue(t).ok());

    let accent = get(UIColorType::Accent);
    let (r, g, b) = accent.map(|c| (c.R, c.G, c.B)).unwrap_or((0x00, 0x78, 0xd7));
    let base = rgb_to_hsl(r, g, b);
    let mut adjusted = base;
    if base.l > 60.0 {
        adjusted = match_lumi(base, 0.6);
    }
    if base.l < 40.0 {
        adjusted = match_lumi(base, 0.4);
    }

    let mut out = Map::new();
    out.insert("accent".into(), json!(hsl_hex(adjusted)));
    out.insert("lighter".into(), json!(hsl_hex(match_lumi(base, 0.85))));
    out.insert("light".into(), json!(hsl_hex(match_lumi(base, 0.52))));
    out.insert("medium".into(), json!(hsl_hex(match_lumi(base, 0.48))));
    out.insert("mediumDark".into(), json!(hsl_hex(desaturate(match_lumi(base, 0.33), 0.1))));
    out.insert("dark".into(), json!(hsl_hex(desaturate(match_lumi(base, 0.275), 0.1))));
    out.insert("transparent".into(), json!(hsl_rgb_string(desaturate(match_lumi(base, 0.275), 0.1))));

    // Merge in the new format (windows-accent-colors). It replaces "accent" with an object.
    let named = [
        ("accent", UIColorType::Accent),
        ("accentDark1", UIColorType::AccentDark1),
        ("accentDark2", UIColorType::AccentDark2),
        ("accentDark3", UIColorType::AccentDark3),
        ("accentLight1", UIColorType::AccentLight1),
        ("accentLight2", UIColorType::AccentLight2),
        ("accentLight3", UIColorType::AccentLight3),
        ("background", UIColorType::Background),
        ("foreground", UIColorType::Foreground),
    ];
    for (name, t) in named {
        if let Some(c) = get(t) {
            out.insert(name.into(), color_json(c));
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_accent_math() {
        // #0078D7: l = 42.2, so the adjusted accent keeps it.
        let base = rgb_to_hsl(0x00, 0x78, 0xd7);
        assert!((base.l - 42.16).abs() < 0.1);
        assert_eq!(hsl_hex(base), "#0078D7");
        assert_eq!(hsl_hex(match_lumi(base, 0.85)), "#B3DDFF");
    }
}
