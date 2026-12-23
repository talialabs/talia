// Runs in a world of its own beside a shown page that somebody looks at, before the page's
// scripts. The page cannot call `taliaLive`. Only what a person did counts (`isTrusted`).
(() => {
  if (window !== window.top) return;
  const say = (message) => window.taliaLive(JSON.stringify(message));

  // A link to the web opens outside, as `HtmlRenderDocument` does with the page's own request.
  addEventListener(
    "click",
    (event) => {
      if (!event.isTrusted) return;
      const link = event.composedPath().find((node) => node.matches?.("a[href]"));
      if (!link) return;
      let url;
      try {
        url = new URL(link.getAttribute("href"), document.baseURI);
      } catch {
        return;
      }
      if (!/^https?:$/.test(url.protocol)) return;
      if (url.href.split("#")[0] === location.href.split("#")[0]) return;
      event.preventDefault();
      if (url.hostname === "t3-page.localhost" || url.href.length > 4096) return;
      const held = event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
      say({ t: "link", url: url.href, held });
    },
    true,
  );

  // The page stands at its whole height, so what nothing in it scrolls, the thread does.
  addEventListener(
    "wheel",
    (event) => {
      if (!event.isTrusted) return;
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
        if (!inside && !event.defaultPrevented) say({ t: "chain", dy });
      }, 0);
    },
    { capture: true, passive: true },
  );

  let cursor = "default";
  addEventListener(
    "mousemove",
    (event) => {
      const node = event.composedPath()[0];
      if (!(node instanceof Element)) return;
      let next = getComputedStyle(node).cursor;
      if (next === "auto") {
        if (node.closest("a[href]")) next = "pointer";
        else if (node.closest("textarea,[contenteditable],input:not([type=range],[type=checkbox],[type=radio],[type=button],[type=submit])")) next = "text";
        else next = "default";
      }
      if (next === cursor) return;
      cursor = next;
      say({ t: "cursor", cursor: next.slice(0, 32) });
    },
    true,
  );
})();
