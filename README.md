# Twinkle Tray (Rust)

A Rust and Tauri port of [Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) v1.17.2.
The original is by Xander Frangos and is MIT licensed. This port keeps its behavior, settings
format, IPC channel names, CSS and translations.

## Status: phase 2 done

Done:

- Tray icon with the original icons, tooltip with the average brightness, and menu
  (pause items, profiles, Refresh displays, Settings, Quit). Scroll on the icon to change the
  brightness.
- Flyout panel: the same layout and CSS as the original, per-monitor sliders, linked levels,
  DDC/CI features (contrast, volume, inputs, custom VCP codes, power), SDR slider for HDR displays,
  mica background.
- Monitor backend: DDC/CI (dxva2), WMI (laptop panels), HDR SDR white level (DisplayConfig).
- Settings in `%APPDATA%\twinkle-tray-rs`. On the first start, the app imports the settings and
  known displays of the original app.
- Open at login (release builds only, Run key value "Twinkle Tray (Rust)").
- Settings window: all seven pages of the original (General, Monitor Settings, DDC/CI Features,
  Time Adjustments, Hotkeys & Shortcuts, Updates, Debug) with the original CSS, the custom title
  bar and the mica background. The window exists only while it is open.
- Hotkeys and the brightness overlay. The overlay shows over windowed and borderless fullscreen
  apps. Caution: no normal window can show over an app in exclusive fullscreen (DirectX), so the
  overlay cannot show there.
- Time-of-day adjustments (fixed times or sun times), idle dimming, and app profiles.
- Display, power and session events (wake, unlock, display changes, theme changes).
- The intro window, the DDC/CI method test ("auto") and the command-line arguments of the
  original (`--List`, `--MonitorNum`, `--MonitorID`, `--All`, `--Set`, `--Offset`, `--UseTime`,
  `--VCP`, `--Overlay`, `--Panel`, `--UDP`).
- Apple Studio Display brightness over USB HID. Caution: this part is not tested on a real Studio
  Display yet. The unit tests check the report format against the original module.
- The UDP command server (Debug page, off by default).

Left out on purpose: analytics, the update check and download, and the "Get coordinates" button
(it asked a web service for the location; type the coordinates in). The port makes no outgoing
network requests. It listens on the network only when you switch on the UDP server.

## Build

Requirements: Rust (MSVC toolchain), the MSVC build tools and WebView2.

```powershell
cd src-tauri
cargo build --release
```

The UI files in `ui/` are embedded at compile time. After a UI change, touch `src-tauri/src/lib.rs`
before you build.

Debug aids (debug builds only): `--show-panel` opens the flyout 3 s after start. `--keep-panel` keeps it open when it
loses focus.

## Security

- The web views run under a strict CSP: scripts from the app only, no inline script, no network.
  The JavaScript prototypes are frozen.
- The app manifest declares the one command (`ipc_send`). The capability lets the app windows call
  only that command and listen for events. No other Tauri API is open to the web views.
- All IPC input is checked in Rust (`app.rs`, "IPC input checks"): brightness 0–100, VCP codes
  0–255, monitor id length and characters, panel height, the mica image type and size. Settings
  from a web view must use known keys with the type of their default, numbers must be in range,
  some keys take only a fixed set of values, and one message is at most 256 KB. Some keys are
  protected: the panel cannot switch on the UDP server, and no web view can change the UDP key.
  The language must be one of the language files. Values that come from the settings file are
  clamped where a large value could overflow (for example `updateInterval`).
- Only the settings window gets the UDP key and the install ID. The panel and the intro window
  get the settings without them.
- The UDP server is off by default. It listens on 127.0.0.1 unless "commands outside of
  localhost" is on. Every message must carry the UDP key (a random UUID). The key check takes
  the same time for every wrong key, and a wrong key gets no answer, so the server cannot
  amplify traffic. It handles at most 20 messages each second, of at most 4 KB. A reset of the
  settings stops the server too. Caution: on the network the key goes without encryption, as in
  the original, so the settings window warns about the remote option.
- The Studio Display code sends only the brightness report of the original module, to devices
  with the Apple vendor and product ID.
- Each window may send only its own channels: the settings window cannot set the panel height or
  turn the displays off, and the panel cannot reset the settings or control the settings window.
- The settings window builds all text from data with DOM text nodes, never with `innerHTML`.
- The power command goes only to a display that the app knows.
- Command-line values are parsed into a typed struct with ranges. The command pipe
  (`\\.\pipe\twinkle-tray-rs\cmds`) refuses remote clients, only the owner and SYSTEM can open
  it, and its client does not let the server act as the user. Pipe names are shared by all users
  of the PC, so the client checks that the pipe server runs as the same user before it sends a
  request. `--UDP` sends the UDP key only when the UDP server is on.
- The Notepad command uses the full path of `notepad.exe`, so no file in the current folder can
  take its place.
- The intro window may send only its four channels.
- No shell commands are built from strings. URLs that the app opens are constants.
- Settings files are written atomically. A damaged settings file is kept as `settings.json.bak`.

## Performance

See [bench/README.md](bench/README.md) for the speed comparison with the original. Summary:
the refresh when the panel opens is 2.2x faster (170 ms to 78 ms), the monitor backend starts
in 0.1 ms in place of 85 ms, and DDC/CI operations are 1.1–1.2x faster (the monitor sets the
limit there).

- Release build: one 7.0 MB exe (LTO, `opt-level = 3`, stripped, `panic = "abort"`). The intro
  video of the original is 1.1 MB of it.
- No background feature polls. The time adjustments sleep until the next event, idle detection
  sleeps until the idle limit, profiles use a foreground-window event hook, and the tray-scroll
  mouse hook runs only for 10 s after the cursor was on the icon.
- The monitor worker blocks while idle and merges fast slider moves into one DDC/CI write.
- The known-displays file is saved 3 s after the last change, with one timer thread at most.
- The panel sync timer stops while the panel is hidden.
- A hidden panel web view is set to not visible and to the low WebView2 memory target.

Idle measurement on the development PC (30 s, panel hidden, release build, all phase 2
features on):

| | Rust port | Original (Electron) |
|---|---|---|
| Disk size | 7.0 MB exe + WebView2 (part of Windows) | 297 MB |
| Working set | 57–108 MB | 90 MB |
| Private memory | 227–233 MB | 221 MB |
| CPU of the app process | 0.00 s | — |

Most of the memory and the remaining idle CPU (about 0.1 s per 40 s) belong to the WebView2
processes.

## License

MIT. See [LICENSE](LICENSE), which keeps the copyright notice of the original project.
