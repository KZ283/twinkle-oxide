# Speed comparison: original Twinkle Tray and the Rust port

The tests run the same operations on the monitor backend of each app:

- **Original:** the installed Twinkle Tray 1.17.2. The harness starts the original `Monitors.js`
  in the original Electron runtime (Electron 39.2.7, Node 22.21.1, V8 14.2), with
  `child_process.fork()`, as the original `electron.js` does.
- **Rust port:** the `MonitorThread` of this repository, release build (`opt-level = 3`, LTO).

Both harnesses send the same messages (`refreshMonitors`, `getVCP`, `brightness`) and use the same
`settings.json`. The time includes the message round trip in each app: a process pipe for the
original, a thread channel for the Rust port.

## Results

Date: 2026-12-16. 3 runs of 20 rounds. Each value is the median over the runs of the per-run
median. Raw data: [`results/results-2026-12-16.json`](results/results-2026-12-16.json).

Test PC: AMD Ryzen 5 7500F (6 cores, 12 threads), 16 GB, Windows 11 Home 10.0.26300, one
DDC/CI monitor (HDR on), rustc 1.100.1.

| Test | Original (Electron) | Rust port | Rust is |
|---|---:|---:|---:|
| Monitor backend start | 85.01 ms | 0.11 ms | 800x faster |
| First full refresh (cold) | 4,589.68 ms | 2,518.84 ms | 1.8x faster |
| Refresh when the panel opens | 170.53 ms | 78.33 ms | 2.2x faster |
| Full refresh | 423.42 ms | 327.81 ms | 1.3x faster |
| DDC/CI brightness read | 93.02 ms | 77.53 ms | 1.2x faster |
| DDC/CI brightness write + read back | 155.05 ms | 139.55 ms | 1.1x faster |
| Parse a capabilities string | 8.80 µs | 4.33 µs | 2.0x faster |
| Parse settings.json (3.4 KB) | 4.12 µs | 11.20 µs | 2.7x slower |

### Whole app, idle, panel hidden

| | Original (Electron) | Rust port |
|---|---:|---:|
| Size on disk | 297 MB | 5.7 MB exe (WebView2 is part of Windows) |
| Working set | 90 MB | 57–108 MB |
| Private memory | 221 MB | 227 MB |

Most of the memory of the Rust port belongs to the WebView2 processes of the panel.

## What the numbers mean

- **Backend start.** The original starts a new Node.js process and loads its native modules.
  The Rust port starts one thread. Caution: the original also runs a DDC/CI method test at start
  when `preferredDDCCIMethod` is `auto`. With that test, its backend start took **24,174 ms**.
  The table uses the original without the test. The Rust port now runs the same test on its
  monitor thread: 2,287 ms for "accurate" and 2,407 ms for "fast" on the test PC (from the app
  log, one run).
- **Refreshes.** The Rust port does the same Win32, WMI and DDC/CI calls, but without the
  JavaScript layer and without the JSON copies between processes.
  The biggest gain is in the refresh when the panel opens: 170 ms to 78 ms.
- **DDC/CI read and write.** The monitor sets the speed here. A DDC/CI transfer over I²C takes
  tens of milliseconds, and both apps wait 20 ms after each read (`checkVCPWaitMS`). So the gain
  is small: about 15 ms for each operation.
- **Capabilities parsing.** The first port was a line-by-line copy of the JavaScript and was
  slower than V8 (19.7 µs). The parser now works on bytes, with the same output as the original
  (a unit test compares it with the output of the original parser in
  [`capabilities.expected.json`](capabilities.expected.json)).
- **Settings parsing is slower in Rust.** V8's `JSON.parse` is very fast. The Rust port parses
  into `serde_json::Value` with `preserve_order`, so that the key order of the settings file does
  not change. The app parses this file once at start, so 11 µs has no effect on use.
- **`opt-level`.** Compared with `opt-level = "s"`, level 3 parsed about 30–45% faster and
  made the exe 1.3 MB larger (4.3 MB to 5.6 MB, measured at the end of phase 1). The port uses
  level 3. With all phase 2 features, the exe is 7.0 MB (5.7 MB in 1.0.0, with the smaller intro video).

## Run the tests

Caution: the tests write the current brightness back to each DDC/CI monitor and read it many
times. The brightness does not change. Close other monitor tools before a run.

Requirements: the original Twinkle Tray installed for the current user, and the Rust toolchain.

```powershell
powershell -ExecutionPolicy Bypass -File bench\run.ps1 -Rounds 20 -Runs 3
```

The script saves `bench/results/results-<date>.json` and prints the table. To print the table
again from a saved file:

```powershell
powershell -ExecutionPolicy Bypass -File bench\summary.ps1 bench\results\results-2026-12-16.json
```

Files:

- [`original/bench-original.js`](original/bench-original.js): drives the original `Monitors.js`.
- [`../src-tauri/examples/bench.rs`](../src-tauri/examples/bench.rs): drives the Rust backend.
- [`capabilities.txt`](capabilities.txt): a sample MCCS capabilities string (not from a real
  monitor).
