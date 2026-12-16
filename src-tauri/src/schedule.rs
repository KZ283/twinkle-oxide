//! Time-of-day adjustments. Port of applyCurrentAdjustmentEvent(), getCurrentAdjustmentEvent(),
//! getNextAdjustmentEvent(), getCurrentAdjustmentEventLERP(), transitionBrightness(),
//! transitionlessBrightness() and handleBackgroundUpdate() of electron.js.
//!
//! The original checks every minute. This thread sleeps until the next event (at most one hour,
//! so the sun times stay current), or every minute only when "animate between times" is on.
//! Settings changes, wake-up and clock changes wake it early.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::{Condvar, Mutex};
use serde_json::{json, Map, Value};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::app::{app as get_app, App};
use crate::util::truthy;

/// `tempSettings.pauseTimeAdjustments` (tray menu).
pub static PAUSED: AtomicBool = AtomicBool::new(false);

/// `lastTimeEvent`
#[derive(Clone, Copy)]
enum LastEvent {
    /// `false`: the next check applies the current event.
    None,
    /// The value at start: no event is "newer" until the day changes or a check is forced.
    Start { day: u16 },
    Event { value: i32, day: u16 },
}

static LAST: Mutex<LastEvent> = Mutex::new(LastEvent::None);
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
static TRANSITION: AtomicU64 = AtomicU64::new(0);

/// Start the schedule thread.
pub fn start() {
    *LAST.lock() = LastEvent::Start { day: local_now().day };
    thread::Builder::new()
        .name("schedule".into())
        .spawn(run)
        .expect("could not start the schedule thread");
}

/// The adjustment times changed: forget the last event and check again (`lastTimeEvent = false`
/// and `restartBackgroundUpdate()`).
pub fn settings_changed() {
    *LAST.lock() = LastEvent::None;
    wake();
}

fn wake() {
    let (lock, cv) = &WAKE;
    *lock.lock() = true;
    cv.notify_one();
}

fn run() {
    loop {
        let a = get_app();
        handle_background_update(a, false);
        let wait = next_wait(a);
        let (lock, cv) = &WAKE;
        let mut woken = lock.lock();
        if !*woken {
            cv.wait_for(&mut woken, wait);
        }
        *woken = false;
    }
}

/// How long to sleep before the next check.
fn next_wait(a: &App) -> Duration {
    let s = a.settings.get();
    let times = s["adjustmentTimes"].as_array().cloned().unwrap_or_default();
    if times.is_empty() {
        return Duration::from_secs(3600);
    }
    let now = local_now();
    let secs_into_minute = now.second as u64;
    if truthy(s.get("adjustmentTimeAnimate")) {
        return Duration::from_secs(60 - secs_into_minute.min(59));
    }
    let now_value = now.minutes as i32;
    let next = times
        .iter()
        .filter_map(|e| event_value(&s, e))
        .map(|v| if v > now_value { v - now_value } else { v + 1440 - now_value })
        .min()
        .unwrap_or(60);
    let secs = (next as u64 * 60).saturating_sub(secs_into_minute).max(1);
    Duration::from_secs(secs.min(3600))
}

/// `handleBackgroundUpdate()`
fn handle_background_update(a: &App, force: bool) {
    let has_times = a.settings.get_key("adjustmentTimes").as_array().is_some_and(|l| !l.is_empty());
    if has_times && !crate::idle::is_dimmed() {
        apply_current_event_inner(a, force, false);
    }
}

/// `applyCurrentAdjustmentEvent(force, instant)` for the idle code. True when an event applied.
pub fn apply_event_now(a: &App, force: bool, instant: bool) -> bool {
    apply_current_event_inner(a, force, instant)
}

/// `checkTimeAtStartup`: apply the current event 3.5 s after the first refresh.
pub fn check_at_startup(a: &App) {
    if truthy(Some(&a.settings.get_key("checkTimeAtStartup"))) {
        *LAST.lock() = LastEvent::None;
        thread::spawn(|| {
            thread::sleep(Duration::from_millis(3500));
            handle_background_update(get_app(), true);
        });
    }
}

/// `handleBackgroundUpdate(true)` from the display events: apply the current event again.
pub fn apply_current_event(a: &App, force: bool) {
    handle_background_update(a, force);
}

/// `applyCurrentAdjustmentEvent(force, instant)`
fn apply_current_event_inner(a: &App, force: bool, instant: bool) -> bool {
    if PAUSED.load(Ordering::SeqCst) || a.profile_sets_brightness() {
        return false;
    }
    let s = a.settings.get();
    let Some(times) = s["adjustmentTimes"].as_array().filter(|l| !l.is_empty()) else { return false };
    if crate::idle::is_dimmed() {
        return false;
    }
    let now = local_now();
    let animate = truthy(s.get("adjustmentTimeAnimate"));
    {
        let mut last = LAST.lock();
        let new_day = match *last {
            LastEvent::Start { day } | LastEvent::Event { day, .. } => day != now.day,
            LastEvent::None => false,
        };
        if force || animate || new_day {
            *last = LastEvent::None;
        }
    }
    let Some(mut found) = current_event(&s, times, now.minutes as i32) else { return false };
    let apply = match *LAST.lock() {
        LastEvent::None => true,
        LastEvent::Start { .. } => false,
        LastEvent::Event { value, .. } => value < found.value,
    };
    if !apply {
        return false;
    }
    if animate {
        if let Some(next) = next_event(&s, times, &found) {
            lerp_event(&s, &mut found, &next, now.minutes as i32);
        }
    }
    *LAST.lock() = LastEvent::Event { value: found.value, day: now.day };
    a.refresh_monitors(false, false);
    let speed = s["adjustmentTimeSpeed"].as_str().unwrap_or("normal");
    if instant || speed == "instant" {
        transitionless_brightness(a, found.brightness, &found.monitors);
    } else {
        transition_brightness(a, found.brightness, found.monitors.clone(), speed);
    }
    true
}

#[derive(Clone)]
struct Event {
    value: i32,
    brightness: f64,
    monitors: Map<String, Value>,
}

/// The time of an event in minutes after midnight. Sun events use today's sun times.
fn event_value(s: &Value, e: &Value) -> Option<i32> {
    if truthy(e.get("useSunCalc")) {
        let name = e.get("sunCalc").and_then(Value::as_str).unwrap_or("solarNoon");
        let lat = num(&s["adjustmentTimeLatitude"]);
        let lng = num(&s["adjustmentTimeLongitude"]);
        sun_time_minutes(name, lat, lng)
    } else {
        parse_time(e.get("time")?.as_str()?)
    }
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).filter(|f| f.is_finite()).unwrap_or(0.0)
}

/// `Utils.parseTime("H:MM")`
fn parse_time(t: &str) -> Option<i32> {
    let (h, m) = t.split_once(':')?;
    let h: i32 = h.trim().parse().ok()?;
    let m: i32 = m.trim().parse().ok()?;
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

fn to_event(s: &Value, e: &Value) -> Option<Event> {
    Some(Event {
        value: event_value(s, e)?,
        brightness: num(e.get("brightness").unwrap_or(&json!(50))).clamp(0.0, 100.0),
        monitors: e.get("monitors").and_then(Value::as_object).cloned().unwrap_or_default(),
    })
}

/// `getCurrentAdjustmentEvent()`: the latest event that is not later than now.
fn current_event(s: &Value, times: &[Value], now: i32) -> Option<Event> {
    let mut found: Option<Event> = None;
    for e in times.iter().take(100).filter_map(|e| to_event(s, e)) {
        if e.value <= now && found.as_ref().is_none_or(|f| f.value <= e.value) {
            found = Some(e);
        }
    }
    found
}

/// `getNextAdjustmentEvent()`: the first event after the current one, or the earliest.
fn next_event(s: &Value, times: &[Value], current: &Event) -> Option<Event> {
    let mut earliest: Option<Event> = None;
    let mut closest: Option<Event> = None;
    for e in times.iter().take(100).filter_map(|e| to_event(s, e)) {
        if e.value > current.value && closest.as_ref().is_none_or(|c| e.value < c.value) {
            closest = Some(e.clone());
        }
        if earliest.as_ref().is_none_or(|x| e.value < x.value) {
            earliest = Some(e);
        }
    }
    closest.or(earliest)
}

/// `getCurrentAdjustmentEventLERP()`
fn lerp_event(s: &Value, current: &mut Event, next: &Event, now: i32) {
    let mut next_value = next.value;
    if current.value > next_value {
        next_value += 1440; // the next event is tomorrow
    }
    let span = next_value - current.value;
    if span <= 0 {
        return;
    }
    let pct = ((now - current.value) as f64 / span as f64).clamp(0.0, 1.0);
    let lerp = |a: f64, b: f64| (a + (b - a) * pct).round();
    if truthy(s.get("adjustmentTimeIndividualDisplays")) {
        for (k, nv) in &next.monitors {
            if let (Some(cur), Some(nv)) = (current.monitors.get(k).and_then(Value::as_f64), nv.as_f64()) {
                if cur > -1.0 {
                    current.monitors.insert(k.clone(), json!(lerp(cur, nv)));
                }
            }
        }
    } else {
        current.brightness = lerp(current.brightness, next.brightness);
    }
}

/// The level of one monitor for an event.
fn target_level(a: &App, level: f64, event_monitors: &Map<String, Value>, monitor_id: &str) -> f64 {
    if truthy(Some(&a.settings.get_key("adjustmentTimeIndividualDisplays"))) {
        if let Some(v) = event_monitors.get(monitor_id).and_then(Value::as_f64).filter(|v| *v >= 0.0) {
            return v.min(100.0);
        }
    }
    level
}

fn monitor_ids(a: &App) -> Vec<(String, f64)> {
    a.monitors
        .lock()
        .values()
        .filter(|m| m.get("type").and_then(Value::as_str) != Some("none"))
        .filter_map(|m| Some((m.get("id")?.as_str()?.to_string(), m.get("brightness").and_then(Value::as_f64).unwrap_or(50.0))))
        .collect()
}

/// `transitionlessBrightness()`
fn transitionless_brightness(a: &App, level: f64, event_monitors: &Map<String, Value>) {
    TRANSITION.fetch_add(1, Ordering::SeqCst); // stop a running transition
    for (id, _) in monitor_ids(a) {
        let target = target_level(a, level, event_monitors, &id);
        a.update_brightness(&json!(id), target, true, &json!("brightness"), true);
    }
    a.emit("monitors-updated", a.monitors.lock().clone());
}

/// `transitionBrightness()`: move each display one step at a time.
fn transition_brightness(a: &App, level: f64, event_monitors: Map<String, Value>, speed: &str) {
    let gen = TRANSITION.fetch_add(1, Ordering::SeqCst) + 1;
    let interval_mult = match speed {
        "slow" => 4,
        "slowest" => 10,
        _ => 1,
    };
    // The original checks "fast", but the settings window writes "faster". Take both.
    let step = match speed {
        "fast" | "faster" => 3.0,
        "fastest" => 6.0,
        _ => 1.0,
    };
    let interval = a.settings.get_key("updateInterval").as_f64().unwrap_or(500.0).clamp(100.0, 2000.0) as u64 * interval_mult;
    thread::spawn(move || {
        let a = get_app();
        // 100 % in 1 % steps, plus a margin: the loop always ends.
        for _ in 0..110 {
            thread::sleep(Duration::from_millis(interval));
            if TRANSITION.load(Ordering::SeqCst) != gen || crate::events::recently_woke() || crate::events::windows_idle() {
                return;
            }
            let mons = monitor_ids(a);
            let mut done = 0;
            for (id, cur) in &mons {
                let target = target_level(a, level, &event_monitors, id);
                let next = if (cur - target).abs() < step + 1.0 {
                    done += 1;
                    target
                } else if *cur < target {
                    cur + step
                } else {
                    cur - step
                };
                a.update_brightness(&json!(id), next, true, &json!("brightness"), false);
            }
            a.emit("monitors-updated", a.monitors.lock().clone());
            if done == mons.len() {
                return;
            }
        }
    });
}

/// Apply the current event now (the debug menu item "DO CURRENT TOD").
pub fn apply_now() {
    thread::spawn(|| {
        apply_current_event_inner(get_app(), true, true);
    });
}

// ---------------------------------------------------------------- time

struct LocalNow {
    minutes: u16,
    second: u16,
    day: u16,
}

fn local_now() -> LocalNow {
    let t: SYSTEMTIME = unsafe { GetLocalTime() };
    LocalNow { minutes: t.wHour * 60 + t.wMinute, second: t.wSecond, day: t.wDay }
}

/// A UTC time (ms since 1970) as local minutes after midnight.
fn local_minutes(ms: f64) -> Option<i32> {
    if !ms.is_finite() {
        return None;
    }
    // FILETIME counts 100 ns steps since 1601.
    let ft100 = (ms as i64 + 11_644_473_600_000) * 10_000;
    let ft = FILETIME { dwLowDateTime: ft100 as u32, dwHighDateTime: (ft100 >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(local.wHour as i32 * 60 + local.wMinute as i32)
}

/// `getSunCalcTime(name)`: today's sun time as local minutes after midnight.
fn sun_time_minutes(name: &str, lat: f64, lng: f64) -> Option<i32> {
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis() as f64;
    let ms = sun_times(now_ms, lat, lng).into_iter().find(|(n, _)| *n == name)?.1;
    local_minutes(ms)
}

/// `SunCalc.getTimes()` (c) 2011-2015 Vladimir Agafonkin, BSD-2-Clause (see LICENSE).
/// Returns the times as UTC ms since 1970. Times that do not happen today (polar day or
/// night) are NaN.
fn sun_times(date_ms: f64, lat: f64, lng: f64) -> Vec<(&'static str, f64)> {
    use std::f64::consts::PI;
    const DAY_MS: f64 = 86_400_000.0;
    const J1970: f64 = 2_440_588.0;
    const J2000: f64 = 2_451_545.0;
    const J0: f64 = 0.0009;
    let rad = PI / 180.0;
    let e = rad * 23.4397;
    let to_days = |ms: f64| ms / DAY_MS - 0.5 + J1970 - J2000;
    let from_julian = |j: f64| (j + 0.5 - J1970) * DAY_MS;
    let lw = rad * -lng;
    let phi = rad * lat;
    let d = to_days(date_ms);
    let n = (d - J0 - lw / (2.0 * PI)).round();
    let approx_transit = |ht: f64| J0 + (ht + lw) / (2.0 * PI) + n;
    let ds = approx_transit(0.0);
    let m = rad * (357.5291 + 0.98560028 * ds);
    let c = rad * (1.9148 * m.sin() + 0.02 * (2.0 * m).sin() + 0.0003 * (3.0 * m).sin());
    let l = m + c + rad * 102.9372 + PI;
    let dec = (0.0f64.sin() * e.cos() + 0.0f64.cos() * e.sin() * l.sin()).asin();
    let transit = |ds: f64| J2000 + ds + 0.0053 * m.sin() - 0.0069 * (2.0 * l).sin();
    let j_noon = transit(ds);
    let mut out = vec![("solarNoon", from_julian(j_noon)), ("nadir", from_julian(j_noon - 0.5))];
    let table: [(f64, &str, &str); 6] = [
        (-0.833, "sunrise", "sunset"),
        (-0.3, "sunriseEnd", "sunsetStart"),
        (-6.0, "dawn", "dusk"),
        (-12.0, "nauticalDawn", "nauticalDusk"),
        (-18.0, "nightEnd", "night"),
        (6.0, "goldenHourEnd", "goldenHour"),
    ];
    for (angle, rise, set) in table {
        let h0 = angle * rad;
        let w = ((h0.sin() - phi.sin() * dec.sin()) / (phi.cos() * dec.cos())).acos();
        let j_set = transit(approx_transit(w));
        let j_rise = j_noon - (j_set - j_noon);
        out.push((rise, from_julian(j_rise)));
        out.push((set, from_julian(j_set)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_time_reads_hours_and_minutes() {
        assert_eq!(parse_time("12:30"), Some(750));
        assert_eq!(parse_time("0:05"), Some(5));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("bad"), None);
    }

    #[test]
    fn sun_times_match_suncalc() {
        // SunCalc's own test: 2013-03-05 UTC, lat 50.5, lng 30.5.
        let t = sun_times(1_362_441_600_000.0, 50.5, 30.5);
        let get = |n: &str| t.iter().find(|(k, _)| *k == n).unwrap().1;
        // Expected values from the SunCalc test suite (ISO times, UTC).
        let close = |ms: f64, expect_ms: f64| (ms - expect_ms).abs() < 1500.0;
        assert!(close(get("solarNoon"), 1_362_478_257_000.0), "solarNoon {}", get("solarNoon")); // 10:10:57
        assert!(close(get("sunrise"), 1_362_458_096_000.0), "sunrise {}", get("sunrise")); // 04:34:56
        assert!(close(get("sunset"), 1_362_498_417_000.0), "sunset {}", get("sunset")); // 15:46:57
    }

    #[test]
    fn current_and_next_events() {
        let s = json!({ "adjustmentTimeIndividualDisplays": false });
        let times = vec![
            json!({ "time": "8:00", "brightness": 80 }),
            json!({ "time": "20:00", "brightness": 20 }),
        ];
        let cur = current_event(&s, &times, 12 * 60).unwrap();
        assert_eq!(cur.brightness, 80.0);
        let next = next_event(&s, &times, &cur).unwrap();
        assert_eq!(next.brightness, 20.0);
        let mut c = cur.clone();
        lerp_event(&s, &mut c, &next, 14 * 60); // halfway between 8:00 and 20:00
        assert_eq!(c.brightness, 50.0);
        assert!(current_event(&s, &times, 7 * 60).is_none());
    }
}
