// What the pages agents show use of a browser and Blitz's scripts do not have yet. Only what is
// missing is added, so a newer Blitz takes over by itself. Runs before there is a page: what needs
// its elements or the time is in `__page.start`, which runs before the page's own scripts.
(() => {
  "use strict";
  const element = Object.getPrototypeOf(document.documentElement);
  const doc = Object.getPrototypeOf(document);
  const node = Object.getPrototypeOf(doc);

  const add = (target, members) => {
    for (const [name, member] of Object.entries(Object.getOwnPropertyDescriptors(members))) {
      if (name in target && target[name] !== undefined) continue;
      Object.defineProperty(target, name, { ...member, enumerable: false, configurable: true });
    }
  };
  // On a prototype a getter would run without an element, so there only the name counts.
  const extend = (prototype, members) => {
    for (const [name, member] of Object.entries(Object.getOwnPropertyDescriptors(members))) {
      if (name in prototype) continue;
      Object.defineProperty(prototype, name, { ...member, enumerable: false, configurable: true });
    }
  };
  const tell = (what) => __blitz_send_message(JSON.stringify(what));
  const tag = (el) => String(el.tagName || "").toLowerCase();

  // Events that scripts make themselves. The page's listeners are remembered here, because
  // Blitz's own list of them cannot be read.

  // The app hands a page's keys to it only when it has a use for them. A field gets its own.
  const hear = (at) => {
    if (!/^(input|textarea)$/.test(tag(at))) tell("keys");
  };

  // By who hears: by type, a list of `{ listener, capture, once }`.
  const listeners = new WeakMap();
  const remembering = (owner, target) => {
    const { addEventListener, removeEventListener } = owner;
    const captures = (options) => Boolean(typeof options === "object" ? options?.capture : options);
    // An object with `handleEvent`, or a listener that is called once, is called by way of another
    // function, and that is the one Blitz knows.
    const known = (at, type, listener, capture) =>
      listeners.get(at)?.get(type)?.find((one) => one.given === listener && one.capture === capture);
    owner.addEventListener = function (type, given, options) {
      const at = target ?? this;
      const capture = captures(options);
      const { once = false, signal } = Object(options);
      if (!given || signal?.aborted || known(at, type, given, capture)) return;
      const call = typeof given === "function" ? given : (event) => given.handleEvent(event);
      const forget = () => owner.removeEventListener.call(this, type, given, capture);
      const listener = once ? function (event) { forget(); return call.call(this, event); } : call;
      if (/^key(down|up|press)$/.test(type)) hear(at);
      if (!listeners.has(at)) listeners.set(at, new Map());
      const types = listeners.get(at);
      if (!types.has(type)) types.set(type, []);
      types.get(type).push({ given, listener, capture });
      signal?.addEventListener("abort", forget);
      addEventListener.call(this, type, listener, capture);
    };
    owner.removeEventListener = function (type, given, options) {
      const at = target ?? this;
      const found = known(at, type, given, captures(options));
      if (!found) return;
      const all = listeners.get(at).get(type);
      all.splice(all.indexOf(found), 1);
      removeEventListener.call(this, type, found.listener, found.capture);
    };
  };
  remembering(node, null);
  remembering(globalThis, globalThis);

  // What is set as `onkeydown` wants the keys, too, whenever that is.
  for (const name of ["onkeydown", "onkeyup", "onkeypress"]) {
    const set = new WeakMap();
    const property = {
      get() { return set.get(this ?? globalThis) ?? null; },
      set(value) {
        set.set(this ?? globalThis, value);
        if (typeof value === "function") hear(this ?? globalThis);
      },
      enumerable: true, configurable: true,
    };
    Object.defineProperty(node, name, property);
    Object.defineProperty(globalThis, name, property);
  }

  // A listener that fails says so and does not keep the others from hearing.
  const call = (listener, at, ...given) => {
    try { return listener.apply(at, given); } catch (error) { setTimeout(() => { throw error; }, 0); }
  };
  const run = (at, event, capture) => {
    event.currentTarget = at;
    event.eventPhase = at === event.target ? 2 : capture ? 1 : 3;
    for (const one of [...(listeners.get(at)?.get(event.type) ?? [])]) {
      if (one.capture !== capture || !listeners.get(at).get(event.type).includes(one)) continue;
      call(one.listener, at, event);
      if (event.stopped > 1) return;
    }
    if (capture) return;
    const own = at[`on${event.type}`];
    if (typeof own === "function" && call(own, at, event) === false) event.preventDefault();
  };
  // Down from the window to the target, and back up.
  const dispatch = function (event) {
    event.target = event.srcElement = this;
    const path = [];
    for (let at = this; at && at !== globalThis; at = at.parentNode) path.push(at);
    if (this === globalThis || path.at(-1) === document) path.push(globalThis);
    for (const at of [...path].reverse()) if (!event.stopped) run(at, event, true);
    for (const at of event.bubbles ? path : [this]) if (!event.stopped) run(at, event, false);
    event.currentTarget = null;
    event.eventPhase = 0;
    return !event.defaultPrevented;
  };
  extend(node, { dispatchEvent: dispatch });
  add(globalThis, {
    dispatchEvent: (event) => dispatch.call(globalThis, event),
  });

  // What a page's own classes that are heard are made of, and nodes are, too.
  const EventTarget = function EventTarget() {
    if (!new.target) throw new TypeError("Please use the 'new' operator");
  };
  Object.assign(EventTarget.prototype, {
    addEventListener() {}, removeEventListener() {}, dispatchEvent: dispatch,
  });
  remembering(EventTarget.prototype, null);
  Object.setPrototypeOf(node, EventTarget.prototype);
  globalThis.EventTarget = EventTarget;

  for (const name of [
    "Event", "CustomEvent", "UIEvent", "MouseEvent", "PointerEvent", "KeyboardEvent",
    "InputEvent", "FocusEvent", "WheelEvent", "SubmitEvent",
  ]) {
    // The events Blitz makes take their methods from this prototype, so it stays.
    const prototype = globalThis[name]?.prototype ?? {};
    const constructor = function (type, init = {}) {
      const own = new.target?.prototype ?? prototype;
      return Object.create(own, Object.getOwnPropertyDescriptors({
        type: String(type), bubbles: false, cancelable: false, composed: false, detail: null, view: null,
        target: null, currentTarget: null, isTrusted: false, defaultPrevented: false, stopped: 0,
        timeStamp: performance.now(),
        preventDefault() { if (this.cancelable) this.defaultPrevented = true; },
        stopPropagation() { this.stopped ||= 1; },
        stopImmediatePropagation() { this.stopped = 2; },
        initEvent(type, bubbles, cancelable) { Object.assign(this, { type, bubbles, cancelable }); },
        ...init,
      }));
    };
    constructor.prototype = prototype;
    Object.defineProperty(prototype, "constructor", { value: constructor, configurable: true, writable: true });
    Object.defineProperty(constructor, "name", { value: name });
    globalThis[name] = constructor;
  }
  Event.prototype.composedPath = function () {
    if (!this.currentTarget) return [];
    const path = [];
    for (let at = this.target; at && at !== globalThis; at = at.parentNode) path.push(at);
    return this.target === globalThis || path.at(-1) === document ? [...path, globalThis] : path;
  };

  // `onclick="…"` in the page's text, also in text that a script puts in later.

  const wires = [
    "click", "dblclick", "input", "change", "submit", "focus", "blur", "keydown", "keyup",
    "mouseenter", "mouseleave", "mouseover", "mouseout", "mousemove", "mousedown", "mouseup",
    "pointerenter", "pointerleave", "pointerover", "pointerout", "pointermove", "pointerdown",
    "pointerup", "wheel", "scroll", "toggle", "resize",
  ];
  const wired = wires.map((name) => `[on${name}]`).join();
  // Read when it is first heard, as in a browser: a `const` that a later script makes is not known
  // to a function from before.
  const written = (code) => {
    let made = null;
    return function (event) {
      made ??= new Function("event", code);
      return made.call(this, event);
    };
  };
  const wire = (el) => {
    for (const name of wires) {
      const code = el.getAttribute(`on${name}`);
      if (code !== null) el[`on${name}`] = written(code);
    }
  };
  const wireAll = (root) => {
    if (root.nodeType === 1) wire(root);
    for (const el of root.querySelectorAll(wired)) wire(el);
  };
  const inner = Object.getOwnPropertyDescriptor(element, "innerHTML");
  if (inner?.set) {
    Object.defineProperty(element, "innerHTML", {
      ...inner,
      set(html) {
        inner.set.call(this, html);
        if (/\son[a-z]+\s*=/i.test(html)) wireAll(this);
      },
    });
  }

  // Elements

  // SVG has names like `viewBox`, which are looked for in small letters.
  const readAttribute = element.getAttribute;
  element.getAttribute = function (name) {
    const found = readAttribute.call(this, name);
    if (found !== null || !/[A-Z]/.test(name)) return found;
    return [...this.attributes].find((one) => one.name === String(name))?.value ?? null;
  };
  element.hasAttribute = function (name) { return this.getAttribute(name) !== null; };

  const attribute = (name, missing = "") => ({
    get() { return this.getAttribute(name) ?? missing; },
    set(value) { this.setAttribute(name, value); },
    configurable: true,
  });
  for (const [property, name] of Object.entries({
    title: "title", lang: "lang", dir: "dir", name: "name", alt: "alt", rel: "rel",
    target: "target", htmlFor: "for", placeholder: "placeholder", role: "role",
  })) {
    if (!(property in element)) Object.defineProperty(element, property, attribute(name));
  }

  const parsed = (html, context) => {
    const holder = context.nodeType === 1 ? context.cloneNode(false) : document.createElement("div");
    holder.innerHTML = html;
    return [...holder.childNodes];
  };
  const put = (el, where, nodes) => {
    const at = String(where).toLowerCase();
    if (at === "beforebegin") el.before(...nodes);
    else if (at === "afterbegin") el.prepend(...nodes);
    else if (at === "beforeend") el.append(...nodes);
    else if (at === "afterend") el.after(...nodes);
    else throw new SyntaxError(`insertAdjacent: ${where}`);
  };
  const local = (name) => String(name).replace(/^.*:/, "");

  // The transform from an <svg>'s viewBox to its box on the page.
  const viewBox = (svg) => {
    const rect = svg.getBoundingClientRect();
    const box = (svg.getAttribute("viewBox") ?? "").split(/[\s,]+/).map(Number);
    const [x, y, width, height] = box.length === 4 ? box : [0, 0, rect.width, rect.height];
    const stretched = svg.getAttribute("preserveAspectRatio") === "none";
    let [sx, sy] = [rect.width / width, rect.height / height];
    if (!stretched) sx = sy = Math.min(sx, sy);
    return {
      x, y, width, height, sx, sy,
      left: rect.left + (stretched ? 0 : (rect.width - width * sx) / 2),
      top: rect.top + (stretched ? 0 : (rect.height - height * sy) / 2),
    };
  };
  const rootSvg = (el) => {
    let found = null;
    for (let at = el; at && at.nodeType === 1; at = at.parentNode) if (tag(at) === "svg") found = at;
    return found;
  };
  const matrix = (svg, left, top) => {
    const box = viewBox(svg);
    return new DOMMatrix([
      box.sx, 0, 0, box.sy, box.left - left - box.x * box.sx, box.top - top - box.y * box.sy,
    ]);
  };
  const rowsOf = (el) => [...el.childNodes].filter((child) => tag(child) === "tr");
  const sectionsOf = (table) =>
    [...table.childNodes].filter((child) => /^(thead|tbody|tfoot)$/.test(tag(child)));
  const placed = (parent, name, siblings, index = -1) => {
    const made = document.createElement(name);
    const next = index < 0 ? null : siblings[index] ?? null;
    if (next) next.before(made);
    else parent.append(made);
    return made;
  };
  const section = (table, name, first) => {
    const found = sectionsOf(table).find((child) => tag(child) === name);
    if (found) return found;
    const made = document.createElement(name);
    if (first) table.prepend(made);
    else table.append(made);
    return made;
  };

  // Properties that stand for an attribute, and the elements they do so on. On another element
  // they are a name like any other.
  const kept = new WeakMap();
  const own = (el) => kept.get(el) ?? kept.set(el, {}).get(el);
  const reflect = (names, tags, read, write) => {
    for (const name of names.split(" ")) {
      if (name in element) continue;
      const [property, attribute = property.toLowerCase()] = name.split(":");
      const holds = (el) => !tags || tags.includes(tag(el));
      Object.defineProperty(element, property, {
        configurable: true,
        get() { return holds(this) ? read(this, attribute) : own(this)[property]; },
        set(value) { if (holds(this)) write(this, attribute, value); else own(this)[property] = value; },
      });
    }
  };
  const put_text = (el, name, value) => el.setAttribute(name, String(value));
  const text = (el, name) => el.getAttribute(name) ?? "";
  const is = (el, name) => el.hasAttribute(name);
  const turn = (el, name, value) => { el.toggleAttribute(name, Boolean(value)); };
  reflect("title lang dir accessKey slot role nonce", null, text, put_text);
  reflect("ariaLabel:aria-label ariaHidden:aria-hidden ariaExpanded:aria-expanded ariaSelected:aria-selected ariaChecked:aria-checked ariaPressed:aria-pressed ariaCurrent:aria-current ariaDisabled:aria-disabled ariaLive:aria-live",
    null, (el, name) => el.getAttribute(name), put_text);
  reflect("src", ["img", "script", "iframe", "input", "source", "audio", "video", "embed"], text, put_text);
  reflect("alt srcset sizes loading decoding crossOrigin useMap", ["img", "input", "source", "area"], text, put_text);
  reflect("name", ["input", "button", "select", "textarea", "form", "a", "iframe", "meta", "output", "slot", "fieldset", "details"], text, put_text);
  reflect("htmlFor:for", ["label", "output"], text, put_text);
  reflect("target rel download hreflang", ["a", "area", "form", "link", "base"], text, put_text);
  reflect("min max step pattern autocomplete list accept inputMode", ["input", "textarea", "form", "meter", "progress"], text, put_text);
  reflect("label", ["option", "optgroup", "track"], text, put_text);
  reflect("scope headers abbr", ["th", "td"], text, put_text);
  reflect("cite dateTime", ["blockquote", "q", "time", "del", "ins"], text, put_text);
  reflect("action method enctype", ["form"], text, put_text);
  reflect("required readOnly multiple", ["input", "textarea", "select"], is, turn);
  reflect("defaultChecked:checked", ["input"], is, turn);
  reflect("defaultSelected:selected", ["option"], is, turn);
  reflect("reversed", ["ol"], is, turn);
  reflect("async defer noModule", ["script"], is, turn);
  reflect("start", ["ol"], (el, name) => Number(el.getAttribute(name) ?? 1), put_text);
  reflect("defaultValue:value", ["input"], text, put_text);
  reflect("maxLength minLength", ["input", "textarea"], (el, name) => Number(el.getAttribute(name) ?? -1), put_text);
  reflect("size rows cols span", ["input", "select", "textarea", "col", "colgroup"],
    (el, name) => Number(el.getAttribute(name) ?? { size: 20, rows: 2, cols: 20, span: 1 }[name]), put_text);
  reflect("contentEditable", null, (el, name) => el.getAttribute(name) ?? "inherit", put_text);
  reflect("inert", null, is, turn);
  reflect("complete", ["img"], () => true, () => {});
  reflect("currentSrc:src", ["img"], text, () => {});
  reflect("valueAsNumber", ["input"], (el) => (el.value === "" ? NaN : Number(el.value)), (el, _, value) => { el.value = String(value); });
  reflect("form", ["input", "button", "select", "textarea", "label", "fieldset"], (el) => el.closest("form"), () => {});
  reflect("draggable spellcheck translate", null, (el, name) => el.getAttribute(name) === "true" || el.getAttribute(name) === "",
    put_text);

  extend(element, {
    insertAdjacentHTML(where, html) {
      const inside = /^(afterbegin|beforeend)$/i.test(where);
      const nodes = parsed(html, inside ? this : this.parentNode);
      put(this, where, nodes);
      if (/\son[a-z]+\s*=/i.test(html)) for (const made of nodes) if (made.nodeType === 1) wireAll(made);
    },
    insertAdjacentElement(where, el) { put(this, where, [el]); return el; },
    insertAdjacentText(where, text) { put(this, where, [document.createTextNode(text)]); },
    toggleAttribute(name, force = !this.hasAttribute(name)) {
      if (force) { if (!this.hasAttribute(name)) this.setAttribute(name, ""); } else this.removeAttribute(name);
      return Boolean(force);
    },
    getAttributeNS(_, name) { return this.getAttribute(name) ?? this.getAttribute(local(name)); },
    hasAttributeNS(_, name) { return this.hasAttribute(local(name)); },
    setAttributeNS(_, name, value) { this.setAttribute(local(name), value); },
    removeAttributeNS(_, name) { this.removeAttribute(local(name)); },
    stepUp(times = 1) {
      const by = (Number(this.step) || 1) * times;
      const [low, high] = ["min", "max"].map((name) => Number.parseFloat(this.getAttribute(name)));
      let value = Number(((Number(this.value) || 0) + by).toFixed(10));
      if (value < low) value = low;
      if (value > high) value = high;
      this.value = String(value);
    },
    stepDown(times = 1) { this.stepUp(-times); },
    get tabIndex() { return Number(this.getAttribute("tabindex") ?? -1); },
    set tabIndex(value) { this.setAttribute("tabindex", value); },
    get colSpan() { return Number(this.getAttribute("colspan") ?? 1); },
    set colSpan(value) { this.setAttribute("colspan", value); },
    get rowSpan() { return Number(this.getAttribute("rowspan") ?? 1); },
    set rowSpan(value) { this.setAttribute("rowspan", value); },
    setPointerCapture() { __blitz_host("capture", this); },
    releasePointerCapture() { __blitz_host("release", this); },
    hasPointerCapture() { return __blitz_host("captures", this); },
    getAnimations() { return []; },
    animate(frames, timing) {
      const last = Array.isArray(frames) ? frames[frames.length - 1] : null;
      if (last && timing && /forwards|both/.test(timing.fill)) Object.assign(this.style, last);
      const made = {
        playState: "finished", currentTime: 0, onfinish: null, ready: Promise.resolve(),
        play() {}, pause() {}, cancel() {}, finish() {}, reverse() {},
        addEventListener(type, listener) { if (type === "finish") setTimeout(() => listener({}), 0); },
        removeEventListener() {},
      };
      made.finished = Promise.resolve(made);
      setTimeout(() => made.onfinish?.({}), 0);
      return made;
    },
    click() {
      if (this.hasAttribute("disabled")) return;
      const kind = tag(this) === "input" ? this.type : "";
      const before = this.checked;
      if (kind === "checkbox") this.checked = !before;
      if (kind === "radio") this.checked = true;
      const went = dispatch.call(this, new MouseEvent("click", { bubbles: true, cancelable: true }));
      if (!went) {
        if (kind) this.checked = before;
      } else if ((kind === "checkbox" || kind === "radio") && before !== this.checked) {
        dispatch.call(this, new Event("input", { bubbles: true }));
        dispatch.call(this, new Event("change", { bubbles: true }));
      } else if (tag(this) === "summary" && this.parentNode) {
        this.parentNode.toggleAttribute("open");
      } else if (tag(this) === "a" && this.getAttribute("href")) {
        tell({ link: this.getAttribute("href") });
      } else if (tag(this) === "label") {
        const id = this.getAttribute("for");
        (id ? document.getElementById(id) : this.querySelector("input,button"))?.click();
      }
    },
    select() { this.focus(); this.setSelectionRange?.(0, String(this.value ?? "").length); },
    get open() { return this.hasAttribute("open"); },
    set open(value) { this.toggleAttribute("open", Boolean(value)); },
    show() { this.setAttribute("open", ""); },
    showModal() { this.setAttribute("open", ""); },
    close(value) {
      if (value !== undefined) this.returnValue = value;
      this.removeAttribute("open");
      dispatch.call(this, new Event("close"));
    },
    get content() {
      if (tag(this) !== "template") return this.getAttribute("content") ?? undefined;
      const fragment = document.createDocumentFragment();
      for (const child of this.childNodes) fragment.appendChild(child.cloneNode(true));
      return fragment;
    },

    get rows() {
      if (tag(this) !== "table") return rowsOf(this);
      const all = [];
      for (const name of ["thead", null, "tbody", "tfoot"]) {
        if (!name) all.push(...rowsOf(this));
        else for (const part of sectionsOf(this)) if (tag(part) === name) all.push(...rowsOf(part));
      }
      return all;
    },
    get cells() { return [...this.childNodes].filter((child) => /^t[dh]$/.test(tag(child))); },
    get tBodies() { return sectionsOf(this).filter((child) => tag(child) === "tbody"); },
    get tHead() { return sectionsOf(this).find((child) => tag(child) === "thead") ?? null; },
    get tFoot() { return sectionsOf(this).find((child) => tag(child) === "tfoot") ?? null; },
    get rowIndex() { return this.closest("table")?.rows.indexOf(this) ?? -1; },
    get sectionRowIndex() { return this.parentNode ? rowsOf(this.parentNode).indexOf(this) : -1; },
    get cellIndex() { return this.parentNode?.cells.indexOf(this) ?? -1; },
    insertRow(index) {
      const rows = this.rows;
      if (tag(this) !== "table") return placed(this, "tr", rows, index);
      const at = index < 0 || index === undefined ? null : rows[index];
      if (at) return placed(at.parentNode, "tr", [at], 0);
      return placed(rows.at(-1)?.parentNode ?? section(this, "tbody"), "tr", [], -1);
    },
    deleteRow(index) { this.rows.at(index)?.remove(); },
    insertCell(index) { return placed(this, "td", this.cells, index); },
    deleteCell(index) { this.cells.at(index)?.remove(); },
    createTHead() { return section(this, "thead", true); },
    createTFoot() { return section(this, "tfoot"); },
    createTBody() { return placed(this, "tbody", [], -1); },

    get ownerSVGElement() { return this.parentNode ? this.parentNode.closest?.("svg") ?? null : null; },
    get viewBox() {
      const [x = 0, y = 0, width = 0, height = 0] =
        (this.getAttribute("viewBox") ?? "").split(/[\s,]+/).filter(Boolean).map(Number);
      return { baseVal: { x, y, width, height } };
    },
    createSVGPoint() { return new DOMPoint(); },
    createSVGRect() { return new DOMRect(); },
    getScreenCTM() { const svg = rootSvg(this); return svg ? matrix(svg, 0, 0) : null; },
    getCTM() {
      const svg = rootSvg(this);
      if (!svg) return null;
      const rect = svg.getBoundingClientRect();
      return matrix(svg, rect.left, rect.top);
    },
    getBBox() {
      const svg = rootSvg(this);
      const rect = this.getBoundingClientRect();
      if (!svg) return new DOMRect(0, 0, rect.width, rect.height);
      const box = viewBox(svg);
      return new DOMRect(
        (rect.left - box.left) / box.sx + box.x, (rect.top - box.top) / box.sy + box.y,
        rect.width / box.sx, rect.height / box.sy,
      );
    },
  });

  extend(node, {
    getRootNode() { return document; },
    normalize() {},
    isSameNode(other) { return other === this; },
  });

  // Document

  const noWalker = (root, show, accept) => {
    const all = [];
    const visit = (at) => {
      for (const child of at.childNodes) {
        const wanted = show === undefined || show === -1 || (show >>> (child.nodeType - 1)) & 1;
        const told = wanted && accept ? (accept.acceptNode ?? accept)(child) : 1;
        if (wanted && told === 1) all.push(child);
        if (told !== 2) visit(child);
      }
    };
    visit(root);
    let at = -1;
    return {
      root, currentNode: root,
      nextNode() { at += 1; const next = all[at] ?? null; if (next) this.currentNode = next; return next; },
      previousNode() { at -= 1; const next = all[at] ?? null; if (next) this.currentNode = next; return next; },
    };
  };
  add(document, {
    hidden: false,
    visibilityState: "visible",
    currentScript: null,
    cookie: "",
    URL: location.href,
    referrer: "",
    hasFocus() { return true; },
    execCommand(name) {
      if (name !== "copy") return false;
      const field = document.activeElement;
      const text = field && typeof field.value === "string" ? field.value : String(getSelection() ?? "");
      if (text) tell({ copy: text });
      return Boolean(text);
    },
    importNode(from, deep) { return from.cloneNode(deep); },
    adoptNode(from) { from.remove?.(); return from; },
    createEvent() { return new Event(""); },
    createTreeWalker: noWalker,
    createNodeIterator: noWalker,
    createRange() {
      return {
        createContextualFragment(html) {
          const fragment = document.createDocumentFragment();
          for (const child of parsed(html, document)) fragment.appendChild(child);
          return fragment;
        },
        selectNodeContents(el) { this.of = el; },
        selectNode(el) { this.of = el; },
        setStart() {}, setEnd() {}, collapse() {},
        getBoundingClientRect() { return (this.of ?? document.body).getBoundingClientRect(); },
      };
    },
  });

  // Window

  let began = 0;
  const soon = (call) => setTimeout(call, 0);
  // Some pages want to know what comes of each layout. `Page` asks `laid` after it from then on.
  // Once at a time, and not for what is asked while it is told: `laid` sees to that itself, and a
  // page that observes anew each time it is told would ask more often with every round.
  let looks = false;
  let isAsked = false;
  let isTelling = false;
  const look = () => {
    if (!looks) tell("looks");
    looks = true;
    if (isAsked || isTelling) return;
    isAsked = true;
    soon(() => { isAsked = false; page.laid(); });
  };

  // Who observes sizes: by element, which of its boxes counts, and how large that was.
  const observers = new Set();
  const boxes = (el) => {
    const { left, top, width, height } = el.getBoundingClientRect();
    const [borderLeft, borderTop, x, y, across, down] = __blitz_host("edges", el);
    const wide = Math.max(0, width - across), tall = Math.max(0, height - down);
    const [startX, startY] = [left + borderLeft + x, top + borderTop + y];
    const dots = (from, long) =>
      Math.round((from + long) * devicePixelRatio) - Math.round(from * devicePixelRatio);
    return {
      contentRect: new DOMRect(wide || tall ? x : 0, wide || tall ? y : 0, wide, tall),
      "content-box": [wide, tall],
      "border-box": [width, height],
      "device-pixel-content-box": [dots(startX, wide), dots(startY, tall)],
    };
  };
  const depth = (el) => {
    let deep = 0;
    for (let at = el; at; at = at.parentNode) deep += 1;
    return deep;
  };
  // From the outside in, as a browser does it before each picture. What a script makes larger
  // further out meanwhile is only told with the next one, or it could go on for ever. Says whether
  // there is such a thing.
  const observe = () => {
    let above = 0;
    for (;;) {
      const all = [];
      let next = Infinity;
      let isLate = false;
      for (const observer of observers) {
        const entries = [];
        for (const [el, seen] of observer.seen) {
          const now = boxes(el);
          const long = now[seen.box].map((one) => Math.round(one * 64)).join();
          if (long === seen.long) continue;
          const deep = depth(el);
          if (deep <= above) { isLate = true; continue; }
          next = Math.min(next, deep);
          seen.long = long;
          const size = ([inlineSize, blockSize]) => [{ inlineSize, blockSize }];
          entries.push({
            target: el, contentRect: now.contentRect, contentBoxSize: size(now["content-box"]),
            borderBoxSize: size(now["border-box"]),
            devicePixelContentBoxSize: size(now["device-pixel-content-box"]),
          });
        }
        if (entries.length) all.push([observer, entries]);
      }
      if (!all.length) return isLate;
      above = next;
      for (const [observer, entries] of all) call(observer.call, observer, entries, observer);
    }
  };
  class ResizeObserver {
    constructor(call) { this.call = call; this.seen = new Map(); }
    observe(el, { box = "content-box" } = {}) {
      if (el?.nodeType !== 1) throw new TypeError("ResizeObserver.observe: this is no element");
      if (this.seen.get(el)?.box === box) return;
      this.seen.set(el, { box, long: null });
      observers.add(this);
      look();
    }
    unobserve(el) { this.seen.delete(el); }
    disconnect() { this.seen.clear(); observers.delete(this); }
  }

  // Which <details> are open, as far as their listeners know.
  const opened = new WeakSet();
  const tellOpened = () => {
    let isAny = false;
    for (const el of document.querySelectorAll("details")) {
      if (el.open === opened.has(el)) continue;
      isAny = true;
      opened[el.open ? "add" : "delete"](el);
      const [oldState, newState] = el.open ? ["closed", "open"] : ["open", "closed"];
      dispatch.call(el, new Event("toggle", { oldState, newState }));
    }
    return isAny;
  };
  // All of the page is laid out and drawn, so everything counts as seen.
  class IntersectionObserver {
    constructor(call) { this.call = call; }
    observe(el) {
      soon(() => {
        const rect = el.getBoundingClientRect();
        const entry = {
          target: el, isIntersecting: true, intersectionRatio: 1, boundingClientRect: rect,
          intersectionRect: rect, rootBounds: null, time: performance.now(),
        };
        this.call([entry], this);
      });
    }
    unobserve() {}
    disconnect() {}
    takeRecords() { return []; }
  }
  class MutationObserver {
    observe() {}
    disconnect() {}
    takeRecords() { return []; }
  }
  const queries = new Set();
  const matches = (query) =>
    String(query).toLowerCase().split(",").some((part) =>
      part.split(/\band\b/).every((one) => {
        const not = /^\s*not\b/.test(one);
        const found = one.match(/\(\s*([a-z-]+)\s*(?::\s*([^)]+?)\s*)?\)/);
        if (!found) return /\b(all|screen)\b/.test(one) !== not;
        const [, name, value = ""] = found;
        const px = parseFloat(value) * (/r?em$/.test(value) ? 16 : 1);
        const answer = {
          "prefers-color-scheme": () => value === page.scheme,
          "prefers-reduced-motion": () => value === "no-preference",
          "min-width": () => innerWidth >= px,
          "max-width": () => innerWidth <= px,
          "min-height": () => innerHeight >= px,
          "max-height": () => innerHeight <= px,
          "hover": () => value === "hover" || value === "",
          "any-hover": () => value === "hover" || value === "",
          "pointer": () => value === "fine" || value === "",
          "any-pointer": () => value === "fine" || value === "",
          "orientation": () => value === (innerWidth > innerHeight ? "landscape" : "portrait"),
        }[name];
        return Boolean(answer?.()) !== not;
      }));
  class Kept {
    #all = new Map();
    get length() { return this.#all.size; }
    key(index) { return [...this.#all.keys()][index] ?? null; }
    getItem(key) { return this.#all.get(String(key)) ?? null; }
    setItem(key, value) { this.#all.set(String(key), String(value)); }
    removeItem(key) { this.#all.delete(String(key)); }
    clear() { this.#all.clear(); }
  }
  class AbortSignal {
    aborted = false;
    reason = undefined;
    onabort = null;
    #calls = [];
    addEventListener(type, call) { if (type === "abort") this.#calls.push(call); }
    removeEventListener(_, call) { this.#calls = this.#calls.filter((one) => one !== call); }
    throwIfAborted() { if (this.aborted) throw this.reason; }
    abort(reason) {
      if (this.aborted) return;
      this.aborted = true;
      this.reason = reason ?? new DOMException("The operation was aborted.", "AbortError");
      const event = { type: "abort", target: this };
      this.onabort?.(event);
      for (const call of this.#calls) call(event);
    }
  }
  const page = {
    scheme: "light",
    start(scheme) {
      began = Date.now();
      this.scheme = scheme;
      wireAll(document.documentElement);
      if (document.querySelector("details")) look();
    },
    started() {
      if (!looks && document.querySelector("details")) look();
      // `function onkeydown() {}` takes the place of the property.
      if (globalThis.onkeydown || globalThis.onkeyup || globalThis.onkeypress) tell("keys");
    },
    focused(is) { dispatch.call(globalThis, new FocusEvent(is ? "focus" : "blur")); },
    resized() {
      dispatch.call(globalThis, new UIEvent("resize"));
      for (const query of queries) {
        const now = matches(query.media);
        if (now === query.matches) continue;
        query.matches = now;
        for (const listener of query.calls) call(listener, query, query);
        if (query.onchange) call(query.onchange, query, query);
      }
    },
    late: 0,
    laid() {
      isTelling = true;
      try {
        // One that is opened may close the others.
        for (let round = 0; round < 8 && tellOpened(); round += 1);
        // A page that grows by it each time does so in a browser, too, but not here for ever.
        this.late = observe() ? this.late + 1 : 0;
      } finally {
        isTelling = false;
      }
      if (this.late && this.late < 60) nextFrame(() => {});
    },
  };
  Object.defineProperty(globalThis, "__page", { value: page, enumerable: false });

  // Blitz tells every frame the same time; a page moves things by the difference.
  const nextFrame = globalThis.requestAnimationFrame;
  globalThis.requestAnimationFrame = (call) => {
    if (typeof call !== "function") throw new TypeError("requestAnimationFrame: this is no function");
    return nextFrame(() => call(performance.now()));
  };

  add(globalThis, {
    performance: {
      get timeOrigin() { return began; },
      now: () => Date.now() - began,
      mark() {}, measure() {}, clearMarks() {}, clearMeasures() {},
      getEntries: () => [], getEntriesByType: () => [], getEntriesByName: () => [],
    },
    ResizeObserver, IntersectionObserver, MutationObserver, AbortSignal,
    AbortController: class AbortController {
      signal = new AbortSignal();
      abort(reason) { this.signal.abort(reason); }
    },
    localStorage: new Kept(),
    sessionStorage: new Kept(),
    matchMedia(media) {
      const query = {
        media: String(media), matches: matches(media), onchange: null, calls: new Set(),
        addListener(call) { this.calls.add(call); },
        removeListener(call) { this.calls.delete(call); },
        addEventListener(_, call) { this.calls.add(call); },
        removeEventListener(_, call) { this.calls.delete(call); },
      };
      queries.add(query);
      return query;
    },
    requestIdleCallback: (call) => setTimeout(() => call({ didTimeout: false, timeRemaining: () => 10 }), 1),
    cancelIdleCallback: (id) => clearTimeout(id),
    name: "",
    open(url) { tell({ link: String(url) }); return null; },
    alert() {},
    confirm: () => false,
    prompt: () => null,
    print() {},
    postMessage() {},
    focus() {},
    blur() {},
    stop() {},
    screen: {
      get width() { return innerWidth; }, get height() { return innerHeight; },
      get availWidth() { return innerWidth; }, get availHeight() { return innerHeight; },
      colorDepth: 24, pixelDepth: 24,
    },
    visualViewport: {
      get width() { return innerWidth; }, get height() { return innerHeight; },
      scale: 1, offsetLeft: 0, offsetTop: 0, pageLeft: 0, pageTop: 0,
      addEventListener() {}, removeEventListener() {},
    },
    crypto: {
      getRandomValues(into) {
        for (let at = 0; at < into.length; at += 1) into[at] = Math.floor(Math.random() * 2 ** 32);
        return into;
      },
      randomUUID: () => "10000000-1000-4000-8000-100000000000".replace(/[018]/g, (digit) =>
        (Number(digit) ^ (Math.random() * 16 >> (Number(digit) / 4))).toString(16)),
    },
    Image: function Image(width, height) {
      const made = document.createElement("img");
      if (width !== undefined) made.setAttribute("width", width);
      if (height !== undefined) made.setAttribute("height", height);
      return made;
    },
    Option: function Option(text, value) {
      const made = document.createElement("option");
      made.textContent = text ?? "";
      if (value !== undefined) made.setAttribute("value", value);
      return made;
    },
    XMLSerializer: class XMLSerializer { serializeToString(from) { return from.outerHTML; } },
    DOMParser: class DOMParser {
      parseFromString(text) {
        const holder = document.createElement("div");
        holder.innerHTML = text;
        return {
          body: holder, documentElement: holder.firstElementChild ?? holder,
          querySelector: (what) => holder.querySelector(what),
          querySelectorAll: (what) => holder.querySelectorAll(what),
          getElementById: (id) => holder.querySelector(`#${CSS.escape(id)}`),
        };
      }
    },
    NodeFilter: {
      SHOW_ALL: -1, SHOW_ELEMENT: 1, SHOW_TEXT: 4, SHOW_COMMENT: 128,
      FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3,
    },
  });
  add(navigator, {
    language: "en-US", languages: ["en-US", "en"], platform: "", vendor: "", onLine: true,
    maxTouchPoints: 0, hardwareConcurrency: 1, cookieEnabled: false,
    clipboard: {
      writeText(text) { tell({ copy: String(text) }); return Promise.resolve(); },
      readText: () => Promise.reject(new DOMException("Read permission denied.", "NotAllowedError")),
    },
  });

  // There is no sound, but a page that makes some goes on as if there were.

  const value = (value = 0) => {
    const made = { value, defaultValue: value, minValue: -3.4e38, maxValue: 3.4e38 };
    const to = (value) => { made.value = Number(value); return made; };
    made.setValueAtTime = made.linearRampToValueAtTime = to;
    made.exponentialRampToValueAtTime = made.setTargetAtTime = to;
    made.setValueCurveAtTime = made.cancelScheduledValues = made.cancelAndHoldAtTime = () => made;
    return made;
  };
  const deaf = { addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; } };
  const sound = (context) => ({
    ...deaf, context, buffer: null, type: "sine", loop: false, curve: null, onended: null,
    numberOfInputs: 1, numberOfOutputs: 1, channelCount: 2,
    fftSize: 2048, frequencyBinCount: 1024, smoothingTimeConstant: 0.8,
    frequency: value(440), detune: value(), gain: value(1), Q: value(1), pan: value(),
    delayTime: value(), threshold: value(-24), knee: value(30), ratio: value(12),
    attack: value(0.003), release: value(0.25), playbackRate: value(1), offset: value(1),
    connect: (to) => to, disconnect() {}, setPeriodicWave() {}, start() {},
    stop(at = 0) {
      const wait = Math.max(0, at - context.currentTime) * 1000;
      setTimeout(() => this.onended?.({ type: "ended", target: this }), wait);
    },
    getByteFrequencyData(into) { into.fill(0); }, getByteTimeDomainData(into) { into.fill(128); },
    getFloatFrequencyData(into) { into.fill(-Infinity); }, getFloatTimeDomainData(into) { into.fill(0); },
  });
  class AudioContext {
    #began = Date.now();
    sampleRate = 48000;
    state = "running";
    baseLatency = 0.01;
    onstatechange = null;
    destination = sound(this);
    listener = {};
    get currentTime() { return (Date.now() - this.#began) / 1000; }
    async resume() { this.state = "running"; }
    async suspend() { this.state = "suspended"; }
    async close() { this.state = "closed"; }
    createBuffer(numberOfChannels, length, sampleRate) {
      const channels = Array.from({ length: numberOfChannels }, () => new Float32Array(length));
      return {
        numberOfChannels, length, sampleRate, duration: length / sampleRate,
        getChannelData: (at) => channels[at],
        copyToChannel(from, at) { channels[at].set(from); }, copyFromChannel() {},
      };
    }
    async decodeAudioData(_, done) {
      const made = this.createBuffer(2, 1, this.sampleRate);
      done?.(made);
      return made;
    }
    createPeriodicWave() { return {}; }
  }
  Object.assign(AudioContext.prototype, deaf);
  for (const name of [
    "Analyser", "BiquadFilter", "BufferSource", "ChannelMerger", "ChannelSplitter",
    "ConstantSource", "Convolver", "Delay", "DynamicsCompressor", "Gain", "Oscillator", "Panner",
    "ScriptProcessor", "StereoPanner", "WaveShaper",
  ]) AudioContext.prototype[`create${name}`] = function () { return sound(this); };
  const heard = (src = "") => ({
    ...deaf, src, currentTime: 0, duration: NaN, volume: 1, muted: false, loop: false,
    paused: true, ended: false, playbackRate: 1, preload: "auto", readyState: 0,
    async play() { this.paused = false; }, pause() { this.paused = true; }, load() {},
    canPlayType: () => "", cloneNode() { return heard(this.src); },
  });
  add(globalThis, {
    AudioContext, webkitAudioContext: AudioContext,
    Audio: function Audio(src) { return heard(src); },
  });

  // Numbers and dates in words. Always as an English browser writes them.

  const grouped = (digits) => digits.replace(/\B(?=(\d{3})+$)/g, ",");
  const signs = { USD: "$", EUR: "€", GBP: "£", JPY: "¥", INR: "₹", CNY: "CN¥", KRW: "₩" };
  const decimal = (value, least, most) => {
    let text = Math.abs(value).toFixed(Math.min(most, 100));
    if (most > least && text.includes(".")) {
      const keep = text.indexOf(".") + 1 + least;
      while (text.length > keep && text.endsWith("0")) text = text.slice(0, -1);
      if (text.endsWith(".")) text = text.slice(0, -1);
    }
    return text;
  };
  const number = (value, options = {}) => {
    value = Number(value);
    if (Number.isNaN(value)) return "NaN";
    const { style, currency, unit, notation, useGrouping, signDisplay } = options;
    const money = style === "currency";
    const cents = currency === "JPY" || currency === "KRW" ? 0 : 2;
    let suffix = "";
    if (style === "percent") { value *= 100; suffix = "%"; }
    if (style === "unit") suffix = ` ${{ kilobyte: "kB", megabyte: "MB", gigabyte: "GB", second: "sec", millisecond: "ms", percent: "%" }[unit] ?? unit}`;
    let usual = money ? cents : style === "percent" ? 0 : 3;
    if (notation === "compact") {
      const step = [[1e12, "T"], [1e9, "B"], [1e6, "M"], [1e3, "K"]].find(([at]) => Math.abs(value) >= at);
      if (step) { value /= step[0]; suffix = step[1] + suffix; }
      usual = Math.abs(value) < 100 ? 1 : 0;
    }
    let least = options.minimumFractionDigits ?? (money && notation !== "compact" ? Math.min(cents, options.maximumFractionDigits ?? cents) : 0);
    let most = options.maximumFractionDigits ?? Math.max(usual, least);
    let text;
    if (options.maximumSignificantDigits && value) {
      const digits = options.maximumSignificantDigits;
      const rounded = Number(value.toPrecision(digits));
      most = Math.max(0, digits - 1 - Math.floor(Math.log10(Math.abs(rounded))));
      text = decimal(rounded, 0, most);
    } else text = Number.isFinite(value) ? decimal(value, least, most) : "∞";
    let [whole, part] = text.split(".");
    whole = whole.padStart(options.minimumIntegerDigits ?? 1, "0");
    if (useGrouping !== false && useGrouping !== "false") whole = grouped(whole);
    const zero = !/[1-9∞]/.test(text);
    const sign = (value < 0 && !zero) ? "-" : signDisplay === "always" || (signDisplay === "exceptZero" && !zero) ? "+" : "";
    const before = money ? signs[currency] ?? `${currency} ` : "";
    return `${sign}${before}${whole}${part ? `.${part}` : ""}${suffix}`;
  };
  const months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
  const days = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
  const two = (value) => String(value).padStart(2, "0");
  const styled = {
    full: { weekday: "long", month: "long", day: "numeric", year: "numeric" },
    long: { month: "long", day: "numeric", year: "numeric" },
    medium: { month: "short", day: "numeric", year: "numeric" },
    short: { month: "numeric", day: "numeric", year: "2-digit" },
  };
  const date = (value, options = {}, usual = "date") => {
    const at = new Date(value);
    if (Number.isNaN(at.getTime())) return "Invalid Date";
    let wants = { ...options };
    if (wants.dateStyle || wants.timeStyle) {
      wants = {
        ...wants, ...(styled[wants.dateStyle] ?? {}),
        ...(wants.timeStyle ? { hour: "numeric", minute: "2-digit", ...(wants.timeStyle === "short" ? {} : { second: "2-digit" }) } : {}),
      };
    }
    const asked = ["weekday", "year", "month", "day", "hour", "minute", "second"].some((name) => wants[name]);
    if (!asked) {
      if (usual !== "time") Object.assign(wants, { year: "numeric", month: "numeric", day: "numeric" });
      if (usual !== "date") Object.assign(wants, { hour: "numeric", minute: "2-digit", second: "2-digit" });
    }
    const utc = wants.timeZone === "UTC" ? "UTC" : "";
    const get = (name) => at[`get${utc}${name}`]();
    const year = wants.year && (wants.year === "2-digit" ? two(get("FullYear") % 100) : String(get("FullYear")));
    const day = wants.day && (wants.day === "2-digit" ? two(get("Date")) : String(get("Date")));
    const weekday = wants.weekday && (wants.weekday === "long" ? days[get("Day")] : days[get("Day")].slice(0, 3));
    let text = "";
    if (wants.month === "long" || wants.month === "short") {
      const month = months[get("Month")].slice(0, wants.month === "short" ? 3 : undefined);
      text = [month, day].filter(Boolean).join(" ");
      if (year) text += day ? `, ${year}` : ` ${year}`;
    } else {
      const month = wants.month && (wants.month === "2-digit" ? two(get("Month") + 1) : String(get("Month") + 1));
      text = [month, day, year].filter(Boolean).join("/");
    }
    if (weekday) text = text ? `${weekday}, ${text}` : weekday;
    if (wants.hour || wants.minute || wants.second) {
      const hour = get("Hours");
      const half = wants.hour12 ?? !(wants.hourCycle === "h23");
      const shown = half ? hour % 12 || 12 : hour;
      const parts = [];
      if (wants.hour) parts.push(wants.hour === "2-digit" || !half ? two(shown) : String(shown));
      if (wants.minute) parts.push(wants.hour ? two(get("Minutes")) : String(get("Minutes")));
      if (wants.second) parts.push(two(get("Seconds")));
      const time = parts.join(":") + (half && wants.hour ? (hour < 12 ? " AM" : " PM") : "");
      text = text ? `${text}, ${time}` : time;
    }
    return text;
  };
  const settled = (options) => () => ({ locale: "en-US", timeZone: "UTC", ...options });
  add(globalThis, {
    Intl: {
      NumberFormat: function NumberFormat(_, options) {
        return { format: (value) => number(value, options), resolvedOptions: settled(options) };
      },
      DateTimeFormat: function DateTimeFormat(_, options) {
        return { format: (value) => date(value ?? Date.now(), options), resolvedOptions: settled(options) };
      },
      PluralRules: function PluralRules() { return { select: (value) => (value === 1 ? "one" : "other") }; },
      Collator: function Collator() { return { compare: (a, b) => String(a).localeCompare(String(b)) }; },
      ListFormat: function ListFormat() {
        return { format: (all) => [...all].join(", ").replace(/, ([^,]*)$/, all.length > 2 ? ", and $1" : " and $1") };
      },
    },
  });
  Number.prototype.toLocaleString = function (_, options) { return number(this, options); };
  BigInt.prototype.toLocaleString = function () { return grouped(String(this)); };
  Date.prototype.toLocaleDateString = function (_, options) { return date(this, options, "date"); };
  Date.prototype.toLocaleTimeString = function (_, options) { return date(this, options, "time"); };
  Date.prototype.toLocaleString = function (_, options) { return date(this, options, "both"); };
})();
