//! Twinkle Tray, ported to Rust and Tauri.
//! The original is Twinkle Tray by Xander Frangos (MIT license).
#![recursion_limit = "512"]

pub mod app;
pub mod backend;
pub mod cli;
pub mod events;
pub mod hotkeys;
pub mod idle;
pub mod intro;
pub mod localization;
pub mod panel;
pub mod settings;
pub mod profiles;
pub mod schedule;
pub mod scroll;
pub mod settings_window;
pub mod startup;
pub mod theme;
pub mod tray;
pub mod udp;
pub mod updates;
pub mod util;

use tauri::{Manager, WindowEvent};

pub fn run() {
    cli::pre_start();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_handle, args, _cwd| {
            // A second start sends its flags. Without flags it does nothing, as in the original.
            if let Some(a) = app::try_app() {
                let a = a.clone();
                std::thread::spawn(move || cli::handle_command_line(&a, &args));
            }
        }))
        .invoke_handler(tauri::generate_handler![app::ipc_send])
        .setup(|tauri_app| {
            let handle = tauri_app.handle().clone();
            let a = app::App::init(handle);
            tray::create_tray(&a)?;
            intro::open(&a);
            cli::start_pipe_server();
            udp::apply(&a);
            hotkeys::start();
            schedule::start();
            idle::start();
            profiles::start();
            // The original adds its event listeners 5 s after start.
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(5));
                events::start();
                // The first update check (at most one each day, only when the setting is on).
                updates::check(app::app(), false);
            });
            // Debug aid: `--show-panel` opens the flyout after start, as a tray click does.
            if cfg!(debug_assertions) && std::env::args().any(|x| x == "--show-panel") {
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    panel::toggle_tray(app::app(), true);
                });
            }
            // Debug aid: `--keep-panel` does not hide the flyout when it loses focus.
            let keep_panel = cfg!(debug_assertions) && std::env::args().any(|x| x == "--keep-panel");
            if let Some(win) = tauri_app.get_webview_window(panel::PANEL_LABEL).filter(|_| !keep_panel) {
                win.on_window_event(|event| {
                    if let WindowEvent::Focused(false) = event {
                        // mainWindow.on("blur"): hide the panel.
                        if panel::is_visible() {
                            panel::show_panel(app::app(), false);
                        }
                    }
                });
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Twinkle Oxide")
        .run(|_handle, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                // Keep the tray app alive when the last window closes.
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}
