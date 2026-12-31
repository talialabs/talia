// Measures the web app's own dialog and question, with refurnish on top, in a browser: where the
// card, its heading, its words, its body, its foot, its cross and its buttons are, in a usual window,
// in one 400 wide and in a very low one. The answers are what `crates/parts/tests/dialog.rs` holds
// ours against.
//
//   node web-dialog.mjs --repo <web app checkout> --refurnish <checkout> [--ref <commit>]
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
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/dialog.json", import.meta.url)) },
  },
});

const WINDOWS = { usual: [1200, 800], narrow: [400, 700], low: [1200, 240] };
// Each is the page's own body, so that each has the window for itself.
const STORIES = ["question", "question-long", "dialog", "dialog-long", "dialog-plain"];
const LONG = "Words that go on for longer than the window is high. ".repeat(60);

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
    stubs: {
      "~/lib/utils": joined(source),
      "gt-react": "export const useGT = () => () => (parts) => parts[0];\n",
      "~/classicIcons": 'export const XIcon = () => <svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="4" /></svg>;\n',
      "~/lib/windowControlsOverlay": "export const useNativeTitlebarHeight = () => 0;\n",
    },
    files: ["dialog.tsx", "dialog-styles.ts", "alert-dialog.tsx", "button.tsx", "scroll-area.tsx"].map((name) => `components/ui/${name}`),
    entry: `import { createRoot } from "react-dom/client";
import { Button } from ${JSON.stringify(join(source, "components", "ui", "button.tsx"))};
import * as D from ${JSON.stringify(join(source, "components", "ui", "dialog.tsx"))};
import * as A from ${JSON.stringify(join(source, "components", "ui", "alert-dialog.tsx"))};
const story = document.body.dataset.story;
const long = story.endsWith("-long");
const Question = () => (
  <A.AlertDialog open><A.AlertDialogPopup>
    <A.AlertDialogHeader>
      <A.AlertDialogTitle>Delete it?</A.AlertDialogTitle>
      <A.AlertDialogDescription>{long ? ${JSON.stringify(LONG)} : "It goes for good."}</A.AlertDialogDescription>
    </A.AlertDialogHeader>
    <A.AlertDialogFooter>
      <A.AlertDialogClose render={<Button variant="outline" />}>Cancel</A.AlertDialogClose>
      <Button variant="destructive">Delete</Button>
    </A.AlertDialogFooter>
  </A.AlertDialogPopup></A.AlertDialog>
);
const Usual = () => (
  <D.Dialog open><D.DialogPopup>
    <D.DialogHeader>
      <D.DialogTitle>Rename it</D.DialogTitle>
      <D.DialogDescription>It is called this everywhere.</D.DialogDescription>
    </D.DialogHeader>
    <D.DialogPanel><div data-story="body" style={{ height: long ? 1500 : 60 }} /></D.DialogPanel>
    {story !== "dialog-plain" && <D.DialogFooter>
      <Button variant="outline">Cancel</Button>
      <D.DialogAction>Save</D.DialogAction>
    </D.DialogFooter>}
  </D.DialogPopup></D.Dialog>
);
createRoot(document.getElementById("root")).render(story.startsWith("question") ? <Question /> : <Usual />);
`,
  }),
);

const page = (story) => `<!doctype html><html><meta charset="utf-8"><style>
${fontFaces()}
${style}
</style><body data-story="${story}"><div id="root"></div><script>${script}</script>`;

const browser = await openBrowser();
try {
  const answer = { refurnish: values.ref };
  for (const [name, size] of Object.entries(WINDOWS)) {
    answer[name] = { window: size };
    for (const story of STORIES) {
      const tab = await browser.page(page(story), ...size);
      // Longer than it takes to open.
      await new Promise((done) => setTimeout(done, 600));
      answer[name][story] = await tab.evaluate(`(() => {
        const round = (value) => Math.round(value * 100) / 100;
        const card = document.querySelector('[data-slot$="dialog-popup"]');
        const outer = card.getBoundingClientRect();
        const box = (part) => {
          const { left, top, width, height } = part.getBoundingClientRect();
          return [left - outer.left, top - outer.top, width, height].map(round);
        };
        const slot = (name) => [...card.querySelectorAll('[data-slot$="' + name + '"]')].at(0);
        const look = getComputedStyle(card);
        const words = (part) => { const own = getComputedStyle(part); return { box: box(part), size: parseFloat(own.fontSize), line: parseFloat(own.lineHeight), weight: Number(own.fontWeight) }; };
        const cross = [...card.children].find((one) => one.tagName === "BUTTON");
        const foot = slot("dialog-footer");
        const body = slot("scroll-area-viewport");
        return {
          card: [outer.left, outer.top, outer.width, outer.height].map(round),
          corner: parseFloat(look.borderTopLeftRadius),
          title: words(slot("dialog-title")),
          words: words(slot("dialog-description")),
          ...(body ? { body: box(body), inside: box(card.querySelector('[data-story="body"]')) } : {}),
          ...(foot ? {
            foot: box(foot),
            buttons: Object.fromEntries([...foot.querySelectorAll("button")].map((one) => [one.textContent, box(one)])),
          } : {}),
          ...(cross ? { cross: box(cross) } : {}),
        };
      })()`);
    }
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
