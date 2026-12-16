// Electron ipcRenderer shim on top of Tauri.
// ipc.send(channel, data) calls the Rust command `ipc_send`.
// ipc.on(channel, cb) listens to events that Rust sends to all windows.
(function () {
  const tauri = window.__TAURI__;
  window.ttIpc = {
    send(channel, data) {
      return tauri.core
        .invoke("ipc_send", { channel, data: data === undefined ? null : data })
        .catch((e) => console.error("ipc_send", channel, e));
    },
    on(channel, cb) {
      return tauri.event.listen(channel, (e) => cb(e, e.payload));
    },
  };
  // Send script errors to the main process log.
  window.addEventListener("error", (e) => window.ttIpc.send("log", `JS error: ${e.message} at ${e.filename}:${e.lineno}`));
  window.addEventListener("unhandledrejection", (e) => window.ttIpc.send("log", `JS rejection: ${e.reason}`));
})();
