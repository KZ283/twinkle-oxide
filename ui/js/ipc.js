// Electron ipcRenderer shim on top of Tauri.
// ipc.send(channel, data) calls the Rust command `ipc_send`.
// ipc.on(channel, cb) listens to events that Rust sends to all windows or to this window only.
(function () {
  const tauri = window.__TAURI__;
  const pending = [];
  // Listen as this window. A global listener also gets the events that Rust sends to one
  // other window (for example the settings with the UDP key, or the raw wallpaper image).
  const self = tauri.webviewWindow.getCurrentWebviewWindow();
  window.ttIpc = {
    send(channel, data) {
      return tauri.core
        .invoke("ipc_send", { channel, data: data === undefined ? null : data })
        .catch((e) => console.error("ipc_send", channel, e));
    },
    on(channel, cb) {
      const p = self.listen(channel, (e) => cb(e, e.payload));
      pending.push(p);
      return p;
    },
    /** Resolves when all listeners so far are registered. Send first requests after this,
     *  or an answer can arrive before its listener and be lost. */
    ready() {
      return Promise.all(pending);
    },
  };
  // Send script errors to the main process log.
  window.addEventListener("error", (e) => window.ttIpc.send("log", `JS error: ${e.message} at ${e.filename}:${e.lineno}`));
  window.addEventListener("unhandledrejection", (e) => window.ttIpc.send("log", `JS rejection: ${e.reason}`));
})();
