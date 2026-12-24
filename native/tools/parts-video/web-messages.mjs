// The web app's side of the messages at the edge: its own `components/ui/toast.tsx` over Base UI,
// read from a checkout of the web app, unchanged, told to add and to close a message.
//
//   node web-messages.mjs --repo <checkout> --ref <commit> --out <directory>
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { bundle } from "./bundle.mjs";
import { openBrowser } from "./cdp.mjs";
import { fontFaces } from "./fonts.mjs";

const { values } = parseArgs({
  options: {
    repo: { type: "string" },
    ref: { type: "string", default: "6deba9acf3" },
    out: { type: "string" },
    dark: { type: "boolean", default: false },
  },
});
const scene = JSON.parse(readFileSync(new URL("scenes/messages.json", import.meta.url), "utf8"));
/** The browser's window: a desktop's, which the component places itself by. Only a corner is kept. */
const WIDE = 1200;
const corner = { x: WIDE - scene.width, width: scene.width, height: scene.height };

const work = mkdtempSync(join(tmpdir(), "parts-video-toast-"));
let built;
try {
  const archive = execFileSync("git", ["-C", values.repo, "archive", values.ref, "apps/web/src"], {
    maxBuffer: 1 << 28,
  });
  execFileSync("tar", ["-x", "-C", work], { input: archive });
  const source = join(work, "apps", "web", "src");
  built = await bundle({
    packages: values.repo,
    source,
    files: ["components/ui/toast.tsx", "components/ui/button.tsx"],
    // What it asks the app: which thread is open, the clipboard, the words in another language.
    stubs: {
      "gt-react":
        "const plain = (words, ...parts) => Array.isArray(words) ? String.raw({ raw: words }, ...parts) : words;\nexport const msg = plain;\nexport const useGT = () => (first) => Array.isArray(first) ? plain(first) : (words, ...parts) => plain(words, ...parts);\n",
      "~/composerDraftStore": "export const useComposerDraftStore = () => null;\n",
      "~/hooks/useCopyToClipboard":
        "export const useCopyToClipboard = () => ({ copyToClipboard() {}, isCopied: false });\n",
      "~/hooks/useThreadRouteTarget": "export const useThreadRouteTarget = () => null;\n",
      "~/threadPopoutStore": "export const useWorkingThreadPopout = () => null;\n",
      "./shared-tooltip": "export const SharedTooltipTrigger = () => null;\n",
    },
    entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { ToastProvider, toastManager } from ${JSON.stringify(join(source, "components", "ui", "toast.tsx"))};
const titles = ${JSON.stringify(scene.titles)};
let shown = [];
window.tell = (next) => flushSync(() => {
  for (const id of shown) if (!next.includes(id)) toastManager.close(id);
  for (const id of next) {
    if (!shown.includes(id)) toastManager.add({ id, title: titles[id][1], description: titles[id][2], timeout: 0 });
  }
  shown = next;
});
flushSync(() => createRoot(document.getElementById("root")).render(<ToastProvider position="top-right" />));
`,
  });
} finally {
  rmSync(work, { recursive: true, force: true });
}

const page = `<!doctype html><html class="${values.dark ? "dark" : ""}"><meta charset="utf-8"><style>
${built.style}
${fontFaces()}
html,body{margin:0;background:var(--background);color:var(--foreground)}
body{font-family:Inter,system-ui,sans-serif}
</style><div id="root"></div><script>
${built.script}
const frames = async (count) => {
  for (let at = 0; at < count; at++) await new Promise((done) => requestAnimationFrame(done));
};
let running = [];
window.change = async (next) => {
  window.tell(next);
  // The component sets a message's first look, and takes it off a frame later: from then on the
  // browser has a transition to stop.
  await frames(3);
  running = document.getAnimations();
  for (const animation of running) animation.pause();
};
window.settle = async (next) => {
  await window.change(next);
  for (const animation of running) animation.finish();
  await frames(3);
  running = [];
};
window.seek = async (at) => {
  for (const animation of running) {
    if (animation.playState === "finished") continue;
    if (at >= animation.effect.getComputedTiming().endTime) animation.finish();
    else animation.currentTime = at;
  }
  await frames(2);
  return [...document.querySelectorAll('[data-slot="toast-viewport"] > *')].map((card) => {
    const box = card.getBoundingClientRect();
    const id = Object.keys(${JSON.stringify(scene.titles)}).find((id) => card.textContent.includes(${JSON.stringify(scene.titles)}[id][1]));
    return { row: id, ghost: card.hasAttribute("data-ending-style"), top: box.left - ${corner.x}, height: box.height, opacity: Number(getComputedStyle(card).opacity) };
  });
};
window.loaded = true;
</script>`;

const step = 1000 / 120;
const browser = await openBrowser();
try {
  const tab = await browser.page(page, WIDE, Math.max(scene.height, 800));
  let shown = scene.shown;
  const all = [];
  for (const change of scene.steps) {
    const out = join(values.out, change.id);
    mkdirSync(out, { recursive: true });
    await tab.evaluate(`window.settle(${JSON.stringify(shown)})`);
    const frames = [];
    const take = async (at, rows) => {
      writeFileSync(join(out, `${String(frames.length).padStart(3, "0")}.png`), await tab.picture(corner));
      frames.push({ at, rows });
    };
    await take(-step, await tab.evaluate("window.seek(0)"));
    await tab.evaluate(`window.change(${JSON.stringify(change.shown)})`);
    for (let count = 0; count * step <= scene.until + 0.01; count++) {
      const at = count * step;
      await take(at, await tab.evaluate(`window.seek(${at})`));
    }
    shown = change.shown;
    all.push({ id: change.id, what: change.what, frames });
    console.log(`web: ${change.id} ${frames.length} frames, last ${JSON.stringify(frames.at(-1).rows)}`);
  }
  writeFileSync(join(values.out, "measured.json"), JSON.stringify(all));
} finally {
  await browser.close();
}
