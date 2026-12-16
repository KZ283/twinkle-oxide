// Port of panel-preload.js (Twinkle Tray). The Electron parts use the ipc shim in ipc.js.
(function () {
  const ipc = window.ttIpc;
  const root = () => document.getElementById("root");
  const body = document.body;

  window.winPosition = [0, 0];

  // Show or hide the brightness panel
  function setPanelVisibility(visible) {
    window.showPanel = visible;
    if (visible) {
      body.dataset["visible"] = true;
      window.dispatchEvent(new CustomEvent("sleepUpdated", { detail: false }));
      if (!window.settings.useNativeAnimation) {
        setTimeout(() => {
          if (window.showPanel) ipc.send("show-acrylic");
        }, 500);
      }
      window.updateMica?.();
    } else {
      body.dataset["visible"] = false;
      body.dataset["acrylicShow"] = false;
      window.dispatchEvent(new CustomEvent("sleepUpdated", { detail: true }));
    }
    window.isAcrylic = false;
    root().dataset["visible"] = window.showPanel;
    window.sleep = !visible;
    // Blur all inputs to fix visual bugs
    if (document.activeElement) document.activeElement.blur();
  }

  function updateBrightness(index, level) {
    if (!window.showPanel) return false;
    ipc.send("update-brightness", { index, level });
  }

  function detectSunValley() {
    if (!window.reactReady) return false;
    try {
      const s = window.settings;
      root().dataset.fluentIcons = !!(s.enableSunValley && document.fonts.check("12px Segoe Fluent Icons"));
      root().dataset.segoeUIVariable = !!(s.enableSunValley && document.fonts.check("12px Segoe UI Variable Text"));
      body.dataset.isWin11 = s.isWin11 ? true : false;
    } catch (e) {
      console.log("Couldn't test for Sun Valley", e);
    }
  }

  function openSettings() {
    setPanelVisibility(false);
    ipc.send("blur-panel");
    setTimeout(() => ipc.send("open-settings"), 111);
  }

  function turnOffDisplays() {
    setPanelVisibility(false);
    ipc.send("blur-panel");
    setTimeout(() => ipc.send("sleep-displays"), 111);
  }

  function panelAnimationDone() {
    if (window.showPanel === false) {
      ipc.send("panel-hidden");
      window.sleep = true;
      body.dataset["acrylicShow"] = false;
      root().dataset["sleep"] = true;
      window.dispatchEvent(new CustomEvent("sleepUpdated", { detail: true }));
    }
  }

  function shouldSendHeightUpdate() {
    setTimeout(() => {
      const panel = document.getElementById("panel");
      if (panel) window.sendHeight(panel.offsetHeight);
    }, 99);
  }

  ipc.on("tray-clicked", () => {
    root().dataset["sleep"] = false;
    setPanelVisibility(true);
  });

  ipc.on("panelBlur", () => setPanelVisibility(false));

  ipc.on("panel-unsleep", () => {
    window.dispatchEvent(new CustomEvent("sleepUpdated", { detail: false }));
  });

  ipc.on("monitors-updated", (e, monitors) => {
    if (JSON.stringify(window.allMonitors) === JSON.stringify(monitors)) return false;
    window.allMonitors = monitors;
    window.lastUpdate = Date.now();
    window.dispatchEvent(new CustomEvent("monitorsUpdated", { detail: monitors }));
  });

  ipc.on("update-colors", (event, data) => {
    const set = (k, v) => body.style.setProperty(k, v);
    set("--system-accent-color", data.accent.hex);
    set("--system-accent-lighter", data.lighter);
    set("--system-accent-light", data.light);
    set("--system-accent-medium", data.medium);
    set("--system-accent-medium-dark", data.mediumDark);
    set("--system-accent-transparent", data.transparent);
    set("--system-accent-dark", data.dark);
    set("--system-accent-dark1", data.accentDark1.hex);
    set("--system-accent-dark2", data.accentDark2.hex);
    set("--system-accent-dark3", data.accentDark3.hex);
    set("--system-accent-light1", data.accentLight1.hex);
    set("--system-accent-light2", data.accentLight2.hex);
    set("--system-accent-light3", data.accentLight3.hex);
  });

  ipc.on("taskbar", (event, taskbar) => {
    root().dataset["position"] = taskbar.position;
  });

  ipc.on("display-mode", (event, mode) => {
    root().dataset["mode"] = mode;
    shouldSendHeightUpdate();
  });

  ipc.on("request-height", () => {
    const panel = document.getElementById("panel");
    if (panel) ipc.send("panel-height", panel.offsetHeight);
  });

  ipc.on("isRefreshing", (event, newValue) => {
    window.isRefreshing = newValue;
    window.dispatchEvent(new CustomEvent("isRefreshing", { detail: newValue }));
  });

  ipc.on("settings-updated", (event, settings) => {
    window.settings = settings;
    detectSunValley();
    window.dispatchEvent(new CustomEvent("settingsUpdated", { detail: settings }));
  });

  ipc.on("localization-updated", (event, localization) => {
    window.dispatchEvent(new CustomEvent("localizationUpdated", { detail: localization }));
  });

  ipc.on("panel-position", (event, pos) => {
    window.winPosition = pos;
    window.updateMica?.();
  });

  ipc.on("theme-settings", (event, theme) => {
    const settings = window.settings || {};
    try {
      window.theme = theme.SystemUsesLightTheme == 0 ? "dark" : "light";
      body.dataset["systemTheme"] = window.theme;
      body.dataset["theme"] = settings.theme == "dark" || settings.theme == "light" ? settings.theme : window.theme;
      body.dataset["transparent"] = theme.EnableTransparency == 0 || theme.UseAcrylic == 0 ? "false" : "true";
      body.dataset["acrylic"] = theme.UseAcrylic == 0 || settings.isWin11 ? "false" : "true";
      body.dataset["coloredTaskbar"] = theme.ColorPrevalence == 0 ? "false" : "true";
      body.dataset["useNativeAnimation"] = settings.useNativeAnimation == false ? "false" : "true";
    } catch (e) {
      body.dataset["systemTheme"] = "default";
      body.dataset["theme"] = "dark";
      body.dataset["transparent"] = "false";
      body.dataset["acrylic"] = "false";
      body.dataset["coloredTaskbar"] = "false";
      body.dataset["useNativeAnimation"] = "false";
    }
  });

  ipc.on("playPanelAnimation", () => {
    root().dataset["visible"] = true;
  });

  ipc.on("closePanelAnimation", () => {
    root().dataset["visible"] = false;
  });

  ipc.on("set-acrylic-show", () => {
    body.dataset["acrylicShow"] = true;
  });

  window.micaState = {
    visibility: "hidden",
    src: "data:image/gif;base64,R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs%3D",
  };
  ipc.on("mica-wallpaper", (event, wallpaper) => {
    const mica = document.querySelector("#mica .displays");
    const micaIMG = document.querySelector("#mica img");
    if (!mica) return false;
    if (!wallpaper) {
      mica.style.visibility = "hidden";
      window.micaState.visibility = "hidden";
      return false;
    }
    if (window.micaState.src !== wallpaper.path) {
      window.micaState.visibility = "visible";
      window.micaState.wallpaper = wallpaper;
      window.micaState.src = wallpaper.path;
      mica.style.visibility = "visible";
      micaIMG.src = wallpaper.path;
    }
    micaIMG.width = wallpaper.size?.width;
    micaIMG.height = wallpaper.size?.height;
  });

  // The original blurs with StackBlur (radius 30 * scale). A canvas Gaussian blur with
  // sigma = (radius + 1) / sqrt(6) gives nearly the same result. The image is drawn larger
  // than the canvas, so the blur does not fade at the edges.
  let lastPath = "";
  ipc.on("mica-wallpaper-create", (event, wallpaper) => {
    if (lastPath === wallpaper.path) {
      ipc.send("mica-wallpaper-same");
      return false;
    }
    lastPath = wallpaper.path;
    const img = new Image();
    const ratio = wallpaper.size.width / wallpaper.size.height;
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(500 * wallpaper.size.scale);
    canvas.height = Math.round((500 / ratio) * wallpaper.size.scale);
    img.addEventListener("load", () => {
      const radius = 30 * wallpaper.size.scale;
      const sigma = (radius + 1) / Math.sqrt(6);
      fitImageToCanvas(img, canvas, Math.ceil(sigma * 3), sigma);
      ipc.send("mica-wallpaper-data", canvas.toDataURL("image/jpeg", 0.95));
    });
    img.src = wallpaper.path;
  });

  function fitImageToCanvas(image, canvas, overscan, sigma) {
    const ctx = canvas.getContext("2d");
    const ratio = image.width / image.height;
    let newWidth = canvas.width;
    let newHeight = newWidth / ratio;
    if (newHeight < canvas.height) {
      newHeight = canvas.height;
      newWidth = newHeight * ratio;
    }
    const xOffset = newWidth > canvas.width ? (canvas.width - newWidth) / 2 : 0;
    const yOffset = newHeight > canvas.height ? (canvas.height - newHeight) / 2 : 0;
    ctx.filter = `blur(${sigma}px)`;
    ctx.drawImage(image, xOffset - overscan, yOffset - overscan, newWidth + overscan * 2, newHeight + overscan * 2);
    ctx.filter = "none";
  }

  window.addEventListener("DOMContentLoaded", () => {
    ipc.send("request-settings");
    ipc.send("request-colors");
  });

  window.updateBrightness = updateBrightness;
  window.requestMonitors = () => ipc.send("request-monitors");
  window.openSettings = openSettings;
  window.sendSettings = (newSettings) => ipc.send("send-settings", { newSettings, sendUpdate: true });
  window.requestSettings = () => ipc.send("request-settings");
  window.pauseMonitorUpdates = () => ipc.send("pause-updates");
  window.sendHeight = (height) => ipc.send("panel-height", height);
  window.panelAnimationDone = panelAnimationDone;
  window.setPanelVisibility = setPanelVisibility;
  window.turnOffDisplays = turnOffDisplays;
  window.detectSunValley = detectSunValley;
  window.allMonitors = [];
  window.lastUpdate = Date.now();
  window.showPanel = false;
  window.isAcrylic = false;
  window.reactReady = false;
  window.theme = "dark";
  window.settings = {};
  window.isRefreshing = true;
})();
