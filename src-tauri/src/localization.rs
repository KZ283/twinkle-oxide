//! Port of getLocalization(), getAllLanguages() and Translate.js.

use serde_json::{json, Value};

use crate::app::App;

/// The language files. The UI folder holds the same files for the web views.
const LANGS: &[&str] = &[
    "ar", "az", "bn", "ckb", "cs", "de", "el", "en", "es", "fa", "fi", "fr", "he", "hi", "hr", "hu", "id", "it",
    "ja", "ko", "lt", "nb", "nl", "pl", "pt-BR", "pt", "ro", "ru", "sk", "sv", "ta", "th", "tr", "uk", "vi",
    "zh-Hant", "zh_Hans",
];

/// True for "system" and for the ID of a language file.
pub fn is_language_setting(id: &str) -> bool {
    id == "system" || LANGS.contains(&id)
}

fn read_lang(app: &App, id: &str) -> Option<Value> {
    if !LANGS.contains(&id) {
        return None;
    }
    let asset = app.handle.asset_resolver().get(format!("localization/{id}.json"))?;
    let mut v: Value = serde_json::from_slice(&asset.bytes).ok()?;
    rename_product(&mut v);
    Some(v)
}

/// The translations name the original app. This port shows its own name.
fn rename_product(v: &mut Value) {
    match v {
        Value::String(s) if s.contains("Twinkle Tray") => *s = s.replace("Twinkle Tray", "Twinkle Oxide"),
        Value::Object(m) => m.values_mut().for_each(rename_product),
        Value::Array(a) => a.iter_mut().for_each(rename_product),
        _ => {}
    }
}

/// The user's language, as `app.getLocale()` gives it ("en-US").
fn system_locale() -> String {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut buf) };
    if n <= 1 {
        return "en".into();
    }
    crate::util::from_wide(&buf)
}

fn detect_language() -> String {
    let locale = system_locale();
    let prefix = locale.split('-').next().unwrap_or("en").to_string();
    match locale.as_str() {
        "zh-CN" | "zh-SG" => "zh_Hans".into(),
        "zh-TW" | "zh-HK" | "zh-MO" => "zh-Hant".into(),
        _ if prefix == "pt" => locale,
        _ => prefix,
    }
}

pub fn get_localization(app: &App) {
    let lang_setting = app.settings.get_key("language");
    let detected = match lang_setting.as_str() {
        Some("system") | None => detect_language(),
        Some(l) => l.to_string(),
    };
    let default = read_lang(app, "en").unwrap_or(json!({}));
    let desired = read_lang(app, &detected).unwrap_or(json!({}));
    let loc = {
        let mut l = app.localization.lock();
        l["detected"] = json!(detected);
        l["default"] = default;
        l["desired"] = desired;
        l.clone()
    };
    app.emit("localization-updated", loc);
    if app.thread_ready.load(std::sync::atomic::Ordering::SeqCst) {
        app.thread.send(crate::backend::Cmd::Localization { generic_display_single: t(app, "GENERIC_DISPLAY_SINGLE") });
    }
}

pub fn get_all_languages(app: &App) {
    let mut languages = Vec::new();
    for id in LANGS {
        if let Some(v) = read_lang(app, id) {
            if let Some(name) = v.get("LANGUAGE").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                languages.push(json!({ "id": id, "name": name }));
            }
        }
    }
    let loc = {
        let mut l = app.localization.lock();
        l["languages"] = json!(languages);
        l.clone()
    };
    app.emit("localization-updated", loc);
}

/// `T.t(key)`: desired language, then English, then "".
pub fn t(app: &App, key: &str) -> String {
    let l = app.localization.lock();
    for src in ["desired", "default"] {
        if let Some(s) = l[src].get(key).and_then(Value::as_str) {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}
