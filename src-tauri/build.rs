fn main() {
    // Declare the app commands, so that a capability must allow each one by name.
    // Without this manifest, every window could call every app command.
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(&["ipc_send"])),
    )
    .expect("failed to run the Tauri build script");
}
