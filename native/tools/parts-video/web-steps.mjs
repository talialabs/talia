// Measures the web app's own steps of a wizard (`components/ui/wizard.tsx`, `WizardSteps`) in a
// browser, as `web-badges.mjs` does its badge: the boxes, and the colours in a light and a dark
// window. The answers are what `crates/parts/tests/steps.rs` holds ours against.
//
//   node web-steps.mjs --repo <web app checkout> [--web <commit>]
//
// `--repo` lends its installed packages and is not written to.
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
    web: { type: "string", default: "6deba9acf37ba113e87354f4cf8d6aadf0370c1e" },
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/steps.json", import.meta.url)) },
  },
});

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

const { script, style } = await sourceAt(values.repo, values.web, (source) =>
  bundle({
    packages: values.repo,
    source,
    stubs: {
      "../../lib/utils": joined(source),
      "~/lib/utils": joined(source),
      // What is said, with what stands in the braces.
      "gt-react": `export const useGT = () => (parts, ...inside) =>
  parts.reduce((said, part, at) => said + Object.values(inside[at - 1])[0] + part);\n`,
      // What the steps do not use.
      "../AnimatedHeight": "export const AnimatedHeight = () => null;\n",
      "./dialog": "export const [DialogPopup, DialogHeader, DialogTitle, DialogDescription, DialogFooter] = [];\n",
      "./scroll-area": "export const ScrollArea = () => null;\n",
    },
    files: ["components/ui/wizard.tsx"],
    entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { WizardSteps } from ${JSON.stringify(join(source, "components", "ui", "wizard.tsx"))};
flushSync(() => createRoot(document.getElementById("root")).render(
  <WizardSteps steps={["First", "Second", "Third"]} currentStep={1} summaries={["Chosen", null, null]} onStepChange={() => {}} />,
));
`,
  }),
);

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
const round = (value) => Math.round(value * 100) / 100;
const rect = (part) => part.getBoundingClientRect();
const look = (part) => getComputedStyle(part);
const type = (part) => ({ size: parseFloat(look(part).fontSize), weight: Number(look(part).fontWeight) });
const steps = [...document.querySelectorAll("li > *")].map((whole) => ({ whole, sign: whole.children[0], words: whole.children[1] }));
const named = (name) => { document.body.style.setProperty("outline-color", "var(--" + name + ")"); return drawn(look(document.body).outlineColor); };
`;

const NAMES = ["done", "now", "later"];
const browser = await openBrowser();
try {
  const answer = { web: values.web };
  // As wide as a desktop window, which the components size themselves by.
  const wide = await browser.page(page(false), 1200, 800);
  answer.boxes = await wide.evaluate(`(() => { ${INSIDE}
    const [done, now] = steps;
    const [a, b, sign, words] = [done.whole, now.whole, now.sign, now.words].map(rect);
    return {
      high: round(b.height), between: round(b.left - a.right), left: round(sign.left - b.left), sign: round(sign.width),
      gap: round(words.left - sign.right), right: round(b.right - words.right), tick: round(rect(done.sign.querySelector("svg")).width),
      line: parseFloat(look(now.whole).borderTopWidth), words: type(now.words), number: type(now.sign),
    };
  })()`);
  answer.said = await wide.evaluate(`(() => { ${INSIDE}
    const list = document.querySelector("ol");
    return { list: list.getAttribute("aria-label"), steps: steps.map(({ whole }) => whole.getAttribute("aria-label")), current: steps.map(({ whole }) => whole.getAttribute("aria-current")) };
  })()`);
  const narrow = await browser.page(page(false), 400, 800);
  answer.narrow = await narrow.evaluate(`(() => { ${INSIDE} return { words: steps.map(({ words }) => round(rect(words).width)) }; })()`);
  for (const theme of ["light", "dark"]) {
    const tab = await browser.page(page(theme === "dark"), 1200, 800);
    const shown = `(() => { ${INSIDE}
      return Object.fromEntries(${JSON.stringify(NAMES)}.map((name, at) => {
        const { whole, sign, words } = steps[at];
        return [name, { words: drawn(look(words).color), line: drawn(look(whole).borderTopColor), sign: drawn(look(sign).color), ground: drawn(look(sign).backgroundColor) }];
      }));
    })()`;
    const paint = `(() => { ${INSIDE} return Object.fromEntries(["foreground", "strong-foreground", "border", "info", "success"].map((name) => [name, named(name)])); })()`;
    answer[theme] = { paint: await tab.evaluate(paint), ...(await tab.evaluate(shown)) };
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
