// Runs before the scripts of an MCP app that somebody looks at as it runs, in the app's own world.
// The app has no frame around it here, so this stands where the web app's host stands: what the app
// posts to its parent goes to the viewer, who decides what it may ask for. What the viewer says
// comes back as a message from that parent.
(() => {
  if (window !== window.top) return;
  const secret = "__SECRET__";
  const host = Object.freeze({
    postMessage(data) {
      try {
        window.taliaApp(secret + JSON.stringify(data));
      } catch {}
    },
  });
  Object.defineProperty(window, "parent", { value: host, configurable: false });
  // The web app lets an app write the clipboard if the server of its tool declared that. Here the
  // clipboard is the viewer's, so what is written goes to them; the browser's own is nobody's.
  if (!window.Clipboard) return;
  const copies = "__COPIES__" === "1";
  const copy = async (text) => {
    if (!copies || !navigator.userActivation?.isActive || text.length > 100000) {
      throw new DOMException("Write permission denied.", "NotAllowedError");
    }
    host.postMessage({ "talia/clipboard": text });
  };
  const fixed = (value) => ({ value, writable: false, configurable: false });
  Object.defineProperties(window.Clipboard.prototype, {
    writeText: fixed((text) => copy(String(text))),
    // Only words reach the viewer.
    write: fixed(async (items) => {
      for (const item of items) {
        if (item.types.includes("text/plain")) {
          return copy(await (await item.getType("text/plain")).text());
        }
      }
      throw new DOMException("Write permission denied.", "NotAllowedError");
    }),
  });
})();
