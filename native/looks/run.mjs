// Compares the native app with the redesigned web app: see `looks` and README.md.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { describe, drawApp } from "./app.mjs";
import { compareBoxes, comparePixels, compareTexts, nameAreas } from "./compare.mjs";
import { makeWorld } from "./data.mjs";
import { writeIndex, writeScene } from "./page.mjs";
import * as png from "./png.mjs";
import { SCENES, THEMES } from "./scenes.mjs";
import { THREADS } from "./turns.mjs";
import { drawWeb, launch, openWeb } from "./web.mjs";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const SIZE = { width: 1360, height: 860 };
/** Fonts and soft edges move the share by this much between runs without anything changing. */
const NOISE = 0.05;

const good = join(homedir(), "talia-restart/last-good");
const { values } = parseArgs({
  options: {
    app: { type: "string", default: join(HERE, "../target/debug/talia-native") },
    server: { type: "string", default: join(HERE, "../../target/debug/talia") },
    web: { type: "string", default: join(good, "web-redesign") },
    out: { type: "string", default: join(HERE, "../target/looks") },
    only: { type: "string", multiple: true },
    update: { type: "boolean", default: false },
  },
});
const server = existsSync(values.server) ? values.server : join(good, "talia");
for (const [what, path] of [["native app", values.app], ["server", server], ["web app", join(values.web, "index.html")]]) {
  if (!existsSync(path)) throw new Error(`no ${what} at ${path}`);
}
const out = resolve(values.out);
mkdirSync(out, { recursive: true });
const scenes = SCENES.filter((scene) => !values.only || values.only.some((word) => scene.name.includes(word)));
const wanted = scenes.flatMap((scene) => THEMES.map((theme) => ({ ...scene, theme, id: `${scene.name}-${theme}` })));

console.log("making the data");
const world = await makeWorld({ server, web: values.web });
let browser;
const results = [];
try {
  browser = await launch();
  const webs = new Map();
  for (const theme of THEMES) {
    const { context, page } = await openWeb({ browser, world, dark: theme === "dark", size: SIZE });
    for (const scene of wanted.filter((s) => s.theme === theme)) {
      console.log(`web    ${scene.id}`);
      webs.set(scene.id, await drawWeb({ page, world, thread: scene.thread, expect: scene.expect, prepare: scene.web, out, name: scene.id }));
    }
    await context.close();
  }
  for (const scene of wanted) {
    console.log(`native ${scene.id}`);
    const draw = (script) => drawApp({ program: values.app, world, thread: scene.thread, dark: scene.theme === "dark", size: SIZE, script, out, name: scene.id });
    const app = scene.app ? await scene.app(draw) : await draw([]);
    const web = webs.get(scene.id);
    const seen = describe(app.tree);
    const texts = compareTexts(web.seen.texts, seen.texts, scene.theme === "dark");
    const rects = [...web.seen.texts, ...seen.texts].map((t) => t.rect);
    const pixels = comparePixels(png.read(web.picture), png.read(app.picture), rects);
    pixels.areas = nameAreas(pixels.areas, web.seen.boxes, seen.boxes);
    const boxes = compareBoxes(web.seen, seen, THREADS.map((t) => t.title), texts.pairs);
    const pictures = { web: web.picture, app: app.picture, diff: join(out, `${scene.id}-diff.png`), coveredWeb: join(out, `${scene.id}-web-covered.png`), coveredApp: join(out, `${scene.id}-app-covered.png`) };
    png.write(pictures.diff, pixels.diff);
    png.write(pictures.coveredWeb, pixels.coveredWeb);
    png.write(pictures.coveredApp, pixels.coveredApp);
    const numbers = {
      outside: Math.round(pixels.share * 100) / 100,
      off: texts.pairs.filter((p) => p.off).length,
      pairs: texts.pairs.length,
      onlyWeb: texts.only.filter((t) => t.side === "web").length,
      onlyApp: texts.only.filter((t) => t.side === "app").length,
    };
    const result = { name: scene.id, title: `${scene.what} (${scene.theme})`, pictures, numbers, texts, pixels, boxes };
    writeScene(out, result);
    // Everything the pages say, for who wants to ask other questions of it.
    writeFileSync(join(out, `${scene.id}.json`), JSON.stringify({ numbers, texts: texts.pairs, only: texts.only, areas: pixels.areas, boxes, web: web.seen, app: seen }));
    results.push({ name: result.name, title: result.title, numbers });
  }
} finally {
  await browser?.close();
  await world.stop();
}

writeIndex(out, results, `Both drawn at ${SIZE.width}x${SIZE.height}, scale 2, from the same server and the same invented threads.`);

// The committed numbers may only fall.
const path = join(HERE, "numbers.json");
const known = existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : {};
const worse = [];
console.log("\nscene              outside text  texts off  only web  only native");
for (const { name, numbers } of results) {
  const before = known[name];
  const note = before ? ` (was ${before.outside} %, ${before.off})` : "";
  console.log(`${name.padEnd(18)} ${String(numbers.outside).padStart(9)} %  ${String(numbers.off).padStart(9)}  ${String(numbers.onlyWeb).padStart(8)}  ${String(numbers.onlyApp).padStart(11)}${note}`);
  if (before && (numbers.outside > before.outside + NOISE || numbers.off > before.off)) worse.push(name);
  if (values.update || !before) known[name] = { outside: numbers.outside, off: numbers.off };
}
writeFileSync(path, `${JSON.stringify(known, Object.keys(known).sort().concat("outside", "off"), 2)}\n`);
console.log(`\npages: ${join(out, "index.html")}`);
if (worse.length > 0 && !values.update) {
  console.error(`WORSE than numbers.json: ${worse.join(", ")}`);
  process.exit(1);
}
