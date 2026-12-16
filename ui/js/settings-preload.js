// Port of settings-preload.js and settings.js (the window glue) of the original.
// The original gave the page Node.js and a raw ipcRenderer. Here the page has only
// window.ttIpc, which sends to one Rust command that checks every message.
(function () {
  "use strict";
  const ipc = window.ttIpc;

  function requestMonitors(fullRefresh = false) {
    ipc.send(fullRefresh ? "full-refresh" : "request-monitors", fullRefresh ? true : undefined);
  }

  // Send settings: at once when there were no recent changes, else at most every 500 ms.
  let sendSettingsThrottle = false;
  let sendSettingsObj = {};
  function actuallySendSettings() {
    if (Object.keys(sendSettingsObj).length === 0) return;
    ipc.send("send-settings", { newSettings: sendSettingsObj, sendUpdate: true });
    sendSettingsObj = {};
  }
  function sendSettings(newSettings = {}) {
    sendSettingsObj = Object.assign(sendSettingsObj, newSettings);
    if (!sendSettingsThrottle) {
      actuallySendSettings();
      sendSettingsThrottle = setTimeout(() => {
        actuallySendSettings();
        sendSettingsThrottle = false;
      }, 500);
    }
  }
  function sendSettingsImmediate(newSettings = {}) {
    ipc.send("send-settings", { newSettings, sendUpdate: false });
  }

  function detectSunValley() {
    try {
      const sv = window.settings.enableSunValley;
      document.body.dataset.fluentIcons = !!(sv && document.fonts.check("12px Segoe Fluent Icons"));
      document.body.dataset.segoeUIVariable = !!(sv && document.fonts.check("12px Segoe UI Variable Text"));
      document.body.dataset.isWin11 = window.settings.isWin11 ? true : false;
    } catch (e) {
      console.log("Couldn't test for Sun Valley", e);
    }
  }

  const fire = (name, detail) => window.dispatchEvent(new CustomEvent(name, { detail }));

  ipc.on("monitors-updated", (e, monitors) => {
    if (JSON.stringify(window.allMonitors) == JSON.stringify(monitors)) return;
    window.allMonitors = monitors;
    window.lastUpdate = Date.now();
    fire("monitorsUpdated", monitors);
  });

  ipc.on("update-colors", (e, data) => {
    const s = document.body.style;
    s.setProperty("--system-accent-color", data.accent.hex);
    s.setProperty("--system-accent-lighter", data.lighter);
    s.setProperty("--system-accent-light", data.light);
    s.setProperty("--system-accent-medium", data.medium);
    s.setProperty("--system-accent-medium-dark", data.mediumDark);
    s.setProperty("--system-accent-transparent", data.transparent);
    s.setProperty("--system-accent-dark", data.dark);
    s.setProperty("--system-accent-dark1", data.accentDark1.hex);
    s.setProperty("--system-accent-dark2", data.accentDark2.hex);
    s.setProperty("--system-accent-dark3", data.accentDark3.hex);
    s.setProperty("--system-accent-light1", data.accentLight1.hex);
    s.setProperty("--system-accent-light2", data.accentLight2.hex);
    s.setProperty("--system-accent-light3", data.accentLight3.hex);
    window.accent = data.accent.hex;
  });

  ipc.on("settings-updated", (e, settings) => {
    window.settings = settings;
    detectSunValley();
    if (window.lastTheme) processTheme(window.lastTheme);
    fire("settingsUpdated", settings);
  });

  ipc.on("window-history", (e, history) => {
    window.windowHistory = history;
    fire("windowHistory", history);
  });

  ipc.on("localization-updated", (e, localization) => fire("localizationUpdated", localization));

  ipc.on("app-info", (e, info) => {
    window.version = "v" + info.version;
    window.settingsPath = info.settingsPath;
    fire("appInfo", info);
  });

  function processTheme(theme) {
    const d = document.body.dataset;
    try {
      window.lastTheme = theme;
      window.theme = theme.SystemUsesLightTheme == 0 ? "dark" : "light";
      d.systemTheme = window.theme;
      const t = window.settings && window.settings.theme;
      d.theme = t == "dark" || t == "light" ? t : window.theme;
      d.transparent = theme.EnableTransparency == 0 || theme.UseAcrylic == 0 ? "false" : "true";
      d.acrylic = theme.UseAcrylic == 0 ? "false" : "true";
      // Acrylic is off on Windows 10, as in the original.
      if (!(window.settings && window.settings.isWin11)) {
        d.transparent = "false";
        d.acrylic = "false";
      }
      d.coloredTaskbar = theme.ColorPrevalence == 0 ? "false" : "true";
    } catch (e) {
      d.systemTheme = "default";
      d.theme = "dark";
      d.transparent = "false";
      d.acrylic = "false";
      d.coloredTaskbar = "false";
    }
  }
  ipc.on("theme-settings", (e, theme) => processTheme(theme));

  ipc.on("mica-wallpaper", (e, wallpaper) => {
    const mica = document.querySelector("#mica .displays");
    const img = document.querySelector("#mica img");
    if (!wallpaper || !wallpaper.path) {
      mica.style.visibility = "hidden";
    } else {
      mica.style.visibility = "visible";
      img.src = wallpaper.path;
      if (wallpaper.size) {
        img.width = wallpaper.size.width;
        img.height = wallpaper.size.height;
      }
    }
  });

  // settings.js: move the mica image against the window position.
  ipc.on("settingsWindowMove", (e, pos) => {
    const mica = document.querySelector("#mica .displays");
    if (mica && Array.isArray(pos)) mica.style.transform = `translate(${pos[0] * -1}px, ${pos[1] * -1}px)`;
  });
  ipc.on("settings-focus", (e, focused) => {
    document.body.dataset.focused = focused ? "true" : "false";
  });

  // VCP changes from the debug and feature sliders.
  window.addEventListener("setVCP", (e) => {
    const { monitor, code, value } = e.detail;
    ipc.send("set-vcp", { monitor, code, value });
  });
  window.addEventListener("set-sdr-brightness", (e) => {
    const { monitor, value } = e.detail;
    ipc.send("set-sdr-brightness", { monitor, value });
  });

  /** Sun times for the time adjustments, as short local times. */
  function getSunCalcTimes(lat, long) {
    const times = window.SunCalc.getTimes(new Date(), lat * 1 || 0, long * 1 || 0);
    const out = {};
    for (const name in times) {
      const d = times[name];
      out[name] = isNaN(d) ? "--" : d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
    }
    return out;
  }

  window.requestMonitors = requestMonitors;
  window.requestSettings = () => ipc.send("request-settings");
  window.resetSettings = () => ipc.send("reset-settings");
  window.sendSettings = sendSettings;
  window.sendSettingsImmediate = sendSettingsImmediate;
  window.openURL = (url) => ipc.send("open-url", url);
  window.reloadReactMonitors = () => fire("monitorsUpdated", window.allMonitors);
  window.getSunCalcTimes = getSunCalcTimes;
  window.allMonitors = {};
  window.lastUpdate = Date.now();
  window.settings = {};
  window.accent = "cyan";
  window.version = "";
  window.settingsPath = "";

  window.addEventListener("DOMContentLoaded", async () => {
    await ipc.ready();
    ipc.send("app-info");
    window.requestSettings();
    requestMonitors();
    ipc.send("request-colors");
  });
})();
