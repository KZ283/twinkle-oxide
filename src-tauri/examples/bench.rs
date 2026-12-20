//! Speed test of the Rust monitor backend.
//!
//! It sends the same messages as `bench/original/bench-original.js` sends to the original
//! `Monitors.js`, and prints one JSON object with the timings.
//!
//! Run: `cargo run --release --example bench -- [rounds] [gap_ms]` (see `bench/run.ps1`).
//! Caution: it writes the current brightness back to each DDC/CI monitor. The level does not change.

use serde_json::{json, Map, Value};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use twinkle_oxide::backend::{ddc::parse_capabilities_string, Cmd, MonitorThread};

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// min, median, p95 and mean of a list of times in ms.
fn stats(mut v: Vec<f64>) -> Value {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n == 0 {
        return Value::Null;
    }
    let pick = |q: f64| v[((n as f64 - 1.0) * q).round() as usize];
    json!({ "n": n, "min": v[0], "median": pick(0.5), "p95": pick(0.95), "mean": v.iter().sum::<f64>() / n as f64 })
}

fn time<T>(f: impl FnOnce() -> T) -> (f64, T) {
    let t = Instant::now();
    let r = f();
    (ms(t.elapsed()), r)
}

/// A typical MCCS capabilities string, the same text as in the JavaScript test.
pub const CAPS: &str = include_str!("../../bench/capabilities.txt");

fn main() {
    let rounds: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(20);
    // Optional idle time before each timed round, not in the time. With 0 the rounds go back to
    // back. The port waits `checkVCPWaitMS` before the next DDC/CI command, not after a read, so
    // back-to-back rounds include the wait of the previous round. A gap shows one operation alone.
    let gap = Duration::from_millis(std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(0));
    let rest = || std::thread::sleep(gap);
    let settings: Value = std::env::var("APPDATA")
        .ok()
        .and_then(|d| std::fs::read_to_string(format!("{d}\\twinkle-tray\\settings.json")).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));

    let mut out = Map::new();

    // 1. Start the monitor backend.
    let (start_ms, mt) = time(|| {
        let (ready_tx, ready_rx) = channel();
        let mt = MonitorThread::start(ready_tx);
        ready_rx.recv().unwrap();
        mt
    });
    out.insert("backendStart".into(), json!(start_ms));
    mt.send(Cmd::Settings(settings));
    mt.send(Cmd::Localization { generic_display_single: "Display".into() });

    // 2. First full refresh (cold caches).
    let (cold_ms, monitors) = time(|| mt.refresh(true));
    out.insert("refreshFirst".into(), json!(cold_ms));
    let monitors = monitors.unwrap_or_default();

    // 3. Refresh, as when the panel opens.
    let v = (0..rounds).map(|_| { rest(); time(|| mt.refresh(false)).0 }).collect();
    out.insert("refreshPanelOpen".into(), stats(v));

    // 4. Full refresh, as after a display change.
    let v = (0..rounds.min(5)).map(|_| { rest(); time(|| mt.refresh(true)).0 }).collect();
    out.insert("refreshFull".into(), stats(v));

    // 5 and 6. DDC/CI read, and write + read back, on each DDC/CI monitor.
    let ddc: Vec<&Value> = monitors.values().filter(|m| m["type"] == "ddcci").collect();
    out.insert("ddcMonitors".into(), json!(ddc.len()));
    if let Some(m) = ddc.first() {
        let key = m["hwid"].as_array().map(|h| h.iter().filter_map(|s| s.as_str()).collect::<Vec<_>>().join("#")).unwrap_or_default();
        let id = m["id"].as_str().unwrap_or_default().to_string();
        let level = m["brightnessRaw"].as_f64().unwrap_or(50.0);
        let v = (0..rounds).map(|_| { rest(); time(|| mt.get_vcp(&key, 0x10)).0 }).collect();
        out.insert("ddcRead".into(), stats(v));
        let v = (0..rounds)
            .map(|_| {
                rest();
                time(|| {
                    mt.send(Cmd::Brightness { id: Some(id.clone()), brightness: level });
                    mt.get_vcp(&key, 0x10)
                })
                .0
            })
            .collect();
        out.insert("ddcWriteRead".into(), stats(v));
    }

    // 7. Pure compute: parse the capabilities string.
    let iters = 20_000;
    let parsed = parse_capabilities_string(CAPS).map(|m| m.len()).unwrap_or(0);
    for _ in 0..2000 {
        std::hint::black_box(parse_capabilities_string(std::hint::black_box(CAPS)));
    }
    let (total, _) = time(|| {
        let mut n = 0;
        for _ in 0..iters {
            n += parse_capabilities_string(std::hint::black_box(CAPS)).map(|m| m.len()).unwrap_or(0);
        }
        std::hint::black_box(n)
    });
    out.insert("capsParse".into(), json!({ "iterations": iters, "codes": parsed, "usPerOp": total * 1000.0 / iters as f64 }));

    // 8. Pure compute: read and parse the settings file text, as at start.
    let text = std::env::var("APPDATA")
        .ok()
        .and_then(|d| std::fs::read_to_string(format!("{d}\\twinkle-tray\\settings.json")).ok())
        .unwrap_or_else(|| "{}".into());
    let (total, _) = time(|| {
        for _ in 0..iters {
            std::hint::black_box(serde_json::from_str::<Value>(std::hint::black_box(&text)).ok());
        }
    });
    out.insert("settingsParse".into(), json!({ "iterations": iters, "bytes": text.len(), "usPerOp": total * 1000.0 / iters as f64 }));

    println!("{}", Value::Object(out));
}
