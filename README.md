# Twinkle Oxide

Twinkle Oxide is an unofficial Rust and Tauri port of
[Twinkle Tray](https://github.com/xanderfrangos/twinkle-tray) v1.17.2. It is not the official
Twinkle Tray. The original is by Xander Frangos and is MIT licensed. This port keeps its behavior,
settings format, IPC channel names, CSS and translations. Version 1.0.7.

## Features

- Tray icon with the original icons, tooltip with the average brightness, and menu
  (pause items, profiles, Refresh displays, Settings, Quit). Scroll on the icon to change the
  brightness.
- Flyout panel: the same layout and CSS as the original, per-monitor sliders, linked levels,
  DDC/CI features (contrast, volume, inputs, custom VCP codes, power), SDR slider for HDR displays,
  mica background.
- Monitor backend: DDC/CI (dxva2), WMI (laptop panels), HDR SDR white level (DisplayConfig).
- Settings in `%APPDATA%\twinkle-oxide`. A folder from before the rename (`twinkle-tray-rs`)
  moves there on the first start. On the very first start, the app imports the settings and
  known displays of the original app.
- Open at login (release builds only, Run key value "Twinkle Oxide"; the value of the old name
  "Twinkle Tray (Rust)" is removed).
- Update check: the app asks GitHub for the releases of this repository, at most once each day
  and only when "Automatically check for new versions" is on. It never downloads or runs a file:
  "Open" shows the release page in the browser.
- Settings window: all seven pages of the original (General, Monitor Settings, DDC/CI Features,
  Time Adjustments, Hotkeys & Shortcuts, Updates, Debug) with the original CSS, the custom title
  bar and the mica background. The window exists only while it is open.
- Hotkeys and the brightness overlay. The overlay shows over windowed and borderless fullscreen
  apps. Caution: no normal window can show over an app in exclusive fullscreen (DirectX), so the
  overlay cannot show there. A brightness, contrast or volume hotkey with no selected display
  changes all displays (in the original, it does nothing). Power commands, typed VCP codes and a
  level of 0 need a selected display or "All Displays".
- Time-of-day adjustments (fixed times or sun times), idle dimming, and app profiles.
- Display, power and session events (wake, unlock, display changes, theme changes).
- The intro window, the DDC/CI method test ("auto") and the command-line arguments of the
  original (`--List`, `--MonitorNum`, `--MonitorID`, `--All`, `--Set`, `--Offset`, `--UseTime`,
  `--VCP`, `--Overlay`, `--Panel`, `--UDP`).
- Apple Studio Display brightness over USB HID. Caution: this part is not tested on a real Studio
  Display yet. The unit tests check the report format against the original module.
- The UDP command server (Debug page, off by default).

Left out on purpose: analytics, the automatic download and install of updates, and the "Get
coordinates" button (it asked a web service for the location; type the coordinates in). The only
outgoing network request is the update check to `api.github.com`. The app listens on the network
only when you switch on the UDP server.

## Install

Download `Twinkle-Oxide-1.0.7-x64-setup.exe` from the
[latest release](https://github.com/KZ283/twinkle-oxide/releases/latest) and run it. It installs for
the current user, with no admin rights. Each release lists the SHA-256 checksum of the installer. The exe is not signed, so Windows SmartScreen can show
"Windows protected your PC": select "More info", then "Run anyway". Uninstall from Windows
Settings > Apps. The uninstaller removes the app, its shortcuts, its startup entry and its
WebView2 cache. It keeps the settings in `%APPDATA%\twinkle-oxide`, as the original does.

## Icons and intro video

The sparkle icon and the intro video are our own. `tools/icon/sparkle.svg` is the master drawing.
`python tools/icon/make_icons.py` makes every icon file, and `python tools/intro/make_intro.py`
makes the intro video (both need Pillow; the video also needs ffmpeg).

## Build

Requirements: Rust (MSVC toolchain), the MSVC build tools and WebView2.

```powershell
cd src-tauri
cargo build --release
```

The exe is `src-tauri\target\release\twinkle-oxide.exe`. For the NSIS installer, install the
Tauri CLI once (`cargo install tauri-cli --version "^2"`), then run `cargo tauri build` in
`src-tauri`. The installer is in `src-tauri\target\release\bundle\nsis`.

For a public release, build with your user folder removed from the paths that the compiler stores
in the exe, then check the exe:

```powershell
$env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE\.cargo\registry\src=crates --remap-path-prefix=$env:USERPROFILE\.cargo\git\checkouts=crates-git --remap-path-prefix=$env:USERPROFILE\.rustup=rustup"
cargo tauri build
Select-String -Path target\release\twinkle-oxide.exe -Pattern $env:USERPROFILE -SimpleMatch -Quiet
```

The last command must print `False`.

After a dependency change, make the Rust license notices again: install cargo-about once
(`cargo install cargo-about --locked --features cli`), then run
`cargo about generate about.hbs -o ../THIRD-PARTY-RUST.md` in `src-tauri`.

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
  (`\\.\pipe\twinkle-oxide\cmds`) refuses remote clients, only the owner and SYSTEM can open
  it, and its client does not let the server act as the user. Pipe names are shared by all users
  of the PC, so the client checks that the pipe server runs as the same user before it sends a
  request. `--UDP` sends the UDP key only when the UDP server is on.
- The Notepad command uses the full path of `notepad.exe`, so no file in the current folder can
  take its place.
- The intro window may send only its four channels.
- No shell commands are built from strings. URLs that the app opens are constants, or the
  release page URL that the update check accepted.
- The update check uses HTTPS with TLS 1.2 or newer to one fixed host, reads at most 1 MB, and
  keeps only the version tag, the release notes as plain text, and a release page URL of this
  repository. The web views cannot give it a URL. It never downloads or runs a file.
- Settings files are written atomically. A damaged settings file is kept as `settings.json.bak`.

## Performance

See [bench/README.md](bench/README.md) for the speed comparison with the original. Summary:
the refresh when the panel opens is 3.0x faster (170 ms to 57 ms), the monitor backend starts
in 0.1 ms in place of 85 ms, and DDC/CI operations are 1.3–1.6x faster (the monitor sets the
limit there).

- Release build: one 5.7 MB exe (LTO, `opt-level = 3`, stripped, `panic = "abort"`). The
  installer is 2.1 MB. The intro video is our own 22 KB drawing (`tools/intro`).
- No background feature polls. The time adjustments sleep until the next event, idle detection
  sleeps until the idle limit, profiles use a foreground-window event hook, and the tray-scroll
  mouse hook runs only for 10 s after the cursor was on the icon.
- The monitor worker blocks while idle and merges fast slider moves into one DDC/CI write.
- The known-displays file is saved 3 s after the last change, with one timer thread at most.
- The panel sync timer stops while the panel is hidden.
- A hidden panel web view is set to not visible and to the low WebView2 memory target.

Idle measurement on the development PC (30 s, panel hidden, release build, all
features on):

| | Rust port | Original (Electron) |
|---|---|---|
| Disk size | 5.7 MB exe + WebView2 (part of Windows) | 297 MB |
| Working set | 57–108 MB | 90 MB |
| Private memory | 227–233 MB | 221 MB |
| CPU of the app process | 0.00 s | — |

Most of the memory and the remaining idle CPU (about 0.1 s per 40 s) belong to the WebView2
processes.

## Trademarks and affiliation

Twinkle Oxide is not affiliated with or endorsed by the Twinkle Tray project, Microsoft, Apple or
any monitor maker. Product names appear only to describe compatibility. See
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## License

MIT. See [LICENSE](LICENSE), which keeps the copyright notice of the original project, and
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for the other parts and their licenses.
The software comes with no warranty. DDC/CI writes go straight to the monitor: use the app at your
own risk.
