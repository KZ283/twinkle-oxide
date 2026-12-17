// Port of the Twinkle Tray flyout (BrightnessPanel.jsx, Slider.jsx, DDCCISliders.jsx,
// HDRSliders.jsx, getMonitorName.js and Translate.js) to plain DOM code.
//
// The DOM is rebuilt only when the structure changes. A change of a level only updates
// the slider elements, so a slider that the user drags keeps its pointer capture.
(function () {
  "use strict";

  // ---------------------------------------------------------------- Translate
  const T = {
    data: {},
    fallback: {},
    t(key, ...args) {
      let s = "";
      if (this.data[key] !== undefined && this.data[key] !== "") s = this.data[key];
      else if (this.fallback[key] !== undefined && this.fallback[key] !== "") s = this.fallback[key];
      for (let i = 1; i <= args.length; i++) s = s.replace(`{{${i}}}`, args[i - 1]);
      return s;
    },
  };

  // ---------------------------------------------------------------- DOM helper
  function h(tag, attrs, ...children) {
    const el = document.createElement(tag);
    for (const k in attrs || {}) {
      const v = attrs[k];
      if (v === undefined || v === null || v === false) continue;
      if (k === "className") el.className = v;
      else if (k === "style") Object.assign(el.style, v);
      else if (k.startsWith("on")) el.addEventListener(k.substring(2).toLowerCase(), v);
      else if (k.startsWith("data-")) el.setAttribute(k, v);
      else if (k in el) el[k] = v;
      else el.setAttribute(k, v);
    }
    for (const c of children.flat()) {
      if (c === undefined || c === null || c === false) continue;
      el.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    return el;
  }

  // ---------------------------------------------------------------- state
  const state = {
    monitors: {},
    linkedLevelsActive: false,
    names: {},
    update: false,
    // The panel window starts hidden. tray-clicked wakes it (sleepUpdated: false).
    sleeping: true,
    isRefreshing: window.isRefreshing,
    updateInterval: 500,
    remaps: {},
    sleepAction: "none",
  };
  let doBackgroundEvent = false;
  let levelsChanged = false;
  let init = false;
  const lastLevels = [];
  // Local state of DDC/CI and SDR sliders (useObject / useState in the original).
  // It is created when the sliders mount and dropped when they unmount.
  let localValues = {};
  // Slider updaters of the current DOM, keyed by slider id.
  let sliderUpdaters = {};
  let lastSignature = null;
  let panelHeight = -1;

  const settings = () => window.settings || {};

  function getMonitorName(monitor, renames) {
    if (Object.keys(renames).indexOf(monitor.id) >= 0 && renames[monitor.id] != "") return renames[monitor.id];
    return monitor.name;
  }

  function numMonitors() {
    let n = 0;
    for (const key in state.monitors) {
      const m = state.monitors[key];
      if ((m.type != "none" || m.hdr === "active") && !(settings().hideDisplays?.[key] === true)) n++;
    }
    return n;
  }

  // ---------------------------------------------------------------- Slider
  // props: { sid, name, level, min, max, monitortype, afterName, onChange, scrollAmount, icon }
  function Slider(props) {
    const min = (props.min || 0) * 1;
    const max = (props.max || 100) * 1;
    const cap = (level) => {
      let capped = level * 1;
      if (level < min) capped = min;
      else if (level > max) capped = max;
      return capped;
    };
    let level = cap(props.level === undefined ? 50 : props.level);

    const fire = (newLevel) => {
      level = cap(newLevel);
      setValue(level);
      if (typeof props.onChange == "function") props.onChange(level * 1);
    };

    const range = h("input", {
      type: "range",
      min,
      max,
      className: "range",
      onInput: (e) => {
        if (e.target.value !== level) fire(e.target.value);
      },
    });
    const progress = h("div", { className: "progress" });
    const val = h("input", {
      type: "number",
      min,
      max,
      className: "val",
      onInput: (e) => {
        if (e.target.value !== "" && e.target.value !== level) fire(e.target.value);
      },
    });

    function setValue(l) {
      const c = cap((l || 0) * 1);
      level = c;
      if (range.value != c) range.value = c;
      range.dataset.percent = c + "%";
      progress.style.width = 0 + (c - min) * (100 / (max - min)) + "%";
      if (document.activeElement !== val) val.value = Math.floor(c);
    }
    setValue(props.level === undefined ? 50 : props.level);

    let nameRow = null;
    if (props.name) {
      nameRow = h(
        "div",
        { className: "name-row" },
        h(
          "div",
          { className: "icon", style: { display: props.icon === false ? "none" : "block" } },
          h("span", null, props.monitortype == "wmi" ? "" : "")
        ),
        h("div", { className: "title" }, props.name),
        props.afterName
      );
    }

    const el = h(
      "div",
      {
        className: "monitor-item",
        onWheel: (event) => {
          if (props.scrolling === false) return false;
          fire(level * 1 + Math.round(event.deltaY * -1 * 0.01 * (props.scrollAmount ?? 1)));
        },
      },
      nameRow,
      h("div", { className: "input--range", "data-height": props.height }, h("div", { className: "rangeGroup" }, range, progress), val)
    );
    if (props.sid) sliderUpdaters[props.sid] = setValue;
    return el;
  }

  // ---------------------------------------------------------------- handlers
  function handleChange(level, hwid) {
    const monitors = state.monitors;
    const sliderMonitor = monitors[hwid];
    if (numMonitors() && state.linkedLevelsActive) {
      for (const key in monitors) monitors[key].brightness = level;
      levelsChanged = true;
      render();
      if (state.updateInterval === 999) syncBrightness();
    } else if (numMonitors() > 0) {
      if (sliderMonitor) sliderMonitor.brightness = level;
      levelsChanged = true;
      if (state.updateInterval === 999) syncBrightness();
    }
    window.pauseMonitorUpdates();
  }

  function toggleLinkedLevels() {
    state.linkedLevelsActive = !state.linkedLevelsActive;
    render();
    window.sendSettings({ linkedLevelsActive: state.linkedLevelsActive });
  }

  function setVCP(monitor, code, value) {
    window.dispatchEvent(new CustomEvent("setVCP", { detail: { monitor, code, value } }));
  }

  window.addEventListener("setVCP", (e) => {
    if (!window.showPanel) return false;
    const { monitor, code, value } = e.detail;
    window.ttIpc.send("set-vcp", { monitor, code, value });
  });

  // ---------------------------------------------------------------- sync loop
  function syncBrightness() {
    const monitors = state.monitors;
    if (init && levelsChanged && (window.showPanel || doBackgroundEvent) && numMonitors()) {
      doBackgroundEvent = false;
      levelsChanged = false;
      try {
        for (const idx in monitors) {
          if (monitors[idx].type != "none" && monitors[idx].brightness != lastLevels[idx]) {
            window.updateBrightness(monitors[idx].id, monitors[idx].brightness);
          }
        }
      } catch (e) {
        console.error("Could not update brightness");
      }
    }
  }

  // While the panel is hidden, syncBrightness() sends nothing: window.updateBrightness()
  // drops calls when the panel is not shown. So the timer runs only while the panel is shown,
  // and a hidden panel does not wake the CPU. A tray hover wakes the panel without showing it,
  // so check both flags.
  let updateTimer = null;
  const timerNeeded = () => window.showPanel === true && !state.sleeping;
  function tick() {
    syncBrightness();
    if (!timerNeeded()) {
      clearInterval(updateTimer);
      updateTimer = null;
    }
  }
  function resetBrightnessInterval() {
    if (updateTimer) clearInterval(updateTimer);
    updateTimer = timerNeeded() ? setInterval(tick, state.updateInterval || 500) : null;
  }

  // ---------------------------------------------------------------- monitor rows
  function powerButton(monitor, monitorFeatures) {
    const customFeatureEnabled = settings().monitorFeaturesSettings?.[monitor?.hwid[1]]?.["0xD6"];
    if (monitorFeatures?.["0xD6"] && (monitor.features?.["0xD6"] || customFeatureEnabled)) {
      const on = monitor.features?.["0xD6"]?.[0] >= 4;
      return h(
        "div",
        {
          className: "feature-power-icon simple",
          onClick: () => {
            window.ttIpc.send("sleep-display", monitor.hwid.join("#"));
            if (monitor.features?.["0xD6"]) {
              monitor.features["0xD6"][0] = monitor.features["0xD6"][0] >= 4 ? 1 : settings().ddcPowerOffValue;
            }
            render(true);
          },
        },
        h("span", { className: "icon vfix" }, ""),
        h("span", null, on ? T.t("PANEL_LABEL_TURN_ON") : T.t("PANEL_LABEL_TURN_OFF"))
      );
    }
    return null;
  }

  function localValue(key, init) {
    if (!(key in localValues)) localValues[key] = init();
    return localValues[key];
  }

  function HDRSliders(monitor) {
    const k = monitor.key + "_sdr";
    const sdrLevel = localValue(k, () => monitor.sdrLevel ?? 50);
    return h(
      "div",
      { className: "feature-row feature-sdr" },
      h("div", { className: "feature-icon" }, h("span", { className: "text vfix" }, "SDR")),
      Slider({
        sid: k,
        level: sdrLevel,
        monitortype: monitor.type,
        scrollAmount: settings().scrollFlyoutAmount,
        onChange: (val) => {
          localValues[k] = val;
          window.ttIpc.send("set-sdr-brightness", { monitor: monitor.id, value: parseInt(val) });
        },
      })
    );
  }

  const inputsData = {
    1: "VGA-1", 2: "VGA-2", 3: "DVI-1", 4: "DVI-2", 5: "Composite video 1", 6: "Composite video 2",
    7: "S-Video-1", 8: "S-Video-2", 9: "Tuner-1", 10: "Tuner-2", 11: "Tuner-3",
    12: "Component video (YPrPb/YCrCb) 1", 13: "Component video (YPrPb/YCrCb) 2",
    14: "Component video (YPrPb/YCrCb) 3", 15: "DisplayPort-1", 16: "DisplayPort-2", 17: "HDMI-1", 18: "HDMI-2",
  };

  function DDCCISliders(monitor, monitorFeatures) {
    const out = [];
    const featureSettings = settings().monitorFeaturesSettings?.[monitor?.hwid[1]];
    if (!monitor?.features) return out;
    for (const vcp in monitor.features) {
      if (vcp == "0x10" || vcp == "0x13" || vcp == "0xD6") continue;
      const feature = monitor.features[vcp];
      if (!(feature && monitorFeatures?.[vcp] && !featureSettings?.[vcp]?.linked)) continue;
      const k = monitor.key + "_" + vcp;
      const initValue = () => (vcp === "0x60" ? monitor.features?.[vcp] ?? 0 : monitor.features?.[vcp]?.[0] ?? 0);
      const value = localValue(k, initValue);
      const slider = (type) =>
        Slider({
          sid: k,
          type,
          level: value,
          monitortype: monitor.type,
          scrollAmount: settings().scrollFlyoutAmount,
          onChange: (val) => {
            localValues[k] = val;
            setVCP(monitor.id, parseInt(vcp), val * (monitor.features[vcp][1] / 100));
          },
        });
      const row = (cls, icon, content) =>
        h("div", { className: "feature-row " + cls }, h("div", { className: "feature-icon" }, icon), content);

      if (vcp === "0x12") {
        out.push(row("feature-contrast", h("span", { className: "icon vfix" }, ""), slider("contrast")));
      } else if (vcp === "0x62") {
        out.push(row("feature-volume", h("span", { className: "icon vfix" }, ""), slider("volume")));
      } else if (vcp === "0x60") {
        const buttons = (value[1] || []).map((e) =>
          h(
            "button",
            {
              className: value[0] === e ? "button disabled" : "button",
              disabled: value[0] === e,
              onClick: () => {
                setVCP(monitor.id, parseInt(vcp), e);
                localValues[k] = [e, [...value[1]]];
                render(true);
              },
            },
            inputsData[e]
          )
        );
        out.push(
          row(
            "feature-inputs",
            h("span", { className: "icon vfix" }, ""),
            h("div", { style: { display: "flex", flexWrap: "wrap", gap: "3px" } }, buttons)
          )
        );
      } else {
        const s = featureSettings?.[vcp] ?? {};
        let icon;
        if (s?.iconType === "windows" && s?.icon) {
          icon = h("span", { className: "icon vfix" }, String.fromCodePoint(parseInt(s.icon, 16) || 0xe897));
        } else if (s?.iconType === "text" && s?.iconText) {
          icon = h("span", { className: "icon icon-text vfix" }, s.iconText);
        } else {
          icon = h("span", { className: "icon vfix" }, "");
        }
        out.push(row("feature-volume", icon, slider("custom")));
      }
    }
    return out;
  }

  function isValidMonitor(m) {
    return m.type == "wmi" || m.type == "studio-display" || (m.type == "ddcci" && m.brightnessType) || m.hdr === "active";
  }

  function getMonitors() {
    if (!state.monitors || numMonitors() == 0) {
      if (state.isRefreshing) {
        return h("div", { className: "no-displays-message", style: { textAlign: "center", paddingBottom: "15px" } }, T.t("GENERIC_DETECTING_DISPLAYS"));
      }
      return h("div", { className: "no-displays-message" }, T.t("GENERIC_NO_COMPATIBLE_DISPLAYS"));
    }

    if (state.linkedLevelsActive) {
      let lastValidMonitor;
      for (const key in state.monitors) {
        if (isValidMonitor(state.monitors[key])) lastValidMonitor = state.monitors[key];
      }
      if (lastValidMonitor) {
        const m = lastValidMonitor;
        return Slider({
          sid: "linked",
          name: T.t("GENERIC_ALL_DISPLAYS"),
          level: m.brightness,
          min: 0,
          max: 100,
          monitortype: m.type,
          onChange: (level) => handleChange(level, m.key),
          scrollAmount: settings().scrollFlyoutAmount,
        });
      }
      return h("div", { className: "no-displays-message" }, T.t("GENERIC_NO_COMPATIBLE_DISPLAYS"));
    }

    const sorted = Object.values(state.monitors)
      .slice(0)
      .sort((a, b) => (a.order === undefined ? 999 : a.order * 1) - (b.order === undefined ? 999 : b.order * 1));

    // Extended DDC/CI layout or simple layout
    let useFeatures = false;
    for (const { hwid } of sorted) {
      const monitorFeatures = settings().monitorFeatures?.[hwid[1]];
      for (const vcp in monitorFeatures) {
        if (vcp == "0x10" || vcp == "0x13" || vcp == "0xD6") continue;
        if (monitorFeatures[vcp]) {
          const featureSettings = settings().monitorFeaturesSettings?.[hwid[1]];
          if (!featureSettings?.[vcp]?.linked) useFeatures = true;
        }
      }
    }

    return sorted.map((monitor) => {
      if ((monitor.type == "none" && monitor.hdr !== "active") || settings().hideDisplays?.[monitor.key] === true) {
        return h("div");
      }
      if (!isValidMonitor(monitor)) return null;

      let hasFeatures = true;
      const monitorFeatures = settings().monitorFeatures?.[monitor.hwid[1]];
      let showHDRSliders = false;
      if ((monitor.hdr === "active" || settings().hdrDisplays?.[monitor.key]) && !settings().sdrAsMainSliderDisplays?.[monitor.key]) {
        hasFeatures = true;
        useFeatures = true;
        showHDRSliders = true;
      }
      const isHDROnlySDR = (monitor.hdr === "active" || monitor.hdr === "supported") && monitor.type === "none";
      const name = getMonitorName(monitor, state.names);

      const header = (iconChar) =>
        h(
          "div",
          { className: "monitor-item", style: { height: "auto", paddingBottom: "18px" } },
          h(
            "div",
            { className: "name-row" },
            h("div", { className: "icon" }, h("span", null, iconChar)),
            h("div", { className: "title" }, name),
            powerButton(monitor, monitorFeatures)
          )
        );

      if (!useFeatures || !hasFeatures) {
        if (isHDROnlySDR) {
          return h("div", { className: "monitor-sliders extended" }, header(""), HDRSliders(monitor));
        }
        return h(
          "div",
          { className: "monitor-sliders" },
          Slider({
            sid: monitor.key,
            name,
            level: monitor.brightness,
            min: 0,
            max: 100,
            monitortype: monitor.type,
            onChange: (level) => handleChange(level, monitor.key),
            afterName: powerButton(monitor, monitorFeatures),
            scrollAmount: settings().scrollFlyoutAmount,
          })
        );
      }
      return h(
        "div",
        { className: "monitor-sliders extended" },
        header(monitor.type == "wmi" ? "" : ""),
        !isHDROnlySDR &&
          h(
            "div",
            { className: "feature-row feature-brightness" },
            h("div", { className: "feature-icon" }, h("span", { className: "icon vfix" }, "")),
            Slider({
              sid: monitor.key,
              level: monitor.brightness,
              min: 0,
              max: 100,
              monitortype: monitor.type,
              onChange: (level) => handleChange(level, monitor.key),
              scrollAmount: settings().scrollFlyoutAmount,
            })
          ),
        DDCCISliders(monitor, monitorFeatures),
        showHDRSliders ? HDRSliders(monitor) : null
      );
    });
  }

  // ---------------------------------------------------------------- render
  // The structure signature: everything that changes the DOM, but not the slider levels.
  function signature() {
    const mons = {};
    for (const key in state.monitors) {
      const m = state.monitors[key];
      const features = {};
      for (const f in m.features || {}) features[f] = f === "0x60" || f === "0xD6" ? m.features[f] : (m.features[f] || []).length;
      mons[key] = [m.id, m.key, m.name, m.type, m.hdr, m.order, m.brightnessType, m.hwid, features];
    }
    const s = settings();
    return JSON.stringify([
      mons,
      state.linkedLevelsActive,
      state.names,
      state.update && [state.update.version, state.update.show],
      state.sleeping,
      state.isRefreshing,
      state.update,
      s.theme,
      s.sleepAction,
      s.hideDisplays,
      s.hdrDisplays,
      s.sdrAsMainSliderDisplays,
      s.monitorFeatures,
      s.monitorFeaturesSettings,
      s.scrollFlyoutAmount,
      T.version, // Not T.data: do not stringify the whole dictionary on each render.
      localValues["__inputs"],
    ]);
  }

  // The update bar of the original. The port does not download or run files: the button opens
  // the release page in the browser, and the user downloads the new version there.
  function updateBar() {
    const u = state.update;
    if (!u || !u.show) return null;
    return h(
      "div",
      { className: "updateBar" },
      h("div", { className: "left" }, T.t("PANEL_UPDATE_AVAILABLE"), " (", u.version, ")"),
      h(
        "div",
        { className: "right" },
        h("a", { onClick: () => window.ttIpc.send("open-update-page") }, "Open"),
        h("a", { className: "icon", title: T.t("GENERIC_DISMISS"), onClick: () => window.ttIpc.send("ignore-update") }, "\uEF2C")
      )
    );
  }

  window.addEventListener("updateUpdated", (e) => {
    state.update = e.detail || false;
    render();
  });

  let mica = null;
  function micaElement() {
    if (mica) return mica;
    mica = h(
      "div",
      { id: "mica" },
      h(
        "div",
        { className: "displays", style: { visibility: window.micaState.visibility } },
        h("div", { className: "blur" }, h("img", { alt: "", src: window.micaState.src, width: 2560, height: 1440 }))
      ),
      h("div", { className: "noise" })
    );
    return mica;
  }

  function updateLevels() {
    for (const key in state.monitors) {
      const m = state.monitors[key];
      sliderUpdaters[key]?.(m.brightness);
    }
    if (state.linkedLevelsActive) {
      let last;
      for (const key in state.monitors) if (isValidMonitor(state.monitors[key])) last = state.monitors[key];
      if (last) sliderUpdaters["linked"]?.(last.brightness);
    }
  }

  function render(force = false) {
    const root = document.getElementById("root");
    const sig = signature();
    if (!force && sig === lastSignature && document.getElementById("panel")) {
      updateLevels();
      afterRender();
      return;
    }
    lastSignature = sig;
    sliderUpdaters = {};
    if (state.sleeping) localValues = {};

    const s = settings();
    const n = numMonitors();
    const panel = h(
      "div",
      { className: "window-base", "data-theme": s.theme || "default", id: "panel", "data-refreshing": String(!!state.isRefreshing) },
      h(
        "div",
        { className: "titlebar" },
        h("div", { className: "title" }, T.t("PANEL_TITLE")),
        h(
          "div",
          { className: "icons" },
          n > 1 &&
            h("div", { title: T.t("PANEL_BUTTON_LINK_LEVELS"), "data-active": String(state.linkedLevelsActive), onClick: toggleLinkedLevels, className: "link" }, ""),
          s.sleepAction !== "none" && h("div", { title: T.t("PANEL_BUTTON_TURN_OFF_DISPLAYS"), className: "off", onClick: window.turnOffDisplays }, ""),
          h("div", { title: T.t("GENERIC_SETTINGS"), className: "settings", onClick: window.openSettings }, "")
        )
      ),
      state.sleeping ? h("div") : getMonitors(),
      updateBar(),
      micaElement()
    );
    const old = document.getElementById("panel");
    if (old) old.replaceWith(panel);
    else root.append(panel);
    window.updateMica();
    afterRender();
  }

  function afterRender() {
    const panel = document.getElementById("panel");
    if (!panel) return;
    const height = panel.offsetHeight;
    if (panelHeight != height) {
      panelHeight = height;
      window.sendHeight(height);
    }
  }

  // ---------------------------------------------------------------- events
  window.addEventListener("monitorsUpdated", (e) => {
    state.monitors = JSON.parse(JSON.stringify(e.detail || {}));
    panelHeight = -1;
    render();
    if (!init) setTimeout(() => (init = true), 333);
  });

  window.addEventListener("settingsUpdated", (e) => {
    const s = e.detail;
    state.linkedLevelsActive = s.linkedLevelsActive ?? false;
    state.sleepAction = s.sleepAction ?? "none";
    state.updateInterval = (s.updateInterval || 500) * 1;
    state.remaps = s.remaps || {};
    state.names = s.names || {};
    levelsChanged = true;
    resetBrightnessInterval();
    // updateMinMax()
    if (numMonitors() > 0) {
      for (const key in state.monitors) {
        for (const remap in state.remaps) {
          if (state.monitors[key].name == remap) {
            state.monitors[key].min = state.remaps[remap].min;
            state.monitors[key].max = state.remaps[remap].max;
          }
        }
      }
      doBackgroundEvent = true;
    }
    doBackgroundEvent = true;
    render();
  });

  window.addEventListener("localizationUpdated", (e) => {
    T.data = e.detail.desired || {};
    T.version = (T.version || 0) + 1;
    T.fallback = e.detail.default || {};
    render();
  });

  window.addEventListener("sleepUpdated", (e) => {
    state.sleeping = e.detail;
    resetBrightnessInterval();
    render();
  });

  window.addEventListener("isRefreshing", (e) => {
    state.isRefreshing = e.detail;
    render();
  });

  // ---------------------------------------------------------------- panel.js entry
  window.updateMica = function () {
    const pos = [window.winPosition[0], window.winPosition[1]];
    if (settings().isWin11) {
      pos[0] += 12;
      pos[1] += 12;
    }
    const micaDisplays = document.querySelector("#mica .displays");
    if (micaDisplays) micaDisplays.style.transform = `translate(${pos[0] * -1}px, ${pos[1] * -1}px)`;
  };

  document.getElementById("root").addEventListener("transitionend", () => window.panelAnimationDone());
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") window.ttIpc.send("blur-panel");
  });

  render(true);
  resetBrightnessInterval();
  window.requestSettings();
  window.requestMonitors();
  window.ttIpc.send("request-localization");
  window.reactReady = true;

  window.ttIpc.send("get-mica-wallpaper");
  window.ttIpc.send("request-update");
  window.ttIpc.send("get-refreshing");
  window.ttIpc.send("request-localization");
  setTimeout(() => window.ttIpc.send("request-localization"), 200);
})();
