// The web side of the switch: refurnish's `components/ui/switch.tsx` itself, with its own style
// sheet, bundled with the packages a checkout of the web app already has. Nothing is installed.
//
//   node web-switch.mjs --component <refurnish checkout> --packages <web app checkout> --out <directory>
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { bundle } from "./bundle.mjs";
import { openBrowser } from "./cdp.mjs";
import { fontFaces } from "./fonts.mjs";

const { values } = parseArgs({
  options: {
    component: { type: "string" },
    packages: { type: "string" },
    out: { type: "string" },
    dark: { type: "boolean", default: false },
  },
});
const scene = JSON.parse(readFileSync(new URL("scenes/switch.json", import.meta.url), "utf8"));
const source = join(values.component, "apps", "web", "src");

const { script, style } = await bundle({
  packages: values.packages,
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
    <p key={name}><Switch data-row={name} checked={on[at]} aria-label={name} /><span>{titles[name][1]}</span></p>
  ));
}
flushSync(() => createRoot(document.getElementById("root")).render(<Page />));
window.turn = (next) => flushSync(() => set(next));
`,
});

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
let running = [];
window.change = (next) => {
  window.turn(next);
  // A style has to be asked for before its transition exists.
  document.body.getBoundingClientRect();
  running = document.getAnimations();
  for (const animation of running) animation.pause();
};
window.seek = async (at) => {
  for (const animation of running) {
    if (animation.playState === "finished") continue;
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
  const all = [];
  for (const change of scene.steps) {
    const out = join(values.out, change.id);
    mkdirSync(out, { recursive: true });
    const frames = [];
    const take = async (at, shown) => {
      writeFileSync(join(out, `${String(frames.length).padStart(3, "0")}.png`), await tab.picture({ width: scene.width, height: scene.height }));
      frames.push({ at, rows: shown });
    };
    await take(-step, await tab.evaluate("window.seek(0)"));
    await tab.evaluate(`window.change(${JSON.stringify(change.on)})`);
    for (let count = 0; count * step <= scene.until + 0.01; count++) {
      const at = count * step;
      await take(at, await tab.evaluate(`window.seek(${at})`));
    }
    all.push({ id: change.id, what: change.what, frames });
    console.log(`web: ${change.id} ${frames.length} frames, knob ${JSON.stringify(frames[0].rows)}`);
  }
  writeFileSync(join(values.out, "measured.json"), JSON.stringify(all));
} finally {
  await browser.close();
}
