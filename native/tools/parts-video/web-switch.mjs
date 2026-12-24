// The web side of the switch: the web app's own `components/ui/switch.tsx` and style sheet, read
// from a checkout of it, turned by an answer and by a press of the mouse.
//
//   node web-switch.mjs --repo <checkout> --ref <commit> --out <directory>
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { bundle, sourceAt } from "./bundle.mjs";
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
const scene = JSON.parse(readFileSync(new URL("scenes/switch.json", import.meta.url), "utf8"));

const { script, style } = await sourceAt(values.repo, values.ref, (source) =>
  bundle({
    packages: values.repo,
    source,
    files: ["components/ui/switch.tsx"],
    entry: `import { useState } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { Switch } from ${JSON.stringify(join(source, "components", "ui", "switch.tsx"))};
const names = ${JSON.stringify(scene.switches)};
const titles = ${JSON.stringify(scene.titles)};
let set;
function Page() {
  const [on, setOn] = useState(${JSON.stringify(scene.on)});
  set = setOn;
  return names.map((name, at) => (
    <p key={name}>
      <Switch data-row={name} checked={on[at]} aria-label={name}
        onCheckedChange={(next) => setOn((all) => all.map((one, i) => (i === at ? next : one)))} />
      <span>{titles[name][1]}</span>
    </p>
  ));
}
flushSync(() => createRoot(document.getElementById("root")).render(<Page />));
window.turn = (next) => flushSync(() => set(next));
`,
  }),
);

const page = `<!doctype html><html class="${values.dark ? "dark" : ""}"><meta charset="utf-8"><style>
${style}
${fontFaces()}
/* The size of the root stays the browser's: every length of the component is counted from it. */
html,body{margin:0;background:var(--background);color:var(--foreground)}
body{font:13px Inter,system-ui,sans-serif}
#root{padding:16px}
p{display:flex;gap:12px;align-items:center;margin:0 0 12px}
</style><div id="root"></div><script>
${script}
// Each movement with the moment of the recording at which it began.
let running = new Map();
window.watch = (now) => {
  // A style has to be asked for before its transition exists.
  document.body.getBoundingClientRect();
  for (const animation of document.getAnimations()) {
    if (running.has(animation)) continue;
    animation.pause();
    running.set(animation, now);
  }
};
window.settle = () => {
  window.watch(0);
  for (const animation of running.keys()) if (animation.playState !== "idle") animation.finish();
  running = new Map();
};
window.seek = async (now) => {
  for (const [animation, began] of running) {
    if (animation.playState === "finished" || animation.playState === "idle") continue;
    const at = now - began;
    if (at >= animation.effect.getComputedTiming().endTime) animation.finish();
    else animation.currentTime = at;
  }
  await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
  return [...document.querySelectorAll('[data-slot="switch"]')].map((track) => {
    const knob = track.querySelector('[data-slot="switch-thumb"]');
    const around = track.getBoundingClientRect();
    const box = knob.getBoundingClientRect();
    return { row: track.dataset.row, ghost: false, top: box.left - around.left, height: box.height, opacity: 1, track: [around.width, around.height], knob: [box.width, box.height] };
  });
};
window.loaded = true;
</script>`;

const step = 1000 / 120;
const browser = await openBrowser();
try {
  // As wide as a desktop window, which the component sizes itself by; only the corner is kept.
  const tab = await browser.page(page, 1200, scene.height);
  const mouse = async (type, name) => {
    const [x, y] = await tab.evaluate(`(() => {
      const box = document.querySelector('[data-row="${name}"]').getBoundingClientRect();
      return [box.x + box.width / 2, box.y + box.height / 2];
    })()`);
    const buttons = type === "mousePressed" ? 1 : 0;
    await tab.call("Input.dispatchMouseEvent", { type, x, y, button: "left", buttons, clickCount: 1 });
  };
  const all = [];
  for (const change of scene.steps) {
    const out = join(values.out, change.id);
    mkdirSync(out, { recursive: true });
    const frames = [];
    const take = async (at, shown) => {
      writeFileSync(join(out, `${String(frames.length).padStart(3, "0")}.png`), await tab.picture({ width: scene.width, height: scene.height }));
      frames.push({ at, rows: shown });
    };
    await tab.evaluate("window.settle()");
    await take(-step, await tab.evaluate("window.seek(0)"));
    let down = change.press !== undefined;
    if (down) await mouse("mousePressed", change.press);
    else await tab.evaluate(`window.turn(${JSON.stringify(change.on)})`);
    await tab.evaluate("window.watch(0)");
    for (let count = 0; count * step <= scene.until + 0.01; count++) {
      const at = count * step;
      if (down && at + 0.01 >= (change.held ?? 0)) {
        down = false;
        await tab.evaluate(`window.seek(${at})`);
        await mouse("mouseReleased", change.press);
        await tab.evaluate(`window.watch(${at})`);
      }
      await take(at, await tab.evaluate(`window.seek(${at})`));
    }
    all.push({ id: change.id, what: change.what, frames });
    console.log(`web: ${change.id} ${frames.length} frames, last ${JSON.stringify(frames.at(-1).rows)}`);
  }
  writeFileSync(join(values.out, "measured.json"), JSON.stringify(all));
} finally {
  await browser.close();
}
