//! "Open at login": the HKCU Run key. The original used the value name
//! 'electron.app.Twinkle Tray'. This port uses its own name, so both can live side by side.

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

use crate::util::wide;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Twinkle Oxide";
/// The value name before the rename. It is removed, so the app does not start twice.
const OLD_VALUE_NAME: &str = "Twinkle Tray (Rust)";

pub fn update_startup_option(open_at_login: bool) {
    // Debug builds run from target\debug: do not register them.
    if cfg!(debug_assertions) {
        return;
    }
    // Each settings change calls this. Write the registry only when the value changes.
    static LAST: parking_lot::Mutex<Option<bool>> = parking_lot::Mutex::new(None);
    let mut last = LAST.lock();
    if *last == Some(open_at_login) {
        return;
    }
    let first_call = last.is_none();
    *last = Some(open_at_login);
    let key = wide(RUN_KEY);
    let name = wide(VALUE_NAME);
    if first_call {
        // First call after start: remove the value of the old name (before the rename).
        let old = wide(OLD_VALUE_NAME);
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(old.as_ptr()));
        }
    }
    unsafe {
        if open_at_login {
            let Ok(exe) = std::env::current_exe() else { return };
            let data = wide(&format!("\"{}\"", exe.display()));
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr() as *const _),
                (data.len() * 2) as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
        }
    }
}
