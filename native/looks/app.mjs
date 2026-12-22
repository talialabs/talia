// The native app's side: the app, connected to the same server, drawn without a window. It gives the
// picture (`--snap`) and the element tree (`--tree`).
import { execFile } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { promisify } from "node:util";

import { NOW } from "./turns.mjs";

const run = promisify(execFile);

/** A home folder that holds only the session. */
async function homeFor(world, dir) {
  const folder = join(dir, ".local/share/talia-desktop");
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, "session.json"), JSON.stringify(await world.session()), { mode: 0o600 });
  return dir;
}

/**
 * One scene. `script` is a list of the input events of Rune's `--script`, which may be empty.
 * Returns the picture's path and the parsed tree.
 */
export async function drawApp({ program, world, thread, dark, size, script = [], out, name }) {
  const home = await homeFor(world, join(world.sandbox.dir, `app-${name}`));
  const picture = join(out, `${name}-app.png`);
  const tree = join(out, `${name}-app.json`);
  const args = ["--scene", "live", "--settle", "--size", `${size.width}x${size.height}`, "--scale", "2"];
  args.push("--theme", dark ? "dark" : "light", "--snap", picture, "--tree", tree);
  if (script.length > 0) {
    const path = join(home, "script.json");
    writeFileSync(path, JSON.stringify(script));
    // Late enough for every event of the script to have run.
    args.push("--script", path, "--at", "3");
  }
  const env = {
    HOME: home,
    PATH: process.env.PATH,
    TZ: "UTC",
    LANG: "C.UTF-8",
    TALIA_LOOKS_NOW: String(NOW),
    TALIA_LOOKS_THREAD: thread,
  };
  const { stderr } = await run(program, args, { env, timeout: 120_000, maxBuffer: 16 * 1024 * 1024 });
  const seen = JSON.parse(readFileSync(tree, "utf8"));
  if (seen.settle && seen.settle.ready === false) throw new Error(`${name}: the app did not get the thread\n${stderr}`);
  return { picture, tree: seen };
}

/** `#rrggbbaa` as [r, g, b, a], a from 0 to 1. */
const rgba = (hex = "#00000000") => {
  const value = (at) => parseInt(hex.slice(at, at + 2), 16);
  return [value(1), value(3), value(5), hex.length > 7 ? Math.round((value(7) / 255) * 1000) / 1000 : 1];
};

/** The tree as web.mjs says a page: every text with its place and type, and every box. */
export function describe(tree) {
  const [width, height] = tree.viewport;
  const elements = tree.elements;
  const clips = elements.filter((e) => e.clips);
  /** What the ancestors that clip leave of an element's box. */
  const clipped = (path, [x, y, w, h]) => {
    let [x1, y1, x2, y2] = [Math.max(0, x), Math.max(0, y), Math.min(width, x + w), Math.min(height, y + h)];
    for (const clip of clips) {
      if (path === clip.path || !path.startsWith(`${clip.path}/`)) continue;
      const [cx, cy, cw, ch] = clip.rect;
      [x1, y1, x2, y2] = [Math.max(x1, cx), Math.max(y1, cy), Math.min(x2, cx + cw), Math.min(y2, cy + ch)];
    }
    return x2 - x1 > 1 && y2 - y1 > 1 ? [x1, y1, x2 - x1, y2 - y1] : null;
  };
  const named = elements.filter((e) => e.key || e.label || (e.role && e.role !== "group"));
  const nameOf = (element) => {
    let best = null;
    for (const other of named) {
      if (element.path !== other.path && !element.path.startsWith(`${other.path}/`)) continue;
      if (!best || other.path.length > best.path.length) best = other;
    }
    if (!best) return "element";
    const word = best.role && best.role !== "group" ? best.role : (best.key ?? "element");
    const label = best.label ?? (best.role && best.role !== "group" ? best.key : "");
    return label ? `${word} "${label}"` : word;
  };
  const region = (path) => /^#0\/sidebar/.test(path) ? "sidebar" : /\/composer/.test(path) ? "composer" : /\/tab\b/.test(path) ? "tabs" : "conversation";

  const texts = [];
  for (const element of elements) {
    // A link is drawn by its paragraph and listed once more for the pointer.
    if (!element.text?.trim() || element.path.includes("#link-") || !element.textStyle) continue;
    const [x, y, w, h] = element.rect;
    const [measured, tall] = element.textSize ?? [w, h];
    const ink = element.inkBounds;
    // A centred or right-aligned text starts where its ink does.
    const left = ink && ink[0] - x > 1.5 ? ink[0] : x;
    const rect = clipped(element.path, [left, y, Math.min(measured, w), tall]);
    if (!rect) continue;
    const color = rgba(element.color);
    color[3] *= element.opacity * (element.layerOpacity ?? 1);
    // What waits for the pointer is not there, as on the page.
    if (color[3] === 0) continue;
    texts.push({
      text: element.text.replace(/[\u200b-\u200f\u2060-\u2069\ufeff]/g, "").replace(/\s+/g, " ").trim(),
      rect,
      baseline: element.baseline,
      size: element.textStyle.size,
      weight: element.textStyle.weight,
      family: element.textStyle.family,
      color,
      where: `${region(element.path)} ${nameOf(element)}`,
      order: texts.length,
    });
  }
  // A placeholder is in no element's text, only in what a screen reader hears.
  const walk = (node) => {
    if (node.placeholder && !node.value) {
      const [x, y, w, h] = node.bounds;
      const style = elements.find((e) => e.textStyle && e.text === "" && e.rect[0] === x && e.rect[1] === y);
      if (style) {
        const color = rgba(style.color);
        texts.push({ text: node.placeholder, rect: [x, y, w, h], baseline: style.baseline, size: style.textStyle.size, weight: style.textStyle.weight, family: style.textStyle.family, color: [color[0], color[1], color[2], color[3] * 0.5], where: `composer textbox "${node.name}" placeholder`, order: texts.length, placeholder: true });
      }
    }
    node.children?.forEach(walk);
  };
  walk(tree.accessibility);

  const boxes = [];
  for (const element of elements) {
    const rect = clipped(element.path, element.rect);
    if (!rect) continue;
    const fill = rgba(element.fill);
    fill[3] *= element.opacity;
    const interesting = fill[3] > 0 || element.radius > 0 || element.key || element.label || element.borderColor || element.shadows || element.role === "icon";
    if (!interesting) continue;
    boxes.push({
      rect,
      path: element.path,
      key: element.key,
      role: element.role,
      label: element.label,
      name: nameOf(element) === "element" ? (element.role || "element") : nameOf(element),
      words: element.text?.slice(0, 40) ?? "",
      fill,
      radius: element.radius,
      border: element.borderColor ? rgba(element.borderColor) : null,
      shadow: element.shadows ? JSON.stringify(element.shadows) : null,
    });
  }
  return { texts, boxes };
}
