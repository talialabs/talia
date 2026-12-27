// Runs in every frame of a tab that an agent may work in, in a world of its own: the page sees
// neither it nor what it holds. It does what the app asks (`driver.rs`) and says when a document
// comes, is ready and goes. The engine only carries the words.
(() => {
  const port = webkit.messageHandlers.taliaDriver;
  const LONGEST = 64_000_000;
  const say = (words) => {
    let text = JSON.stringify({ of: me, ...words });
    if (text.length > LONGEST) text = JSON.stringify({ of: me, id: words.id, lost: "Object is too large" });
    // What a frame says that is going is lost with it.
    port.postMessage(text).catch(() => {});
  };
  const me = Array.from(crypto.getRandomValues(new Uint8Array(12)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");

  // Which frame this is: its place among the frames of each one above it, from the top.
  const indexOf = (child, parent) => {
    for (let at = 0; at < parent.length; at++) if (parent[at] === child) return at;
    return -1;
  };
  const path = () => {
    const way = [];
    for (let one = window; one !== one.parent; one = one.parent)
      way.unshift(indexOf(one, one.parent));
    return way;
  };

  const objects = new Map();
  let counted = 0;
  const hold = (value) => {
    const id = `${me}:${++counted}`;
    objects.set(id, value);
    return id;
  };
  const held = (id) => {
    if (!objects.has(id)) throw new Lost("Could not find object with given id");
    return objects.get(id);
  };
  // The app's own refusals, which are not what a script threw.
  class Lost extends Error {}

  const nodes = [];
  const numbers = new WeakMap();
  const numberOf = (node) => {
    if (!numbers.has(node)) numbers.set(node, nodes.push(new WeakRef(node)));
    return numbers.get(node);
  };
  const nodeOf = (number) => {
    const node = nodes[number - 1]?.deref();
    if (!node) throw new Lost("Could not find node with given id");
    return node;
  };

  const DEEPEST = 300;
  const plain = (value, depth = 0) => {
    if (depth > DEEPEST) throw new Lost("Object reference chain is too long");
    if (value === null || typeof value !== "object")
      return typeof value === "bigint" || typeof value === "symbol" || typeof value === "function"
        ? undefined
        : value;
    if (Array.isArray(value)) return value.map((one) => plain(one, depth + 1) ?? null);
    const copy = {};
    for (const key of Object.keys(value)) copy[key] = plain(value[key], depth + 1);
    return copy;
  };

  const describe = (value) => {
    if (typeof value === "function") return Function.prototype.toString.call(value).slice(0, 1000);
    if (value instanceof Error) return `${value.name}: ${value.message}`;
    return Object.prototype.toString.call(value).slice(8, -1);
  };
  const remote = (value, byValue) => {
    const type = typeof value;
    if (value === undefined) return { type };
    if (value === null) return { type, subtype: "null", value };
    if (type === "bigint") return { type, unserializableValue: `${value}n`, description: `${value}n` };
    if (type === "number" && !(Number.isFinite(value) && !Object.is(value, -0))) {
      const words = Object.is(value, -0) ? "-0" : String(value);
      return { type, unserializableValue: words, description: words };
    }
    if (type === "symbol") return { type, description: String(value) };
    if (type !== "object" && type !== "function") return { type, value };
    if (byValue) return { type, value: plain(value) ?? {} };
    return { type, description: describe(value), objectId: hold(value) };
  };
  const thrown = (error) => {
    const isObject = error !== null && typeof error === "object";
    const description = isObject ? describe(error) : String(error);
    return {
      exceptionDetails: {
        text: "Uncaught",
        exception: { type: typeof error, className: error?.name ?? "", description },
      },
    };
  };

  // What an agent wrote, as the body of a function for the page's own world. That world may forbid
  // code from words, so the engine runs the body, and here it is only looked at.
  const Async = (async () => {}).constructor;
  const parses = (Kind, body) => {
    try {
      new Kind(body);
      return true;
    } catch {
      return false;
    }
  };
  const OWN = /^(?:\s|\/\/[^\n]*\n|\/\*[^]*?\*\/)*(?:\{|(?:async\s+)?function\b|class\b)/;
  const MOST_CUTS = 200;
  // The value of a script is that of its last expression.
  const valued = (Kind, script) => {
    const text = script.replace(/[\s;]+$/, "");
    const asked = (words) => `return [(\n${words}\n)];`;
    if (!OWN.test(text) && parses(Kind, asked(text))) return asked(text);
    let tries = 0;
    for (let at = text.length - 1; at >= 0 && tries < MOST_CUTS; at--) {
      if (text[at] !== ";" && text[at] !== "\n" && text[at] !== "}") continue;
      tries++;
      const [before, last] = [text.slice(0, at + 1), text.slice(at + 1)];
      if (!last.trim() || OWN.test(last)) continue;
      const body = `${before}\n${asked(last)}`;
      if (parses(Kind, asked(last)) && parses(Kind, before) && parses(Kind, body)) return body;
    }
    return `${script}\nreturn [];`;
  };
  const prepare = (script) => {
    if (parses(Function, script)) {
      const words = JSON.stringify(script);
      return `let can = true; try { (0, eval)("0"); } catch { can = false; }
if (can) return [(0, eval)(${words})];
${valued(Function, script)}`;
    }
    if (/\bawait\b/.test(script) && parses(Async, script)) return valued(Async, script);
    // Says what is wrong with it.
    new Function(script);
    throw new SyntaxError("Unexpected token");
  };

  const elements = function* (root) {
    for (const element of root.querySelectorAll("*")) {
      yield element;
      if (element.shadowRoot) yield* elements(element.shadowRoot);
    }
  };
  const boxed = (node) => {
    const rects = node.getClientRects?.() ?? [];
    if (!rects.length) throw new Lost("Could not compute box model.");
    return node.getBoundingClientRect();
  };
  const quad = (left, top, right, bottom) => [left, top, right, top, right, bottom, left, bottom];

  const does = {
    where: () => ({ path: path(), view: [innerWidth, innerHeight] }),
    async evaluate({ expression, byValue, awaits }) {
      const value = (0, eval)(expression);
      return { result: remote(awaits ? await value : value, byValue) };
    },
    async call({ code, object, given, byValue, awaits }) {
      const values = given.map((one) => (one.objectId ? held(one.objectId) : one.value));
      const self = object ? held(object) : globalThis;
      const value = (0, eval)(`(${code}\n)`).apply(self, values);
      return { result: remote(awaits ? await value : value, byValue) };
    },
    release: ({ object }) => void objects.delete(object),
    describe({ object }) {
      const node = held(object);
      const shown = node?.contentWindow;
      return { number: numberOf(node), name: node.nodeName, child: shown ? indexOf(shown, window) : -1 };
    },
    resolve: ({ number }) => remote(nodeOf(number), false),
    // The element that shows the frame at this place.
    owner({ child }) {
      for (const element of elements(document))
        if (element.contentWindow && element.contentWindow === window[child])
          return { number: numberOf(element) };
      throw new Lost("Frame with the given id was not found.");
    },
    // Where what the element has in it stands, in this frame.
    box({ number }) {
      const node = nodeOf(number);
      const { left, top, width, height } = boxed(node);
      const style = getComputedStyle(node);
      const by = (side) => parseFloat(style[`border${side}Width`]) + parseFloat(style[`padding${side}`]);
      const across = node.offsetWidth ? width / node.offsetWidth : 1;
      const down = node.offsetHeight ? height / node.offsetHeight : 1;
      return quad(
        left + by("Left") * across,
        top + by("Top") * down,
        left + width - by("Right") * across,
        top + height - by("Bottom") * down,
      );
    },
    quads({ object }) {
      const node = held(object);
      boxed(node);
      return Array.from(node.getClientRects())
        .filter((one) => one.width > 0 && one.height > 0)
        .map((one) => quad(one.left, one.top, one.right, one.bottom));
    },
    scroll({ object }) {
      const node = held(object);
      if (!node.isConnected) throw new Lost("Node is detached from document");
      boxed(node);
      node.scrollIntoViewIfNeeded(true);
    },
    // The frame in this one that has the focus, or none.
    focused() {
      let at = document.activeElement;
      while (at?.shadowRoot?.activeElement) at = at.shadowRoot.activeElement;
      return at?.contentWindow ? indexOf(at.contentWindow, window) : -1;
    },
    insert: ({ text }) => document.execCommand("insertText", false, text),
    bind({ name }) {
      globalThis[name] = (words) => say({ bound: name, words: String(words) });
    },
    prepare: ({ script }) => prepare(script),
    ping: () => null,
    // Files of this computer's for a field, a part at a time.
    takes({ object, files }) {
      const input = held(object);
      if (!isPicker(input)) throw new Lost("Node is not a file input element");
      return hold({ input, files: files.map((file) => ({ ...file, parts: [] })) });
    },
    part({ upload, file, bytes }) {
      const words = atob(bytes);
      const part = new Uint8Array(words.length);
      for (let at = 0; at < words.length; at++) part[at] = words.charCodeAt(at);
      held(upload).files[file].parts.push(new Blob([part]));
    },
    gives({ upload }) {
      const { input, files } = held(upload);
      objects.delete(upload);
      const all = new DataTransfer();
      for (const { name, type, changed, parts } of files)
        all.items.add(new File(parts, name, { type, lastModified: changed ?? Date.now() }));
      input.files = all.files;
      input.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
    },
    drops: ({ upload }) => void objects.delete(upload),
    // The frame at this place, and where that is in it.
    under({ x, y }) {
      const frame = elementAt(x, y);
      if (!frame?.contentWindow) return { child: -1 };
      const [left, top] = does.box({ number: numberOf(frame) });
      const { width, height } = frame.getBoundingClientRect();
      const [across, down] = [width / (frame.offsetWidth || 1), height / (frame.offsetHeight || 1)];
      return { child: indexOf(frame.contentWindow, window), x: (x - left) / across, y: (y - top) / down };
    },
    catches({ on }) {
      catches = on ? performance.now() + LONGEST_DRAG : 0;
      visited = null;
      if (carried) does.dropped({ effect: "none", x: 0, y: 0 });
    },
    // What is dragged is over this place, or let go there: what becomes of it.
    drags({ type, x, y, items, allowed }) {
      const isNew = visited === null;
      if (isNew) {
        const own = carried;
        // As a real one: until it is let go here a page sees only what kinds there are.
        const kinds = own ? Array.from(own.transfer.types).filter((type) => type !== "Files") : items.map(([type]) => type);
        const transfer = filled(kinds.map((type) => [type, ""]), own?.transfer.files);
        visited = { transfer, allowed: own?.allowed ?? allowed, target: null, effect: "none" };
      }
      const visit = visited;
      const fires = (name, target, relatedTarget = null) => fire(name, target, visit, { x, y, relatedTarget });
      const target = elementAt(x, y) ?? document.documentElement;
      if (carried) fire("drag", carried.source, { ...carried, transfer: visit.transfer }, { x, y });
      if (target !== visit.target) {
        const before = visit.target;
        visit.target = target;
        fires("dragenter", target, before);
        if (before) fires("dragleave", before, target);
      }
      if (type === "dragOver" || isNew) {
        const { is, effect } = fires("dragover", target);
        const takes = is ? effect : writes(target, visit) ? usual(visit.allowed) : "none";
        visit.effect = allows(visit.allowed, takes) ? takes : "none";
      }
      if (type !== "drop") return visit.effect;
      visited = null;
      if (visit.effect === "none") {
        fires("dragleave", target);
        return "none";
      }
      visit.transfer = carried?.transfer ?? filled(items);
      if (!fires("drop", target).is && writes(target, visit)) {
        target.focus();
        document.execCommand("insertText", false, visit.transfer.getData("text/plain"));
      }
      return visit.effect;
    },
    dropped({ effect, x, y }) {
      const own = carried;
      carried = null;
      // It is the word of another frame.
      const is = /^(copy|move|link)$/.test(effect) ? effect : "none";
      if (own) fire("dragend", own.source, own, { x, y, effect: is });
    },
    hides() {
      hides = performance.now() + 2000;
    },
  };

  const act = async (order) => {
    // The program on Linux asks this, and hears of which tab the load is. Nothing is there.
    if (order.do === "name") return void fetch(`talia-driver:${me}`, { mode: "no-cors" }).catch(() => {});
    let answer;
    try {
      answer = { did: (await does[order.do](order)) ?? null };
    } catch (error) {
      answer = error instanceof Lost ? { lost: error.message } : { did: thrown(error) };
    }
    say({ id: order.id, ...answer });
  };

  // One question is always open: the answer to it is the next orders.
  let round = 0;
  const listen = async () => {
    const mine = ++round;
    while (mine === round) {
      let orders;
      try {
        orders = await port.postMessage(JSON.stringify({ of: me, waits: true }));
      } catch {
        return;
      }
      if (mine === round) for (const order of JSON.parse(orders)) void act(order);
    }
  };

  const LONGEST_ADDRESS = 16_384;
  const stage = () => (document.readyState === "complete" ? 2 : document.readyState === "loading" ? 0 : 1);
  const comes = () => {
    say({ comes: { path: path(), url: location.href.slice(0, LONGEST_ADDRESS), stage: stage() } });
    void listen();
  };
  addEventListener("DOMContentLoaded", (event) => event.isTrusted && say({ stage: 1 }), true);
  addEventListener("load", (event) => {
    if (event.isTrusted && event.target === document) say({ stage: 2 });
  }, true);
  addEventListener("pagehide", (event) => {
    if (!event.isTrusted) return;
    round++;
    // It may come back.
    [catches, carried, visited] = [0, null, null];
    say({ goes: true });
  });
  // Back from where the engine keeps pages that were left.
  addEventListener("pageshow", (event) => event.isTrusted && event.persisted && comes());

  // A window of its own is the person's alone, as in upstream's desktop app, and WebKit does not say
  // all that a page asked for. So the engine takes what `window.open` opens for one, unless this says
  // that Chromium would make a tab of it (its `ParseWindowFeatures`; `web-linux/windows.tsv`).
  const isTab = (features) => {
    let [isGiven, menu, status, tool, scroll, resizable, popup] = [false, true, true, true, true, true, null];
    const text = features.replace(/[A-Z]/g, (sign) => sign.toLowerCase());
    for (const [, key, words = ""] of text.matchAll(
      /[ \t\n\r\f=,]*([^ \t\n\r\f=,]+)[ \t\n\r\f]*(?:=[ \t\n\r\f=]*([^ \t\n\r\f=,]*))?/g,
    )) {
      // Chromium leaves out these spaces before a number, and no others.
      const digits = /^[\v\u1680\u2000-\u200a\u2028\u205f\u3000]*([+-]?\d+)/.exec(words)?.[1];
      const number = Number(digits ?? 0);
      const is = /^(yes|true)?$/.test(words) || (number !== 0 && number === (number | 0));
      if (!isGiven && !["noopener", "noreferrer", "attributionsrc"].includes(key))
        [isGiven, menu, status, tool, scroll] = [true, false, false, false, false];
      if (key === "popup") popup = is;
      else if (key === "menubar") menu = is;
      else if (key === "status") status = is;
      else if (key === "toolbar" || key === "location") tool ||= is;
      else if (key === "scrollbars") scroll = is;
      else if (key === "resizable") resizable = is;
    }
    return resizable && (popup === null ? menu && status && tool && scroll : !popup);
  };
  // With Shift a new window is wanted, whatever the page asks. The engine sees the real one as well, in
  // whichever frame it is. Of a click that the page makes itself only this knows, and not when the link
  // opens: so it holds until the next real press begins.
  let [isHeld, isMade] = [false, false];
  const opens = (what) => say({ opens: isMade ? "window" : what });
  for (const kind of ["pointerdown", "mousedown", "pointerup", "mouseup", "click", "keydown", "keyup"])
    addEventListener(
      kind,
      ({ isTrusted, shiftKey }) => {
        const before = isMade;
        if (!isTrusted) isMade ||= kind === "click" && shiftKey;
        else {
          if (kind === "pointerdown" || kind === "keydown") isMade = false;
          isHeld = shiftKey;
          // What runs later is of no press any more.
          if (isHeld) setTimeout(() => (isHeld = false));
        }
        if (before !== isMade) opens("none");
      },
      true,
    );
  // A picker that an agent is to answer ends in the engine with nothing chosen, which the engine tells
  // the field it was for. So it is known which one that is, whatever else the page does meanwhile, and
  // the page is not told.
  let hides = 0;
  // One in no document may be held by nobody else, and would be gone before the agent answers.
  let [watched, picked] = [null, null];
  const isPicker = (one) => one?.localName === "input" && one.type === "file";
  const ends = (event) => {
    // That of a dialog in the field passes here too, and a page can have one end when it likes.
    if (!event.isTrusted || event.target !== event.currentTarget || performance.now() > hides) return;
    hides = 0;
    event.stopImmediatePropagation();
    picked = event.currentTarget;
    say({ picks: numberOf(picked) });
  };
  const watches = (one) => {
    if (!isPicker(one)) return;
    watched = one;
    one.addEventListener("cancel", ends, true);
  };
  addEventListener("click", (event) => watches(event.composedPath()[0]), true);

  // `console.js` has the other end of it.
  const MARK = "talia-opens";
  let line = document.lastChild;
  if (line?.nodeType === 8 && line.data === MARK) line.remove();
  else line = document.appendChild(document.createComment(MARK));
  line.addEventListener(MARK, ({ detail }) =>
    opens(detail === null ? "none" : isHeld ? "window" : isTab(detail) ? "tab" : "none"),
  );
  // Of a field in no document, or without a click, nothing else tells.
  line.addEventListener("talia-picks", ({ relatedTarget }) => watches(relatedTarget));

  // Dragging. An agent's moves have the engine begin a drag as a person's do, and the page is asked by the
  // engine itself. But then the system would carry it, to whatever lies at the person's pointer: so that is
  // called off, and the page is told the rest from here. What a page sets on such a drag `console.js` holds,
  // since WebKit lets nobody set it on one that is made.
  const LONGEST_DRAG = 60_000;
  const LARGEST_DRAG = 8_000_000;
  // Until when a drag is an agent's, the one that began in this frame, and what is over it.
  let [catches, carried, visited] = [0, null, null];
  const elementAt = (x, y) => {
    let found = document.elementFromPoint(x, y);
    while (found?.shadowRoot) {
      const inner = found.shadowRoot.elementFromPoint(x, y);
      // It says the host itself where nothing inside is there.
      if (!inner || inner.getRootNode() !== found.shadowRoot) break;
      found = inner;
    }
    return found;
  };
  const filled = (items, files = []) => {
    const transfer = new DataTransfer();
    for (const [type, words] of items) transfer.setData(type, words);
    for (const file of files) transfer.items.add(file);
    return transfer;
  };
  const allows = (allowed, effect) =>
    effect !== "none" && (/^(all|uninitialized)$/.test(allowed) || allowed.toLowerCase().includes(effect));
  // The effect that it has unless the page says another.
  const usual = (allowed) => ["copy", "move", "link"].find((one) => allows(allowed, one)) ?? "none";
  let effectNow = "none";
  line.addEventListener("talia-drag-says", ({ detail }) => (effectNow = String(detail)));
  const fire = (name, target, { transfer, allowed }, { x, y, relatedTarget = null, effect }) => {
    const words = (kind, detail) => line.dispatchEvent(new CustomEvent(kind, { detail }));
    line.dispatchEvent(new DragEvent("talia-drag", { dataTransfer: transfer }));
    words("talia-drag-is", `${allowed} ${effect ?? (/^drag(enter|over)$/.test(name) ? usual(allowed) : "none")}`);
    const event = new DragEvent(name, {
      bubbles: true,
      composed: true,
      cancelable: name !== "dragleave" && name !== "dragend",
      view: window,
      dataTransfer: transfer,
      clientX: x,
      clientY: y,
      relatedTarget,
    });
    target.dispatchEvent(event);
    words("talia-drag-asks");
    return { is: event.defaultPrevented, effect: effectNow };
  };
  // A field takes words without the page doing anything.
  const NO_WORDS = /^(button|checkbox|color|date|datetime-local|file|hidden|image|month|radio|range|reset|submit|time|week)$/;
  const writes = (target, { transfer }) =>
    transfer.types.includes("text/plain") &&
    (target.isContentEditable ||
      (/^(input|textarea)$/.test(target.localName) && !NO_WORDS.test(target.type) && !target.disabled && !target.readOnly));
  // What the engine has a link, a picture and marked words be, unless the page says something else.
  const usually = (path) => {
    const dragged = path.find((one) => one instanceof HTMLElement && one.draggable);
    const own = dragged?.getAttribute("draggable") !== "true";
    if (dragged && own) {
      const address = dragged.href ?? dragged.src ?? "";
      return [["text/uri-list", address], ["text/plain", address], ["text/html", dragged.outerHTML]];
    }
    const marked = getSelection();
    if (dragged || !marked.rangeCount || marked.isCollapsed) return [];
    const html = document.createElement("div");
    html.append(marked.getRangeAt(0).cloneContents());
    return [["text/plain", marked.toString()], ["text/html", html.innerHTML]];
  };
  const carries = (event, path) => {
    const { dataTransfer } = event;
    const items = Array.from(dataTransfer.types)
      .filter((type) => type !== "Files")
      .map((type) => [type, dataTransfer.getData(type)]);
    for (const one of usually(path)) if (!items.some(([type]) => type === one[0])) items.push(one);
    const allowed = dataTransfer.effectAllowed;
    const transfer = filled(items, dataTransfer.files);
    const source = path[0] instanceof Element ? path[0] : path[0].parentElement;
    carried = { source, transfer, allowed, until: performance.now() + LONGEST_DRAG };
    source.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, composed: true, pointerId: 1, pointerType: "mouse", isPrimary: true }));
    const size = items.reduce((sum, [, words]) => sum + words.length, 0);
    // Another frame gets none of one that is too large.
    say({ drags: { items: size > LARGEST_DRAG ? [] : items, allowed } });
  };
  addEventListener("dragstart", (event) => {
    if (!event.isTrusted || performance.now() > catches || carried) return;
    // The page hears it first. These come after its own listeners, and the last of them that is reached
    // sees what it made of it.
    const path = event.composedPath();
    const last = (now) => {
      if (!event.cancelBubble && now.currentTarget !== window) return;
      for (const one of path) one.removeEventListener("dragstart", last);
      if (event.defaultPrevented) return;
      event.preventDefault();
      if (event.dataTransfer.effectAllowed !== "none") carries(event, path);
    };
    for (const one of path) one.addEventListener("dragstart", last);
  }, true);
  // While something is dragged the page hears nothing of the button that is held, nor that it is let go.
  for (const kind of ["pointermove", "mousemove", "pointerup", "mouseup", "click"])
    addEventListener(
      kind,
      (event) => {
        if (!event.isTrusted || !carried || performance.now() > carried.until) return;
        event.stopImmediatePropagation();
        event.preventDefault();
      },
      true,
    );

  if (window === window.parent)
    addEventListener("resize", (event) => event.isTrusted && say({ sized: true }));

  // What the page logs (`console.js`), what goes wrong in it and what it loads: so much in a second,
  // and the rest is left out.
  const MOST_WORDS = 2000;
  const MOST_AT_ONCE = 100;
  const paced = () => {
    let [since, count] = [0, 0];
    return () => {
      const now = performance.now();
      if (now - since > 1000) [since, count] = [now, 0];
      return ++count <= MOST_AT_ONCE;
    };
  };
  const [mayLog, mayTell] = [paced(), paced()];
  const logs = (level, text) => {
    if (mayLog()) say({ logs: { level: String(level), text: String(text).slice(0, MOST_WORDS) } });
  };
  addEventListener("talia-logs", ({ detail }) => {
    const [level, ...text] = String(detail).split(" ");
    logs(level, text.join(" "));
  });
  addEventListener("error", (event) => {
    if (event.message) logs("error", `Uncaught ${event.message}`);
  });
  addEventListener("unhandledrejection", ({ reason }) => {
    logs("error", `Uncaught (in promise) ${reason instanceof Object ? describe(reason) : reason}`);
  });
  new PerformanceObserver((list) => {
    for (const { name, responseStatus } of list.getEntries())
      if (mayTell()) say({ loads: { url: name.slice(0, 2048), status: responseStatus || null } });
  }).observe({ type: "resource", buffered: true });
  comes();
})();
