//! Command-line arguments and the command pipe. Port of handleCommandLine(), the named pipe
//! server and handleClientMessage() of electron.js, and processArgs() and
//! handleProcessedArgs() of Utils.js.
//!
//! A second start sends its arguments to the running app (single-instance plugin). Before
//! that, it prints the help, "OK" or the display list (`--List`) to the console it was
//! started from.
//!
//! Security: the arguments are parsed into a typed struct, and every value has a range.
//! The pipe accepts no remote clients, and only the same user and SYSTEM can open it.
//! The pipe name is not the name of the original, so both apps can run at the same time.

use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, LocalFree, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};

use crate::app::{app as get_app, App};
use crate::backend::{parse_int_js, Cmd};
use crate::util::{hwid_str, min_max};

const PIPE_NAME: PCWSTR = w!(r"\\.\pipe\twinkle-oxide\cmds");
/// Only SYSTEM and the owner (the user who started the app) may open the pipe.
const PIPE_SDDL: PCWSTR = w!("D:P(A;;GA;;;SY)(A;;GA;;;OW)");
const MAX_PIPE_INSTANCES: u32 = 4;
const MAX_REQUEST: usize = 4096;
const MAX_RESPONSE: usize = 1 << 20;
const MAX_MONITOR_NUM: usize = 64;
const MAX_ID_LEN: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Set,
    Offset,
}

/// `processArgs()`: the flags of one command line.
#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub list: bool,
    pub use_udp: bool,
    pub monitor_num: Option<usize>,
    pub monitor_id: Option<String>,
    pub all: bool,
    pub brightness: Option<(f64, Kind)>,
    pub use_time: bool,
    pub vcp: Option<(u32, u32)>,
    pub overlay: bool,
    pub panel: bool,
    /// A flag of this app was on the command line, also one with a bad value.
    pub seen: bool,
}

impl Args {
    /// True when the command line has a flag of this app.
    pub fn any(&self) -> bool {
        self.seen
    }
}

/// JavaScript `Number()` for an argument value. Empty or bad text gives None.
fn js_number(s: &str) -> Option<f64> {
    let s = s.trim().trim_matches('"');
    if s.is_empty() {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Parse the arguments (without the program path). Unknown flags do nothing.
pub fn parse<I: IntoIterator<Item = S>, S: AsRef<str>>(argv: I) -> Args {
    let mut a = Args::default();
    for raw in argv {
        let arg = raw.as_ref().to_lowercase();
        if !arg.starts_with("--") {
            continue;
        }
        let known = ["--udp", "--list", "--monitornum=", "--monitorid=", "--set=", "--offset=", "--usetime", "--vcp=", "--overlay", "--panel"];
        if arg == "--all" || known.iter().any(|k| arg.starts_with(k)) {
            a.seen = true;
        }
        if arg.starts_with("--udp") {
            a.use_udp = true;
        } else if arg.starts_with("--list") {
            a.list = true;
        } else if let Some(v) = arg.strip_prefix("--monitornum=") {
            a.monitor_num = js_number(v).filter(|n| n.fract() == 0.0 && *n >= 1.0 && *n <= MAX_MONITOR_NUM as f64).map(|n| n as usize);
        } else if let Some(v) = arg.strip_prefix("--monitorid=") {
            let v = v.trim_matches('"');
            a.monitor_id = (!v.is_empty() && v.len() <= MAX_ID_LEN).then(|| v.to_string());
        } else if arg == "--all" {
            a.all = true;
        } else if let Some(v) = arg.strip_prefix("--set=") {
            a.brightness = js_number(v).map(|n| (n.clamp(0.0, 100.0), Kind::Set));
        } else if let Some(v) = arg.strip_prefix("--offset=") {
            a.brightness = js_number(v).map(|n| (n.clamp(-100.0, 100.0), Kind::Offset));
        } else if arg.starts_with("--usetime") {
            a.use_time = true;
        } else if let Some(v) = arg.strip_prefix("--vcp=") {
            let v = v.replace('"', "");
            a.vcp = v.split_once(':').and_then(|(c, val)| {
                let code = parse_int_js(c.trim()).filter(|c| *c <= 0xFF)?;
                let value = parse_int_js(val.trim()).filter(|v| *v <= 0xFFFF)?;
                Some((code, value))
            });
        } else if arg.starts_with("--overlay") {
            a.overlay = true;
        } else if arg.starts_with("--panel") {
            a.panel = true;
        }
    }
    a
}

/// The hardware ID as the monitor thread names a display.
/// A value as JavaScript prints it in a template string: strings without quotes, 40.0 as 40.
fn js_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) if n.as_f64().is_some_and(|f| f.fract() == 0.0 && f.abs() < 1e15) => {
            format!("{}", n.as_f64().unwrap_or(0.0) as i64)
        }
        v => v.to_string(),
    }
}

/// `findMonitor()`: the first display whose ID contains the text (case ignored).
fn find_monitor(a: &App, search: &str) -> Option<Value> {
    let search = search.to_lowercase();
    a.monitors.lock().iter().find(|(id, _)| id.to_lowercase().contains(&search)).map(|(_, m)| m.clone())
}

/// `handleCommandLine()`: run the flags of a second start in this app.
pub fn handle_command_line(a: &App, argv: &[String]) {
    let args = parse(argv.iter().skip(1));
    if !args.any() {
        return;
    }
    enum Target {
        All,
        One(Value),
    }
    let mut target = None;
    if let Some(n) = args.monitor_num {
        target = a.monitors.lock().values().nth(n - 1).cloned().map(Target::One);
    }
    if let Some(id) = &args.monitor_id {
        target = find_monitor(a, id).map(Target::One);
    }
    if args.all {
        target = Some(Target::All);
    }
    if args.overlay && !crate::panel::is_visible() {
        crate::panel::overlay_start(a);
    }
    if args.panel && !crate::panel::is_visible() {
        crate::panel::toggle_tray(a, true);
    }
    if let (Some(t), Some((level, kind))) = (&target, args.brightness) {
        match t {
            Target::All => a.update_all_brightness(level, if kind == Kind::Set { "set" } else { "offset" }),
            Target::One(m) => {
                let cur = m["brightness"].as_f64().unwrap_or(50.0);
                let new = min_max(if kind == Kind::Set { level } else { cur + level }, 0.0, 100.0);
                a.update_brightness_throttle(m["id"].clone(), new, true, true, json!("brightness"));
            }
        }
    }
    if let (Some(t), Some((code, value))) = (&target, args.vcp) {
        let monitors: Vec<String> = match t {
            Target::All => a.monitors.lock().values().map(hwid_str).collect(),
            Target::One(m) => vec![hwid_str(m)],
        };
        for monitor in monitors {
            a.thread.send(Cmd::Vcp { monitor, code, value: value as f64 });
        }
    }
    if args.use_time {
        crate::schedule::apply_event_now(a, true, false);
    }
}

// ------------------------------------------------------------------ second start

const HELP: &str = "
\x1b[36m--List\x1b[0m
List all displays.

\x1b[36m--MonitorNum\x1b[0m
Select monitor by number. Starts at 1.
\x1b[2mExample: --MonitorNum=2\x1b[0m

\x1b[36m--MonitorID\x1b[0m
Select monitor by internal ID. Partial or whole matches accepted.
\x1b[2mExample: --MonitorID=\"UID2353\"\x1b[0m

\x1b[36m--All\x1b[0m
Flag to update all monitors.
\x1b[2mExample: --All\x1b[0m

\x1b[36m--Set\x1b[0m
Set brightness percentage.
\x1b[2mExample: --Set=95\x1b[0m

\x1b[36m--Offset\x1b[0m
Adjust brightness percentage.
\x1b[2mExample: --Offset=-20\x1b[0m

\x1b[36m--UseTime\x1b[0m
Adjust brightness using Time of Day Adjustments.
\x1b[2mExample: --UseTime\x1b[0m

\x1b[36m--VCP\x1b[0m
Send a specific DDC/CI VCP code and value instead of brightness. The first part is the VCP code (decimal or hexadecimal), and the second is the value.
\x1b[2mExample: --VCP=\"0xD6:5\"\x1b[0m

\x1b[36m--Overlay\x1b[0m
Flag to show brightness levels in the overlay
\x1b[2mExample: --Overlay\x1b[0m

\x1b[36m--Panel\x1b[0m
Flag to show brightness levels in the panel
\x1b[2mExample: --Panel\x1b[0m
";

/// `handleProcessedArgs()`: the text that a second start prints.
fn second_start_output(args: &Args, list: impl FnOnce() -> Option<String>) -> String {
    if args.panel {
        return "Showing panel".into();
    }
    if args.list {
        let displays: Value = list().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let mut out = String::new();
        for d in displays.as_object().map(|m| m.values().collect::<Vec<_>>()).unwrap_or_default() {
            let field = |k: &str| match &d[k] {
                Value::Null => "undefined".into(),
                v => js_display(v),
            };
            out.push_str(&format!(
                "\n\x1b[36mMonitorNum:\x1b[0m {}\n\x1b[36mMonitorID:\x1b[0m {}\n\x1b[36mName:\x1b[0m {}\n\x1b[36mBrightness:\x1b[0m {}\n\x1b[36mType:\x1b[0m {}\n",
                field("num"),
                field("key"),
                field("name"),
                field("brightness"),
                field("type")
            ));
        }
        return out;
    }
    let mut out = String::new();
    if !(args.monitor_id.is_some() || args.monitor_num.is_some() || args.all || args.use_time) {
        out.push_str("\x1b[41mMissing monitor argument.\x1b[0m\n");
    }
    if args.brightness.is_none() && args.vcp.is_none() && !args.use_time {
        out.push_str("\x1b[41mMissing brightness argument.\x1b[0m\n");
    }
    if out.is_empty() {
        "OK".into()
    } else {
        out.push_str("\nSupported args:\n");
        out.push_str(HELP);
        out
    }
}

/// Call before the app starts. When another instance runs and the command line has flags,
/// print the result to the console that started this process. The single-instance plugin
/// then sends the flags to the running app and ends this process.
pub fn pre_start() {
    let args = parse(std::env::args().skip(1));
    if !args.any() {
        return;
    }
    let Some(pipe) = open_pipe() else { return }; // The first instance ignores the flags.
    let text = second_start_output(&args, || {
        if args.use_udp {
            // `--UDP`: ask the UDP server with the port and key from the settings file.
            let s: Value = std::fs::read_to_string(crate::settings::settings_path())
                .ok()
                .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{FEFF}')).ok())
                .unwrap_or(Value::Null);
            // Send the key only to a server that is on. Otherwise another program can hold the port.
            if s["udpEnabled"] != Value::Bool(true) {
                return None;
            }
            // Port 0: the server could not bind a port.
            let port = s["udpPortActive"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0)?;
            crate::udp::send_command(port, s["udpKey"].as_str()?, "list")
        } else {
            pipe_request(pipe, br#"{"type":"list"}"#)
        }
    });
    unsafe {
        let _ = CloseHandle(pipe);
        // A GUI process has no console. Use the console of the shell that started it.
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    println!("{text}");
}

/// Open the pipe of a running instance. The flags stop the server from acting as this user.
/// Pipe names are shared by all users, so check that this user's process serves the pipe.
fn open_pipe() -> Option<HANDLE> {
    let pipe = unsafe {
        CreateFileW(
            PIPE_NAME,
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(SECURITY_SQOS_PRESENT.0 | SECURITY_IDENTIFICATION.0),
            None,
        )
        .ok()?
    };
    if server_is_same_user(pipe) {
        Some(pipe)
    } else {
        unsafe {
            let _ = CloseHandle(pipe);
        }
        None
    }
}

/// The SID bytes of the user that runs `process`.
fn process_user_sid(process: HANDLE) -> Option<Vec<u8>> {
    use windows::Win32::Security::{GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        // u64 items give the alignment that TOKEN_USER needs.
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let ok = (len as usize) >= std::mem::size_of::<TOKEN_USER>()
            && GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len).is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let sid = (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid;
        let n = GetLengthSid(sid) as usize;
        Some(std::slice::from_raw_parts(sid.0 as *const u8, n).to_vec())
    }
}

fn server_is_same_user(pipe: HANDLE) -> bool {
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let mut pid = 0u32;
        if GetNamedPipeServerProcessId(pipe, &mut pid).is_err() {
            return false;
        }
        let Ok(server) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let theirs = process_user_sid(server);
        let _ = CloseHandle(server);
        theirs.is_some() && theirs == process_user_sid(GetCurrentProcess())
    }
}

fn pipe_request(pipe: HANDLE, request: &[u8]) -> Option<String> {
    unsafe {
        WriteFile(pipe, Some(request), None, None).ok()?;
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let mut n = 0u32;
            if ReadFile(pipe, Some(&mut buf), Some(&mut n), None).is_err() || n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > MAX_RESPONSE {
                return None;
            }
        }
        String::from_utf8(out).ok()
    }
}

// ------------------------------------------------------------------ pipe server

/// Start the command pipe server.
pub fn start_pipe_server() {
    thread::Builder::new().name("pipe".into()).spawn(serve).expect("could not start the pipe thread");
}

fn serve() {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(PIPE_SDDL, SDDL_REVISION_1, &mut sd, None) }.is_err() {
        return;
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let mut first = true;
    let mut failures = 0u32;
    loop {
        let open_mode = if first { PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_DUPLEX };
        let pipe = unsafe {
            CreateNamedPipeW(
                PIPE_NAME,
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                MAX_PIPE_INSTANCES,
                64 * 1024,
                MAX_REQUEST as u32,
                0,
                Some(&sa),
            )
        };
        if pipe.is_invalid() {
            if first {
                // Another process holds the name: do not serve a pipe that is not ours.
                break;
            }
            // All instances are busy. Wait and try again: never stop the server for good.
            // The wait gets longer while the instances stay busy (at most 10 s).
            failures = (failures + 1).min(10);
            thread::sleep(Duration::from_secs(failures.into()));
            continue;
        }
        first = false;
        failures = 0;
        let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok() || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if !connected {
            unsafe {
                let _ = CloseHandle(pipe);
            }
            continue;
        }
        let raw = pipe.0 as usize;
        thread::spawn(move || serve_client(HANDLE(raw as *mut _)));
    }
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
}

fn serve_client(pipe: HANDLE) {
    unsafe {
        let mut buf = vec![0u8; MAX_REQUEST];
        let mut n = 0u32;
        if ReadFile(pipe, Some(&mut buf), Some(&mut n), None).is_ok() && n > 0 {
            let message = String::from_utf8_lossy(&buf[..n as usize]).to_string();
            let response = handle_client_message(get_app(), &message);
            let _ = WriteFile(pipe, Some(response.as_bytes()), None, None);
            let _ = FlushFileBuffers(pipe);
        }
        let _ = DisconnectNamedPipe(pipe);
        let _ = CloseHandle(pipe);
    }
}

/// `determineVCP()`
fn determine_vcp(vcp: &str) -> Option<u32> {
    match vcp {
        "brightness" => Some(0x10),
        "contrast" => Some(0x12),
        "power" => Some(0xD6),
        "volume" => Some(0x62),
        other => parse_int_js(other).filter(|c| *c <= 0xFF),
    }
}

/// `handleClientMessage()` for the pipe. The answer is the text the original sends.
pub(crate) fn handle_client_message(a: &App, message: &str) -> String {
    let result = (|| -> Option<Value> {
        let data: Value = serde_json::from_str(message).ok()?;
        let kind = data.get("type")?.as_str()?;
        let s = |k: &str| data.get(k).and_then(Value::as_str).map(str::to_string);
        match kind {
            "list" => Some(Value::String(serde_json::to_string(&*a.monitors.lock()).ok()?)),
            "get" => {
                let monitor = find_monitor(a, &s("monitor")?)?;
                let property = s("property")?;
                if property == "vcp" {
                    let code = match &data["code"] {
                        Value::Number(n) => n.as_u64().map(|c| c as u32),
                        Value::String(t) => parse_int_js(t),
                        _ => None,
                    }
                    .filter(|c| *c <= 0xFF)?;
                    return Some(a.thread.get_vcp(&hwid_str(&monitor), code));
                }
                monitor_property(&monitor, &property)
            }
            "set" | "setvcp" => {
                let target = s("monitor")?;
                let vcp = s("vcp")?;
                let value = match &data["value"] {
                    Value::Number(n) => n.as_f64(),
                    Value::String(t) => js_number(t).map(f64::trunc),
                    _ => None,
                }?;
                let mode = s("mode").unwrap_or_else(|| "set".into());
                if target == "all" {
                    a.update_all_brightness(value.clamp(-100.0, 100.0), if mode == "offset" { "offset" } else { "set" });
                    return Some(Value::Bool(true));
                }
                let monitor = find_monitor(a, &target)?;
                if vcp == "brightness" {
                    let cur = monitor["brightness"].as_f64().unwrap_or(50.0);
                    let new = min_max(if mode != "offset" { value } else { cur + value }, 0.0, 100.0);
                    a.update_brightness_throttle(monitor["id"].clone(), new, true, true, json!("brightness"));
                } else {
                    let code = determine_vcp(&vcp)?;
                    a.thread.send(Cmd::Vcp { monitor: hwid_str(&monitor), code, value: value.clamp(0.0, 65535.0) });
                }
                None
            }
            "checktime" => {
                crate::schedule::apply_event_now(a, true, false);
                None
            }
            "refresh" => {
                a.refresh_monitors_async(true, true);
                None
            }
            _ => None,
        }
    })();
    match result {
        Some(v) => js_display(&v),
        None => "undefined".into(),
    }
}

/// `getMonitorProperty()`
fn monitor_property(m: &Value, property: &str) -> Option<Value> {
    let feature = |name: &str, idx: usize| m["features"].get(name).and_then(|f| f.get(idx)).cloned().unwrap_or(json!(-1));
    Some(match property {
        "brightness" => m["brightness"].clone(),
        "maxbrightness" => m["brightnessMax"].clone(),
        "rawbrightness" => m["brightnessRaw"].clone(),
        "brightnesstype" => m["brightnessType"].clone(),
        "id" => m["id"].clone(),
        "key" => m["key"].clone(),
        "name" => m["name"].clone(),
        "hwid" => Value::String(hwid_str(m)),
        "type" => m["type"].clone(),
        "connector" => m["connector"].clone(),
        "serial" => m["serial"].clone(),
        "order" => m["order"].clone(),
        "contrast" => feature("0x12", 0),
        "maxcontrast" => feature("0x12", 1),
        "powerstate" => feature("0xD6", 0),
        "maxpowerstate" => feature("0xD6", 1),
        "volume" => feature("0x62", 0),
        "maxvolume" => feature("0x62", 1),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_parse_like_the_original() {
        let a = parse(["--MonitorNum=2", "--Offset=-30", "--Overlay"]);
        assert_eq!(a.monitor_num, Some(2));
        assert_eq!(a.brightness, Some((-30.0, Kind::Offset)));
        assert!(a.overlay);
        let a = parse(["--All", "--Set=150"]);
        assert!(a.all);
        assert_eq!(a.brightness, Some((100.0, Kind::Set)));
        let a = parse(["--MonitorID=\"UID2353\"", "--VCP=\"0xD6:5\""]);
        assert_eq!(a.monitor_id.as_deref(), Some("uid2353"));
        assert_eq!(a.vcp, Some((0xD6, 5)));
    }

    #[test]
    fn bad_values_are_refused() {
        assert_eq!(parse(["--MonitorNum=0"]).monitor_num, None);
        assert_eq!(parse(["--MonitorNum=1000"]).monitor_num, None);
        assert_eq!(parse(["--MonitorNum=1.5"]).monitor_num, None);
        assert_eq!(parse(["--Set=abc"]).brightness, None);
        assert_eq!(parse(["--VCP=0x1FF:5"]).vcp, None);
        assert_eq!(parse(["--VCP=0x10:70000"]).vcp, None);
        assert_eq!(parse(["--MonitorID="]).monitor_id, None);
        assert!(!parse(["--allx", "--unknown", "plain"]).any());
        assert!(parse(["--Set=abc"]).any());
    }

    #[test]
    fn second_start_prints_help_or_ok() {
        assert_eq!(second_start_output(&parse(["--All", "--Set=50"]), || None), "OK");
        let help = second_start_output(&parse(["--Set=50"]), || None);
        assert!(help.contains("Missing monitor argument"));
        assert!(help.contains("--MonitorNum"));
        let list = second_start_output(&parse(["--List"]), || {
            Some(r#"{"a":{"num":1,"key":"k","name":"N","brightness":40.0,"type":"ddcci"}}"#.into())
        });
        assert!(list.contains("MonitorNum:\x1b[0m 1"));
        assert!(list.contains("Brightness:\x1b[0m 40"));
    }

    #[test]
    fn pipe_messages_are_checked() {
        assert_eq!(determine_vcp("power"), Some(0xD6));
        assert_eq!(determine_vcp("0x1FF"), None);
        let m = json!({ "brightness": 40, "hwid": ["a", "b", "c"], "features": { "0x12": [50, 100] } });
        assert_eq!(monitor_property(&m, "hwid"), Some(json!("a#b#c")));
        assert_eq!(monitor_property(&m, "maxcontrast"), Some(json!(100)));
        assert_eq!(monitor_property(&m, "volume"), Some(json!(-1)));
        assert_eq!(monitor_property(&m, "bad"), None);
    }
}
