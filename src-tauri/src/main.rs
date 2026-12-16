// Do not open a console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    twinkle_tray_rs::run();
}
