//! The first-run window: `showIntro()` and the "close-intro" handler of electron.js.
//!
//! The window exists only until the user closes it, and close destroys it.

use serde_json::{json, Map};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use crate::app::App;
use crate::util::truthy;

pub const INTRO_LABEL: &str = "intro";

/// `showIntro()`: open the window once, until the user closes it.
pub fn open(app: &App) {
    if truthy(Some(&app.settings.get_key("userClosedIntro"))) {
        return;
    }
    if let Some(w) = app.handle.get_webview_window(INTRO_LABEL) {
        let _ = w.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(&app.handle, INTRO_LABEL, WebviewUrl::App("intro.html".into()))
        .title("Twinkle Oxide")
        .inner_size(500.0, 650.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .visible(false)
        .center()
        .build();
}

/// The page is ready (`ready-to-show`): show it with the current theme.
pub fn on_ready(app: &App) {
    let Some(w) = app.handle.get_webview_window(INTRO_LABEL) else { return };
    app.emit_to(INTRO_LABEL, "theme-settings", app.last_theme.lock().clone());
    let _ = w.show();
    let _ = w.set_focus();
}

/// "close-intro": close the window and do not show it again.
pub fn close(app: &App) {
    if let Some(w) = app.handle.get_webview_window(INTRO_LABEL) {
        let _ = w.destroy();
        let mut s = Map::new();
        s.insert("userClosedIntro".into(), json!(true));
        app.write_settings(s, true, true);
    }
}
