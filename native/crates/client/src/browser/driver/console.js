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

  // Both scripts run before the page and either may be first: it leaves this for the other, and from
  // then on it stands in no document, so nothing of the page can speak through it.
  const MARK = "talia-opens";
  let line = document.lastChild;
  if (line?.nodeType === 8 && line.data === MARK) line.remove();
  else line = document.appendChild(document.createComment(MARK));
  const [tells, apply] = [Function.prototype.call.bind(EventTarget.prototype.dispatchEvent), Reflect.apply];
  // Without a prototype: a page could else have its own code run by what is asked for and not there.
  const told = (detail) => tells(line, new Said(MARK, { __proto__: null, detail }));
  const text = (one) => (one === undefined ? one : `${one}`);
  window.open = new Proxy(window.open, {
    apply(own, self, all) {
      // Made words of once and before it is told: that may run the page's code, which may open more.
      const given = [text(all[0]), text(all[1]), all[2] === null ? "" : text(all[2])];
      told(given[2] ?? "");
      try {
        return apply(own, self, given);
      } finally {
        told(null);
      }
    },
  });
  const Picks = FocusEvent;
  for (const [of, name] of [
    [HTMLElement.prototype, "click"],
    [HTMLInputElement.prototype, "showPicker"],
  ])
    of[name] = new Proxy(of[name], {
      apply(own, self, all) {
        try {
          tells(line, new Picks("talia-picks", { __proto__: null, relatedTarget: self }));
        } catch {}
        return apply(own, self, all);
      },
    });
})();
