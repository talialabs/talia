// talia's own, not upstream's: picking an element of a page for a viewer of the preview browser.
// The desktop app of upstream does this in its webview's preload (`PickPreload.ts`); here the page
// is the server's. Runs in a world the page's scripts cannot reach. What it reads is the page's
// text all the same, so every part of it is cut, with room to spare: the app holds it to the
// record's limits (`picked.rs`) after it has taken the tokens of files out.
(op) => {
  const state = globalThis.__taliaPick;
  const stop = () => {
    if (!globalThis.__taliaPick) return;
    for (const [type, listener] of globalThis.__taliaPick.listeners) {
      window.removeEventListener(type, listener, true);
    }
    globalThis.__taliaPick.box.remove();
    delete globalThis.__taliaPick;
  };
  if (op === "stop") return stop();
  // The picked node itself, for what only the page's own world can tell of it.
  if (op === "element") return state?.picked ? state.element : null;
  if (op === "take") {
    const picked = state?.picked ?? null;
    if (picked) stop();
    return picked;
  }
  stop();

  const box = document.createElement("div");
  box.style.cssText =
    "position:fixed;left:0;top:0;margin:0;padding:0;pointer-events:none;display:none;" +
    "box-sizing:border-box;border:2px solid #2563eb;background:rgba(37,99,235,.12);" +
    "border-radius:3px;z-index:2147483647";
  document.documentElement.append(box);
  const next = { box, picked: null, listeners: [] };
  globalThis.__taliaPick = next;

  const cut = (text, most) => {
    const value = String(text ?? "");
    const last = value.charCodeAt(most - 1);
    return value.slice(0, value.length > most && last >= 0xd800 && last <= 0xdbff ? most - 1 : most);
  };
  const under = (event) => {
    const element = document.elementFromPoint(event.clientX, event.clientY);
    return element === document.documentElement || element === document.body ? null : element;
  };
  const outline = (element) => {
    if (!element) {
      box.style.display = "none";
      return;
    }
    const rect = element.getBoundingClientRect();
    box.style.display = "block";
    box.style.transform = `translate(${rect.x}px, ${rect.y}px)`;
    box.style.width = `${rect.width}px`;
    box.style.height = `${rect.height}px`;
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
  const STYLES = [
    "display", "position", "width", "height", "margin", "padding", "color", "background-color",
    "font-family", "font-size", "font-weight", "line-height", "text-align", "border",
    "border-radius", "box-shadow", "gap", "flex-direction", "justify-content", "align-items",
  ];
  const describe = (element) => {
    const rect = element.getBoundingClientRect();
    const computed = getComputedStyle(element);
    return {
      pageUrl: cut(location.href, 16384),
      pageTitle: cut(document.title.trim(), 4096) || null,
      tagName: cut(element.localName, 64),
      selector: cut(selector(element), 8192),
      htmlPreview: cut(element.outerHTML, 16000),
      styles: cut(STYLES.map((name) => `${name}: ${computed.getPropertyValue(name)};`).join("\n"), 8000),
      rect: { x: rect.x, y: rect.y, width: rect.width, height: rect.height },
      view: [window.innerWidth, window.innerHeight],
    };
  };
  const swallow = (event) => {
    event.preventDefault();
    event.stopImmediatePropagation();
  };
  const listen = (type, listener) => {
    next.listeners.push([type, listener]);
    window.addEventListener(type, listener, true);
  };
  listen("mousemove", (event) => {
    if (!next.picked) outline(under(event));
  });
  listen("pointerdown", (event) => {
    swallow(event);
    const element = event.button === 0 && !next.picked ? under(event) : null;
    if (!element) return;
    // The picture is marked by who asked, so the page goes back to how it was.
    box.style.display = "none";
    next.element = element;
    next.picked = describe(element);
  });
  for (const type of ["pointerup", "mousedown", "mouseup", "click", "dblclick", "auxclick", "contextmenu"]) {
    listen(type, swallow);
  }
}
