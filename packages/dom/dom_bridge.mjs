// Zero-dependency Dual-Mode DOM Bridge for @dom (Real Browser DOM + Bun Headless DOM)
// Embedded at top-level after Dado JS runtime (`$dado` is in scope).

const dadoDom = (() => {
  const VOID_TAGS = new Set([
    "area", "base", "br", "col", "embed", "hr", "img", "input",
    "link", "meta", "param", "source", "track", "wbr"
  ]);
  const FORBIDDEN_TAGS = new Set([
    "script", "iframe", "object", "embed", "applet", "style", "base"
  ]);
  const URL_ATTRS = new Set([
    "href", "src", "srcset", "action", "formaction", "xlink:href", "poster"
  ]);
  const ALLOWED_EVENTS = new Set(["click", "input", "submit"]);

  function isBrowserEnv() {
    return typeof document !== "undefined" && document !== null && typeof document.querySelector === "function";
  }

  function escapeHtml(s) {
    return String(s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function isSafeTag(raw) {
    if (typeof raw !== "string") return false;
    const t = raw.trim().toLowerCase();
    return /^[a-z][a-z0-9-]*$/.test(t) && !FORBIDDEN_TAGS.has(t);
  }

  function isSafeAttr(rawKey, rawVal) {
    if (typeof rawKey !== "string") return false;
    const k = rawKey.trim().toLowerCase();
    if (!/^[a-z][a-z0-9:-]*$/.test(k)) return false;
    if (k.startsWith("on") || k === "srcdoc") return false;
    if (URL_ATTRS.has(k)) {
      const norm = String(rawVal == null ? "" : rawVal).replace(/[\u0000-\u0020]+/g, "").toLowerCase();
      if (
        norm.startsWith("javascript:") ||
        norm.startsWith("vbscript:") ||
        norm.startsWith("data:text/html") ||
        norm.startsWith("data:text/javascript") ||
        norm.startsWith("data:image/svg+xml") ||
        norm.startsWith("data:application/xhtml+xml")
      ) {
        return false;
      }
    }
    return true;
  }

  function invokeDado(cb, args) {
    if (typeof cb === "function") return cb(...args);
    if (cb && typeof cb.fn === "function") {
      const r = cb.fn(...args);
      if (r && typeof r.next === "function") {
        const step = r.next();
        if (!step.done) throw new Error("effect suspension is not supported inside DOM event callback");
        return step.value;
      }
      return r;
    }
    throw new Error("expected callable Dado closure");
  }

  function normalizeVNode(raw) {
    const js = $dado.toJs(raw);
    if (js && typeof js === "object" && Object.prototype.hasOwnProperty.call(js, "Text")) {
      return { kind: "text", text: String(js.Text == null ? "" : js.Text) };
    }
    if (js && typeof js === "object" && js.Elem && typeof js.Elem === "object") {
      const e = js.Elem;
      const tag = String(e.tag == null ? "" : e.tag).trim().toLowerCase();
      if (!isSafeTag(tag)) return { kind: "text", text: "" };
      const attrs = [];
      if (Array.isArray(e.attrs)) {
        for (const a of e.attrs) {
          if (a && isSafeAttr(a.key, a.val)) {
            attrs.push([String(a.key).trim().toLowerCase(), String(a.val == null ? "" : a.val)]);
          }
        }
      }
      const events = Object.create(null);
      if (Array.isArray(e.events)) {
        for (const ev of e.events) {
          const evType = ev && typeof ev.event === "string" ? ev.event.trim().toLowerCase() : "";
          const action = ev && typeof ev.action === "string" ? ev.action : "";
          if (ALLOWED_EVENTS.has(evType) && action.length > 0) events[evType] = action;
        }
      }
      const children = [];
      if (!VOID_TAGS.has(tag) && Array.isArray(e.children)) {
        for (const ch of e.children) children.push(normalizeVNode(ch));
      }
      return { kind: "elem", tag, attrs, events, children };
    }
    return { kind: "text", text: "" };
  }

  function countNodes(n) {
    if (!n) return 0;
    if (n.kind === "text") return 1;
    let total = 1;
    for (const ch of n.children) total += countNodes(ch);
    return total;
  }

  function sameAttrs(a, b) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (a[i][0] !== b[i][0] || a[i][1] !== b[i][1]) return false;
    }
    return true;
  }

  function sameEvents(a, b) {
    const ka = Object.keys(a), kb = Object.keys(b);
    if (ka.length !== kb.length) return false;
    for (const k of ka) if (a[k] !== b[k]) return false;
    return true;
  }

  function renderHtml(node) {
    if (!node) return "";
    if (node.kind === "text") return escapeHtml(node.text);
    let attrStr = "";
    for (const [k, v] of node.attrs) attrStr += ` ${k}="${escapeHtml(v)}"`;
    if (VOID_TAGS.has(node.tag)) return `<${node.tag}${attrStr}>`;
    let inner = "";
    for (const ch of node.children) inner += renderHtml(ch);
    return `<${node.tag}${attrStr}>${inner}</${node.tag}>`;
  }

  function findAction(node, action) {
    if (!node || node.kind !== "elem") return null;
    for (const evType of Object.keys(node.events)) {
      if (node.events[evType] === action) return evType;
    }
    for (const ch of node.children) {
      const hit = findAction(ch, action);
      if (hit) return hit;
    }
    return null;
  }

  function diffHeadless(oldN, newN) {
    if (!oldN || oldN.kind !== newN.kind) return countNodes(newN);
    if (oldN.kind === "text") return oldN.text === newN.text ? 0 : 1;
    if (oldN.tag !== newN.tag) return countNodes(newN);
    let patched = (!sameAttrs(oldN.attrs, newN.attrs) || !sameEvents(oldN.events, newN.events)) ? 1 : 0;
    const maxLen = Math.max(oldN.children.length, newN.children.length);
    for (let i = 0; i < maxLen; i++) {
      if (i >= newN.children.length) patched += 1;
      else if (i >= oldN.children.length) patched += countNodes(newN.children[i]);
      else patched += diffHeadless(oldN.children[i], newN.children[i]);
    }
    return patched;
  }

  function clearDomListeners(domNode, st) {
    if (!domNode) return;
    if (Array.isArray(domNode.__dadoListeners)) {
      for (const [evType, fn] of domNode.__dadoListeners) {
        domNode.removeEventListener(evType, fn);
        st.listeners.delete(fn);
      }
      domNode.__dadoListeners = [];
    }
    if (domNode.childNodes) {
      for (let i = 0; i < domNode.childNodes.length; i++) {
        clearDomListeners(domNode.childNodes[i], st);
      }
    }
  }

  function applyDomEvents(el, events, st) {
    if (Array.isArray(el.__dadoListeners)) {
      for (const [evType, fn] of el.__dadoListeners) {
        el.removeEventListener(evType, fn);
        st.listeners.delete(fn);
      }
    }
    el.__dadoListeners = [];
    for (const evType of Object.keys(events)) {
      const action = events[evType];
      const fn = (e) => {
        if (!st.mounted) return;
        if (evType === "submit" && e && typeof e.preventDefault === "function") e.preventDefault();
        const payload = evType === "input" && e && e.target && e.target.value != null ? String(e.target.value) : "";
        dispatchAndPatch(st, action, payload);
      };
      el.addEventListener(evType, fn);
      el.__dadoListeners.push([evType, fn]);
      st.listeners.set(fn, [el, evType]);
    }
  }

  const BOOL_PROPS = new Set(["checked", "disabled", "selected"]);

  function applyDomAttrs(el, oldAttrs, newAttrs) {
    const nextMap = new Map(newAttrs);
    for (const [k] of oldAttrs) {
      if (!nextMap.has(k)) {
        el.removeAttribute(k);
        if (k === "value" && "value" in el) el.value = "";
        else if (BOOL_PROPS.has(k) && k in el) el[k] = false;
      }
    }
    for (const [k, v] of newAttrs) {
      if (k === "value" && "value" in el) {
        if (el.value !== v) el.value = v;
      } else if (BOOL_PROPS.has(k) && k in el) {
        const b = v !== "false";
        if (el[k] !== b) el[k] = b;
        if (b) {
          if (el.getAttribute(k) !== "") el.setAttribute(k, "");
        } else {
          el.removeAttribute(k);
        }
        continue;
      }
      if (el.getAttribute(k) !== v) el.setAttribute(k, v);
    }
  }

  function buildBrowserNode(node, st) {
    if (node.kind === "text") return document.createTextNode(node.text);
    const el = document.createElement(node.tag);
    applyDomAttrs(el, [], node.attrs);
    applyDomEvents(el, node.events, st);
    for (const ch of node.children) el.appendChild(buildBrowserNode(ch, st));
    return el;
  }

  function patchBrowser(parent, domNode, oldN, newN, st) {
    if (!domNode || !oldN || oldN.kind !== newN.kind || (oldN.kind === "elem" && oldN.tag !== newN.tag)) {
      const fresh = buildBrowserNode(newN, st);
      if (domNode) {
        clearDomListeners(domNode, st);
        parent.replaceChild(fresh, domNode);
      } else {
        parent.appendChild(fresh);
      }
      return { dom: fresh, patched: countNodes(newN) };
    }
    if (newN.kind === "text") {
      if (oldN.text !== newN.text) {
        domNode.nodeValue = newN.text;
        return { dom: domNode, patched: 1 };
      }
      return { dom: domNode, patched: 0 };
    }
    let patched = 0;
    if (!sameAttrs(oldN.attrs, newN.attrs)) {
      applyDomAttrs(domNode, oldN.attrs, newN.attrs);
      patched += 1;
    }
    if (!sameEvents(oldN.events, newN.events)) {
      applyDomEvents(domNode, newN.events, st);
      patched += 1;
    }
    const oldLen = oldN.children.length;
    const newLen = newN.children.length;
    const shared = Math.min(oldLen, newLen);
    for (let i = 0; i < shared; i++) {
      const r = patchBrowser(domNode, domNode.childNodes[i], oldN.children[i], newN.children[i], st);
      patched += r.patched;
    }
    for (let i = shared; i < newLen; i++) {
      domNode.appendChild(buildBrowserNode(newN.children[i], st));
      patched += countNodes(newN.children[i]);
    }
    for (let i = oldLen - 1; i >= newLen; i--) {
      const rem = domNode.childNodes[i];
      if (rem) {
        clearDomListeners(rem, st);
        domNode.removeChild(rem);
      }
      patched += 1;
    }
    return { dom: domNode, patched };
  }

  function patchState(st, rawVNode) {
    const nextTree = normalizeVNode(rawVNode);
    let patched = 0;
    if (st.mode === "browser") {
      const r = patchBrowser(st.container, st.rootDom, st.tree, nextTree, st);
      st.rootDom = r.dom;
      patched = r.patched;
    } else {
      patched = diffHeadless(st.tree, nextTree);
    }
    st.tree = nextTree;
    st.renders += 1;
    st.patchedNodes += patched;
    return patched;
  }

  function dispatchAndPatch(st, action, payload) {
    st.eventsFired += 1;
    if (st.dispatchFn) {
      const nextState = invokeDado(st.dispatchFn, [st.state, String(action), String(payload)]);
      st.state = nextState;
    }
    if (st.viewFn) {
      const nextVNode = invokeDado(st.viewFn, [st.state]);
      patchState(st, nextVNode);
    }
    return st.state;
  }

  function getLiveState(h) {
    if (!$dado.isHandle(h) || h.tag !== "DomMount" || $dado.isClosed(h) || !h.ptr) return null;
    return h.ptr;
  }

  function dtor(st) {
    if (!st || !st.mounted) return;
    st.mounted = false;
    if (st.mode === "browser" && st.container) {
      for (const [fn, [el, evType]] of st.listeners.entries()) {
        el.removeEventListener(evType, fn);
      }
      st.listeners.clear();
      while (st.container.firstChild) st.container.removeChild(st.container.firstChild);
    }
    st.rootDom = null;
    st.tree = null;
    st.container = null;
  }

  return {
    mount(selector, initState, viewFn, dispatchFn) {
      const sel = String(selector == null ? "" : selector).trim();
      if (!sel) return $dado.err("DOM_ERR", "mount selector must be non-empty");
      const browser = isBrowserEnv();
      let container = null;
      if (browser) {
        container = document.querySelector(sel);
        if (!container) return $dado.err("DOM_NOT_FOUND", `DOM container '${sel}' not found`);
        while (container.firstChild) container.removeChild(container.firstChild);
      }
      const st = {
        mode: browser ? "browser" : "headless",
        selector: sel,
        container,
        rootDom: null,
        tree: null,
        state: initState,
        viewFn: viewFn || null,
        dispatchFn: dispatchFn || null,
        listeners: new Map(),
        renders: 0,
        patchedNodes: 0,
        eventsFired: 0,
        mounted: true
      };
      const initialVNode = st.viewFn ? invokeDado(st.viewFn, [st.state]) : initState;
      patchState(st, initialVNode);
      return $dado.ok($dado.handle("DomMount", st, dtor));
    },

    patch(h, vnode) {
      const st = getLiveState(h);
      if (!st) return $dado.err("DOM_CLOSED", "DOM mount handle is closed");
      patchState(st, vnode);
      return $dado.ok(true);
    },

    unmount(h) {
      const st = getLiveState(h);
      if (!st) return $dado.err("DOM_CLOSED", "DOM mount handle is already closed");
      $dado.closeHandle(h);
      return $dado.ok(true);
    },

    readHtml(h) {
      const st = getLiveState(h);
      if (!st) return $dado.err("DOM_CLOSED", "DOM mount handle is closed");
      return $dado.ok(renderHtml(st.tree));
    },

    trigger(h, action, payload) {
      const st = getLiveState(h);
      if (!st) return $dado.err("DOM_CLOSED", "DOM mount handle is closed");
      const act = String(action == null ? "" : action);
      if (!findAction(st.tree, act)) {
        return $dado.err("DOM_NO_HANDLER", `no mounted element bound to action '${act}'`);
      }
      const nextState = dispatchAndPatch(st, act, payload == null ? "" : String(payload));
      return $dado.ok(nextState);
    },

    stats(h) {
      const st = getLiveState(h);
      if (!st) return $dado.err("DOM_CLOSED", "DOM mount handle is closed");
      return $dado.ok($dado.rec({
        renders: BigInt(st.renders),
        patched_nodes: BigInt(st.patchedNodes),
        events_fired: BigInt(st.eventsFired),
        mode: st.mode,
        mounted: st.mounted
      }));
    }
  };
})();
