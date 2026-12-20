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

3 runs of 20 rounds. Each value is the median over the runs of the per-run median.

- Original: 2026-12-16. Raw data: [`results/results-2026-12-16.json`](results/results-2026-12-16.json).
- Rust port, refresh and DDC/CI rows: 2026-12-20, after the DDC/CI pacing change, with 300 ms of
  idle time before each timed round. Raw data:
  [`results/results-2026-12-20-rust.json`](results/results-2026-12-20-rust.json).
  The other Rust rows are from 2026-12-16 (that code did not change).

Test PC: AMD Ryzen 5 7500F (6 cores, 12 threads), 16 GB, Windows 11 Home 10.0.26300, one
DDC/CI monitor (HDR on), rustc 1.100.1. `preferredDDCCIMethod` is `accurate`.

| Test | Original (Electron) | Rust port | Rust is |
|---|---:|---:|---:|
| Monitor backend start | 85.01 ms | 0.11 ms | 800x faster |
| First full refresh (cold) | 4,589.68 ms | 2,460.93 ms | 1.9x faster |
| Refresh when the panel opens | 170.53 ms | 56.79 ms | 3.0x faster |
| Full refresh | 423.42 ms | 272.05 ms | 1.6x faster |
| DDC/CI brightness read | 93.02 ms | 56.62 ms | 1.6x faster |
| DDC/CI brightness write + read back | 155.05 ms | 118.97 ms | 1.3x faster |
| Parse a capabilities string | 8.80 µs | 4.33 µs | 2.0x faster |
| Parse settings.json (3.4 KB) | 4.12 µs | 11.20 µs | 2.7x slower |

### 1.0.1 against this version (Rust port only)

| Test | 1.0.1 | Now |
|---|---:|---:|
| Full refresh, `preferredDDCCIMethod` `fast` (back to back) | 2,313 ms | 387 ms |
| Full refresh, `accurate` (back to back) | 327.81 ms | 263.47 ms |
| Refresh when the panel opens | 78.33 ms | 56.79 ms |
| DDC/CI brightness read | 77.53 ms | 56.62 ms |
| DDC/CI brightness write + read back | 139.55 ms | 118.97 ms |

The 1.0.1 values for `fast` are from one run on 2026-12-20, the others from 2026-12-16 (back to
back). 1.0.1 sleeps `checkVCPWaitMS` inside each read, so idle time before a round does not
shorten its times. The new values in the last 3 rows use the 300 ms gap. Back to back, they stay
at about 78 ms and 140 ms, because each round then waits for the gap of the round before it.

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
  The biggest gain is in the refresh when the panel opens: 170 ms to 57 ms.
- **`checkVCPWaitMS`.** Both apps keep a 20 ms gap after each DDC/CI read before the next
  DDC/CI command. The original sleeps for this gap inside the read. The Rust port starts the gap
  after the read and makes only the next DDC/CI command wait for the rest of it. The monitor gets
  the same gap, but the reply, the WMI and HDR steps and the next screen update do not wait.
  When the commands come back to back (as in a back-to-back test), the time is the same.
- **DDC/CI read and write.** The monitor sets the speed here. A DDC/CI transfer over I²C takes
  tens of milliseconds. Without the 20 ms wait, a read takes 57 ms in place of 93 ms.
- **The "fast" DDC/CI method.** 1.0.1 read the capabilities string of the monitor again over I²C
  in each full refresh (for the input source, VCP 0x60), because it did not look in its own
  cache. That cost about 2 s for each full refresh on the test PC. The port now uses the cached
  string, as the "accurate" method always did, and reads VCP 0x60 one time, not two times.
- **Capabilities parsing.** The first port was a line-by-line copy of the JavaScript and was
  slower than V8 (19.7 µs). The parser now works on bytes, with the same output as the original
  (a unit test compares it with the output of the original parser in
  [`capabilities.expected.json`](capabilities.expected.json)).
- **Settings parsing is slower in Rust.** V8's `JSON.parse` is very fast. The Rust port parses
  into `serde_json::Value` with `preserve_order`, so that the key order of the settings file does
  not change. The app parses this file once at start, so 11 µs has no effect on use.
- **`opt-level`.** Compared with `opt-level = "s"`, level 3 parsed about 30–45% faster and
  made the exe 1.3 MB larger (4.3 MB to 5.6 MB, measured on an early build with fewer features).
  The port uses level 3. The release exe of 1.0.1 is 5.7 MB.
  A test on 2026-12-20 with `opt-level = "s"` for the dependencies only (Tauri, serde_json and the
  others) made the exe 207 KB smaller (5,950,976 to 5,743,616 bytes, 3.5%). That is too small a
  gain for slower JSON code, so the profile did not change.

## Run the tests

Caution: the tests write the current brightness back to each DDC/CI monitor and read it many
times. The brightness does not change. Close other monitor tools before a run.

Requirements: the original Twinkle Tray installed for the current user, and the Rust toolchain.

```powershell
powershell -ExecutionPolicy Bypass -File bench\run.ps1 -Rounds 20 -Runs 3 -GapMs 300
```

`-GapMs` is the idle time before each timed round (default 300). Use `-GapMs 0` for back-to-back
rounds, as in the 2026-12-16 run. The script saves `bench/results/results-<date>.json` and prints the table. To print the table
again from a saved file:

```powershell
powershell -ExecutionPolicy Bypass -File bench\summary.ps1 bench\results\results-2026-12-16.json
```

Files:

- [`original/bench-original.js`](original/bench-original.js): drives the original `Monitors.js`.
- [`../src-tauri/examples/bench.rs`](../src-tauri/examples/bench.rs): drives the Rust backend.
- [`capabilities.txt`](capabilities.txt): a sample MCCS capabilities string (not from a real
  monitor).
