// talia's own, after upstream's annotation preload (`PickPreload.ts`): the part of it that has to be
// in the page, for a viewer of the preview browser. Selecting elements, their outlines and labels,
// and the changes of their looks are here; the panels are the app's. Runs in a world the page's
// scripts cannot reach. What it reads is the page's text all the same, so every part of it is cut,
// with room to spare: the app holds it to the record's limits (`picked.rs`) after it has taken the
// tokens of files out.
// It hears no press of the page: the server tells it where the viewer's pointer is, and the press
// never reaches the page. So neither the page nor a frame of it sees the press or makes one.
(op, arg) => {
  const KEY = "__taliaPick";
  const PRIMARY = "#2563eb";
  const MAX_IN_RECT = 20;
  const MAX_SELECTED = 100;
  const EDITABLE = [
    "font-family", "font-size", "font-weight", "line-height", "color", "background-color",
    "opacity", "border-radius", "border-color", "border-style", "border-width", "width", "height",
    "padding", "margin", "gap",
  ];
  const STYLES = [
    "display", "position", "width", "height", "margin", "padding", "color", "background-color",
    "font-family", "font-size", "font-weight", "line-height", "text-align", "border",
    "border-radius", "box-shadow", "gap", "flex-direction", "justify-content", "align-items",
  ];

  const cut = (text, most) => {
    // Half a character alone is no JSON, and would leave the server waiting.
    const value = String(text ?? "").toWellFormed();
    const last = value.charCodeAt(most - 1);
    return value.slice(0, value.length > most && last >= 0xd800 && last <= 0xdbff ? most - 1 : most);
  };
  // A form answers to the names of its controls, so what is read or written for putting the page
  // back comes from the prototypes: a control called "style" is not the form's style.
  const styleOf = (element) => {
    for (const kind of [globalThis.HTMLElement, globalThis.SVGElement, globalThis.MathMLElement]) {
      if (kind && element instanceof kind) {
        return Object.getOwnPropertyDescriptor(kind.prototype, "style")?.get?.call(element);
      }
    }
    return undefined;
  };
  const attribute = (element, method, ...args) => Element.prototype[method].call(element, ...args);
  const rectOf = (element) => {
    const rect = element.getBoundingClientRect();
    return { x: rect.left, y: rect.top, width: rect.width, height: rect.height };
  };

  const longhandsOf = (property) => {
    const scratch = document.createElement("div").style;
    scratch.setProperty(property, "initial");
    return scratch.length > 0 ? Array.from(scratch) : [property];
  };
  // Upstream's: per-property snapshots lose shorthands, so the edited longhands are cleared and
  // every declaration that was there before and overlaps them is put back.
  const restoreBaseline = (target) => {
    if (target.baselineCssText === null) return;
    const style = styleOf(target.element);
    if (!style) return;
    const baseline = document.createElement("div").style;
    baseline.cssText = target.baselineCssText;
    const edited = new Set(Array.from(target.editedProperties).flatMap(longhandsOf));
    for (const longhand of edited) style.removeProperty(longhand);
    for (const [, property = ""] of baseline.cssText.matchAll(/(?:^|;\s*)(-?-?[a-z][\w-]*):/gi)) {
      const value = baseline.getPropertyValue(property);
      if (!value || !longhandsOf(property).some((longhand) => edited.has(longhand))) continue;
      style.setProperty(property, value, baseline.getPropertyPriority(property));
    }
    // Where nothing else changed the looks, the attribute gets its own words back, or none.
    if (style.cssText !== target.baselineCssText) return;
    if (target.attribute === null) attribute(target.element, "removeAttribute", "style");
    else attribute(target.element, "setAttribute", "style", target.attribute);
  };

  const stop = () => {
    const state = globalThis[KEY];
    if (!state) return;
    // One element that cannot be put back keeps no other from it, nor the page from being let go.
    for (const target of state.selected.values()) {
      try {
        restoreBaseline(target);
      } catch {}
    }
    for (const [target, type, listener] of state.listeners) {
      target.removeEventListener(type, listener, true);
    }
    state.observer.disconnect();
    state.host.remove();
    delete globalThis[KEY];
  };
  if (op === "stop") return stop();

  if (op !== "start") {
    const state = globalThis[KEY];
    // A page that went on has nothing of this any more.
    return state ? state.run(op, arg) : { gone: true };
  }
  stop();

  const host = document.createElement("div");
  host.setAttribute("data-talia-pick", "");
  host.style.cssText =
    "position:fixed;inset:0;width:auto;height:auto;margin:0;border:0;padding:0;overflow:visible;" +
    "background:transparent;pointer-events:none;z-index:2147483646";
  const root = host.attachShadow({ mode: "closed" });
  const createBox = () => {
    const node = document.createElement("div");
    node.style.cssText =
      `position:fixed;left:0;top:0;pointer-events:none;border:2px solid ${PRIMARY};` +
      "background:rgba(37,99,235,.1);border-radius:3px;box-sizing:border-box;display:none";
    return node;
  };
  const positionBox = (node, rect) => {
    if (rect.width <= 0 || rect.height <= 0) {
      node.style.display = "none";
      return;
    }
    node.style.display = "block";
    node.style.transform = `translate(${rect.x}px, ${rect.y}px)`;
    node.style.width = `${rect.width}px`;
    node.style.height = `${rect.height}px`;
  };
  const createLabel = () => {
    const label = document.createElement("div");
    label.style.cssText =
      "position:fixed;left:0;top:0;pointer-events:none;white-space:nowrap;text-overflow:ellipsis;" +
      "overflow:hidden;max-width:280px;border-radius:6px;padding:4px 8px;color:#fff;" +
      `background:${PRIMARY};font:600 12px/16px system-ui,sans-serif;display:none`;
    return label;
  };
  const hover = createBox();
  root.append(hover);
  document.documentElement.append(host);
  try {
    host.popover = "manual";
    host.showPopover();
  } catch {
    host.removeAttribute("popover");
  }

  const selected = new Map();
  const changes = new Map();
  const listeners = [];
  const nonce = Array.from(crypto.getRandomValues(new Uint32Array(2)), (x) => x.toString(36)).join("");
  let sequence = 0;
  let dirty = false;
  let hoverPoint = null;

  // The part of an element that can be seen: clipped by the view and by what scrolls around it.
  const visibleRect = (element) => {
    const rect = element.getBoundingClientRect();
    let left = Math.max(0, rect.left);
    let top = Math.max(0, rect.top);
    let right = Math.min(document.documentElement.clientWidth, rect.right);
    let bottom = Math.min(document.documentElement.clientHeight, rect.bottom);
    const topLayer = (one) => one.matches(":popover-open, :modal, :fullscreen");
    if (getComputedStyle(element).position !== "fixed" && !topLayer(element)) {
      for (let one = element.parentElement; one; one = one.parentElement) {
        if (one === document.body || one === document.documentElement) break;
        const style = getComputedStyle(one);
        if (style.display !== "contents") {
          const bounds = one.getBoundingClientRect();
          const clipLeft = bounds.left + one.clientLeft;
          const clipTop = bounds.top + one.clientTop;
          if (style.overflowX !== "visible") {
            left = Math.max(left, clipLeft);
            right = Math.min(right, clipLeft + one.clientWidth);
          }
          if (style.overflowY !== "visible") {
            top = Math.max(top, clipTop);
            bottom = Math.min(bottom, clipTop + one.clientHeight);
          }
        }
        if (topLayer(one)) break;
      }
    }
    return { x: left, y: top, width: Math.max(0, right - left), height: Math.max(0, bottom - top) };
  };
  // `tag#id.class.class`, as upstream labels what is selected.
  const raw = (element) => {
    const id = element.id ? `#${element.id}` : "";
    const classes =
      typeof element.className === "string"
        ? element.className.trim().split(/\s+/).filter(Boolean).slice(0, 2).map((x) => `.${x}`).join("")
        : "";
    return cut(`${element.localName}${id}${classes}`, 200);
  };
  const update = (target) => {
    if (!target.element.isConnected) {
      target.outline.style.display = "none";
      target.label.style.display = "none";
      return;
    }
    target.rect = rectOf(target.element);
    const rect = visibleRect(target.element);
    positionBox(target.outline, rect);
    if (rect.width === 0 || rect.height === 0) {
      target.label.style.display = "none";
      return;
    }
    target.label.textContent = raw(target.element);
    target.label.style.display = "block";
    target.label.style.transform = `translate(${Math.max(4, rect.x)}px, ${Math.max(4, rect.y - 22)}px)`;
  };
  const remove = (target) => {
    restoreBaseline(target);
    selected.delete(target.element);
    target.outline.remove();
    target.label.remove();
    for (const [key, change] of changes) {
      if (change.targetId === target.id) changes.delete(key);
    }
    dirty = true;
  };
  const add = (element) => {
    if (selected.has(element) || selected.size >= MAX_SELECTED) return;
    const target = {
      id: `element_${nonce}_${(++sequence).toString(36)}`,
      element,
      outline: createBox(),
      label: createLabel(),
      baselineCssText: null,
      attribute: null,
      editedProperties: new Set(),
      rect: rectOf(element),
    };
    selected.set(element, target);
    root.append(target.outline, target.label);
    update(target);
    dirty = true;
  };
  // What is under a point, through open shadow roots, but never what is ours.
  const pickIn = (scope, x, y) => {
    for (const candidate of scope.elementsFromPoint(x, y)) {
      if (!scope.contains(candidate)) continue;
      if (candidate === host || candidate === document.documentElement || candidate === document.body) {
        continue;
      }
      return (candidate.shadowRoot && pickIn(candidate.shadowRoot, x, y)) ?? candidate;
    }
    return null;
  };
  const paintHover = () => {
    const element = hoverPoint && pickIn(document, hoverPoint.x, hoverPoint.y);
    if (element) positionBox(hover, visibleRect(element));
    else hover.style.display = "none";
  };
  const repaint = () => {
    for (const target of selected.values()) update(target);
    paintHover();
  };

  // The shortest path of tags from an element with an id of its own, or from the body.
  const selector = (element) => {
    const parts = [];
    for (let one = element; one && one !== document.documentElement; one = one.parentElement) {
      if (one.id && document.querySelectorAll(`#${CSS.escape(one.id)}`).length === 1) {
        parts.unshift(`#${CSS.escape(one.id)}`);
        break;
      }
      let part = one.localName;
      const same = [...(one.parentElement?.children ?? [])].filter((x) => x.localName === part);
      if (same.length > 1) part += `:nth-of-type(${same.indexOf(one) + 1})`;
      parts.unshift(part);
      if (parts.length >= 8) break;
    }
    return parts.join(" > ");
  };
  const describe = (element) => {
    const computed = getComputedStyle(element);
    return {
      pageUrl: cut(location.href, 16384),
      pageTitle: cut(document.title.trim(), 4096) || null,
      tagName: cut(element.localName, 64),
      selector: cut(selector(element), 8192),
      htmlPreview: cut(element.outerHTML, 16000),
      styles: cut(STYLES.map((name) => `${name}: ${computed.getPropertyValue(name)};`).join("\n"), 8000),
    };
  };
  // What the style panel shows: the looks of the first selected element.
  const looks = () => {
    const first = selected.values().next().value;
    if (!first) return null;
    const computed = getComputedStyle(first.element);
    const rect = first.element.getBoundingClientRect();
    const out = { rectWidth: rect.width, rectHeight: rect.height };
    for (const name of EDITABLE) out[name] = cut(computed.getPropertyValue(name), 200);
    return out;
  };
  const view = () => [window.innerWidth, window.innerHeight];
  const summary = () => ({
    view: view(),
    elements: Array.from(selected.values(), (target) => ({ id: target.id, rect: rectOf(target.element) })),
    styles: looks(),
    changes: changes.size,
  });

  const run = (op, arg) => {
    if (op === "move") {
      hoverPoint = { x: arg.x, y: arg.y };
      paintHover();
      return true;
    }
    // A press of the main button: it selects what is there, or takes it out again.
    if (op === "press") {
      const element = pickIn(document, arg.x, arg.y);
      if (!element) return false;
      const existing = selected.get(element);
      if (existing) {
        remove(existing);
        return true;
      }
      if (!arg.shift) for (const target of Array.from(selected.values())) remove(target);
      add(element);
      return true;
    }
    // What was selected since it was last told, or nothing.
    if (op === "state") {
      if (!dirty) return null;
      dirty = false;
      return summary();
    }
    // Removes the topmost selected element whose box holds a point.
    if (op === "erase") {
      for (const target of Array.from(selected.values()).reverse()) {
        const rect = target.element.getBoundingClientRect();
        if (arg.x >= rect.left && arg.x <= rect.right && arg.y >= rect.top && arg.y <= rect.bottom) {
          remove(target);
          return true;
        }
      }
      return false;
    }
    // Selects what is inside a dragged box, as upstream's region tool does; says how many.
    if (op === "rect") {
      const found = Array.from(document.querySelectorAll("body *"))
        .filter((element) => element !== host)
        .map((element) => ({ element, rect: element.getBoundingClientRect() }))
        .filter(({ element, rect }) => {
          if (rect.width < 2 || rect.height < 2) return false;
          const x = rect.left + rect.width / 2;
          const y = rect.top + rect.height / 2;
          return (
            x >= arg.x && x <= arg.x + arg.width && y >= arg.y && y <= arg.y + arg.height &&
            (element.children.length === 0 || element.localName === "button" ||
              element.localName === "a" || element.getAttribute("role") === "button")
          );
        })
        .sort((a, b) => a.rect.width * a.rect.height - b.rect.width * b.rect.height)
        .slice(0, MAX_IN_RECT);
      for (const one of found) add(one.element);
      return found.length;
    }
    // One property of every selected element, as upstream's panel sets it.
    if (op === "style") {
      const property = String(arg.property);
      const value = cut(arg.value, 200);
      if (!EDITABLE.includes(property)) return false;
      for (const target of selected.values()) {
        const style = styleOf(target.element);
        if (!style) continue;
        if (target.baselineCssText === null) {
          target.baselineCssText = style.cssText;
          target.attribute = attribute(target.element, "getAttribute", "style");
        }
        target.editedProperties.add(property);
        const key = `${target.id}:${property}`;
        const previousValue =
          changes.get(key)?.previousValue ??
          getComputedStyle(target.element).getPropertyValue(property).trim();
        style.setProperty(property, value, "important");
        changes.set(key, { targetId: target.id, selector: null, property, previousValue, value });
        update(target);
      }
      dirty = true;
      return true;
    }
    // All that goes with the message. The outlines stay, for the picture; the hover goes.
    if (op === "submit") {
      hoverPoint = null;
      hover.style.display = "none";
      for (const target of selected.values()) update(target);
      const elements = Array.from(selected.values(), (target) => ({
        id: target.id,
        rect: target.element.isConnected ? rectOf(target.element) : target.rect,
        element: describe(target.element),
      }));
      const styleChanges = Array.from(changes.values(), (change) => ({
        ...change,
        previousValue: cut(change.previousValue, 8000),
        selector: elements.find((one) => one.id === change.targetId)?.element.selector ?? null,
      }));
      return { view: view(), elements, styleChanges };
    }
    // The pointer is about something else now: nothing stays outlined under it.
    if (op === "calm") {
      hoverPoint = null;
      hover.style.display = "none";
      return true;
    }
    // The nth selected node itself, for what only the page's own world can tell of it.
    if (op === "node") return Array.from(selected.keys())[arg] ?? null;
    return null;
  };

  const listen = (type, listener) => {
    listeners.push([window, type, listener]);
    window.addEventListener(type, listener, true);
  };
  listen("scroll", repaint);
  listen("resize", repaint);
  const observer = new ResizeObserver(repaint);
  observer.observe(document.documentElement);
  globalThis[KEY] = { run, selected, listeners, observer, host };
  return true;
}
