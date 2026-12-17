; Twinkle Oxide installer hooks (NSIS, used by the Tauri bundler).

; The app writes its own "open at login" value. Remove it on uninstall, so Windows does not try to
; start a deleted exe. Also remove the value of the name before the rename.
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Twinkle Oxide"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Twinkle Tray (Rust)"
  ; The WebView2 cache of the app (no user data). The settings in %APPDATA%\twinkle-oxide stay,
  ; so a new install keeps them, as the original does.
  RMDir /r "$LOCALAPPDATA\com.twinkleoxide.app"
!macroend
