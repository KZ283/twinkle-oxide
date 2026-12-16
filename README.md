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

## License

MIT. See the original project for its copyright notice.
