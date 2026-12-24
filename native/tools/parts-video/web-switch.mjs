// The web side of the switch: refurnish's `components/ui/switch.tsx` itself, with its own style
// sheet, bundled with the packages a checkout of the web app already has. Nothing is installed.
//
//   node web-switch.mjs --component <refurnish checkout> --packages <web app checkout> --out <directory>
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";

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
const modules = join(values.packages, "apps", "web", "node_modules");

/** A package from the store of the web app's checkout, whoever there depends on it. */
function load(name) {
  const store = join(values.packages, "node_modules", ".pnpm");
  const prefix = `${name.replace("/", "+")}@`;
  const found = readdirSync(store).filter((one) => one.startsWith(prefix)).sort().at(-1);
  if (!found) throw new Error(`${name} is not in ${store}`);
  return createRequire(join(store, found, "node_modules", name, "package.json"))(name);
}

const work = mkdtempSync(join(tmpdir(), "parts-video-switch-"));
let script, style;
try {
  symlinkSync(modules, join(work, "node_modules"));
  // The component imports one helper of the app's, which brings half the app with it.
  writeFileSync(
    join(work, "utils.ts"),
    'import { cx } from "class-variance-authority";\nimport { twMerge } from "tailwind-merge";\nexport const cn = (...inputs) => twMerge(cx(inputs));\n',
  );
  writeFileSync(
    join(work, "entry.tsx"),
    `import { useState } from "react";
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
  );
  const built = await load("esbuild").build({
    entryPoints: [join(work, "entry.tsx")],
    bundle: true,
    write: false,
    format: "iife",
    jsx: "automatic",
    alias: { "~/lib/utils": join(work, "utils.ts") },
    nodePaths: [modules],
    define: { "process.env.NODE_ENV": '"production"' },
  });
  script = built.outputFiles[0].text;
  const { compile } = load("@tailwindcss/node");
  const sheet = readFileSync(join(source, "index.css"), "utf8");
  for (const name of ["classicLayout.css"]) {
    writeFileSync(join(work, name), readFileSync(join(source, name)));
  }
  const compiler = await compile(sheet, { base: work, onDependency() {} });
  const words = readFileSync(join(source, "components", "ui", "switch.tsx"), "utf8");
  style = compiler.build(words.split(/[\s"'`]+/));
} finally {
  rmSync(work, { recursive: true, force: true });
}

const page = `<!doctype html><html class="${values.dark ? "dark" : ""}"><meta charset="utf-8"><style>
${style}
${fontFaces()}
/* The size of the root stays the browser's: every length of the component is counted from it. */
html,body{margin:0;background:var(--background);color:var(--foreground)}
body{font:13px Inter,system-ui,sans-serif}
#root{padding:16px}
p{display:flex;gap:12px;align-items:center;margin:0 0 12px}
</style><div id="root"></div><script>
${script.replaceAll("</script", "<\\/script")}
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
