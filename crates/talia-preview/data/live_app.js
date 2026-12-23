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
})();
