# Twinkle Tray (Rust)

A Rust and Tauri port of [Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) v1.17.2.
The original is by Xander Frangos and is MIT licensed. This port keeps its behavior, settings
format, IPC channel names, CSS and translations.

## Status: phase 1 (core)

Done:

- Tray icon with the original icons, tooltip with the average brightness, and menu
  (Refresh displays, Settings, Quit).
- Flyout panel: the same layout and CSS as the original, per-monitor sliders, linked levels,
  DDC/CI features (contrast, volume, inputs, custom VCP codes, power), SDR slider for HDR displays,
  mica background.
- Monitor backend: DDC/CI (dxva2), WMI (laptop panels), HDR SDR white level (DisplayConfig).
- Settings in `%APPDATA%\twinkle-tray-rs`. On the first start, the app imports the settings and
  known displays of the original app.
- Open at login (release builds only, Run key value "Twinkle Tray (Rust)").

Not done yet (phase 2): the settings window (the Settings item opens `settings.json`), the intro
window, hotkeys, time-of-day adjustments, idle dimming, profiles, the hotkey overlay, tray scroll,
display and power events, Apple Studio Display, UDP server and command-line arguments.

Left out on purpose: analytics and the update check.

## Build

Requirements: Rust (MSVC toolchain), the MSVC build tools and WebView2.

```powershell
cd src-tauri
cargo build --release
```

The UI files in `ui/` are embedded at compile time. After a UI change, touch `src-tauri/src/lib.rs`
before you build.

Debug aids: `--show-panel` opens the flyout 3 s after start. `--keep-panel` keeps it open when it
loses focus.

## Security

- The web views run under a strict CSP: scripts from the app only, no inline script, no network.
  The JavaScript prototypes are frozen.
- The app manifest declares the one command (`ipc_send`). The capability lets the app windows call
  only that command and listen for events. No other Tauri API is open to the web views.
- All IPC input is checked in Rust (`app.rs`, "IPC input checks"): brightness 0–100, VCP codes
  0–255, monitor id length and characters, panel height, the mica image type and size. Settings
  from a web view must use known keys with the type of their default; some keys are protected.
- The power command goes only to a display that the app knows.
- No shell commands are built from strings. URLs that the app opens are constants.
- Settings files are written atomically. A damaged settings file is kept as `settings.json.bak`.

## Performance

See [bench/README.md](bench/README.md) for the speed comparison with the original. Summary:
the refresh when the panel opens is 2.2x faster (170 ms to 78 ms), the monitor backend starts
in 0.1 ms in place of 85 ms, and DDC/CI operations are 1.1–1.2x faster (the monitor sets the
limit there).

- Release build: one 5.6 MB exe (LTO, `opt-level = 3`, stripped, `panic = "abort"`).
- The monitor worker blocks while idle and merges fast slider moves into one DDC/CI write.
- The known-displays file is saved 3 s after the last change, with one timer thread at most.
- The panel sync timer stops while the panel is hidden.
- A hidden panel web view is set to not visible and to the low WebView2 memory target.

Idle measurement on the development PC (60 s, panel hidden, release build):

| | Rust port | Original (Electron) |
|---|---|---|
| Disk size | 5.6 MB exe + WebView2 (part of Windows) | 297 MB |
| Working set | 57–108 MB | 90 MB |
| Private memory | 227 MB | 221 MB |
| CPU of the app process | 0.00 s | — |

Most of the memory and the remaining idle CPU (about 0.1 s per 40 s) belong to the WebView2
processes.

## License

MIT. See [LICENSE](LICENSE), which keeps the copyright notice of the original project.
