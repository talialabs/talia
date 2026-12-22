/// <reference lib="dom" />
// Around each picture: what differs between two runs by nature (times, ids, ports, temporary
// folders) is replaced by a fixed word, and moving things are stopped. Everything is put back
// afterwards. Both servers are pictured the same way, so what is replaced cannot hide a
// difference between them in anything else.
import type { Browser } from "@e2e-dev/web";

declare global {
  interface Window {
    taliaFrozen?: Array<() => void>;
  }
}

export async function freeze(browser: Browser) {
  await browser.evaluate(() => {
    const undo: Array<() => void> = (window.taliaFrozen = []);
    const month = "(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]*";
    const rules: ReadonlyArray<readonly [RegExp, string]> = [
      [/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi, "<id>"],
      [/\b(?=[0-9a-f]*[0-9])(?=[0-9a-f]*[a-f])[0-9a-f]{7,40}\b/g, "<hash>"],
      [/\b(127\.0\.0\.1|localhost):\d{2,5}\b/g, "$1:<port>"],
      [/\bw-[A-Za-z0-9_]{6}\b/g, "w-<tmp>"],
      [new RegExp(`\\b${month}\\.? \\d{1,2}(?:, \\d{4})?\\b`, "g"), "<date>"],
      [/\b\d{1,2}\/\d{1,2}(?:\/\d{2,4})?\b/g, "<date>"],
      [/\b\d{1,2}:\d{2}(?::\d{2})?(?:\s?[AP]M)?\b/g, "<time>"],
      [/\bjust now\b|^\s*now\s*$/g, "<ago>"],
      [/\b\d+[smhd] ago\b/g, "<ago>"],
      [/^\s*\d+[smhd]\s*$/g, "<ago>"],
      [/\b(?:\d+h )?(?:\d+m )?\d+(?:\.\d+)?s\b|\b\d+(?:\.\d+)?ms\b/g, "<took>"],
    ];
    const replaced = (text: string) =>
      rules.reduce((current, [pattern, word]) => current.replace(pattern, word), text);

    const roots: Array<Document | ShadowRoot> = [document];
    for (let index = 0; index < roots.length; index += 1) {
      const root = roots[index]!;
      for (const element of root.querySelectorAll("*")) {
        if (element.shadowRoot) roots.push(element.shadowRoot);
        if (element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement) {
          const before = element.value;
          const after = replaced(before);
          if (after === before || element.type === "file") continue;
          // Set on the element only, without events, so the app's state is left alone.
          element.value = after;
          undo.push(() => (element.value = before));
        }
      }
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const text = node as Text;
        if (text.parentElement?.closest("style, script")) continue;
        const before = text.data;
        const after = replaced(before);
        if (after === before) continue;
        text.data = after;
        undo.push(() => {
          if (text.data === after) text.data = before;
        });
      }
      const style = document.createElement("style");
      style.textContent =
        "*, *::before, *::after { animation: none !important; transition: none !important; }";
      (root === document ? document.head : (root as ShadowRoot)).append(style);
      undo.push(() => style.remove());
    }
    return null;
  });
  // Two frames, so that what was replaced is drawn before the picture.
  await browser.evaluate(
    () =>
      new Promise<null>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve(null))),
      ),
  );
}

export async function thaw(browser: Browser) {
  await browser.evaluate(() => {
    for (const restore of window.taliaFrozen?.splice(0).reverse() ?? []) restore();
    return null;
  });
}
