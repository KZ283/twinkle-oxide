// Port of the Twinkle Tray settings window (SettingsWindow.jsx, SettingsOption.jsx, Slider.jsx,
// MonitorInfo.jsx, MonitorFeatures.jsx, Titlebar.jsx and SafeRender.jsx) to plain DOM code.
//
// The whole window renders from `S` (the state) again after each change. TT.morph() patches
// the live DOM, so focus, carets and slider drags stay.
//
// Differences from the original, on purpose:
// - No analytics option: the port has no analytics.
// - No "Get coordinates" button: the original asked a web service. The port makes no
//   network requests. Type the coordinates in.
// - Updates: a check only. The port never downloads or runs a file: "Open the download page"
//   opens the GitHub release page in the browser. Release notes show as plain text.
// - All text from settings and monitors goes into text nodes, never into HTML.
(function () {
  "use strict";
  const { h, icon, morph } = window.TT;
  const ipc = window.ttIpc;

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
    /** A translation with a node (such as a link) in place of {{1}}. */
    withNode(key, node) {
      const parts = this.t(key).split("{{1}}");
      return parts.length > 1 ? [parts[0], node, parts.slice(1).join("")] : [parts[0]];
    },
  };

  // ---------------------------------------------------------------- state
  const S = {
    raw: {},
    activePage: "general",
    monitors: {},
    languages: [],
    expanded: {},
    windowHistory: [],
    showAddFeatureOverlay: false,
    addFeatureMonitor: "",
    addFeatureValue: "",
    addFeatureError: false,
    vcpInputs: {}, // BrightnessFeatureSettings: text in the field, per hwid
    debugValues: {}, // MonitorInfo: slider values and the manual VCP fields, per monitor
    draggingIndex: -1,
  };
  let downKeys = {};
  let adjustmentTimesTimeout = false;
  const pageRef = { el: null };

  const uuid = () => crypto.randomUUID();
  const vcpStr = (code) => `0x${parseInt(code).toString(16).toUpperCase()}`;
  const monitorSort = (a, b) => (a.order === undefined ? 999 : a.order * 1) - (b.order === undefined ? 999 : b.order * 1);
  const monitorList = () => Object.values(S.monitors || {});
  const hasMonitors = () => S.monitors && Object.keys(S.monitors).length > 0;
  const numMonitors = () => monitorList().filter((m) => m.type != "none").length;
  const hwidOf = (m) => (Array.isArray(m.hwid) ? m.hwid : []);

  function getMonitorName(monitor, renames = S.raw.names || {}) {
    if (renames[monitor.id] !== undefined && renames[monitor.id] != "") return `${renames[monitor.id]} (${monitor.name})`;
    return monitor.name;
  }

  let renderQueued = false;
  function render() {
    if (renderQueued) return;
    renderQueued = true;
    requestAnimationFrame(() => {
      renderQueued = false;
      try {
        morph(document.getElementById("settings"), App());
      } catch (e) {
        // SafeRender: show the error in place of a blank window.
        console.error(e);
        document.getElementById("settings").replaceChildren(h("pre", { className: "try-catch-failure" }, `Error: ${e && e.message}`));
      }
    });
  }

  function sendSettings(obj) {
    window.sendSettings(obj);
  }

  /** setSetting(): "on"/"off" become true/false, as in the original. */
  function setSetting(setting, sentVal) {
    let value = sentVal;
    if (sentVal === "on") value = true;
    if (sentVal === "off") value = false;
    S.raw = Object.assign({}, S.raw, { [setting]: value });
    sendSettings({ [setting]: value });
    render();
  }

  // ---------------------------------------------------------------- components

  function SettingsOption(p) {
    const key = p.k || (typeof p.title === "string" ? p.title : "") + (p.className || "");
    const expanded = S.expanded[key] ?? p.startExpanded ?? false;
    return h("div", {
      className: `settings-option-elem ${p.className ?? ""}`,
      "data-expandable": p.expandable ? "true" : undefined,
      "data-force-expandable": p.forceExpandable ? "true" : "false",
      "data-expanded": expanded ? "true" : "false",
    },
      h("div", { className: "parent-panel" },
        p.icon ? h("div", { className: "option-icon icon" }, icon(p.icon)) : null,
        h("div", { className: "content-area" },
          p.title ? h("div", { className: "option-title" }, p.title) : null,
          p.description ? h("div", { className: "option-description" }, p.description) : null,
          p.content ? h("div", { className: "option-elem" }, p.content) : null,
        ),
        p.input ? h("div", { className: "input-area" }, p.input) : null,
        h("div", { className: "expand", onClick: () => { S.expanded[key] = !expanded; render(); } }, h("div", { className: "icon" }, icon("E70D"))),
      ),
      h("div", { className: "settings-option-children" }, h("div", { className: "children-inner" }, p.children)),
    );
  }

  /** `bare`: the original renders an array child list without the child panel. */
  function SettingsChild(p) {
    const kids = (p.children || []).filter((c) => c !== null && c !== undefined && c !== false);
    if (p.bare) return h("div", null, kids.length ? h("div", { className: "option-elem" }, kids) : null);
    return h("div", { className: `settings-child-elem ${p.className ?? ""}` },
      h("div", { className: "child-panel" },
        p.icon ? h("div", { className: "option-icon icon" }, icon(p.icon)) : null,
        h("div", { className: "content-area" },
          p.title ? h("div", { className: "child-option-title" }, p.title) : null,
          p.description ? h("div", { className: "child-option-description" }, p.description) : null,
          p.content ? h("div", { className: "option-elem" }, p.content) : null,
          kids.length ? h("div", { className: "option-elem" }, kids) : null,
        ),
        p.input ? h("div", { className: "input-area" }, p.input) : null,
      ),
    );
  }

  function Slider(p) {
    const min = (p.min || 0) * 1;
    const max = (p.max || 100) * 1;
    const cap = (level) => {
      let capped = level * 1;
      if (level < min) capped = min;
      else if (level > max) capped = max;
      return capped;
    };
    const level = cap(p.level === undefined ? 50 : p.level);
    const change = (e) => {
      const v = cap(e.target.value);
      if (isNaN(v)) return;
      if (p.onChange) p.onChange(v);
    };
    return h("div", { className: "monitor-item", "data-key": p.k },
      p.name ? h("div", { className: "name-row" },
        h("div", { className: "icon", style: { display: p.icon === false ? "none" : "block" } }, h("span", null, icon(p.monitortype == "wmi" ? "E770" : "E7F4"))),
        h("div", { className: "title" }, p.name),
        p.afterName,
      ) : null,
      h("div", { className: "input--range", "data-height": p.height },
        h("div", { className: "rangeGroup" },
          h("input", { type: "range", min, max, value: String(level), "data-percent": level + "%", onInput: change, className: "range" }),
          h("div", { className: "progress", style: { width: (level - min) * (100 / (max - min)) + "%" } }),
        ),
        h("input", { type: "number", min, max, value: String(Math.floor(level)), onInput: change, className: "val" }),
      ),
    );
  }

  /** A toggle bound to a setting. `inverse` shows "on" when the setting is false. */
  function renderToggle(setting, showText = true, textSide = "right", inverse = false) {
    const isActive = S.raw?.[setting] ? true : false;
    const visible = inverse ? !isActive : isActive;
    return h("div", { className: "inputToggle-generic", "data-textside": textSide },
      h("input", { type: "checkbox", checked: isActive, "data-checked": visible ? "true" : "false", onChange: (e) => setSetting(setting, e.target.checked) }),
      h("div", { className: "text" }, visible ? T.t("GENERIC_ON") : T.t("GENERIC_OFF")),
    );
  }

  /** A plain checkbox toggle with no text. */
  function checkToggle(checked, onChange) {
    return h("div", { className: "inputToggle-generic" },
      h("input", { type: "checkbox", checked: !!checked, "data-checked": checked ? "true" : "false", onChange }));
  }

  function select(value, options, onChange, attrs = {}) {
    return h("select", Object.assign({ value: String(value ?? ""), onChange }, attrs),
      options.map(([v, label]) => h("option", { value: String(v) }, label)));
  }

  function numberInput(value, min, max, onInput, attrs = {}) {
    return h("input", Object.assign({ type: "number", min, max, value: String(value ?? ""), onInput }, attrs));
  }

  function link(text, onClick) {
    return h("a", { href: "#", onClick: (e) => { e.preventDefault(); onClick(); } }, text);
  }

  const deleteIcon = () => h("span", { className: "icon" }, icon("E74D"));
  const noDisplays = () => h("div", { className: "no-displays-message" }, T.t("GENERIC_NO_COMPATIBLE_DISPLAYS"), h("br"), h("br"));

  function debugMonitorType(type) {
    const ok = (name) => [h("b", null, name), " ", h("span", { className: "icon green vfix" }, icon("E73D"))];
    const bad = (name) => [h("b", null, name), " ", h("span", { className: "icon red vfix" }, icon("EB90"))];
    if (type == "none") return bad("None");
    if (type == "ddcci") return ok("DDC/CI");
    if (type == "ddcci-hl") return ok("DDC/CI (HL)");
    if (type == "wmi") return ok("WMI");
    if (type == "studio-display") return ok("Studio Display");
    return bad(`Unknown (${type})`);
  }

  // ---------------------------------------------------------------- title bar and sidebar

  function Titlebar() {
    return h("div", { className: "window-titlebar" },
      h("div", {
        className: "titlebar-drag-region",
        // In place of -webkit-app-region: drag.
        onMousedown: (e) => { if (e.button === 0 && e.detail === 1) ipc.send("windowStartDrag"); },
        onDblclick: () => ipc.send("windowToggleMaximize"),
      }),
      h("div", { className: "window-title" }, h("div", { className: "appIcon", style: { display: "none" } }), h("div", null, T.t("SETTINGS_TITLE"))),
      h("div", { className: "window-controls-container" },
        h("div", { className: "window-icon-bg", onClick: () => ipc.send("windowMinimize") }, h("div", { className: "window-icon window-minimize" })),
        h("div", { className: "window-icon-bg", onClick: () => ipc.send("windowToggleMaximize") }, h("div", { className: "window-icon window-max-restore window-maximize" })),
        h("div", { className: "window-icon-bg window-close-bg", onClick: () => ipc.send("windowClose") }, h("div", { className: "window-icon window-close" })),
      ),
    );
  }

  function Sidebar() {
    const items = [
      { id: "general", label: T.t("SETTINGS_SIDEBAR_GENERAL"), icon: "E713" },
      { id: "monitors", label: T.t("SETTINGS_SIDEBAR_MONITORS"), icon: "E7F4" },
      { id: "features", label: T.t("SETTINGS_SIDEBAR_FEATURES"), icon: "E9E9" },
      { id: "time", label: T.t("SETTINGS_SIDEBAR_TIME"), icon: "E823" },
      { id: "hotkeys", label: T.t("SETTINGS_SIDEBAR_HOTKEYS"), icon: "F210" },
      { id: "updates", label: T.t("SETTINGS_SIDEBAR_UPDATES"), icon: "E895" },
      { id: "debug", label: "Debug", icon: "EBE8", type: "debug" },
    ];
    return items.map((item, index) => h("div", {
      className: "item",
      "data-key": item.id,
      "data-active": S.activePage === item.id ? "true" : "false",
      "data-type": item.type || "none",
      onClick: () => {
        S.activePage = item.id;
        if (pageRef.el) pageRef.el.scrollTop = 0;
        window.requestMonitors();
        render();
      },
    }, h("div", { className: "icon" }, icon(item.icon || "E770")), h("div", { className: "label" }, item.label || `Item ${index}`)));
  }

  // ---------------------------------------------------------------- General

  function PageGeneral() {
    const r = S.raw;
    const languages = [["system", T.t("SETTINGS_GENERAL_LANGUAGE_SYSTEM")], ...(S.languages || []).map((l) => [l.id, l.name])];
    const iconOption = (name, src) => h("div", { className: "icon-option", "data-active": r.icon === name ? "true" : "false", onClick: () => setSetting("icon", name) }, h("img", { src }));
    const featureLink = link(T.t("SETTINGS_GENERAL_ANALYTICS_LINK"), () => window.openURL("troubleshooting-features"));
    return [
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_GENERAL_TITLE")),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_STARTUP"), input: renderToggle("openAtLogin") }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_BRIGHTNESS_STARTUP_TITLE"), description: T.t("SETTINGS_GENERAL_BRIGHTNESS_STARTUP_DESC"), input: renderToggle("brightnessAtStartup") }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_DISABLE_ON_LOCK_SCREEN_TITLE"), description: T.t("SETTINGS_GENERAL_DISABLE_ON_LOCK_SCREEN_DESC"), input: renderToggle("disableOnLockScreen") }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_LANGUAGE_TITLE"), input: select(r.language, languages, (e) => setSetting("language", e.target.value)) }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_THEME_TITLE"), input: select(r.theme, [["default", T.t("SETTINGS_GENERAL_THEME_SYSTEM")], ["dark", T.t("SETTINGS_GENERAL_THEME_DARK")], ["light", T.t("SETTINGS_GENERAL_THEME_LIGHT")]], (e) => setSetting("theme", e.target.value)) }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_WINDOWS_UI_STYLE_TITLE"), input: select(r.windowsStyle, [["system", T.t("SETTINGS_GENERAL_THEME_SYSTEM")], ["win10", "Windows 10"], ["win11", "Windows 11"]], (e) => setSetting("windowsStyle", e.target.value)) }),
        h("div", { className: "win10only" }, SettingsOption({ k: "acrylic10", title: T.t("SETTINGS_GENERAL_ACRYLIC_TITLE"), description: T.t("SETTINGS_GENERAL_ACRYLIC_DESC"), input: renderToggle("useAcrylic") })),
        h("div", { className: "win11only" }, SettingsOption({ k: "mica11", title: T.t("SETTINGS_GENERAL_MICA_TITLE"), description: T.t("SETTINGS_GENERAL_MICA_DESC"), input: renderToggle("useAcrylic") })),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_TRAY_ICON_TITLE"), input: h("div", { className: "icons-row" }, iconOption("icon", "img/icon@4x.png"), iconOption("mdl2", "img/mdl2@4x.png"), iconOption("fluent", "img/fluent@4x.png")) }),
      ),
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_GENERAL_TROUBLESHOOTING")),
        SettingsOption({
          title: T.t("SETTINGS_GENERAL_DIS_MONITOR_FEATURES_TITLE"),
          description: T.withNode("SETTINGS_GENERAL_DIS_MONITOR_FEATURES_DESC", featureLink),
          expandable: true,
          children: [
            SettingsChild({ title: "Apple Studio Displays", input: renderToggle("disableAppleStudio", true, "right", true) }),
            SettingsChild({ title: "DDC/CI HL", input: renderToggle("disableHighLevel", true, "right", true) }),
            SettingsChild({ title: "HDR", input: renderToggle("disableHDR", true, "right", true) }),
            SettingsChild({ title: "WMIC", input: renderToggle("disableWMIC", true, "right", true) }),
            SettingsChild({ title: "WMI-Bridge", input: renderToggle("disableWMI", true, "right", true) }),
            SettingsChild({ title: "Win32-DisplayConfig", input: renderToggle("disableWin32", true, "right", true) }),
          ],
        }),
        SettingsOption({
          title: T.t("SETTINGS_GENERAL_LEGACY_DDC_TITLE"),
          description: T.t("SETTINGS_GENERAL_LEGACY_DDC_DESC"),
          input: h("div", { className: "inputToggle-generic", "data-textside": "right" },
            h("input", { type: "checkbox", checked: r.preferredDDCCIMethod == "legacy", "data-checked": r.preferredDDCCIMethod == "legacy" ? "true" : "false", onChange: (e) => setSetting("preferredDDCCIMethod", e.target.checked ? "legacy" : "accurate") }),
            h("div", { className: "text" }, r.preferredDDCCIMethod == "legacy" ? T.t("GENERIC_ON") : T.t("GENERIC_OFF"))),
        }),
        SettingsOption({
          title: T.t("SETTINGS_GENERAL_OVERLAY_TITLE"),
          description: T.t("SETTINGS_GENERAL_OVERLAY_DESC"),
          expandable: true,
          input: select(r.defaultOverlayType, [["disabled", T.t("SETTINGS_GENERAL_DIS_OVERLAY_TITLE")], ["safe", T.t("SETTINGS_GENERAL_ON_OVERLAY_TITLE")], ["aggressive", T.t("SETTINGS_GENERAL_FORCE_OVERLAY_TITLE")]], (e) => setSetting("defaultOverlayType", e.target.value)),
          children: [SettingsChild({ children: [h("p", null, h("i", null,
            h("b", null, T.t("SETTINGS_GENERAL_DIS_OVERLAY_TITLE") + ":"), " ", T.t("SETTINGS_GENERAL_DIS_OVERLAY_DESC"), h("br"),
            h("b", null, T.t("SETTINGS_GENERAL_ON_OVERLAY_TITLE") + ":"), " ", T.t("SETTINGS_GENERAL_ON_OVERLAY_DESC"), h("br"),
            h("b", null, T.t("SETTINGS_GENERAL_FORCE_OVERLAY_TITLE") + ":"), " ", T.t("SETTINGS_GENERAL_FORCE_OVERLAY_DESC")))] })],
        }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_AUTOBRIGHT_TITLE"), description: T.t("SETTINGS_GENERAL_AUTOBRIGHT_DESC"), input: renderToggle("disableAutoApply", true, "right", true) }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_SKIP_APPLY_TITLE"), description: T.t("SETTINGS_GENERAL_SKIP_APPLY_DESC"), expandable: true, children: skipRestoreMonitors() }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_SKIP_THEME_CHANGES_TITLE"), description: T.t("SETTINGS_GENERAL_SKIP_THEME_CHANGES_DESC"), input: renderToggle("disableThemeChanges", true, "right", true) }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_SKIP_POWER_EVENTS_TITLE"), description: T.t("SETTINGS_GENERAL_SKIP_POWER_EVENTS_DESC"), input: renderToggle("disablePowerNotifications", true, "right", true) }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_REPORT_TITLE"), description: T.t("SETTINGS_GENERAL_REPORT_DESC"), input: h("a", { className: "button", onClick: () => ipc.send("save-report") }, T.t("SETTINGS_GENERAL_REPORT_TITLE")) }),
        SettingsOption({ title: T.t("SETTINGS_GENERAL_RESET_TITLE"), description: T.t("SETTINGS_GENERAL_RESET_DESC"), input: h("a", { className: "button", onClick: () => window.resetSettings() }, T.t("SETTINGS_GENERAL_RESET_BUTTON")) }),
      ),
    ];
  }

  /** Toggles that edit a per-monitor map setting (hideDisplays, hdrDisplays, ...). */
  function monitorMapToggles(setting) {
    if (!hasMonitors()) return [SettingsChild({ title: T.t("GENERIC_NO_COMPATIBLE_DISPLAYS") })];
    return monitorList().map((monitor) => {
      const on = S.raw?.[setting]?.[monitor.key] ? true : false;
      return SettingsChild({
        icon: "E7F4",
        title: getMonitorName(monitor),
        input: checkToggle(on, (e) => {
          const map = Object.assign({}, S.raw?.[setting]);
          map[monitor.key] = e.target.checked;
          setSetting(setting, map);
        }),
      });
    });
  }

  function skipRestoreMonitors() {
    if (!hasMonitors()) return [SettingsChild({ title: T.t("GENERIC_NO_COMPATIBLE_DISPLAYS") })];
    return monitorList().map((monitor) => {
      const list = Array.isArray(S.raw?.userSkipReapply) ? S.raw.userSkipReapply.slice() : [];
      const id = hwidOf(monitor)[1];
      const on = list.indexOf(id) >= 0;
      return SettingsChild({
        icon: "E7F4",
        title: getMonitorName(monitor),
        input: checkToggle(on, (e) => {
          const index = list.indexOf(id);
          if (index >= 0 && !e.target.checked) list.splice(index, 1);
          else if (index === -1 && e.target.checked) list.push(id);
          setSetting("userSkipReapply", list);
        }),
      });
    });
  }

  // ---------------------------------------------------------------- Time

  function adjustmentTimesUpdated() {
    S.raw = Object.assign({}, S.raw, { adjustmentTimes: (S.raw.adjustmentTimes || []).slice() });
    render();
    // sendSettingsThrottle() of the original: send 2 s after the last change.
    clearTimeout(adjustmentTimesTimeout);
    adjustmentTimesTimeout = setTimeout(() => sendSettings({ adjustmentTimes: S.raw.adjustmentTimes.slice() }), 2000);
  }

  function adjustmentTimes() {
    const list = S.raw.adjustmentTimes || [];
    if (!list.length) return h("div");
    const times = window.getSunCalcTimes(S.raw.adjustmentTimeLatitude, S.raw.adjustmentTimeLongitude);
    const lat = parseFloat(S.raw.adjustmentTimeLatitude) || 0;
    const long = parseFloat(S.raw.adjustmentTimeLongitude) || 0;
    const canShowSunCalc = lat !== 0 && long !== 0;
    return list.map((time, index) => {
      let timeElem = h("input", { type: "time", min: "00:00", max: "23:59", value: time.time, onInput: (e) => {
        const v = e.target.value;
        if (!/^\d{1,2}:\d{2}$/.test(v)) return;
        time.time = v;
        adjustmentTimesUpdated();
      } });
      if (time.useSunCalc) {
        timeElem = select(time.sunCalc ?? "solarNoon", [
          ["dawn", `Dawn (${times.dawn})`], ["sunrise", `Sunrise (${times.sunrise})`], ["solarNoon", `Solar Noon (${times.solarNoon})`],
          ["goldenHour", `Golden Hour (${times.goldenHour})`], ["sunsetStart", `Sunset Start (${times.sunsetStart})`],
          ["sunset", `Sunset (${times.sunset})`], ["dusk", `Dusk (${times.dusk})`], ["night", `Night (${times.night})`],
        ], (e) => { time.sunCalc = e.target.value; adjustmentTimesUpdated(); });
      }
      return SettingsOption({
        k: "time" + index,
        className: "win10-has-background",
        content: h("div", { className: "input-row" }, timeElem,
          h("input", { type: "button", className: "button button-primary", value: T.t("SETTINGS_TIME_REMOVE"), onClick: () => { list.splice(index, 1); adjustmentTimesUpdated(); } })),
        input: h("div", { className: "inputToggle-generic", style: { display: canShowSunCalc ? "flex" : "none" } },
          h("input", { type: "checkbox", checked: !!time.useSunCalc, "data-checked": time.useSunCalc ? "true" : "false", onChange: (e) => { time.useSunCalc = e.target.checked; adjustmentTimesUpdated(); } }),
          h("div", { className: "text" }, T.t("SETTINGS_TIME_USE_SUN_POSITION"))),
        children: [adjustmentTimesMonitors(time, index)],
      });
    });
  }

  function adjustmentTimesMonitors(time, index) {
    if (S.raw.adjustmentTimeIndividualDisplays) {
      if (!time.monitors) time.monitors = {};
      return SettingsChild({ bare: true, children: monitorList().map((monitor) => {
        if (monitor.type == "none") return h("div");
        const level = time.monitors[monitor.id] >= 0 ? time.monitors[monitor.id] : time.brightness;
        return Slider({ k: monitor.id + ".brightness", min: 0, max: 100, name: getMonitorName(monitor), level, onChange: (v) => { time.monitors[monitor.id] = v; adjustmentTimesUpdated(); } });
      }) });
    }
    return SettingsChild({ children: [Slider({ k: index + ".brightness", name: T.t("GENERIC_ALL_DISPLAYS"), min: 0, max: 100, level: time.brightness, onChange: (v) => { time.brightness = v; adjustmentTimesUpdated(); } })] });
  }

  function PageTime() {
    const r = S.raw;
    return [
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_TIME_TITLE")),
        h("p", null, T.t("SETTINGS_TIME_DESC")),
        h("div", { className: "adjustmentTimes" }, adjustmentTimes()),
        h("p", null, h("a", { className: "button", onClick: () => {
          S.raw.adjustmentTimes = (S.raw.adjustmentTimes || []).concat([{ brightness: 50, time: "12:30", monitors: {}, useSunCalc: false, sunCalc: "sunrise" }]);
          adjustmentTimesUpdated();
        } }, "+ " + T.t("SETTINGS_TIME_ADD"))),
      ),
      h("div", { className: "pageSection" },
        SettingsOption({
          title: T.t("SETTINGS_TIME_SUN_TITLE"), description: T.t("SETTINGS_TIME_SUN_DESC"), expandable: true,
          children: [SettingsChild({ children: [h("div", { style: { display: "flex" } },
            h("div", { style: { marginRight: "6px", flex: "1" } },
              h("label", { style: { textTransform: "capitalize" } }, T.t("SETTINGS_TIME_LAT")),
              numberInput(r.adjustmentTimeLatitude * 1, -90, 90, (e) => setSetting("adjustmentTimeLatitude", e.target.value), { style: { width: "100%", boxSizing: "border-box" } })),
            h("div", { style: { flex: "1" } },
              h("label", { style: { textTransform: "capitalize" } }, T.t("SETTINGS_TIME_LONG")),
              numberInput(r.adjustmentTimeLongitude * 1, -180, 180, (e) => setSetting("adjustmentTimeLongitude", e.target.value), { style: { width: "100%", boxSizing: "border-box" } })),
          )] })],
        }),
        SettingsOption({ title: T.t("SETTINGS_TIME_INDIVIDUAL_TITLE"), description: T.t("SETTINGS_TIME_INDIVIDUAL_DESC"), input: renderToggle("adjustmentTimeIndividualDisplays") }),
        SettingsOption({ title: T.t("SETTINGS_TIME_ANIMATE_TITLE"), description: T.t("SETTINGS_TIME_ANIMATE_DESC"), input: renderToggle("adjustmentTimeAnimate") }),
        SettingsOption({ title: T.t("SETTINGS_TIME_TRANSITON_TITLE"), description: T.t("SETTINGS_TIME_TRANSITON_DESC"), input: select(r.adjustmentTimeSpeed, [
          ["slowest", T.t("GENERIC_SPEED_VERY_SLOW")], ["slow", T.t("GENERIC_SPEED_SLOW")], ["normal", T.t("GENERIC_SPEED_NORMAL")],
          ["faster", T.t("GENERIC_SPEED_FAST")], ["fastest", T.t("GENERIC_SPEED_VERY_FAST")], ["instant", T.t("GENERIC_SPEED_INSTANT")],
        ], (e) => setSetting("adjustmentTimeSpeed", e.target.value)) }),
        SettingsOption({ title: T.t("SETTINGS_TIME_STARTUP_TITLE"), description: T.t("SETTINGS_TIME_STARTUP_DESC"), input: renderToggle("checkTimeAtStartup") }),
      ),
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_TIME_IDLE_TITLE")),
        SettingsOption({
          k: "idle", title: T.t("SETTINGS_TIME_IDLE_TITLE"), description: T.t("SETTINGS_TIME_IDLE_DESC"), input: renderToggle("detectIdleTimeEnabled"),
          children: [SettingsChild({ content: h("div", { style: { display: "flex" } },
            h("div", { style: { marginRight: "6px" } }, h("label", { style: { textTransform: "capitalize" } }, T.t("GENERIC_MINUTES")),
              numberInput(r.detectIdleTimeMinutes * 1, 0, 600, (e) => setSetting("detectIdleTimeMinutes", e.target.value))),
            h("div", null, h("label", { style: { textTransform: "capitalize" } }, T.t("GENERIC_SECONDS")),
              numberInput(r.detectIdleTimeSeconds * 1, 0, 600, (e) => setSetting("detectIdleTimeSeconds", e.target.value))),
          ) })],
        }),
        SettingsOption({ title: T.t("SETTINGS_TIME_IDLE_FS_TITLE"), description: T.t("SETTINGS_TIME_IDLE_FS_DESC"), input: renderToggle("detectIdleCheckFullscreen") }),
        SettingsOption({ title: T.t("SETTINGS_TIME_IDLE_MEDIA_TITLE"), description: T.t("SETTINGS_TIME_IDLE_MEDIA_DESC"), input: renderToggle("detectIdleMedia") }),
      ),
    ];
  }

  // ---------------------------------------------------------------- Monitors

  function infoMonitors() {
    if (!hasMonitors()) return noDisplays();
    return monitorList().map((monitor) => {
      let brightness = monitor.brightness;
      let brightnessMax = monitor.brightnessMax;
      if (monitor.type == "ddcci" && !monitor.brightnessType) {
        brightness = "???";
        brightnessMax = "???";
      }
      return h("div", { className: "monitorItem", "data-key": monitor.key },
        h("br"),
        h("div", { className: "sectionSubtitle" }, h("div", { className: "icon" }, icon("E7F4")), h("div", null, monitor.name)),
        monitorDetails(monitor, getMonitorName(monitor), brightness, brightnessMax));
    });
  }

  function monitorDetails(monitor, name, brightness = monitor.brightness, brightnessMax = monitor.brightnessMax) {
    const commType = monitor.type === "ddcci" && monitor.highLevelSupported?.brightness ? "ddcci-hl" : monitor.type;
    return h("p", null,
      T.t("SETTINGS_MONITORS_DETAILS_NAME") + ": ", h("b", null, name),
      h("br"), T.t("SETTINGS_MONITORS_DETAILS_INTERNAL_NAME") + ": ", h("b", null, hwidOf(monitor)[1]),
      h("br"), T.t("SETTINGS_MONITORS_DETAILS_COMMUNICATION") + ": ", debugMonitorType(commType),
      h("br"), T.t("SETTINGS_MONITORS_DETAILS_BRIGHTNESS") + ": ", h("b", null, monitor.type == "none" ? T.t("GENERIC_NOT_SUPPORTED") : brightness),
      h("br"), T.t("SETTINGS_MONITORS_DETAILS_MAX_BRIGHTNESS") + ": ", h("b", null, monitor.type !== "ddcci" ? T.t("GENERIC_NOT_SUPPORTED") : brightnessMax),
      h("br"), T.t("SETTINGS_MONITORS_DETAILS_BRIGHTNESS_NORMALIZATION") + ": ", h("b", null, monitor.type == "none" ? T.t("GENERIC_NOT_SUPPORTED") : monitor.min + " - " + monitor.max),
      h("br"), T.t("SETTINGS_MONITORS_DETAILS_HDR") + ": ", h("b", null, monitor.hdr == "active" ? T.t("GENERIC_ACTIVE") : monitor.hdr == "supported" ? T.t("GENERIC_SUPPORTED") : T.t("GENERIC_UNSUPPORTED")));
  }

  function renameMonitors() {
    if (!hasMonitors()) return [SettingsChild({ content: noDisplays() })];
    return monitorList().filter((m) => m.type != "none").map((monitor) => SettingsChild({
      icon: "E7F4",
      title: monitor.name,
      input: h("input", {
        type: "text", "data-key": monitor.key, placeholder: T.t("SETTINGS_MONITORS_ENTER_NAME"), maxlength: 100,
        value: (S.raw.names || {})[monitor.id] || "",
        onInput: (e) => {
          const names = Object.assign({}, S.raw.names);
          names[monitor.id] = e.target.value;
          S.raw = Object.assign({}, S.raw, { names });
          sendSettings({ names });
          render();
        },
      }),
    }));
  }

  /** Drag to reorder (react-beautiful-dnd in the original). */
  function reorderMonitors() {
    if (!hasMonitors() || numMonitors() == 0) return noDisplays();
    const sorted = monitorList().slice(0).sort(monitorSort);
    const drop = (to) => {
      const from = S.draggingIndex;
      S.draggingIndex = -1;
      if (from < 0 || from === to) return render();
      const items = sorted.slice();
      const [moved] = items.splice(from, 1);
      items.splice(to, 0, moved);
      const order = items.map((m, idx) => {
        if (S.monitors[m.key]) S.monitors[m.key].order = idx;
        return { id: m.id, order: idx };
      });
      S.raw = Object.assign({}, S.raw, { order });
      sendSettings({ order });
      render();
    };
    return h("div", null, sorted.map((monitor, index) => {
      if (monitor.type == "none") return h("div", { "data-key": monitor.id });
      return h("div", {
        "data-key": monitor.id,
        draggable: "true",
        style: { userSelect: "none", background: S.draggingIndex === index ? "rgba(122, 122, 122, 0.2)" : "none" },
        onDragstart: (e) => { S.draggingIndex = index; e.dataTransfer.effectAllowed = "move"; e.dataTransfer.setData("text/plain", String(index)); render(); },
        onDragover: (e) => { e.preventDefault(); e.dataTransfer.dropEffect = "move"; },
        onDrop: (e) => { e.preventDefault(); drop(index); },
        onDragend: () => { if (S.draggingIndex >= 0) { S.draggingIndex = -1; render(); } },
      }, h("div", { className: "sectionSubtitle" }, h("div", { className: "icon" }, icon("E7F4")), h("div", null, getMonitorName(monitor))));
    }));
  }

  function getRemap(name) {
    const remaps = S.raw.remaps || {};
    if (remaps[name] === undefined) return { isFallback: true, min: 0, max: 100, calibration: [] };
    return remaps[name];
  }

  function remapsChanged(remaps) {
    S.raw = Object.assign({}, S.raw, { remaps });
    sendSettings({ remaps });
    render();
  }

  function minMaxChanged(value, type, name) {
    const remaps = JSON.parse(JSON.stringify(S.raw.remaps || {}));
    if (remaps[name] === undefined) remaps[name] = { min: 0, max: 100, calibration: [] };
    const r = remaps[name];
    // Keep min and max at least 10 apart, inside 0-100.
    if (type == "min") {
      r.min = value;
      if (r.min > r.max - 10) r.max = r.min + 10;
      if (r.max > 100) r.max = 100;
      if (r.min > r.max - 10) r.min = r.max - 10;
    } else {
      r.max = value;
      if (r.min > r.max - 10) r.min = r.max - 10;
      if (r.min < 0) r.min = 0;
      if (r.min > r.max - 10) r.max = r.min + 10;
    }
    remapsChanged(remaps);
  }

  function editCalibration(monitorID, fn) {
    const remaps = JSON.parse(JSON.stringify(S.raw.remaps || {}));
    if (remaps[monitorID] === undefined) remaps[monitorID] = { min: 0, max: 100, calibration: [] };
    if (!Array.isArray(remaps[monitorID].calibration)) remaps[monitorID].calibration = [];
    fn(remaps[monitorID].calibration);
    remapsChanged(remaps);
  }

  function minMaxMonitors() {
    if (!hasMonitors()) return noDisplays();
    return monitorList().map((monitor) => {
      if (monitor.type == "none") return h("div", { "data-key": monitor.name });
      let remap = getRemap(monitor.id);
      if (remap.isFallback) remap = getRemap(monitor.name); // the old method, by name
      const points = (getRemap(monitor.id).calibration || []).map((point, idx) => h("div", { className: "input-row", "data-key": String(idx) },
        h("div", { className: "monitor-item" }, h("label", null, "Input"),
          Slider({ level: point.input, onChange: (v) => editCalibration(monitor.id, (c) => { c[idx].input = v; }), height: "short" })),
        h("div", { className: "monitor-item" }, h("label", null, "Output"),
          Slider({ level: point.output, onChange: (v) => editCalibration(monitor.id, (c) => { c[idx].output = v; }), height: "short" })),
        h("div", { style: { display: "flex", alignItems: "flex-end" } },
          h("a", { className: "add-new button button-primary block", onClick: () => editCalibration(monitor.id, (c) => c.splice(idx, 1)) }, deleteIcon(), " ", h("span", null, T.t("GENERIC_DELETE"))))));
      return SettingsOption({
        k: "minmax" + monitor.id,
        icon: "E7F4",
        title: getMonitorName(monitor),
        children: [
          SettingsChild({ content: h("div", { className: "input-row" },
            h("div", { className: "monitor-item" }, h("label", null, T.t("GENERIC_MINIMUM")),
              Slider({ k: monitor.id + ".min", level: remap.min, monitortype: monitor.type, onChange: (v) => minMaxChanged(v, "min", monitor.id), height: "short" })),
            h("div", { className: "monitor-item" }, h("label", null, T.t("GENERIC_MAXIMUM")),
              Slider({ k: monitor.id + ".max", level: remap.max, monitortype: monitor.type, onChange: (v) => minMaxChanged(v, "max", monitor.id), height: "short" }))) }),
          SettingsChild({ content: h("div", { className: "calibration-points-menu" }, points,
            h("div", { className: "input-row" }, h("div", { className: "button", onClick: () => editCalibration(monitor.id, (c) => c.push({ input: 0, output: 100 })) }, "+ " + T.t("GENERIC_CALIBRATION_POINT")))) }),
        ],
      });
    });
  }

  function PageMonitors() {
    return [
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("GENERIC_ALL_DISPLAYS")),
        h("div", { className: "monitorItem-list" }, infoMonitors())),
      h("div", { className: "pageSection" },
        SettingsOption({ title: T.t("SETTINGS_MONITORS_RATE_TITLE"), description: T.t("SETTINGS_MONITORS_RATE_DESC"), input: select((S.raw.updateInterval || 500) * 1, [
          [100, T.t("SETTINGS_MONITORS_RATE_0")], [250, T.t("SETTINGS_MONITORS_RATE_1")], [500, T.t("SETTINGS_MONITORS_RATE_2")],
          [1000, T.t("SETTINGS_MONITORS_RATE_3")], [2000, T.t("SETTINGS_MONITORS_RATE_4")],
        ], (e) => setSetting("updateInterval", e.target.value * 1)) }),
        SettingsOption({ title: T.t("SETTINGS_MONITORS_HIDE_DISPLAYS_TITLE"), description: T.t("SETTINGS_MONITORS_HIDE_DISPLAYS_DESC"), expandable: true, children: monitorMapToggles("hideDisplays") }),
        SettingsOption({ title: T.t("SETTINGS_MONITORS_HIDE_INTERNAL_TITLE"), description: T.t("SETTINGS_MONITORS_HIDE_INTERNAL_DESC"), input: renderToggle("hideClosedLid") }),
        SettingsOption({ title: T.t("SETTINGS_MONITORS_RENAME_TITLE"), description: T.t("SETTINGS_MONITORS_RENAME_DESC"), expandable: true, children: renameMonitors() }),
        SettingsOption({ title: T.t("SETTINGS_MONITORS_REORDER_TITLE"), description: T.t("SETTINGS_MONITORS_REORDER_DESC"), expandable: true, children: [SettingsChild({ content: h("div", { className: "reorderList" }, reorderMonitors()) })] }),
        SettingsOption({ title: T.t("SETTINGS_MONITORS_SDR_SLIDER_TITLE"), description: T.t("SETTINGS_MONITORS_SDR_SLIDER_DESCRIPTION"), expandable: true, children: monitorMapToggles("sdrAsMainSliderDisplays") }),
      ),
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_MONITORS_NORMALIZE_TITLE")),
        h("p", null, T.t("SETTINGS_MONITORS_NORMALIZE_DESC")),
        h("p", null, T.t("SETTINGS_MONITORS_CALIBRATION_DESC")),
        minMaxMonitors()),
    ];
  }

  // ---------------------------------------------------------------- Features

  const IGNORE_CODES = ["0x10", "0x12", "0x13", "0x62", "0xD6", "0x60"];
  const INPUT_NAMES = {
    1: "VGA-1", 2: "VGA-2", 3: "DVI-1", 4: "DVI-2", 5: "Composite video 1", 6: "Composite video 2",
    7: "S-Video-1", 8: "S-Video-2", 9: "Tuner-1", 10: "Tuner-2", 11: "Tuner-3",
    12: "Component video (YPrPb/YCrCb) 1", 13: "Component video (YPrPb/YCrCb) 2", 14: "Component video (YPrPb/YCrCb) 3",
    15: "DisplayPort-1", 16: "DisplayPort-2", 17: "HDMI-1", 18: "HDMI-2",
  };
  const WINDOWS_ICONS = [
    "e897", "e706", "e70c", "e71d", "e727", "e733", "e734", "e73a", "e772", "e767", "e760", "e761", "e781", "e783", "e793",
    "e794", "e7a1", "e7b3", "e7e8", "e7f4", "e7f7", "e82f", "e836", "ea61", "ea80", "eb67", "ebaa", "edb1", "edb5", "f08c",
    "f093", "f094", "f095", "f096", "f0ce", "f1db", "f1e8", "f4a5", "f736", "f78b", "f785", "f78d", "f0b2", "e8be", "e88e",
    "e839", "e7fc", "e78b", "e713", "eb9f", "ed39", "ed3a",
  ];
  const findVCPCodeName = (code) => {
    for (const name in window.VCP_CODES) if (window.VCP_CODES[name] == code) return name;
    return false;
  };

  function toggleFeature(monitorHwid, featureRaw) {
    const feature = vcpStr(featureRaw);
    if (feature === "0x10" || feature === "0x13") return false; // brightness
    if (feature === "0x" || feature === "0xNAN") return false; // not valid
    const all = JSON.parse(JSON.stringify(S.raw.monitorFeatures || {}));
    if (!all[monitorHwid]) all[monitorHwid] = {};
    all[monitorHwid][feature] = all[monitorHwid][feature] ? false : true;
    S.raw = Object.assign({}, S.raw, { monitorFeatures: all });
    sendSettings({ monitorFeatures: all });
    render();
  }

  function featureSettings(hwid, vcp) {
    const all = S.raw.monitorFeaturesSettings || {};
    return Object.assign({ icon: "e897", iconType: "windows", iconText: "", iconPath: "", min: 0, max: 100, maxVisual: 100, linked: false }, all[hwid]?.[vcp]);
  }

  function setFeatureSetting(hwid, vcp, name, value) {
    const all = JSON.parse(JSON.stringify(S.raw.monitorFeaturesSettings || {}));
    if (!all[hwid]) all[hwid] = {};
    if (!all[hwid][vcp]) all[hwid][vcp] = {};
    all[hwid][vcp][name] = value;
    S.raw = Object.assign({}, S.raw, { monitorFeaturesSettings: all });
    sendSettings({ monitorFeaturesSettings: all });
    render();
  }

  function MonitorFeaturesSettings(hwid, vcp) {
    const s = featureSettings(hwid, vcp);
    const on = (name) => (v) => setFeatureSetting(hwid, vcp, name, v);
    const iconSettings = h("div", { className: "input-row" },
      h("div", { className: "field" }, h("label", null, T.t("GENERIC_SLIDER_INDICATOR_TYPE")),
        select(s.iconType, [["windows", T.t("GENERIC_ICON")], ["text", T.t("GENERIC_TEXT")]], (e) => on("iconType")(e.target.value), { style: { flex: "0.65" } })),
      s.iconType === "windows" ? h("div", { className: "field" }, h("label", null, T.t("GENERIC_SLIDER_ICON")),
        h("select", { value: s.icon, onChange: (e) => on("icon")(e.target.value), style: { fontFamily: `"Segoe Fluent Icons", "Segoe MDL2 Assets"` } },
          WINDOWS_ICONS.map((ic) => h("option", { value: ic, style: { fontFamily: `"Segoe Fluent Icons", "Segoe MDL2 Assets"`, fontSize: "18px" } }, icon(ic))))) : null,
      s.iconType === "text" ? h("div", { className: "field" }, h("label", null, T.t("GENERIC_SLIDER_TEXT")),
        h("input", { type: "text", maxlength: 40, value: s.iconText, placeholder: T.t("GENERIC_SLIDER_NAME"), onInput: (e) => on("iconText")(e.target.value) })) : null);
    return h("div", { className: "feature-toggle-settings" },
      IGNORE_CODES.indexOf(vcp) === -1 ? iconSettings : null,
      h("div", { className: "input-row" },
        Slider({ min: 0, max: 100, name: T.t("GENERIC_MINIMUM"), onChange: on("min"), level: s.min, height: "short", icon: false }),
        Slider({ min: 0, max: 100, name: T.t("GENERIC_MAXIMUM"), onChange: on("max"), level: s.max, height: "short", icon: false })),
      h("div", { className: "input-row" }, h("div", { className: "feature-toggle-row" },
        h("input", { type: "checkbox", checked: !!s.linked, "data-checked": s.linked ? "true" : "false", onChange: (e) => on("linked")(e.target.checked) }),
        h("div", { className: "feature-toggle-label" }, h("span", null, T.t("SETTINGS_FEATURES_LINKED_TO_BRIGHTNESS"))))),
      h("div", { style: { display: s.linked ? "block" : "none" } }, h("br"),
        Slider({ min: 0, max: 100, name: T.t("SETTINGS_FEATURES_STOP_ON_BRIGHTNESS"), onChange: on("maxVisual"), level: s.maxVisual ?? 100, height: "short", icon: false })));
  }

  /** BrightnessFeatureSettings: a custom VCP code for brightness, "0x00".."0xFF". */
  function BrightnessFeatureSettings(hwid) {
    const current = S.raw.userDDCBrightnessVCPs?.[hwid] || "";
    const value = S.vcpInputs[hwid] ?? current;
    return h("div", { className: "feature-toggle-settings" },
      h("p", { className: "description", style: { marginBottom: "12px", opacity: "0.8", fontSize: "12px" } }, T.t("SETTINGS_FEATURES_BRIGHTNESS_VCP_INFO")),
      h("div", { className: "input-row" }, h("div", { className: "field", style: { flex: "1" } },
        h("label", null, T.t("SETTINGS_FEATURES_ADD_VCP")),
        h("input", { type: "text", maxlength: 6, value, placeholder: "0x10", style: { maxWidth: "120px" }, onInput: (e) => {
          const v = e.target.value.trim();
          S.vcpInputs[hwid] = v;
          const vcps = Object.assign({}, S.raw.userDDCBrightnessVCPs || {});
          if (v === "") delete vcps[hwid];
          else {
            const parsed = parseInt(v, 16);
            if (isNaN(parsed) || parsed < 0 || parsed > 0xff) return; // not valid: do not save
            vcps[hwid] = v;
          }
          setSetting("userDDCBrightnessVCPs", vcps);
        } }))),
      h("p", { className: "description", style: { marginTop: "8px", opacity: "0.7", fontSize: "12px" } }, T.t("SETTINGS_FEATURES_BRIGHTNESS_VCP_DESC")));
  }

  function MonitorFeatures(monitor) {
    const hwid = hwidOf(monitor)[1];
    const monitorFeatures = (S.raw.monitorFeatures || {})[hwid] || {};
    const features = monitor.features || {};
    const out = [];
    const toggle = (vcp) => checkToggle(monitorFeatures[vcp], () => toggleFeature(hwid, vcp));
    if (monitor.ddcciSupported && Object.keys(features).length > 0) {
      if (features["0x10"]) {
        out.push(SettingsOption({ k: hwid + "0x10", className: "monitor-feature-item", icon: "e706", title: T.t("PANEL_LABEL_BRIGHTNESS"), expandable: true,
          children: [SettingsChild({ children: [BrightnessFeatureSettings(hwid)] })] }));
      }
      for (const [vcp, ic, label] of [["0x12", "E793", "PANEL_LABEL_CONTRAST"], ["0x62", "E767", "PANEL_LABEL_VOLUME"]]) {
        if (!features[vcp]) continue;
        out.push(SettingsOption({ k: hwid + vcp, className: "monitor-feature-item", icon: ic, title: T.t(label), expandable: true, input: toggle(vcp),
          children: [SettingsChild({ children: [MonitorFeaturesSettings(hwid, vcp)] })] }));
      }
      const inputs = features["0x60"];
      if (Array.isArray(inputs) && inputs[1]) {
        out.push(SettingsOption({ k: hwid + "0x60", className: "monitor-feature-item", icon: "e839", title: `${T.t("PANEL_LABEL_INPUTS")} ⚠️`, expandable: true, input: toggle("0x60"),
          children: [SettingsChild({ description: [
            h("div", { style: { display: "flex", flexWrap: "wrap", gap: "10px" } },
              (Array.isArray(inputs[1]) ? inputs[1] : []).map((e) => h("div", { className: "button", style: { color: features["0x60"] === e ? "red" : "" } }, INPUT_NAMES[e]))),
            h("div", { style: { marginTop: "10px" } }, "⚠️ " + T.t("GENERIC_DDC_WARNING")),
          ] })] }));
      }
      if (features["0xD6"]) {
        out.push(SettingsOption({ k: hwid + "0xD6", className: "monitor-feature-item", icon: "E7E8", title: `${T.t("PANEL_LABEL_OFF_ON")} ⚠️`, expandable: true, input: toggle("0xD6"),
          children: [SettingsChild({ description: `⚠️ ${T.t("GENERIC_DDC_WARNING")}` })] }));
      }
      const deleteFeature = (vcp) => {
        const mf = JSON.parse(JSON.stringify(S.raw.monitorFeatures || {}));
        const mfs = JSON.parse(JSON.stringify(S.raw.monitorFeaturesSettings || {}));
        if (mf[hwid]) delete mf[hwid][vcp];
        if (mfs[hwid]) delete mfs[hwid][vcp];
        S.raw = Object.assign({}, S.raw, { monitorFeatures: mf, monitorFeaturesSettings: mfs });
        sendSettings({ monitorFeatures: mf, monitorFeaturesSettings: mfs });
        render();
      };
      for (const vcp in monitorFeatures) {
        if (IGNORE_CODES.indexOf(vcp) !== -1 || monitorFeatures[vcp] === undefined) continue;
        const s = (S.raw.monitorFeaturesSettings || {})[hwid]?.[vcp];
        const name = s?.iconType === "text" && s?.iconText?.length ? s.iconText : "Custom Feature";
        const ic = s?.iconType === "windows" && s?.icon ? s.icon : "E9E9";
        out.push(SettingsOption({ k: hwid + vcp, className: "monitor-feature-item", icon: ic, title: `${name} (${vcp})`, expandable: true,
          input: h("div", { className: "input-row" }, h("div", { style: { cursor: "pointer" }, onClick: () => deleteFeature(vcp) }, deleteIcon()), toggle(vcp)),
          children: [SettingsChild({ children: [MonitorFeaturesSettings(hwid, vcp)] })] }));
      }
      if (monitor.vcpCodes && typeof monitor.vcpCodes === "object" && Object.values(monitor.vcpCodes).length) {
        const list = Object.keys(monitor.vcpCodes).map((code) => h("div", { className: "vcp-code" }, h("b", null, code), ": " + (findVCPCodeName(code) || "???"),
          monitor.vcpCodes[code].length ? h("div", { className: "supported-values" }, `${T.t("SETTINGS_FEATURES_VCP_EXPECTED")}: ${monitor.vcpCodes[code].toString()}`) : ""));
        out.push(SettingsOption({ k: hwid + "vcp-codes", className: "monitor-feature-item", description: T.t("SETTINGS_FEATURES_VCP_LIST_TITLE"), expandable: true, forceExpandable: true,
          children: [SettingsChild({ children: [h("div", { className: "detected-vcp-codes" }, h("div", { className: "vcp-code" }, "⚠️ " + T.t("SETTINGS_FEATURES_VCP_LIST_DESC"), h("br"), h("br")), list)] })] }));
      }
      out.push(h("div", { className: "input-row" }, h("p", null, h("a", { className: "button", onClick: () => {
        Object.assign(S, { showAddFeatureOverlay: true, addFeatureMonitor: hwid, addFeatureValue: "", addFeatureError: false });
        render();
        requestAnimationFrame(() => requestAnimationFrame(() => document.querySelector(".add-feature-overlay input[type=text]")?.focus()));
      } }, "+ " + T.t("SETTINGS_FEATURES_ADD")))));
    } else {
      out.push(h("p", null, T.t("SETTINGS_FEATURES_UNSUPPORTED")));
    }
    return h("div", { "data-key": monitor.key }, h("br"),
      h("div", { className: "sectionSubtitle" }, h("div", { className: "icon" }, icon("E7F4")), h("div", null, monitor.name)), out);
  }

  function PageFeatures() {
    return [
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_SIDEBAR_FEATURES")),
        h("p", null, T.t("SETTINGS_FEATURES_DESCRIPTION")),
        hasMonitors() ? monitorList().map(MonitorFeatures) : noDisplays()),
      h("div", { className: "pageSection" },
        SettingsOption({ title: T.t("SETTINGS_FEATURES_CUR_BRIGHTNESS_TITLE"), description: T.t("SETTINGS_FEATURES_CUR_BRIGHTNESS_DESC"), input: renderToggle("getDDCBrightnessUpdates") }),
        SettingsOption({
          title: T.t("SETTINGS_FEATURES_POWER_TITLE"), description: T.t("SETTINGS_FEATURES_POWER_DESC"),
          input: select(S.raw.ddcPowerOffValue, [[4, `${T.t("SETTINGS_FEATURES_POWER_STANDBY")} (4) ⚠️`], [5, `${T.t("SETTINGS_FEATURES_POWER_OFF")} (5)`], [6, `${T.t("SETTINGS_FEATURES_POWER_COMPAT")} (4 & 5)`]],
            (e) => setSetting("ddcPowerOffValue", parseInt(e.target.value))),
          children: [SettingsChild({ description: ["⚠️ ", h("em", null, T.t("SETTINGS_FEATURES_POWER_WARNING"))] })],
        })),
    ];
  }

  function AddFeatureOverlay() {
    const ok = () => {
      const vcp = vcpStr(S.addFeatureValue);
      const isActive = (S.raw.monitorFeatures || {})[S.addFeatureMonitor]?.[vcp];
      if (isActive) {
        S.addFeatureError = true;
        render();
      } else {
        S.showAddFeatureOverlay = false;
        toggleFeature(S.addFeatureMonitor, vcp);
      }
    };
    const cancel = () => { S.showAddFeatureOverlay = false; render(); };
    return h("div", { className: "add-feature-overlay", "data-show": S.showAddFeatureOverlay ? "true" : "false" },
      h("div", { className: "inner" },
        h("div", { className: "input-row" }, h("div", { className: "field" },
          h("p", null, T.t("SETTINGS_FEATURES_ADD_DESC")),
          h("label", null, T.t("SETTINGS_FEATURES_ADD_VCP")),
          h("input", { type: "text", maxlength: 6, placeholder: T.t("SETTINGS_FEATURES_ADD_PLACEHOLDER"), value: S.addFeatureValue,
            onInput: (e) => { S.addFeatureValue = e.target.value; render(); },
            onKeyup: (e) => { if (e.key === "Enter" && S.addFeatureValue) ok(); else if (e.key === "Escape") cancel(); } }))),
        h("div", { className: "input-row", style: { display: S.addFeatureError ? "block" : "none" } }, h("p", null, h("b", null, T.t("SETTINGS_FEATURES_ADD_EXISTS")))),
        h("div", { className: "input-row flex-end" },
          h("input", { type: "button", value: "Cancel", className: "button", onClick: cancel }),
          h("input", { type: "button", value: "OK", className: "button", onClick: ok }))));
  }

  // ---------------------------------------------------------------- Hotkeys and profiles

  function cleanUpKeyboardKeys(inKey, code = false) {
    let key = inKey.length == 1 ? inKey.toUpperCase() : inKey;
    key = { Meta: "Super", " ": "Space", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", "+": "Plus", "-": "Minus" }[key] || key;
    if (code >= 96 && code <= 105) key = "num" + (code - 96);
    key = { 106: "nummult", 107: "numadd", 109: "numsub", 110: "numdec", 111: "numdiv" }[code] || key;
    return key;
  }

  const defaultAction = () => ({ type: "set", target: "brightness", monitors: {}, allMonitors: true, value: 50, values: [50], id: uuid() });
  // An action with no display selected changes all displays (`action_uses_all` in hotkeys.rs),
  // so the "All displays" box shows a check mark for it. The power mode, typed VCP codes
  // and a level of 0 need a selection or "All displays".
  const usesAllMonitors = (action) => {
    if (action.allMonitors) return true;
    const zero = (v) => !(parseInt(v, 10) > 0);
    if (action.type === "set" && zero(action.value)) return false;
    if (action.type === "cycle" && (!Array.isArray(action.values) || action.values.every(zero))) return false;
    const target = typeof action.target === "string" ? action.target : "brightness";
    if (!["brightness", "sdr", "contrast", "volume"].includes(target)) return false;
    const m = action.monitors;
    return !(m && typeof m === "object" && !Array.isArray(m) && Object.values(m).some(Boolean));
  };

  function hotkeysChanged() {
    const hotkeys = (S.raw.hotkeys || []).slice();
    S.raw = Object.assign({}, S.raw, { hotkeys });
    sendSettings({ hotkeys });
    render();
  }

  function ActionItem(action, title, onChange, onDelete) {
    const showDisplaysList = action.type != "off" && action.type != "refresh";
    const monitorsList = () => {
      if (usesAllMonitors(action)) return null;
      if (!hasMonitors()) return h("div", { className: "no-displays-message option-description", style: { lineHeight: "1.35" } }, T.t("GENERIC_NO_COMPATIBLE_DISPLAYS"));
      return monitorList().filter((m) => m.type !== "none").map((monitor) => h("div", { className: "feature-toggle-row", "data-key": monitor.key },
        h("input", { type: "checkbox", checked: !!action.monitors?.[monitor.id], "data-checked": action.monitors?.[monitor.id] ? "true" : "false", onChange: (e) => {
          if (!action.monitors) action.monitors = {};
          action.monitors[monitor.id] = e.target.checked;
          onChange();
        } }),
        h("div", { className: "feature-toggle-label", style: { display: "flex", alignItems: "center", gap: "8px" } }, getMonitorName(monitor))));
    };
    const hotkeyInput = () => {
      if (action.type === "off") return h("div", { className: "input-row" }, h("p", { style: { lineHeight: "1.2" } }, T.t("SETTINGS_HOTKEY_OFF_WARN")));
      if (action.type === "refresh") return null;
      let selectValue = action.target;
      if (!["brightness", "sdr", "contrast", "volume", "powerState"].includes(selectValue)) selectValue = "vcp";
      const valueInput = (value, onValue) => numberInput(value ?? 0, -65535, 65535, (e) => onValue(e.target.value ?? 0), { placeholder: T.t("SETTINGS_HOTKEY_VALUE_PLACEHOLDER") });
      const single = h("div", { className: "input-row hotkey-action-value" }, h("div", { className: "hotkey-value field" },
        h("label", null, T.t("SETTINGS_HOTKEY_VALUE")), valueInput(action.value, (v) => { action.value = v; onChange(); })));
      const list = h("div", { className: "input-row hotkey-action-values" }, h("div", { className: "hotkey-values-list" },
        h("label", null, T.t("SETTINGS_HOTKEY_VALUES")),
        (action.values || []).map((value, idx2) => h("div", { className: "hotkey-value", "data-key": String(idx2) },
          valueInput(value, (v) => { action.values[idx2] = v; onChange(); }),
          idx2 ? h("input", { type: "button", className: "button", value: T.t("GENERIC_DELETE"), onClick: () => { action.values.splice(idx2, 1); onChange(); } }) : null)),
        h("p", null, h("a", { className: "button button-primary", onClick: () => { if (!action.values) action.values = []; action.values.push(50); onChange(); } }, "+ " + T.t("SETTINGS_HOTKEY_ADD_VALUE")))));
      return [
        h("div", { className: "input-row hotkey-action-type" }, h("div", { className: "field" },
          h("label", null, T.t("SETTINGS_HOTKEY_TARGET")),
          select(selectValue, [["brightness", T.t("PANEL_LABEL_BRIGHTNESS")], ["contrast", T.t("PANEL_LABEL_CONTRAST")], ["volume", T.t("PANEL_LABEL_VOLUME")], ["vcp", T.t("SETTINGS_FEATURES_ADD_VCP")], ["sdr", T.t("SETTINGS_FEATURES_SDR_BRIGHTNESS")]],
            (e) => {
              action.target = e.target.value === "vcp" ? "" : e.target.value;
              // A typed code can be a reset: the user must select "All displays" for it.
              if (!action.target) action.allMonitors = false;
              onChange();
            }))),
        h("div", { className: "input-row hotkey-action-code", style: { display: selectValue === "vcp" ? "block" : "none" } }, h("div", { className: "field" },
          h("label", null, T.t("SETTINGS_FEATURES_ADD_VCP")),
          h("input", { type: "text", maxlength: 6, value: action.target ?? "", placeholder: T.t("SETTINGS_FEATURES_ADD_PLACEHOLDER"), onInput: (e) => { action.target = e.target.value; onChange(); } }))),
        action.type === "cycle" ? list : single,
      ];
    };
    return h("div", { className: "action-item-base" },
      onDelete
        ? h("div", { className: "" }, h("a", { className: "button button-primary", onClick: onDelete }, deleteIcon(), " ", h("span", null, title)), h("br"), h("br"))
        : h("div", { className: "option-title" }, title),
      h("div", { className: "input-row" },
        h("div", { className: "hotkey-monitors-list", style: { display: showDisplaysList ? "block" : "none" } },
          h("div", { className: "input-row" }, h("div", { className: "field" },
            h("div", { className: "feature-toggle-row" },
              h("input", { type: "checkbox", checked: usesAllMonitors(action), "data-checked": usesAllMonitors(action) ? "true" : "false", onChange: (e) => {
                action.allMonitors = e.target.checked;
                // Without a selection, start the list with each display selected (not for the
                // actions that need a selection: their list starts empty).
                if (!e.target.checked && usesAllMonitors(action)) {
                  action.monitors = Object.fromEntries(monitorList().filter((m) => m.type !== "none").map((m) => [m.id, true]));
                }
                onChange();
              } }),
              h("div", { className: "feature-toggle-label" }, T.t("GENERIC_ALL_DISPLAYS"))),
            monitorsList()))),
        h("div", { className: "hotkey-action-fields" },
          h("div", { className: "input-row" }, h("div", { className: "field" },
            h("label", null, T.t("SETTINGS_HOTKEY_ACTION")),
            select(action.type, [["set", T.t("SETTINGS_HOTKEY_ACTION_SET")], ["offset", T.t("SETTINGS_HOTKEY_ACTION_OFFSET")], ["cycle", T.t("SETTINGS_HOTKEY_ACTION_CYCLE")], ["off", T.t("PANEL_BUTTON_TURN_OFF_DISPLAYS")], ["refresh", T.t("GENERIC_REFRESH_DISPLAYS")]],
              (e) => { action.type = e.target.value; onChange(); }))),
          hotkeyInput())));
  }

  function hotkeyList() {
    const hotkeys = Array.isArray(S.raw.hotkeys) ? S.raw.hotkeys : [];
    return hotkeys.map((hotkey, idx) => SettingsOption({
      k: "hotkey" + hotkey.id,
      className: "win10-has-background",
      expandable: true,
      content: h("div", { className: "row hotkey-combo-input" },
        h("input", { type: "text", readOnly: true, placeholder: T.t("SETTINGS_HOTKEYS_PRESS_KEYS_HINT"), value: hotkey.accelerator || "",
          onKeydown: (e) => {
            e.preventDefault();
            const key = cleanUpKeyboardKeys(e.key, e.keyCode);
            if (downKeys[key] === undefined) {
              downKeys[key] = true;
              hotkey.accelerator = Object.keys(downKeys).join("+");
              hotkeysChanged();
            }
          },
          onKeyup: (e) => { delete downKeys[cleanUpKeyboardKeys(e.key, e.keyCode)]; },
          onBlur: () => { downKeys = {}; } }),
        h("input", { type: "button", value: T.t("GENERIC_CLEAR"), onClick: () => { downKeys = {}; hotkey.accelerator = ""; hotkeysChanged(); } }),
        hotkey?.active ? h("div", { className: "status icon active" }, icon("E73E")) : h("div", { className: "status icon inactive" })),
      input: h("a", { className: "button button-primary", onClick: () => { hotkeys.splice(idx, 1); hotkeysChanged(); } }, deleteIcon(), " ", h("span", null, T.t("GENERIC_DELETE"))),
      children: [
        ...(hotkey.actions || []).map((action, actionIdx) => SettingsChild({ children: [ActionItem(action, `${T.t("SETTINGS_HOTKEY_ACTION")} #${actionIdx + 1}`, hotkeysChanged, () => { hotkey.actions.splice(actionIdx, 1); hotkeysChanged(); })] })),
        SettingsChild({ children: [h("a", { className: "button full-width", onClick: () => { if (!hotkey.actions?.length) hotkey.actions = []; hotkey.actions.push(defaultAction()); hotkeysChanged(); } }, "+ " + T.t("SETTINGS_HOTKEY_ADD_ACTION"))] }),
      ],
    }));
  }

  function profilesChanged(immediate) {
    const profiles = (S.raw.profiles || []).slice();
    S.raw = Object.assign({}, S.raw, { profiles });
    if (immediate) window.sendSettingsImmediate({ profiles });
    else sendSettings({ profiles });
    render();
  }

  function AppProfile(profile, idx) {
    if (!profile.monitors) profile.monitors = {};
    const update = (key, value) => { profile[key] = value; profilesChanged(false); };
    const toggleRow = (checked, label, onChange) => h("div", { className: "feature-toggle-row" },
      h("input", { type: "checkbox", checked: !!checked, "data-checked": checked ? "true" : "false", onChange }),
      h("div", { className: "feature-toggle-label" }, h("span", null, label)));
    return SettingsOption({
      k: "profile" + profile.uuid,
      className: "appProfileItem win10-has-background",
      expandable: true,
      title: h("input", { type: "text", maxlength: 100, placeholder: T.t("SETTINGS_PROFILES_NAME"), value: profile.name || "", style: { width: "100%" }, onInput: (e) => update("name", e.target.value) }),
      input: h("a", { className: "add-new button button-primary block", onClick: () => { S.raw.profiles.splice(idx, 1); profilesChanged(true); } }, deleteIcon(), " ", h("span", null, T.t("GENERIC_DELETE"))),
      children: [
        SettingsChild({ content: [
          toggleRow(profile.setBrightness, T.t("SETTINGS_PROFILES_BRIGHTNESS_TOGGLE"), (e) => update("setBrightness", e.target.checked)),
          h("div", { className: "profile-monitors" }, profile.setBrightness ? monitorList().filter((m) => m.type != "none").map((monitor) =>
            Slider({ k: monitor.id + ".brightness", min: 0, max: 100, name: monitor.name, height: "short", level: profile.monitors?.[monitor.id] ?? 50,
              onChange: (level) => { profile.monitors[monitor.id] = level; update("monitors", profile.monitors); } })) : null),
          profile.setBrightness ? toggleRow(profile.showInMenu, T.t("SETTINGS_PROFILES_SHOW_MENU"), (e) => update("showInMenu", e.target.checked)) : null,
        ] }),
        SettingsChild({ content: [
          h("div", { className: "option-title" }, `${T.t("SETTINGS_PROFILES_TRIGGER_TITLE")} (${T.t("GENERIC_OPTIONAL")})`),
          h("br"),
          h("label", null, T.t("SETTINGS_PROFILES_APP_PATH")),
          h("p", null, T.t("SETTINGS_PROFILES_APP_DESC")),
          h("input", { type: "text", maxlength: 260, placeholder: T.t("SETTINGS_PROFILES_APP_PATH"), value: profile.path || "", style: { width: "100%" }, onInput: (e) => update("path", e.target.value) }),
          h("label", null, T.t("SETTINGS_PROFILES_OVERLAY_TITLE")),
          h("p", null, T.t("SETTINGS_PROFILES_OVERLAY_DESC")),
          select(profile.overlayType, [["normal", T.t("GENERIC_DEFAULT")], ["safe", T.t("SETTINGS_GENERAL_DIS_OVERLAY_TITLE")], ["disabled", T.t("SETTINGS_GENERAL_ON_OVERLAY_TITLE")], ["aggressive", T.t("SETTINGS_GENERAL_FORCE_OVERLAY_TITLE")]],
            (e) => update("overlayType", e.target.value)),
        ] }),
      ],
    });
  }

  function PageHotkeys() {
    const r = S.raw;
    return [
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_HOTKEYS_TITLE")),
        h("p", null, T.t("SETTINGS_HOTKEYS_DESC")),
        h("div", { className: "hotkey-monitors" }, hotkeyList(),
          h("p", null, h("a", { className: "button", onClick: () => {
            S.raw.hotkeys = (Array.isArray(S.raw.hotkeys) ? S.raw.hotkeys : []).concat([{ accelerator: "", actions: [defaultAction()], id: uuid() }]);
            hotkeysChanged();
          } }, "+ " + T.t("SETTINGS_HOTKEYS_ADD"))))),
      h("div", { className: "pageSection" },
        SettingsOption({ title: T.t("SETTINGS_HOTKEYS_BREAK_TITLE"), description: T.t("SETTINGS_HOTKEYS_BREAK_DESC"), input: renderToggle("hotkeysBreakLinkedLevels") })),
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_GENERAL_SCROLL_TITLE")),
        SettingsOption({
          k: "scroll", title: T.t("SETTINGS_GENERAL_SCROLL_TITLE"), description: T.t("SETTINGS_GENERAL_SCROLL_DESC"), input: renderToggle("scrollShortcut"),
          children: [
            SettingsChild({ title: T.t("SETTINGS_HOTKEYS_SCROLL_AMOUNT"), className: "win10-stack-input", input: numberInput(r.scrollShortcutAmount, 1, 100, (e) => {
              const v = parseInt(e.target.value);
              if (!isNaN(v)) setSetting("scrollShortcutAmount", v);
            }, { step: 1 }) }),
            SettingsChild({ title: T.t("SETTINGS_HOTKEYS_INVERT_SCROLL_TITLE"), description: T.t("SETTINGS_HOTKEYS_INVERT_SCROLL_DESC"), input: renderToggle("invertScroll") }),
          ],
        })),
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_HOTKEYS_TOD_TITLE")),
        SettingsOption({
          k: "tod", title: T.t("SETTINGS_HOTKEYS_TOD_TITLE"), description: T.t("SETTINGS_HOTKEYS_TOD_DESC"),
          input: select(r.sleepAction, [["none", T.t("SETTINGS_HOTKEYS_TOD_NONE")], ["ps", T.t("SETTINGS_HOTKEYS_TOD_SOFT")], ["ddcci", T.t("SETTINGS_HOTKEYS_TOD_HARD")], ["ps_ddcci", T.t("SETTINGS_HOTKEYS_TOD_BOTH")]],
            (e) => setSetting("sleepAction", e.target.value)),
          children: [SettingsChild({ description: h("div", null, h("i", null, T.t("SETTINGS_HOTKEYS_TOD_NOTE")),
            r.sleepAction === "ddcci" || r.sleepAction === "ps_ddcci" ? h("div", { className: "ddc-warning" }, h("br"), "⚠️ ", h("em", null, T.t("GENERIC_DDC_WARNING"))) : null) })],
        }),
        h("p")),
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_PROFILES_TITLE")),
        h("p", null, T.t("SETTINGS_PROFILES_DESC")),
        h("div", { className: "hotkey-profiles" },
          (Array.isArray(r.profiles) ? r.profiles : []).map(AppProfile),
          h("p", null, h("a", { className: "add-new button", onClick: () => {
            if (!Array.isArray(S.raw.profiles)) S.raw.profiles = [];
            S.raw.profiles.push({ id: uuid(), uuid: uuid(), name: "", overlayType: "normal", setBrightness: false, monitors: {}, showInMenu: false });
            profilesChanged(false);
          } }, "+ " + T.t("SETTINGS_PROFILES_ADD"))))),
    ];
  }

  // ---------------------------------------------------------------- Updates and Debug

  function PageUpdates() {
    const version = window.version || "not available";
    const parts = T.t("SETTINGS_UPDATES_VERSION").split("{{1}}");
    const u = S.update;
    const r = S.raw;
    let status = null;
    if (S.checking) {
      status = h("p", null, "Checking for updates…");
    } else if (u && !u.current && u.version) {
      status = h("div", null,
        h("p", null, h("b", null, T.t("SETTINGS_UPDATES_AVAILABLE") + ` (${u.version})`)),
        u.changelog ? h("div", { className: "changelog plain" }, h("h3", null, u.version), u.changelog) : null,
        h("br"),
        h("a", { className: "button", onClick: () => window.openUpdatePage() }, "Open the download page"));
    } else if (u && u.current) {
      status = h("p", null, "You have the newest version.");
    } else if (u && u.error) {
      status = h("p", null, "Could not check for updates. Check the internet connection, then try again.");
    }
    return [
      h("div", { className: "pageSection" },
        h("div", { className: "sectionTitle" }, T.t("SETTINGS_UPDATES_TITLE")),
        h("p", null, parts[0], h("b", null, version), parts.slice(1).join("")),
        status),
      h("div", { className: "pageSection" },
        SettingsOption({ title: T.t("SETTINGS_UPDATES_AUTOMATIC_TITLE"), description: T.t("SETTINGS_UPDATES_AUTOMATIC_DESC"), input: renderToggle("checkForUpdates") }),
        SettingsOption({ title: T.t("SETTINGS_UPDATES_CHANNEL"), input: select(r.branch || "master",
          [["master", T.t("SETTINGS_UPDATES_BRANCH_STABLE")], ["beta", T.t("SETTINGS_UPDATES_BRANCH_BETA")]],
          (e) => window.sendSettings({ branch: e.target.value })) }),
        SettingsOption({ title: "Check for updates now", description: "Asks GitHub for the newest release. Nothing is downloaded.",
          input: h("a", { className: "button", onClick: () => { S.checking = true; render(); window.checkForUpdates(); } }, "Check now") })),
    ];
  }

  /** MonitorInfo with debug: true. The slider values live in S.debugValues. */
  function MonitorInfo(monitor) {
    const id = monitor.id;
    const dv = (S.debugValues[id] = S.debugValues[id] || {});
    const f = monitor.features || {};
    const val = (name, code, fallback) => dv[name] ?? (f[code] ? f[code][0] : fallback);
    const setVCP = (code, value) => window.dispatchEvent(new CustomEvent("setVCP", { detail: { monitor: id, code, value } }));
    const row = (name, ic, slider) => h("div", { className: "feature-row", "data-key": name }, h("div", { className: "feature-icon" }, ic ? h("span", { className: "icon vfix" }, icon(ic)) : "SDR"), slider);
    const extra = [h("div", null,
      h("br"), "Raw Brightness: ", h("b", null, monitor.type == "none" ? "Not supported" : monitor.brightnessRaw),
      h("br"), "Features: ", h("b", null, monitor.type == "ddcci" && monitor.features ? JSON.stringify(monitor.features) : "Unsupported"),
      h("br"), "Order: ", h("b", null, monitor.order ? monitor.order : "0"),
      h("br"), "Key: ", h("b", null, monitor.key),
      h("br"), "ID: ", h("b", null, monitor.id),
      h("br"), "Connection Type: ", h("b", null, monitor.connector),
      h("br"), h("br"))];
    for (const [name, code, ic] of [["brightness", "0x10", "E706"], ["contrast", "0x12", "E793"], ["volume", "0x62", "E767"]]) {
      if (!f[code]) continue;
      extra.push(row(name, ic, Slider({ level: val(name, code, 50), monitortype: monitor.type, onChange: (v) => { dv[name] = v; setVCP(parseInt(code), v * (f[code][1] / 100)); render(); } })));
    }
    if (f["0xD6"]) {
      extra.push(row("powerState", "E7E8", Slider({ level: val("powerState", "0xD6", 50), max: f["0xD6"][1], monitortype: monitor.type, onChange: (v) => { dv.powerState = v; setVCP(0xd6, v); render(); } })));
    }
    extra.push(h("div", { className: "manual-vcp-row", "data-key": "manual" },
      h("input", { placeholder: "VCP code", maxlength: 6, value: dv.manualVCP || "", onInput: (e) => { dv.manualVCP = e.target.value; } }),
      h("input", { placeholder: "Value", maxlength: 6, value: dv.manualValue || "", onInput: (e) => { dv.manualValue = e.target.value; } }),
      h("a", { className: "button", onClick: () => setVCP(parseInt(dv.manualVCP), parseInt(dv.manualValue)) }, "Send VCP")));
    extra.push(row("sdrLevel", null, Slider({ level: dv.sdr ?? (monitor.sdrLevel >= 0 ? monitor.sdrLevel : 50), max: 100, monitortype: monitor.type, onChange: (v) => {
      dv.sdr = v;
      window.dispatchEvent(new CustomEvent("set-sdr-brightness", { detail: { monitor: id, value: v } }));
      render();
    } })));
    return h("div", { "data-key": monitor.key }, h("br"),
      h("div", { className: "sectionSubtitle" }, h("div", { className: "icon" }, icon("E7F4")), h("div", null, monitor.name)),
      monitorDetails(monitor, getMonitorName(monitor)), extra);
  }

  function PageDebug() {
    const r = S.raw;
    const num = (key, min, max) => numberInput(r[key] * 1, min, max, (e) => setSetting(key, e.target.value));
    const toggles = [
      ["Disable theme update detection", "disableThemeChanges", "Prevent the app from detecting theme/wallpaper changes from Windows. This may help if a 3rd party app is frequently changing the theme, increasing CPU usage."],
      ["Restart app on wake", "restartOnWake"],
      ["Disable Auto Refresh", "disableAutoRefresh", "Prevent last known brightness from read after certain hardware/user events."],
      ["Use Win32 hardware events", "useWin32Event"],
      ["Use Electron hardware events", "useElectronEvents"],
      ["Use WM_DISPLAYCHANGE events", "useWmDisplayChangeEvent"],
      ["Use SC_MONITORPOWER events", "useScMonitorPowerEvent"],
      ["Use GUID_SESSION_USER_PRESENCE events", "useGuidPresenceEvent"],
      ["Use GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS events", "useGuidBrightnessEvent"],
      ["Reload tray icon on hardware events", "reloadTray"],
      ["Reload flyout panel on hardware events", "reloadFlyout"],
      ["Show console window (requires restart)", "showConsole"],
      ["Use Taskbar Registry", "useTaskbarRegistry"],
      ["Disable Mouse Events (requires restart)", "disableMouseEvents"],
    ];
    return [
      h("div", { className: "pageSection debug" },
        SettingsOption({
          title: "All Displays", expandable: true, forceExpandable: true,
          input: [h("a", { className: "button", onClick: () => window.requestMonitors(true) }, "Refresh Monitors"), " ", h("a", { className: "button", onClick: () => ipc.send("flush-vcp-cache") }, "Clear Cache")],
          children: [SettingsChild({ description: hasMonitors() ? monitorList().map(MonitorInfo) : noDisplays() })],
        }),
        SettingsOption({ title: "Save Report", description: "Save a text file with information about your monitors and settings for debugging.", input: h("a", { className: "button", onClick: () => ipc.send("save-report") }, "Generate Report") }),
        SettingsOption({
          title: "Settings", description: window.settingsPath, expandable: true, forceExpandable: true,
          input: h("a", { className: "button", onClick: () => ipc.send("open-settings-file") }, "Open Settings"),
          children: [SettingsChild({ children: [h("p", { style: { whiteSpace: "pre-wrap", fontFamily: '"Cascadia Code", "Consolas", sans-serif' } }, JSON.stringify(r, undefined, 2))] })],
        }),
        SettingsOption({ title: "Raw Monitor Data", expandable: true, forceExpandable: true,
          children: [SettingsChild({ children: [h("pre", { style: { whiteSpace: "pre-wrap" } }, JSON.stringify(window.allMonitors, undefined, 2))] })] })),
      h("div", { className: "pageSection debug" },
        h("div", { className: "sectionTitle" }, "Other"),
        SettingsOption({ title: "Dev Mode", input: renderToggle("isDev") }),
        SettingsOption({ title: "UDP Server", expandable: true, children: [
          SettingsChild({ title: "Enable UDP server", input: renderToggle("udpEnabled") }),
          SettingsChild({ title: "Enable UDP commands outside of localhost", description: "Other devices send the UDP key without encryption. Use this only on a network that you trust.", input: renderToggle("udpRemote") }),
          SettingsChild({ title: "Default port for UDP commands", input: num("udpPortStart", 1, 65535) }),
          SettingsChild({ title: `Active port: ${r.udpPortActive}` }),
          SettingsChild({ title: `UDP key: ${r.udpKey}` }),
        ] }),
        SettingsOption({ title: "DDC/CI Scanning Mode", description: `Last test result: ${r.lastDetectedDDCCIMethod}`,
          input: select(r.preferredDDCCIMethod, [["auto", "Auto"], ["fast", "Fast"], ["accurate", "Accurate"], ["no-validation", "No validation"], ["legacy", "Legacy (v1.15.4 behavior)"]], (e) => setSetting("preferredDDCCIMethod", e.target.value)) }),
        SettingsOption({ title: T.t("SETTINGS_MONITORS_HDR_DISPLAYS_TITLE"), description: T.t("SETTINGS_MONITORS_HDR_DISPLAYS_DESC"), expandable: true, children: monitorMapToggles("hdrDisplays") }),
        SettingsOption({ title: "Idle restore time", description: "How long (in seconds) after going idle to rescan displays and apply last known brightness.", input: num("idleRestoreSeconds", 0, 60) }),
        SettingsOption({ title: "Wake restore time", description: "How long (in seconds) after waking from sleep to rescan displays and apply last known brightness.", input: num("wakeRestoreSeconds", 0, 60) }),
        SettingsOption({ title: "Hardware change time", description: "How long (in seconds) after detecting a hardware change to rescan displays and apply last known brightness.", input: num("hardwareRestoreSeconds", 0, 60) }),
        SettingsOption({ title: "VCP read delay", description: "How long (in miliseconds) to delay returning a VCP code value. This can help some displays not return random errors.", input: num("checkVCPWaitMS", 0, 200) }),
        SettingsOption({ title: "Flyout scroll amount", description: "How large of steps to take when scrolling over a slider.", input: num("scrollFlyoutAmount", 1, 10) }),
        toggles.map(([title, key, description]) => SettingsOption({ k: "debug-" + key, title, description, input: renderToggle(key) }))),
    ];
  }

  // ---------------------------------------------------------------- window

  const PAGES = { general: PageGeneral, time: PageTime, monitors: PageMonitors, features: PageFeatures, hotkeys: PageHotkeys, updates: PageUpdates, debug: PageDebug };

  function App() {
    const page = PAGES[S.activePage] || PageGeneral;
    return h("div", { className: "window-base", "data-theme": S.raw.theme || "default" },
      Titlebar(),
      h("div", { className: "window-base-inner" },
        h("div", { id: "sidebar" }, Sidebar()),
        h("div", { id: "page", ref: (el) => { pageRef.el = el; } },
          // data-key per page: a page change replaces the page, as React unmounts it.
          h("div", { className: "settings-page", "data-key": S.activePage }, page()))),
      AddFeatureOverlay());
  }

  // morph() keeps the live #page element, so keep the reference to it.
  const observer = new MutationObserver(() => { pageRef.el = document.getElementById("page"); });

  window.addEventListener("monitorsUpdated", (e) => { S.monitors = e.detail || {}; render(); });
  window.addEventListener("settingsUpdated", (e) => {
    const settings = e.detail || {};
    if (Object.keys(settings).length > 0) S.raw = JSON.parse(JSON.stringify(settings));
    render();
  });
  window.addEventListener("localizationUpdated", (e) => {
    S.languages = e.detail.languages || [];
    T.data = e.detail.desired || {};
    T.fallback = e.detail.default || {};
    render();
  });
  window.addEventListener("windowHistory", (e) => { S.windowHistory = e.detail || []; });
  window.addEventListener("updateUpdated", (e) => { S.update = e.detail || false; S.checking = false; render(); });
  window.addEventListener("appInfo", render);

  window.addEventListener("DOMContentLoaded", async () => {
    observer.observe(document.getElementById("settings"), { childList: true });
    await ipc.ready();
    ipc.send("get-window-history");
    ipc.send("request-localization");
    ipc.send("request-update");
    render();
    // Show the window once the first frame is ready.
    requestAnimationFrame(() => ipc.send("settings-ready"));
  });
})();
