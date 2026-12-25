// Measures the web app's own button, with refurnish on top, in a browser: the box of each size, and
// the colours of each kind at rest, under the pointer and held down. The answers are what
// `crates/parts/tests/button.rs` holds ours against.
//
//   node web-buttons.mjs --repo <web app checkout> --refurnish <checkout> [--ref <commit>]
//
// `--repo` lends its installed packages; neither checkout is written to.
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { bundle, sourceAt } from "./bundle.mjs";
import { openBrowser } from "./cdp.mjs";
import { fontFaces } from "./fonts.mjs";

const { values } = parseArgs({
  options: {
    repo: { type: "string" },
    refurnish: { type: "string" },
    ref: { type: "string", default: "121103fdb09f1065995f0f7fc9e53e7369c20656" },
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/buttons.json", import.meta.url)) },
  },
});

const SIZES = ["micro", "xs", "compact", "sm", "default", "lg", "xl"];
const SQUARES = ["icon-tiny", "icon-micro", "icon-xs", "icon-sm", "icon", "icon-lg"];
const KINDS = ["default", "secondary", "destructive", "destructive-outline", "ghost", "ghost-muted"];
const LOOKS = { rest: [], pointer: ["hover"], held: ["hover", "active"] };

/** The web app's own `cn`: which class wins over which hangs on how it is set up. */
function joined(source) {
  const file = readFileSync(join(source, "lib", "utils.ts"), "utf8");
  const setUp = /const twMerge = extendTailwindMerge\(\{.*?\n\}\);/s.exec(file);
  if (!setUp) throw new Error("lib/utils.ts sets up its classes another way");
  return `import { cx } from "class-variance-authority";
import { extendTailwindMerge } from "tailwind-merge";
${setUp[0]}
export const cn = (...inputs) => twMerge(cx(inputs));
`;
}

const { script, style } = await sourceAt(values.refurnish, values.ref, (source) =>
  bundle({
    packages: values.repo,
    source,
    stubs: { "~/lib/utils": joined(source) },
    files: ["components/ui/button.tsx"],
    entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { Button } from ${JSON.stringify(join(source, "components", "ui", "button.tsx"))};
const Mark = () => <svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="4" /></svg>;
flushSync(() => createRoot(document.getElementById("root")).render(<>
  {${JSON.stringify(SIZES)}.map((size) => ["plain", "before", "after"].map((where) => (
    <div key={size + where}><Button data-story={size + "." + where} size={size}>
      {where === "before" && <Mark />}<span>Send it</span>{where === "after" && <Mark />}
    </Button></div>)))}
  {${JSON.stringify(SQUARES)}.map((size) => <div key={size}><Button data-story={size} size={size}><Mark /></Button></div>)}
  {${JSON.stringify(KINDS)}.map((kind) => ${JSON.stringify(Object.keys(LOOKS))}.map((look) => (
    <div key={kind + look}><Button data-story={kind + "." + look} variant={kind}><Mark /><span>Send it</span></Button></div>)))}
</>));
`,
  }),
);

// A headless browser says that it has no pointer, and then leaves out what is for one.
const page = (dark) => `<!doctype html><html class="${dark ? "dark" : ""}"><meta charset="utf-8"><style>
${fontFaces()}
${style.replaceAll(/@media \(hover:\s*hover\)/g, "@media all")}
#root{padding:20px;display:block}
</style><div id="root"></div><script>${script}</script>`;

// In the page: a colour as the eight bits a browser draws, with how much of it is seen.
const INSIDE = `
const drawn = (color) => {
  const canvas = Object.assign(document.createElement("canvas"), { width: 1, height: 1 });
  const pen = canvas.getContext("2d");
  pen.fillStyle = color;
  pen.fillRect(0, 0, 1, 1);
  const [r, g, b, a] = pen.getImageData(0, 0, 1, 1).data;
  return [r, g, b, Math.round((a / 255) * 100) / 100];
};
const one = (name) => document.querySelector('[data-story="' + name + '"]');
const round = (value) => Math.round(value * 100) / 100;
`;

const browser = await openBrowser();
try {
  const answer = { refurnish: values.ref, sizes: {}, squares: {}, light: {}, dark: {} };
  for (const theme of ["light", "dark"]) {
    // As wide as a desktop window, which the components size themselves by.
    const tab = await browser.page(page(theme === "dark"), 1200, 800);
    await tab.call("DOM.enable");
    await tab.call("CSS.enable");
    const { root } = await tab.call("DOM.getDocument", { depth: -1 });
    if (theme === "light") {
      const [sizes, squares] = await tab.evaluate(`(() => { ${INSIDE}
        const box = (name) => {
          const button = one(name);
          const [outer, words, mark] = [button, button.querySelector("span"), button.querySelector("svg")]
            .map((part) => part?.getBoundingClientRect());
          const look = getComputedStyle(button);
          return {
            high: round(outer.height), corner: parseFloat(look.borderTopLeftRadius),
            ...(words ? {
              words: parseFloat(look.fontSize), weight: Number(look.fontWeight),
              left: round(words.left - outer.left), right: round(outer.right - words.right),
            } : { wide: round(outer.width) }),
            ...(mark ? { icon: round(mark.width), mark: round(mark.left - outer.left) } : {}),
          };
        };
        return [
          ${JSON.stringify(SIZES)}.map((size) => [size, Object.fromEntries(["plain", "before", "after"].map((where) => [where, box(size + "." + where)]))]),
          ${JSON.stringify(SQUARES)}.map((size) => [size, box(size)]),
        ];
      })()`);
      answer.sizes = Object.fromEntries(sizes);
      answer.squares = Object.fromEntries(squares);
    }
    for (const kind of KINDS) {
      for (const [look, forcedPseudoClasses] of Object.entries(LOOKS)) {
        const { nodeId } = await tab.call("DOM.querySelector", { nodeId: root.nodeId, selector: `[data-story="${kind}.${look}"]` });
        await tab.call("CSS.forcePseudoState", { nodeId, forcedPseudoClasses });
      }
    }
    // Longer than any of their transitions.
    await new Promise((done) => setTimeout(done, 800));
    answer[theme] = await tab.evaluate(`(() => { ${INSIDE}
      const shown = (name) => {
        const look = getComputedStyle(one(name));
        return { fill: drawn(look.backgroundColor), words: drawn(look.color), icon: drawn(getComputedStyle(one(name).querySelector("svg")).color) };
      };
      const root = getComputedStyle(document.documentElement);
      const named = (name) => { document.body.style.setProperty("outline-color", "var(--" + name + ")"); return drawn(getComputedStyle(document.body).outlineColor); };
      return {
        paint: Object.fromEntries(["background", "foreground", "muted-foreground", "contrast-muted-foreground", "destructive", "destructive-foreground"].map((name) => [name, named(name)])),
        ...Object.fromEntries(${JSON.stringify(KINDS)}.map((kind) => [kind, Object.fromEntries(${JSON.stringify(Object.keys(LOOKS))}.map((look) => [look, shown(kind + "." + look)]))])),
      };
    })()`);
  }
  // A line for each size and kind, so that a change is seen.
  const lines = Object.entries(answer).map(([name, value]) => {
    if (typeof value === "string") return `"${name}": ${JSON.stringify(value)}`;
    const inside = Object.entries(value).map(([key, one]) => `  "${key}": ${JSON.stringify(one)}`);
    return `"${name}": {\n${inside.join(",\n")}\n}`;
  });
  writeFileSync(values.out, `{\n${lines.join(",\n")}\n}\n`);
  console.log(values.out);
} finally {
  await browser.close();
}
