//! The UDP command server. Port of the `udp` object of electron.js. It is off by default.
//!
//! Security, stricter than the original:
//! - It listens on 127.0.0.1. Only with "udpRemote" on does it listen on all interfaces.
//! - Every message must carry the UDP key (a random UUID v4). The key check takes the same time
//!   for each wrong key, and a message with a wrong key gets no answer, so the server cannot be
//!   used to amplify traffic or to guess the key.
//! - Messages are at most 4 KB, and at most 20 messages each second are handled.
//! - Only the settings window can switch the server on (see `filter_settings`).
//!
//! The commands are those of the command pipe (`cli::handle_client_message`).

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{json, Map, Value};

use crate::app::{app as get_app, App};
use crate::util::truthy;

const DEFAULT_PORT: u16 = 14715;
const MAX_MESSAGE: usize = 4096;
const MAX_PER_SECOND: u32 = 20;

struct Server {
    stop: Arc<AtomicBool>,
    port: u16,
    thread: Option<thread::JoinHandle<()>>,
}

static SERVER: Mutex<Option<Server>> = Mutex::new(None);
/// One `apply` at a time: two at once could both bind a socket and lose one of them.
static APPLY: Mutex<()> = Mutex::new(());

/// Start, stop or restart the server to match the settings.
pub fn apply(a: &App) {
    let _one = APPLY.lock();
    stop();
    let s = a.settings.get();
    if s["udpEnabled"] != Value::Bool(true) {
        return;
    }
    let port = s["udpPortStart"]
        .as_f64()
        .or_else(|| s["udpPortStart"].as_str().and_then(|t| t.trim().parse().ok()))
        .filter(|p| (1.0..=65535.0).contains(p))
        .map(|p| p as u16)
        .unwrap_or(DEFAULT_PORT);
    start(a, port, truthy(s.get("udpRemote")));
}

fn start(a: &App, port: u16, remote: bool) {
    let ip = if remote { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
    // Bind to the default port, or to one of two others as the original does.
    let candidates = [Some(port), port.checked_add(13137), port.checked_add(1603)];
    let Some(socket) = candidates.into_iter().flatten().find_map(|p| UdpSocket::bind((ip, p)).ok()) else {
        crate::dlog!("udp", "could not bind a port");
        // Clear the old active port. Otherwise `--UDP --List` sends the key to the program
        // that holds that port now.
        let mut s = Map::new();
        s.insert("udpPortActive".into(), json!(0));
        a.write_settings(s, false, false);
        a.send_settings();
        return;
    };
    let Ok(local) = socket.local_addr() else { return };
    crate::dlog!("udp", "listening at {local}");
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let thread = thread::Builder::new().name("udp".into()).spawn(move || serve(socket, flag)).ok();
    *SERVER.lock() = Some(Server { stop, port: local.port(), thread });
    let mut s = Map::new();
    s.insert("udpPortActive".into(), json!(local.port()));
    a.write_settings(s, false, false);
    a.send_settings();
}

/// Stop the server. A packet to its own port wakes the blocked receive, so the thread ends
/// without a poll timer. Wait for the thread, so that a restart can bind the same port.
pub fn stop() {
    let Some(mut server) = SERVER.lock().take() else { return };
    server.stop.store(true, Ordering::SeqCst);
    if let Ok(s) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
        let _ = s.send_to(&[0], (Ipv4Addr::LOCALHOST, server.port));
    }
    if let Some(t) = server.thread.take() {
        if t.thread().id() != thread::current().id() {
            let _ = t.join();
        }
    }
    crate::dlog!("udp", "stopped");
}

fn serve(socket: UdpSocket, stop: Arc<AtomicBool>) {
    let mut buf = vec![0u8; MAX_MESSAGE + 1];
    let mut window = Instant::now();
    let mut count = 0u32;
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf) else {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            continue;
        };
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if window.elapsed() >= Duration::from_secs(1) {
            window = Instant::now();
            count = 0;
        }
        count += 1;
        if count > MAX_PER_SECOND || n > MAX_MESSAGE {
            continue;
        }
        let Ok(message) = std::str::from_utf8(&buf[..n]) else { continue };
        if let Some(response) = handle(get_app(), message, from) {
            let _ = socket.send_to(response.as_bytes(), from);
        }
    }
}

/// Compare two byte strings in a time that does not depend on where they differ.
fn same_key(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// True for a key that nobody can guess at 20 tries each second: at least 32 printable
/// ASCII characters, as the UUID v4 that the app makes. A short key typed into the
/// settings file (for example "1234") is not used; the app makes a new key at start.
pub fn is_strong_key(key: &Value) -> bool {
    key.as_str().is_some_and(|k| (32..=128).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_graphic()))
}

/// Check the key, then run the command. None means: send no answer.
fn handle(a: &App, message: &str, from: SocketAddr) -> Option<String> {
    let data: Value = serde_json::from_str(message).ok()?;
    let key = data.get("key").and_then(Value::as_str).unwrap_or("");
    let expected = a.settings.get_key("udpKey");
    let expected = expected.as_str().filter(|_| is_strong_key(&expected))?;
    if !same_key(key.as_bytes(), expected.as_bytes()) {
        crate::dlog!("udp", "refused a message with a wrong key from {from}");
        return None;
    }
    crate::dlog!("udp", "command from {from}");
    Some(crate::cli::handle_client_message(a, message))
}

/// `udpSendCommand()`: send one command to the UDP server of a running app (for `--UDP --List`).
pub fn send_command(port: u16, key: &str, kind: &str) -> Option<String> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    socket.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    let message = json!({ "type": kind, "data": false, "key": key }).to_string();
    socket.send_to(message.as_bytes(), (Ipv4Addr::LOCALHOST, port)).ok()?;
    let mut buf = vec![0u8; 65536];
    let (n, _) = socket.recv_from(&mut buf).ok()?;
    String::from_utf8(buf[..n].to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_compare_exactly() {
        assert!(same_key(b"abc", b"abc"));
        assert!(!same_key(b"abc", b"abd"));
        assert!(!same_key(b"abc", b"abcd"));
        assert!(!same_key(b"", b"a"));
    }

    #[test]
    fn short_or_odd_keys_are_weak() {
        assert!(is_strong_key(&json!(crate::util::new_uuid())));
        assert!(!is_strong_key(&json!("1234")));
        assert!(!is_strong_key(&json!("")));
        assert!(!is_strong_key(&json!(null)));
        assert!(!is_strong_key(&json!(12345678901234567890u64)));
        assert!(!is_strong_key(&json!(format!("{} {}", "a".repeat(20), "b".repeat(20)))));
        assert!(!is_strong_key(&json!("k".repeat(129))));
    }
}
