// Measures the web app's own toggle group in a browser, as `web-buttons.mjs` does its button, and
// its card that is one choice of a few. The boxes are the web app's; the colours of a segment are
// refurnish's, which are flat, as a button's are. The answers are what
// `crates/parts/tests/choices.rs` holds ours against.
//
//   node web-choices.mjs --repo <web app checkout> --refurnish <checkout> [--web <commit>] [--ref <commit>]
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
    web: { type: "string", default: "6deba9acf37ba113e87354f4cf8d6aadf0370c1e" },
    ref: { type: "string", default: "121103fdb09f1065995f0f7fc9e53e7369c20656" },
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/choices.json", import.meta.url)) },
  },
});

const LOOKS = { rest: [], pointer: ["hover"], chosen: [], "chosen-pointer": ["hover"], disabled: [] };
const CARDS = "components/settings/AddProviderInstanceDialog.tsx";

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

/** `body` is what stands on the page, in TSX. */
const made = (repo, ref, files, body) =>
  sourceAt(repo, ref, (source) =>
    bundle({
      packages: values.repo,
      source,
      stubs: { "~/lib/utils": joined(source) },
      files: ["components/ui/toggle-group.tsx", "components/ui/toggle.tsx", ...files],
      entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { ToggleGroup, Toggle } from ${JSON.stringify(join(source, "components", "ui", "toggle-group.tsx"))};
flushSync(() => createRoot(document.getElementById("root")).render(<>${body(source)}</>));
`,
    }),
  );

const group = (name, props) => `<div><ToggleGroup ${props} data-story="${name}" defaultValue={["a"]}>
  <Toggle data-story="${name}.first" value="a"><span>Tokens</span></Toggle>
  <Toggle data-story="${name}.second" value="b"><span>Tokens</span></Toggle>
</ToggleGroup></div>`;

/** The classes of the card and of its tick, as they are written there. */
function card(source) {
  const file = readFileSync(join(source, CARDS), "utf8");
  const [, one, sign, words, tick] =
    /<RadioPrimitive\.Root\s[^>]*?className="([^"]+)"[^>]*>\s*<span className="([^"]+)">.*?<span className="([^"]+)">\{option\.label\}.*?<CheckIcon className="([^"]+)"/s.exec(file) ?? [];
  if (!tick) throw new Error(`${CARDS} draws its cards another way`);
  return `<div style={{ width: 240 }}><button data-story="card" data-checked="" className="${one} w-full">
    <span data-story="card.sign" className="${sign}" /><span data-story="card.words" className="${words}">Tokens</span>
    <span className="flex size-4 shrink-0 items-center justify-center"><svg data-story="card.tick" viewBox="0 0 24 24" className="${tick}" /></span>
  </button></div>`;
}

const page = ({ script, style }, dark) => `<!doctype html><html class="${dark ? "dark" : ""}"><meta charset="utf-8"><style>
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
const rect = (part) => part.getBoundingClientRect();
const corner = (part) => parseFloat(getComputedStyle(part).borderTopLeftRadius);
const type = (part) => ({ words: parseFloat(getComputedStyle(part).fontSize), weight: Number(getComputedStyle(part).fontWeight) });
`;

const browser = await openBrowser();
try {
  const answer = { refurnish: values.ref, web: values.web };
  const web = await made(values.repo, values.web, [CARDS], (source) =>
    [
      group("segmented", 'variant="segmented"'),
      group("wide", 'variant="segmented" size="segmented-wide"'),
      group("chips", 'multiple detached variant="outline" size="sm"'),
      card(source),
    ].join("\n"),
  );
  // As wide as a desktop window, which the components size themselves by.
  const boxes = await browser.page(page(web, false), 1200, 800);
  answer.boxes = await boxes.evaluate(`(() => { ${INSIDE}
    const box = (name) => {
      const [track, first, second] = [one(name), one(name + ".first"), one(name + ".second")];
      const [t, a, b, words] = [track, first, second, first.querySelector("span")].map(rect);
      return {
        high: round(t.height), track: corner(track), edge: round(a.left - t.left), between: round(b.left - a.right),
        one: round(a.height), corner: corner(first), left: round(words.left - a.left), ...type(first),
      };
    };
    const [whole, sign, words, tick] = ["card", "card.sign", "card.words", "card.tick"].map(one);
    const [c, s, w, t] = [whole, sign, words, tick].map(rect);
    return {
      segmented: box("segmented"), wide: box("wide"), chips: box("chips"),
      card: {
        high: round(c.height), corner: corner(whole), left: round(s.left - c.left), between: round(w.left - s.right),
        tick: round(t.width), right: round(c.right - t.right), ...type(words),
      },
    };
  })()`);
  const calm = await made(values.refurnish, values.ref, [], () =>
    Object.keys(LOOKS)
      .map((look) => `<div><ToggleGroup data-story="track" defaultValue={[${look.startsWith("chosen") ? '"a"' : ""}]}>
        <Toggle data-story="${look}" value="a" disabled={${look === "disabled"}}><span>Tokens</span></Toggle>
      </ToggleGroup></div>`)
      .join("\n"),
  );
  for (const theme of ["light", "dark"]) {
    const tab = await browser.page(page(calm, theme === "dark"), 1200, 800);
    await tab.call("DOM.enable");
    await tab.call("CSS.enable");
    const { root } = await tab.call("DOM.getDocument", { depth: -1 });
    for (const [look, forcedPseudoClasses] of Object.entries(LOOKS)) {
      const { nodeId } = await tab.call("DOM.querySelector", { nodeId: root.nodeId, selector: `[data-story="${look}"]` });
      await tab.call("CSS.forcePseudoState", { nodeId, forcedPseudoClasses });
    }
    // Longer than any of their transitions.
    await new Promise((done) => setTimeout(done, 800));
    answer[theme] = await tab.evaluate(`(() => { ${INSIDE}
      const shown = (name) => {
        const look = getComputedStyle(one(name));
        return { fill: drawn(look.backgroundColor), words: drawn(look.color), seen: Number(look.opacity) };
      };
      const named = (name) => { document.body.style.setProperty("outline-color", "var(--" + name + ")"); return drawn(getComputedStyle(document.body).outlineColor); };
      return {
        paint: Object.fromEntries(["background", "foreground", "muted-foreground", "input"].map((name) => [name, named(name)])),
        track: { fill: drawn(getComputedStyle(one("track")).backgroundColor) },
        ...Object.fromEntries(${JSON.stringify(Object.keys(LOOKS))}.map((look) => [look, shown(look)])),
      };
    })()`);
  }
  // A line for each, so that a change is seen.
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
