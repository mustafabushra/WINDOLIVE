// Windolive page reader: runs inside the page, only when the app asks.
//
// read: the controls a person can see and use right now (never a password
//       box, nor what is typed in one), with where they are in the window.
// act:  press, focus or fill one of them, by the number the last read gave.
(() => {
  if (globalThis.__windolivePage) return;

  const TEXT_LIMIT = 160;
  const MAX_CONTROLS = 600;
  const MAX_TEXTS = 150;
  let generation = 0;
  let known = []; // element per number, for the last read only

  const clean = (s) => (s || "").replace(/\s+/g, " ").trim().slice(0, TEXT_LIMIT);

  const ROLES = {
    button: "button", link: "link", tab: "tab", menuitem: "menuitem", menuitemcheckbox: "menuitem",
    menuitemradio: "menuitem", checkbox: "checkbox", switch: "checkbox", radio: "radio", combobox: "combobox",
    listbox: "combobox", slider: "slider", spinbutton: "slider", textbox: "field", searchbox: "field",
    option: "row", row: "row", treeitem: "row", gridcell: "cell",
  };
  const TEXT_INPUTS = new Set(["text", "search", "email", "url", "tel", "number", "date", "time", "datetime-local", "month", "week", ""]);

  function roleOf(el) {
    const aria = (el.getAttribute("role") || "").trim().toLowerCase().split(" ")[0];
    if (ROLES[aria]) return ROLES[aria];
    switch (el.localName) {
      case "a": return el.hasAttribute("href") ? "link" : null;
      case "button": case "summary": return "button";
      case "select": return "combobox";
      case "textarea": return "field";
      case "option": return "row";
      case "input": {
        const t = (el.getAttribute("type") || "").toLowerCase();
        if (t === "hidden") return null;
        if (t === "password") return "secure";
        if (t === "checkbox") return "checkbox";
        if (t === "radio") return "radio";
        if (t === "range") return "slider";
        if (["button", "submit", "reset", "image", "file", "color"].includes(t)) return "button";
        return TEXT_INPUTS.has(t) ? "field" : "field";
      }
    }
    if (el.isContentEditable && !(el.parentElement && el.parentElement.isContentEditable)) return "field";
    return null;
  }

  function labelOf(el) {
    const aria = el.getAttribute("aria-label");
    if (aria && aria.trim()) return clean(aria);
    const by = el.getAttribute("aria-labelledby");
    if (by) {
      const root = el.getRootNode();
      const t = by.split(/\s+/).map((id) => (root.getElementById ? root.getElementById(id) : null)).filter(Boolean)
        .map((n) => n.innerText || n.textContent).join(" ");
      if (t.trim()) return clean(t);
    }
    if (el.labels && el.labels.length) return clean(el.labels[0].innerText);
    return clean(el.getAttribute("title") || el.getAttribute("alt") || "");
  }

  function visible(el, r) {
    if (r.width < 2 || r.height < 2) return false;
    if (r.bottom <= 0 || r.right <= 0 || r.top >= innerHeight || r.left >= innerWidth) return false;
    if (el.checkVisibility && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
    return true;
  }

  // What a click in the middle of the element would land on: the element, a
  // part of it, or its label. Something else there means it is covered.
  function onTop(el, r) {
    const x = Math.min(Math.max(r.left + r.width / 2, 0), innerWidth - 1);
    const y = Math.min(Math.max(r.top + r.height / 2, 0), innerHeight - 1);
    let hit = document.elementFromPoint(x, y);
    while (hit && hit.shadowRoot) {
      const inner = hit.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === hit) break;
      hit = inner;
    }
    for (let n = hit; n; n = n.parentNode || n.host) {
      if (n === el) return true;
    }
    return !!hit && (el.contains(hit) || (el.labels && [...el.labels].some((l) => l.contains(hit))));
  }

  function* everything(root) {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      yield n;
      if (n.shadowRoot) yield* everything(n.shadowRoot);
    }
  }

  function dialogOf(el) {
    for (let n = el; n; n = n.parentNode || n.host) {
      if (n.nodeType !== 1) continue;
      const role = n.getAttribute("role");
      if ((n.localName === "dialog" && n.open) || role === "dialog" || role === "alertdialog" || n.getAttribute("aria-modal") === "true") return n;
    }
    return null;
  }

  function read() {
    generation += 1;
    known = [];
    const nodes = [];
    const dialogs = [];
    const dialogIndex = new Map();
    let texts = 0;
    const inDialog = (el) => {
      const d = dialogOf(el);
      if (!d) return undefined;
      if (!dialogIndex.has(d)) {
        dialogIndex.set(d, dialogs.length);
        dialogs.push({ title: labelOf(d) });
      }
      return dialogIndex.get(d);
    };
    for (const el of everything(document)) {
      const role = roleOf(el);
      if (role && known.length < MAX_CONTROLS) {
        const r = el.getBoundingClientRect();
        if (!visible(el, r) || !onTop(el, r)) continue;
        const node = { n: known.length, role, rect: [r.left, r.top, r.width, r.height], dialog: inDialog(el) };
        if (role === "secure") {
          known.push(null); // listed as protected, never read, never acted on
          nodes.push(node);
          continue;
        }
        known.push(el);
        const label = labelOf(el);
        const own = el.localName === "input" || el.localName === "textarea" || el.localName === "select" ? "" : clean(el.innerText);
        if (own) node.title = own;
        if (label && label !== own) node.label = label;
        if (!own && !label && el.localName === "input" && el.value && role === "button") node.title = clean(el.value);
        const ph = el.getAttribute("placeholder") || el.getAttribute("aria-placeholder");
        if (ph) node.placeholder = clean(ph);
        if (role === "field" || role === "combobox" || role === "slider") {
          const v = el.localName === "select" ? (el.selectedOptions[0] || {}).label : "value" in el ? el.value : el.isContentEditable ? el.innerText : "";
          if (v) node.value = clean(String(v));
        }
        if (role === "checkbox" || role === "radio") {
          const c = "checked" in el && el.localName === "input" ? el.checked : el.getAttribute("aria-checked") === "true";
          node.value = c ? "on" : "off";
        }
        node.enabled = !(el.disabled || el.getAttribute("aria-disabled") === "true");
        nodes.push(node);
      } else if (!role && texts < MAX_TEXTS) {
        // A piece of text the person can read: an element with words of its own.
        let own = "";
        for (const c of el.childNodes) if (c.nodeType === 3) own += c.nodeValue;
        own = clean(own);
        if (own.length < 2 || ["script", "style", "noscript", "template"].includes(el.localName)) continue;
        if (el.closest("a[href],button,[role=button],[role=link],label,option,select,textarea,[contenteditable]")) continue;
        const r = el.getBoundingClientRect();
        if (!visible(el, r)) continue;
        texts += 1;
        nodes.push({ role: "text", title: own, rect: [r.left, r.top, r.width, r.height], dialog: inDialog(el) });
      }
    }
    return {
      ok: true,
      generation,
      title: document.title,
      view: [innerWidth, innerHeight],
      dialogs,
      nodes,
      more: known.length >= MAX_CONTROLS,
    };
  }

  // Fills the way typing does: through the element's own setter, then the
  // events a page built with a framework listens for.
  function setValue(el, text) {
    if (el.isContentEditable) {
      el.focus();
      const sel = getSelection();
      sel.selectAllChildren(el);
      sel.collapseToEnd();
      if (!document.execCommand("insertText", false, text)) el.append(text);
      return el.innerText;
    }
    const proto = el.localName === "textarea" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    const set = Object.getOwnPropertyDescriptor(proto, "value").set;
    el.focus();
    set.call(el, el.value + text);
    el.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: text }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return el.value;
  }

  function act(m) {
    if (m.generation !== generation) return { ok: false, error: "stale_target" };
    const el = known[m.n];
    if (el === null) return { ok: false, error: "bad_command: secure text fields are never read or typed by element" };
    if (!el || !el.isConnected) return { ok: false, error: "stale_target" };
    const r = el.getBoundingClientRect();
    if (!visible(el, r) || !onTop(el, r)) return { ok: false, error: "stale_target" };
    if (el.disabled || el.getAttribute("aria-disabled") === "true") return { ok: false, error: "bad_command: the element is turned off" };
    const role = roleOf(el);
    if (m.do === "focus" || (m.do === "press" && role === "field")) {
      el.focus();
      return { ok: true, via: "page-focus", focused: document.activeElement === el || el.contains(document.activeElement) };
    }
    if (m.do === "press") {
      el.click();
      return { ok: true, via: "page-press" };
    }
    if (m.do === "insert") {
      const text = String(m.text || "");
      const editable = el.isContentEditable || el.localName === "textarea" || (el.localName === "input" && (role === "field" || role === "combobox"));
      if (!editable) return { ok: false, error: "bad_command: element takes no text" };
      if (el.readOnly) return { ok: false, error: "bad_command: the field is read-only" };
      const before = el.isContentEditable ? el.innerText : el.value;
      const after = setValue(el, text);
      // The page may refuse or rewrite what was put in: say so, never "done".
      const kept = String(after).replace(/\s+/g, " ").includes(text.replace(/\s+/g, " ").trim()) && after !== before;
      return kept || !text ? { ok: true, via: "page-insert" } : { ok: false, error: "field_no_text: the page did not keep the text" };
    }
    return { ok: false, error: "bad_command" };
  }

  globalThis.__windolivePage = {
    handle(m) {
      try {
        return m.op === "read" ? read() : act(m);
      } catch (e) {
        return { ok: false, error: "page_error", detail: String(e && e.message).slice(0, 120) };
      }
    },
  };
})();
