// The web app's side of the thread list: its own list motion (`Sidebar.motion.ts`, read from a
// checkout of the web app, unchanged) over made-up rows, stepped on the browser's animation clock.
//
//   node web-threads.mjs --repo <checkout> --ref <commit> --out <directory>
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { openBrowser } from "./cdp.mjs";
import { fontFaces } from "./fonts.mjs";

const { values } = parseArgs({
  options: {
    repo: { type: "string" },
    ref: { type: "string", default: "6deba9acf3" },
    out: { type: "string" },
    step: { type: "string", default: String(1000 / 120) },
  },
});
const scene = JSON.parse(readFileSync(new URL("scenes/threads.json", import.meta.url), "utf8"));
const source = execFileSync(
  "git",
  ["-C", values.repo, "show", `${values.ref}:apps/web/src/components/Sidebar.motion.ts`],
  { encoding: "utf8" },
);

const page = `<!doctype html><meta charset="utf-8"><style>
${fontFaces()}
html,body{margin:0;background:#f7f7f7;font:13px Inter,"Inter Variable",system-ui,sans-serif;color:#171717}
ul{position:relative;margin:0;padding:8px;list-style:none;width:${scene.width - 16}px}
li{box-sizing:border-box;height:${scene.pitch}px;padding-top:${scene.cardTop}px}
li div{box-sizing:border-box;height:${scene.rowHeight}px;padding:9px 10px;border-radius:10px;border:1px solid #dcdcdc;background:#fdfdfd;overflow:hidden;white-space:nowrap}
li b{display:block;font-weight:500;font-size:14px;line-height:22px}
li span{display:block;color:#636363;font-size:12px;line-height:18px}
</style><ul></ul><script type="module">
${stripTypeScriptTypes(source)}
const scene = ${JSON.stringify(scene)};
const list = document.querySelector("ul");
const nodes = new Map();
const node = (id) => {
  if (!nodes.has(id)) {
    const li = document.createElement("li");
    li.dataset.row = id;
    const [project, title, machine] = scene.titles[id];
    const card = li.appendChild(document.createElement("div"));
    card.append(Object.assign(document.createElement("span"), { textContent: project }));
    card.append(Object.assign(document.createElement("b"), { textContent: title }));
    card.append(Object.assign(document.createElement("span"), { textContent: machine }));
    nodes.set(id, li);
  }
  return nodes.get(id);
};
const order = (rows) => {
  for (const [id, li] of nodes) if (!rows.includes(id)) { li.remove(); nodes.delete(id); }
  // Only what has to move is moved, as React does it: a node taken out and put back keeps its box.
  rows.forEach((id, at) => {
    const real = [...list.children].filter((one) => one.ariaHidden !== "true");
    if (real[at] !== node(id)) list.insertBefore(node(id), real[at] ?? null);
  });
};
let motion;
let running = [];
window.show = (rows) => {
  motion?.dispose();
  list.replaceChildren();
  nodes.clear();
  order(rows);
  motion = createSidebarListMotion(list);
  motion.update(false);
};
window.change = (rows) => {
  order(rows);
  motion.update(true);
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
  const top = list.getBoundingClientRect().top;
  // The card is what is seen, as on our side.
  return [...list.children].map((li) => {
    const card = li.firstElementChild.getBoundingClientRect();
    return {
      row: li.dataset.row,
      ghost: li.ariaHidden === "true",
      top: card.top - top,
      height: card.height,
      opacity: Number(getComputedStyle(li).opacity),
    };
  });
};
window.ready = document.fonts.ready.then(() => true);
window.loaded = true;
</script>`;

const step = Number(values.step);
const browser = await openBrowser();
try {
  const tab = await browser.page(page, scene.width, scene.height);
  await tab.evaluate(
    "new Promise((done) => { const look = () => window.loaded ? done(true) : setTimeout(look, 10); look(); })",
  );
  let rows = scene.rows;
  const all = [];
  for (const change of scene.steps) {
    const out = join(values.out, change.id);
    mkdirSync(out, { recursive: true });
    await tab.evaluate(`window.show(${JSON.stringify(rows)})`);
    const frames = [];
    const take = async (at, shown) => {
      writeFileSync(join(out, `${String(frames.length).padStart(3, "0")}.png`), await tab.picture());
      frames.push({ at, rows: shown });
    };
    await take(-step, await tab.evaluate("window.seek(0)"));
    await tab.evaluate(`window.change(${JSON.stringify(change.rows)})`);
    for (let count = 0; count * step <= scene.until + 0.01; count++) {
      const at = count * step;
      await take(at, await tab.evaluate(`window.seek(${at})`));
    }
    rows = change.rows;
    all.push({ id: change.id, what: change.what, frames });
  }
  writeFileSync(join(values.out, "measured.json"), JSON.stringify(all));
  console.log(`web: ${all.map((one) => `${one.id} ${one.frames.length}`).join(", ")} frames`);
} finally {
  await browser.close();
}
