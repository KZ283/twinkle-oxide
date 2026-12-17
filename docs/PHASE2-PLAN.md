# Phase 2 plan: the rest of the port

Status on 2026-12-17: all steps are done. This file is the plan as it was written, kept as a
record. Where a step says "now", it describes the state before that step.
Each step ended with a test and a commit.

Rules for every step:

- Read the original code first: `reference/app/src/electron.js` and the components in
  `reference/src-1.17.2/src`. Copy the behavior, not only the look.
- Security: check all IPC input in Rust. Add each new channel to `channel_allowed` for the window
  that uses it. No network code, no shell strings.
- Optimization: no polling when an OS event exists. Threads sleep when the feature is off. Measure
  idle CPU and memory after the step (with a local script; `bench/` has the benchmark).
- Cleanup: remove placeholders that the step replaces. No unused code or warnings.
- Before a push: scan the full history for personal data (see the memory notes).

## 1. Display, power and session events

The original listens for display changes, sleep and wake, lock and unlock, and the theme change.
Many later steps use these events.

- A hidden message window on its own thread: `WM_DISPLAYCHANGE`, `WM_POWERBROADCAST`
  (`PBT_APMRESUMEAUTOMATIC`, `GUID_SESSION_USER_PRESENCE`, `GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS`,
  monitor power), `WM_WTSSESSION_CHANGE` (lock and unlock), `WM_SETTINGCHANGE` (theme).
- The Debug page toggles already exist: `useWin32Event`, `useWmDisplayChangeEvent`,
  `useScMonitorPowerEvent`, `useGuidPresenceEvent`, `useGuidBrightnessEvent`, `restartOnWake`,
  `disableAutoRefresh`, `disableThemeChanges`, `disablePowerNotifications`, `reloadTray`,
  `reloadFlyout`.
- Restore the last known brightness after `wakeRestoreSeconds`, `hardwareRestoreSeconds`.
  Skip displays in `userSkipReapply`. Respect `disableOnLockScreen`.
- Test: sleep and wake, turn the monitor off and on, lock and unlock.

## 2. Startup DDC/CI method test

- Port the original test that picks `fast`, `accurate` or `no-validation`. Write
  `lastDetectedDDCCIMethod`. Run it on the monitor thread, so the tray is ready at once.
- Test: compare the result with the original (the original took 24 s; measure ours).

## 3. Hotkeys and the hotkey overlay

- Register with `RegisterHotKey` on the event thread from step 1 (or the Tauri global-shortcut
  plugin, if it supports all the original key names). Map the original accelerator names
  (`num0`, `numadd`, `Super` and others) to virtual keys.
- Actions: set, offset, cycle, turn off displays, refresh. Targets: brightness, contrast, volume,
  power state, SDR, custom VCP codes. Respect `hotkeysBreakLinkedLevels` and `hotkeyPercent`.
- Write `active` per hotkey back to the settings, so the settings window shows the true status.
  (Now it shows the status that came with the settings of the original.)
- Overlay: the original shows the panel near the tray for a short time after a hotkey. Port its
  timing.
- Security: refuse hotkey actions on unknown monitors. Limit the number of hotkeys and actions.
- Test: each action type, and a key that another app already uses (the status must say inactive).

## 4. Tray scroll

- A low-level mouse hook only while the cursor is over the tray icon area, or
  `NIN_*` notifications if they give wheel events. Do not keep a global hook all the time.
- Settings: `scrollShortcut`, `scrollShortcutAmount`, `invertScroll`, `scrollFlyoutAmount`.
- Test: scroll on the icon, and confirm the hook is not active when the feature is off.

## 5. Time-of-day adjustments

- Port SunCalc `getTimes()` to Rust (it is also in `ui/js/suncalc.js`) for "sun position" times.
- One timer thread that sleeps until the next event, not a poll. Wake it when the settings or the
  clock change, and after sleep.
- Settings: `adjustmentTimes`, `adjustmentTimeIndividualDisplays`, `adjustmentTimeAnimate`,
  `adjustmentTimeSpeed`, `checkTimeAtStartup`, the latitude and longitude.
- Tray menu: the original has "Pause time adjustments" items. Fill the `_ => {}` arm in `tray.rs`.
- Test: an event one minute ahead, the animate mode, and a sun-position event.

## 6. Idle dimming

- `GetLastInputInfo` on a timer that runs only when `detectIdleTimeEnabled` is on.
- Fullscreen check (`detectIdleCheckFullscreen`) and the media check (`detectIdleMedia`); find how
  the original detects media, then use the Windows API for it.
- Dim after `detectIdleTimeMinutes` and `detectIdleTimeSeconds`. Restore after `idleRestoreSeconds`.
- Tray menu: "Pause idle detection".
- Test: a short idle time, a video in fullscreen.

## 7. Profiles

- `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` to see the active app. No polling.
- Match `profile.path`; apply the brightness and the overlay type. Profiles with `showInMenu` go
  into the tray menu.
- Fill `get-window-history` (now it sends an empty list). Keep only the exe paths, a short list,
  in memory only.
- Test: switch between two apps with profiles.

## 8. Intro window

- Port the first-run window of the original. Make it on demand and destroy it on close, as the
  settings window does. Add its channels to `channel_allowed`.

## 9. Command-line arguments

- Port `--MonitorNum`, `--MonitorID`, `--All`, `--Set`, `--Offset`, `--VCP`, `--Overlay`, `--Panel`
  and the others. A second start passes them to the running app through the single-instance
  plugin.
- Security: parse into a typed struct, check every range, refuse unknown flags.

## 10. Apple Studio Display and UDP server (the user chose both)

- Apple Studio Display (USB HID), with the Windows HID API in place of libusb. Not tested on a
  real display yet.
- UDP server: off by default, localhost only by default, the key required, and only the settings
  window can switch it on.

## Finish (done)

- Run the benchmark again and update `bench/README.md` and the README performance section.
- Update the README status section.
