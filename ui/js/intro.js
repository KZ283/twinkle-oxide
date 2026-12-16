// Port of intro-preload.js and IntroWindow.jsx of the original: the first-run window.
// The page may send only "intro-ready", "close-intro", "request-localization" and "log".
(function () {
  "use strict";
  const ipc = window.ttIpc;

  function detectSunValley() {
    try {
      const d = document.body.dataset;
      // Detect new Fluent Icons (Windows build 21327+)
      if (document.fonts.check("12px Segoe Fluent Icons")) {
        d.fluentIcons = true;
        d.isWin11 = true;
      } else {
        d.fluentIcons = false;
      }
      // Detect new system font (Windows build 21376+)
      d.segoeUIVariable = document.fonts.check("12px Segoe UI Variable Text");
    } catch (e) {
      console.log("Couldn't test for Sun Valley", e);
    }
  }

  // The theme of the original pages: dark or light from the Windows setting.
  ipc.on("theme-settings", (e, theme) => {
    const d = document.body.dataset;
    d.systemTheme = d.theme = theme && theme.SystemUsesLightTheme == 0 ? "dark" : "light";
  });

  ipc.on("localization-updated", (e, loc) => {
    const desired = (loc && loc.desired) || {};
    const fallback = (loc && loc.default) || {};
    for (const el of document.querySelectorAll("[data-t]")) {
      const key = el.dataset.t;
      el.textContent = desired[key] || fallback[key] || key;
    }
  });

  document.getElementById("close").addEventListener("click", () => ipc.send("close-intro"));

  window.addEventListener("load", async () => {
    detectSunValley();
    await ipc.ready();
    ipc.send("request-localization");
    requestAnimationFrame(() => ipc.send("intro-ready"));
    setTimeout(() => document.getElementById("video").play().catch(() => {}), 2400);
  });
})();
