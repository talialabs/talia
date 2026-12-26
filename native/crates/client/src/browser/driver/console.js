// Runs in the page's own world, before the page: what it logs is said to `page.js` as well.
(() => {
  const dispatch = window.dispatchEvent.bind(window);
  const [Said, join, map, words, tag] = [
    CustomEvent,
    Function.prototype.call.bind(Array.prototype.join),
    Function.prototype.call.bind(Array.prototype.map),
    String,
    Function.prototype.call.bind(Object.prototype.toString),
  ];
  const shown = (one) => {
    try {
      if (one instanceof Error) return words(one.stack && one.message ? `${one.name}: ${one.message}` : one);
      return one !== null && typeof one === "object" ? tag(one).slice(8, -1) : words(one);
    } catch {
      return "";
    }
  };
  for (const [name, level] of Object.entries({
    log: "log",
    info: "info",
    debug: "debug",
    warn: "warning",
    error: "error",
  })) {
    const own = console[name];
    console[name] = {
      [name](...all) {
        dispatch(new Said("talia-logs", { detail: `${level} ${join(map(all, shown), " ")}` }));
        return own.apply(console, all);
      },
    }[name];
  }
})();
