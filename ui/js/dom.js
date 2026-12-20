// A small DOM toolkit for the settings window, in place of React.
//
// h() builds real elements. morph() patches the live DOM to match a new tree, so a page can
// render its whole state again after each change (as React does) and still keep the focus,
// the caret and a slider drag. Inline styles go through the CSSOM, because the CSP blocks
// style attributes.
(function () {
  "use strict";

  const PROPS = ["value", "checked", "disabled", "readOnly", "selected"];

  // One listener per event type on each element. It calls the current handler, so morph()
  // only has to swap the handler table.
  function dispatch(e) {
    const fn = e.currentTarget.__on && e.currentTarget.__on[e.type];
    if (fn) return fn(e);
  }

  function listen(el, type) {
    el.__types = el.__types || new Set();
    if (!el.__types.has(type)) {
      el.__types.add(type);
      el.addEventListener(type, dispatch);
    }
  }

  function setStyle(el, style) {
    el.style.cssText = "";
    for (const k in style || {}) {
      if (k.startsWith("--")) el.style.setProperty(k, style[k]);
      else el.style[k] = style[k];
    }
    el.__style = style ? JSON.stringify(style) : "";
  }

  function h(tag, attrs, ...children) {
    if (typeof tag === "function") return tag(Object.assign({}, attrs, { children: children.flat() }));
    const el = document.createElement(tag);
    const props = {};
    el.__on = {};
    for (const k in attrs || {}) {
      const v = attrs[k];
      if (v === undefined || v === null || v === false) continue;
      if (k === "className") el.className = v;
      else if (k === "style") setStyle(el, v);
      else if (k === "ref") v(el);
      else if (k.startsWith("on") && typeof v === "function") {
        const type = k.substring(2).toLowerCase();
        el.__on[type] = v;
        listen(el, type);
      } else if (PROPS.includes(k)) props[k] = v;
      else el.setAttribute(k, v === true ? "" : String(v));
    }
    for (const c of children.flat(Infinity)) {
      if (c === undefined || c === null || c === false || c === true) continue;
      el.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    // Set value and checked last, so a <select> already has its options.
    for (const k in props) el[k] = props[k];
    el.__props = props;
    return el;
  }

  /** A text node from a Segoe icon code point, such as "E713". */
  function icon(hex) {
    return String.fromCodePoint(parseInt(hex, 16));
  }

  function sameKind(a, b) {
    if (a.nodeType !== b.nodeType) return false;
    if (a.nodeType !== 1) return true;
    return a.tagName === b.tagName && a.getAttribute("data-key") === b.getAttribute("data-key") &&
      a.getAttribute("type") === b.getAttribute("type");
  }

  function morphElement(from, to) {
    // Attributes
    for (const { name } of Array.from(from.attributes)) {
      if (name !== "style" && !to.hasAttribute(name)) from.removeAttribute(name);
    }
    for (const { name, value } of Array.from(to.attributes)) {
      if (name !== "style" && from.getAttribute(name) !== value) from.setAttribute(name, value);
    }
    // Styles
    if ((from.__style || "") !== (to.__style || "")) setStyle(from, to.__style ? JSON.parse(to.__style) : null);
    // Handlers
    from.__on = to.__on || {};
    for (const type in from.__on) listen(from, type);
    // Children first, so a <select> has its options before its value is set.
    morphChildren(from, to);
    // Properties. The element that has the focus keeps the value the user is typing or dragging.
    // A read-only field (the hotkey field) gets its value from the code, so it is always updated.
    const props = to.__props || {};
    const focused = from === document.activeElement && !props.readOnly;
    for (const k of PROPS) {
      if (!(k in props)) {
        if ((k === "checked" || k === "disabled" || k === "readOnly") && from[k]) from[k] = false;
        continue;
      }
      if (focused && k === "value") continue;
      if (from[k] !== props[k]) from[k] = props[k];
    }
    from.__props = props;
  }

  function morphChildren(from, to) {
    const newKids = Array.from(to.childNodes);
    let i = 0;
    for (; i < newKids.length; i++) {
      const n = newKids[i];
      const o = from.childNodes[i];
      if (!o) from.append(n);
      else if (!sameKind(o, n)) from.replaceChild(n, o);
      else if (o.nodeType === 1) morphElement(o, n);
      else if (o.nodeValue !== n.nodeValue) o.nodeValue = n.nodeValue;
    }
    while (from.childNodes.length > i) from.removeChild(from.lastChild);
  }

  /** Make `container` show `tree`, with as few DOM changes as possible. */
  function morph(container, tree) {
    const old = container.firstChild;
    if (!old || !sameKind(old, tree)) container.replaceChildren(tree);
    else morphElement(old, tree);
  }

  window.TT = Object.assign(window.TT || {}, { h, icon, morph });
})();
