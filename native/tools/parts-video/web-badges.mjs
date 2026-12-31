// Measures the web app's own badge and refurnish's key in a browser, as `web-buttons.mjs` does the
// button: the boxes, and the colours in a light and a dark window. The key's corner where it stands by
// itself is the web app's. The answers are what `crates/parts/tests/badge.rs` holds ours against.
//
//   node web-badges.mjs --repo <web app checkout> --refurnish <checkout> [--web <commit>] [--ref <commit>]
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
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/badges.json", import.meta.url)) },
  },
});

const SIZES = ["sm", "default", "lg"];
/** Colours nobody has: what is asked is how much of them is seen. */
const TONE = "#2060c0";
const LABEL = "#c02060";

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
const made = (repo, ref, body) =>
  sourceAt(repo, ref, (source) =>
    bundle({
      packages: values.repo,
      source,
      stubs: { "~/lib/utils": joined(source) },
      // The popover, for the class that says a key is in what floats.
      files: ["components/ui/badge.tsx", "components/ui/kbd.tsx", "components/ui/popover.tsx"],
      entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { Badge } from ${JSON.stringify(join(source, "components", "ui", "badge.tsx"))};
import { Kbd, KbdGroup } from ${JSON.stringify(join(source, "components", "ui", "kbd.tsx"))};
const Mark = (props) => <svg {...props} viewBox="0 0 16 16"><circle cx="8" cy="8" r="4" /></svg>;
flushSync(() => createRoot(document.getElementById("root")).render(<>${body}</>));
`,
    }),
  );

const page = ({ script, style }, dark) => `<!doctype html><html class="${dark ? "dark" : ""}"><meta charset="utf-8"><style>
${fontFaces()}
${style}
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
const type = (part) => ({
  corner: parseFloat(getComputedStyle(part).borderTopLeftRadius),
  words: parseFloat(getComputedStyle(part).fontSize),
  weight: Number(getComputedStyle(part).fontWeight),
});
const named = (name) => { document.body.style.setProperty("outline-color", "var(--" + name + ")"); return drawn(getComputedStyle(document.body).outlineColor); };
// A ground that is one colour may be written as a picture.
const ground = (look) => drawn(look.backgroundColor);
const inks = (name) => { const look = getComputedStyle(one(name)); return { fill: ground(look), words: drawn(look.color) }; };
`;

/** What the web app writes muted words with; the variable of that name is another colour. */
const MUTED = `<span data-story="muted" className="text-muted-foreground">Draft</span>`;
const badges = [
  ...SIZES.map((size) => `<div><Badge data-story="${size}" size="${size}" variant="secondary"><Mark /><span>Draft</span></Badge>
    <Badge data-story="${size}.count" size="${size}" variant="secondary"><span>1</span></Badge></div>`),
  `<div><Badge data-story="plain" variant="secondary">Draft</Badge>
   <Badge data-story="tone" variant="tone" style={{ "--badge-tone": "${TONE}" }}>Draft</Badge>
   <Badge data-story="label" variant="label" style={{ "--label": "${LABEL}" }}>Draft</Badge>${MUTED}</div>`,
  `<div><Kbd data-story="alone">N</Kbd></div><div className="kbd-in-popover"><Kbd data-story="floats">N</Kbd></div>`,
].join("\n");
const caps = `<div><KbdGroup><Kbd data-story="first">Ctrl</Kbd><Kbd data-story="second"><span>N</span></Kbd></KbdGroup>${MUTED}</div>`;

const browser = await openBrowser();
try {
  const answer = { refurnish: values.ref, web: values.web, tone: TONE, label: LABEL };
  const web = await made(values.repo, values.web, badges);
  const calm = await made(values.refurnish, values.ref, caps);
  // As wide as a desktop window, which the components size themselves by.
  const boxes = await browser.page(page(web, false), 1200, 800);
  answer.badges = await boxes.evaluate(`(() => { ${INSIDE}
    return Object.fromEntries(${JSON.stringify(SIZES)}.map((size) => {
      const [whole, count] = [one(size), one(size + ".count")];
      const [b, i, w] = [whole, whole.querySelector("svg"), whole.querySelector("span")].map(rect);
      return [size, {
        high: round(b.height), left: round(i.left - b.left), icon: round(i.width), between: round(w.left - i.right),
        right: round(b.right - w.right), least: round(rect(count).width),
        seen: Number(getComputedStyle(whole.querySelector("svg")).opacity), ...type(whole),
      }];
    }));
  })()`);
  const corners = await boxes.evaluate(`(() => { ${INSIDE} return { alone: type(one("alone")).corner, floats: type(one("floats")).corner }; })()`);
  const group = await browser.page(page(calm, false), 1200, 800);
  answer.keys = await group.evaluate(`(() => { ${INSIDE}
    const [a, b, words] = [one("first"), one("second"), one("second").querySelector("span")].map(rect);
    const range = document.createRange();
    range.selectNodeContents(one("first"));
    const inside = range.getBoundingClientRect();
    const { corner: _, ...said } = type(one("first"));
    return { high: round(a.height), least: round(b.width), left: round(inside.left - a.left), between: round(b.left - a.right), ...said };
  })()`);
  Object.assign(answer.keys, corners);
  for (const theme of ["light", "dark"]) {
    const [shown, keys] = [
      await browser.page(page(web, theme === "dark"), 1200, 800),
      await browser.page(page(calm, theme === "dark"), 1200, 800),
    ];
    const names = ["background", "foreground"];
    const paint = `(() => { ${INSIDE} return Object.fromEntries(${JSON.stringify(names)}.map((name) => [name, named(name)]).concat([["muted", inks("muted").words]])); })()`;
    answer[theme] = {
      paint: await shown.evaluate(paint),
      ...(await shown.evaluate(`(() => { ${INSIDE} return Object.fromEntries(["plain", "tone", "label"].map((name) => [name, inks(name)])); })()`)),
      "key-paint": await keys.evaluate(paint),
      key: await keys.evaluate(`(() => { ${INSIDE} return inks("first"); })()`),
    };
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
