// The web side of the surface: refurnish's composer pill (`ComposerActivityPill`), in its own
// running app, with its own content hidden and a plain box of the scene's sizes put in its place.
// The frame's size, its way in and out and the fade of what is new are the pill's own.
//
//   node web-surface.mjs --out <directory> [--refurnish <directory>] [--name parts] [--dark]
//
// `--refurnish` (or PARTS_REFURNISH) is the directory of `refurnish-up` and `lib.mjs`. The instance
// of `--name` is started here and ended here.
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { pathToFileURL } from "node:url";

const { values } = parseArgs({
  options: {
    repo: { type: "string" },
    refurnish: { type: "string", default: process.env.PARTS_REFURNISH },
    name: { type: "string", default: "parts" },
    out: { type: "string" },
    dark: { type: "boolean", default: false },
  },
});
if (!values.refurnish) throw new Error("--refurnish or PARTS_REFURNISH is needed");
const scene = JSON.parse(readFileSync(new URL("scenes/surface.json", import.meta.url), "utf8"));
const tool = (name) => join(values.refurnish, name);
const { start } = await import(pathToFileURL(tool("lib.mjs")));

const step = 1000 / 120;
// Where the box's bottom edge and middle are in our picture.
const FOOT = scene.height - 20;
const MIDDLE = scene.width / 2;

/** Put into the page: the box in the pill's place, and the pill's movements held by hand. */
function stage() {
  const style = document.createElement("style");
  style.textContent = `
    [data-activity="inner"] > :not([data-sizer]) { display: none !important }
    body * { visibility: hidden }
    [data-activity="frame"]:not([inert]) { visibility: visible }
    [data-activity="frame"] * { visibility: inherit }`;
  document.head.append(style);
  const frame = document.querySelector('[data-activity="frame"]');
  const inner = frame.querySelector('[data-activity="inner"]');
  const painted = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
  // Each movement with the moment of the recording at which it began.
  let running = new Map();
  const watch = (now) => {
    // A style has to be asked for before its transition exists.
    document.body.getBoundingClientRect();
    for (const animation of document.getAnimations()) {
      if (running.has(animation)) continue;
      animation.pause();
      running.set(animation, now);
    }
  };
  const finish = () => {
    watch(0);
    for (const animation of running.keys()) {
      // One without an end, a spinner that is not shown, is left as it is.
      if (animation.playState !== "idle" && animation.effect.getComputedTiming().endTime !== Infinity) animation.finish();
    }
    running = new Map();
  };
  /** A new node each time, so that the pill's own fade for new content runs. */
  const fill = ([words, width, height]) => {
    const box = document.createElement("div");
    box.dataset.sizer = "";
    box.dataset.activity = "details";
    box.style.cssText = `width:${width}px;height:${height}px;margin:0;padding:0;border:0;max-height:none;display:grid;place-items:center;white-space:nowrap`;
    box.textContent = words;
    inner.querySelector("[data-sizer]")?.remove();
    inner.append(box);
  };
  window.settle = async (content) => {
    if (content) fill(content);
    frame.inert = !content;
    await painted();
    finish();
    await painted();
    finish();
  };
  window.change = async (content, now) => {
    if (content && frame.inert) {
      // What comes has its size before it comes.
      fill(content);
      await painted();
      finish();
    }
    if (content) fill(content);
    frame.inert = !content;
    watch(now);
    await painted();
    watch(now);
  };
  window.seek = async (now) => {
    for (const [animation, began] of running) {
      if (animation.playState === "finished" || animation.playState === "idle") continue;
      const end = animation.effect.getComputedTiming().endTime;
      if (end === Infinity) continue;
      if (now - began >= end) animation.finish();
      else animation.currentTime = now - began;
    }
    await painted();
    const style = getComputedStyle(frame);
    if (frame.inert && style.visibility === "hidden") return [];
    // The box as it is seen, scaled and moved on its way in or out: ours reports it so.
    const box = frame.getBoundingClientRect();
    const opacity = Number(style.opacity);
    const sizes = { width: box.width, height: box.height, foot: box.bottom - window.clip.y };
    return Object.entries(sizes).map(([row, top]) => ({ row, ghost: frame.inert, top, opacity }));
  };
}

execFileSync(tool("refurnish-up"), [values.name], { stdio: ["ignore", "ignore", "inherit"] });
let app;
try {
  app = await start({ name: values.name, scheme: values.dark ? "dark" : "light" });
  const { thread, error } = await app.ctl("new?demo=working");
  if (error) throw new Error(error);
  await app.thread(thread);
  await app.page.locator('[data-activity="frame"]:not([inert])').waitFor({ timeout: 30_000 });
  await app.page.mouse.move(0, 0);
  await app.page.evaluate(stage);
  const clip = await app.page.evaluate(
    ([foot, middle]) => {
      const at = document.querySelector('[data-activity="anchor"]').getBoundingClientRect();
      window.clip = { x: Math.round(at.x + at.width / 2 - middle), y: Math.round(at.bottom - foot) };
      return window.clip;
    },
    [FOOT, MIDDLE],
  );
  Object.assign(clip, { width: scene.width, height: scene.height });

  const all = [];
  let before = scene.content;
  for (const change of scene.steps) {
    const out = join(values.out, change.id);
    mkdirSync(out, { recursive: true });
    const frames = [];
    const take = async (at, seek) => {
      const rows = await app.page.evaluate((now) => window.seek(now), seek);
      await app.page.screenshot({ path: join(out, `${String(frames.length).padStart(3, "0")}.png`), clip });
      frames.push({ at, rows });
    };
    await app.page.evaluate((content) => window.settle(content), before);
    await take(-step, 0);
    await app.page.evaluate((content) => window.change(content, 0), change.content);
    let then = change.then;
    for (let count = 0; count * step <= scene.until + 0.01; count++) {
      const at = count * step;
      if (then && at + 0.01 >= then.at) {
        await app.page.evaluate((now) => window.seek(now), at);
        await app.page.evaluate(([content, now]) => window.change(content, now), [then.content, at]);
        then = undefined;
      }
      await take(at, at);
    }
    before = change.then ? change.then.content : change.content;
    all.push({ id: change.id, what: change.what, frames });
    console.log(`web: ${change.id} ${frames.length} frames, last ${JSON.stringify(frames.at(-1).rows)}`);
  }
  writeFileSync(join(values.out, "measured.json"), JSON.stringify(all));
  if (app.errors.length) console.error(`the page reported:\n${app.errors.join("\n")}`);
} finally {
  await app?.browser.close();
  execFileSync(tool("refurnish-down"), [values.name], { stdio: ["ignore", "ignore", "inherit"] });
}
