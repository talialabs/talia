// Runs in the document of an MCP app before anything of it. The document has no frame around it
// here, so this stands where the web app's host stands: what the app posts to its parent goes to
// talia, which decides what it may ask for, and what talia says comes back as from that parent.
//
// `say` and the secret are only here: what comes with the secret is this script's word, that a
// person pressed something above all. A frame inside the app has neither.
(() => {
  if (window !== window.top) return;
  const ipc = window.webkit.messageHandlers.ipc;
  const send = ipc.postMessage.bind(ipc);
  const { stringify, parse } = JSON;
  const say = (message) => send("__SECRET__" + stringify(message));

  // The document is new. A second time means that the app went elsewhere.
  say({ t: "born" });

  // What the server puts into the document speaks first, with the port that it hears its host by
  // (`injectMcpAppDocumentBootstrap`).
  let port;
  const early = [];
  const host = Object.freeze({
    postMessage(data, _origin, transfer) {
      if (!port && data?.t3 === "t3-mcp-app-document") {
        port = (Array.isArray(transfer) ? transfer : transfer?.transfer)?.[0];
        port.onmessage = (event) => {
          if (event.data?.closed) say({ t: "closed" });
        };
        for (const message of early.splice(0)) port.postMessage(message);
        return;
      }
      say({ t: "app", data });
    },
  });
  Object.defineProperty(window, "parent", { value: host, writable: false, configurable: false });

  let asked = 0;
  const waiting = new Map();
  Object.defineProperty(window, "taliaSays", {
    value: (text) => {
      const { data, copied, ok } = parse(text);
      if (copied !== undefined) {
        waiting.get(copied)?.(ok);
        waiting.delete(copied);
        return;
      }
      const message = { message: data, origin: "http://localhost" };
      if (port) port.postMessage(message);
      else early.push(message);
    },
  });

  let pressed = -Infinity;
  const press = (event) => {
    if (!event.isTrusted) return;
    // The way out of a full screen, whatever runs in it.
    if (event.key === "Escape") say({ t: "escape" });
    if (event.type === "keydown" && event.key !== "Enter" && event.key !== " ") return;
    pressed = event.timeStamp;
    say({ t: "pressed" });
  };
  addEventListener("mouseup", press, true);
  addEventListener("keydown", press, true);

  // The document stays where it is: a link is something the app asks its host for.
  addEventListener("click", (event) => {
    const link = event.composedPath().find((node) => node.matches?.("a[href], area[href]"));
    if (link && !link.getAttribute("href").startsWith("#")) event.preventDefault();
  });

  // The app stands at its whole height, so what nothing in it scrolls, the thread does.
  addEventListener(
    "wheel",
    (event) => {
      if (!event.isTrusted || event.ctrlKey) return;
      const { deltaX: dx, deltaY: dy } = event;
      const takes = (node) => {
        if (!(node instanceof Element)) return false;
        const root = node === document.documentElement || node === document.body;
        const style = getComputedStyle(node);
        const scrolls = (value) => (root ? value !== "hidden" : /auto|scroll|overlay/.test(value));
        const along = (by, at, seen, all, overflow) =>
          by !== 0 && scrolls(overflow) && all > seen + 1 && (by < 0 ? at > 0 : at + seen < all - 1);
        return (
          along(dy, node.scrollTop, node.clientHeight, node.scrollHeight, style.overflowY) ||
          along(dx, node.scrollLeft, node.clientWidth, node.scrollWidth, style.overflowX)
        );
      };
      const inside = event.composedPath().some(takes);
      setTimeout(() => {
        if (!inside && !event.defaultPrevented && dy) say({ t: "chain", dy });
      }, 0);
    },
    { capture: true, passive: true },
  );

  // An app writes the clipboard if the server of its tool declared that. The old copy command and
  // the person's own keys are the engine's.
  const denied = () => new DOMException("Write permission denied.", "NotAllowedError");
  const copy = (text) =>
    new Promise((resolve, reject) => {
      if ("__COPIES__" !== "1" || performance.now() - pressed > 5000) return reject(denied());
      asked += 1;
      waiting.set(asked, (ok) => (ok ? resolve() : reject(denied())));
      say({ t: "copy", text, id: asked });
    });
  const clipboard = Object.freeze({
    writeText: (text) => copy(String(text)),
    // Only words are taken.
    async write(items) {
      for (const item of items) {
        if (item.types.includes("text/plain")) {
          return copy(await (await item.getType("text/plain")).text());
        }
      }
      throw denied();
    },
    readText: () => Promise.reject(denied()),
    read: () => Promise.reject(denied()),
  });
  Object.defineProperty(navigator, "clipboard", { value: clipboard });
})();
