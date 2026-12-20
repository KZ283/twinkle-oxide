//! Port of checkForUpdates() of electron.js, as a check only.
//!
//! The original downloads the installer and runs it. This port only tells the user that a new
//! version exists and opens its GitHub release page in the browser: it never downloads or runs
//! a file. Safety rules:
//! - One fixed host (`api.github.com`) over HTTPS with TLS 1.2 or newer. WinHTTP refuses a
//!   redirect from HTTPS to HTTP.
//! - The answer is at most 1 MB and is parsed as JSON. Only the tag, the release page URL and
//!   the release notes (as plain text, at most 10 000 characters) are kept.
//! - The page URL must be on `https://github.com/<REPO>/releases/`, and the web views cannot
//!   send a URL: they ask Rust to open the URL that Rust checked.
//! - At most one check each day unless the user asks, and none when `checkForUpdates` is off.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use parking_lot::Mutex;
use serde_json::{json, Value};
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

use crate::app::App;
use crate::settings::APP_VERSION;
use crate::util::{get_version_value, truthy};

/// The GitHub repository whose releases the app checks. GitHub forwards a renamed repository.
pub const REPO: &str = "KZ283/twinkle-oxide";
const MAX_RESPONSE: usize = 1024 * 1024;
const MAX_NOTES: usize = 10_000;
const TIMEOUT_MS: i32 = 10_000;

#[derive(Clone, Default)]
struct Latest {
    version: String,
    url: String,
    notes: String,
}

/// The newest release found, and the day of the last automatic check (`lastCheck`).
static LATEST: Mutex<Option<Latest>> = Mutex::new(None);
static LAST_CHECK_DAY: Mutex<Option<u16>> = Mutex::new(None);
static CHECKING: AtomicBool = AtomicBool::new(false);
/// The user asked while a check ran: that check answers the settings window too.
static FORCE_WANTED: AtomicBool = AtomicBool::new(false);

fn today() -> u16 {
    unsafe { windows::Win32::System::SystemInformation::GetLocalTime().wDay }
}

/// `checkForUpdates(force)`. Runs on its own thread, so a slow network never blocks the app.
pub fn check(a: &App, force: bool) {
    let s = a.settings.get();
    if !force {
        if !truthy(s.get("checkForUpdates")) {
            return;
        }
        let mut last = LAST_CHECK_DAY.lock();
        if *last == Some(today()) {
            return;
        }
        *last = Some(today());
    }
    if force {
        FORCE_WANTED.store(true, Ordering::SeqCst);
    }
    if CHECKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let beta = s["branch"].as_str() == Some("beta");
    let dismissed = s["dismissedUpdate"].as_str().unwrap_or("").to_string();
    let a = crate::app::app().clone();
    thread::spawn(move || {
        let releases = fetch_releases();
        let found = releases.as_ref().and_then(|r| newest_release(r, beta, APP_VERSION));
        CHECKING.store(false, Ordering::SeqCst);
        let force = FORCE_WANTED.swap(false, Ordering::SeqCst);
        crate::dlog!("updates", "check done: {:?}", found.as_ref().map(|l| l.version.clone()));
        if releases.is_some() {
            *LATEST.lock() = found.clone();
        }
        match (releases, found) {
            (_, Some(l)) => {
                let show = !force && l.version != dismissed;
                a.emit("latest-version", payload(&l, show));
            }
            // Only the settings window (a check that the user asked for) shows these states.
            (Some(_), None) if force => a.emit("latest-version", json!({ "version": format!("v{APP_VERSION}"), "show": false, "current": true })),
            (None, None) if force => a.emit("latest-version", json!({ "show": false, "error": true })),
            _ => {}
        }
    });
}

fn payload(l: &Latest, show: bool) -> Value {
    json!({ "version": l.version, "changelog": l.notes, "show": show, "error": false })
}

/// The setting changed: off clears the result (`latestVersion = false`), on allows a new check.
pub fn settings_changed(a: &App, new: &serde_json::Map<String, Value>) {
    if let Some(v) = new.get("checkForUpdates") {
        if *v == Value::Bool(false) {
            *LATEST.lock() = None;
            a.emit("latest-version", false);
        } else {
            *LAST_CHECK_DAY.lock() = None;
        }
    }
    if new.contains_key("branch") {
        *LAST_CHECK_DAY.lock() = None;
        check(a, false);
    }
}

/// Send the last result again (a window opened).
pub fn resend(a: &App) {
    if let Some(l) = LATEST.lock().clone() {
        let dismissed = a.settings.get_key("dismissedUpdate");
        a.emit("latest-version", payload(&l, dismissed.as_str() != Some(l.version.as_str())));
    }
}

/// `ignore-update`: hide the panel bar for this version.
pub fn dismiss(a: &App) {
    let Some(l) = LATEST.lock().clone() else { return };
    let mut m = serde_json::Map::new();
    m.insert("dismissedUpdate".into(), json!(l.version));
    a.write_settings(m, false, false);
    a.emit("latest-version", payload(&l, false));
}

/// Open the release page of the update in the browser. The URL was checked when it arrived.
pub fn open_release_page() {
    let Some(l) = LATEST.lock().clone() else { return };
    if is_release_url(&l.url) {
        crate::app::shell_open(&l.url);
    }
}

fn is_release_url(url: &str) -> bool {
    let prefix = format!("https://github.com/{REPO}/releases/");
    let Some(rest) = url.strip_prefix(&prefix) else { return false };
    rest.len() <= 100
        && rest.chars().all(|c| c.is_ascii_alphanumeric() || "-._/".contains(c))
        // "/../" would take the browser out of this repository (to another GitHub page).
        && !rest.split('/').any(|part| part == ".." || part == ".")
}

/// A tag such as "v1.2.3" or "v1.2.3-beta1".
fn is_version_tag(tag: &str) -> bool {
    tag.len() <= 32
        && tag.trim_start_matches('v').chars().next().is_some_and(|c| c.is_ascii_digit())
        && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// The newest release that is newer than `current`, as the original selects it: the first
/// release in the list (GitHub sorts by date) that is not a skipped prerelease.
fn newest_release(releases: &Value, beta: bool, current: &str) -> Option<Latest> {
    let current = get_version_value(&format!("v{current}"));
    for r in releases.as_array()?.iter().take(30) {
        if truthy(r.get("draft")) || (!beta && truthy(r.get("prerelease"))) {
            continue;
        }
        let tag = r["tag_name"].as_str().unwrap_or("");
        let url = r["html_url"].as_str().unwrap_or("");
        if !is_version_tag(tag) || !is_release_url(url) {
            continue;
        }
        if get_version_value(tag) <= current {
            return None; // The newest usable release is not newer.
        }
        let notes: String = r["body"].as_str().unwrap_or("").chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_NOTES).collect();
        return Some(Latest { version: tag.to_string(), url: url.to_string(), notes });
    }
    None
}

/// GET https://api.github.com/repos/<REPO>/releases with WinHTTP.
fn fetch_releases() -> Option<Value> {
    let path = crate::util::wide(&format!("/repos/{REPO}/releases?per_page=30"));
    let body = https_get(w!("api.github.com"), PCWSTR(path.as_ptr()))?;
    serde_json::from_slice(&body).ok()
}

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn https_get(host: PCWSTR, path: PCWSTR) -> Option<Vec<u8>> {
    unsafe {
        let agent = w!("TwinkleOxide-UpdateCheck");
        let session = Handle(WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return None;
        }
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS).ok()?;
        let protocols: u32 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        WinHttpSetOption(Some(session.0), WINHTTP_OPTION_SECURE_PROTOCOLS, Some(&protocols.to_ne_bytes())).ok()?;
        let connect = Handle(WinHttpConnect(session.0, host, INTERNET_DEFAULT_HTTPS_PORT, 0));
        if connect.0.is_null() {
            return None;
        }
        let request = Handle(WinHttpOpenRequest(connect.0, w!("GET"), path, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if request.0.is_null() {
            return None;
        }
        let headers = crate::util::wide("Accept: application/vnd.github+json\r\n");
        WinHttpSendRequest(request.0, Some(&headers[..headers.len() - 1]), None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let mut status = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
        // 404: the repository is private or has no releases yet. That is "nothing newer".
        if status == 404 {
            crate::dlog!("updates", "no public releases (404)");
            return Some(b"[]".to_vec());
        }
        if status != 200 {
            crate::dlog!("updates", "HTTP status {status}");
            return None;
        }
        let mut out = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let mut n = 0u32;
            WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).ok()?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > MAX_RESPONSE {
                return None;
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, pre: bool) -> Value {
        json!({ "tag_name": tag, "prerelease": pre, "draft": false,
                "html_url": format!("https://github.com/{REPO}/releases/tag/{tag}"), "body": "Notes\u{1b}[31m" })
    }

    #[test]
    fn picks_the_newest_newer_release() {
        let list = json!([rel("v1.2.0-beta1", true), rel("v1.1.0", false), rel("v1.0.0", false)]);
        assert_eq!(newest_release(&list, false, "1.0.0").unwrap().version, "v1.1.0");
        assert_eq!(newest_release(&list, true, "1.0.0").unwrap().version, "v1.2.0-beta1");
        assert!(newest_release(&list, false, "1.1.0").is_none());
        // Control characters (terminal escapes) are removed from the notes.
        assert_eq!(newest_release(&list, false, "1.0.0").unwrap().notes, "Notes[31m");
    }

    /// Network check: `cargo test --lib updates -- --ignored --nocapture`.
    /// It reads the public releases of the original app, because this repository is private.
    #[test]
    #[ignore]
    fn https_get_reads_public_releases() {
        let path = crate::util::wide("/repos/xanderfrangos/twinkle-tray/releases?per_page=2");
        let body = https_get(w!("api.github.com"), PCWSTR(path.as_ptr())).expect("no answer");
        let v: Value = serde_json::from_slice(&body).unwrap();
        println!("tags: {:?}", v.as_array().unwrap().iter().map(|r| r["tag_name"].clone()).collect::<Vec<_>>());
        // This repository is private (or not yet public): the check finds no release.
        println!("own repo: {:?}", fetch_releases());
    }

    #[test]
    fn refuses_foreign_urls_and_bad_tags() {
        assert!(!is_release_url("https://evil.example/releases/tag/v9"));
        assert!(!is_release_url(&format!("https://github.com/{REPO}/releases/tag/v9?x=<script>")));
        assert!(!is_release_url(&format!("http://github.com/{REPO}/releases/tag/v9")));
        assert!(is_release_url(&format!("https://github.com/{REPO}/releases/tag/v9.0.1")));
        assert!(!is_release_url(&format!("https://github.com/{REPO}/releases/../../../other/repo/releases")));
        assert!(!is_release_url(&format!("https://github.com/{REPO}/releases/./tag/v9")));
        assert!(!is_version_tag("latest"));
        assert!(!is_version_tag("v1.0<b>"));
        assert!(is_version_tag("v2.0.0-beta.1"));
        let bad = json!([{ "tag_name": "v9.0.0", "html_url": "https://evil.example/x", "draft": false, "prerelease": false }]);
        assert!(newest_release(&bad, false, "1.0.0").is_none());
    }
}
