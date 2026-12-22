// The web app's side: the redesigned app on the same server in headless Chromium. It gives the
// picture, and from the page every line of text with its place and type, and every box.
import { existsSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { join } from "node:path";

import { NOW } from "./turns.mjs";

/** Playwright is a dependency of upstream's web app; its browsers are in its cache. */
export async function launch() {
  const upstream = process.env.TALIA_UPSTREAM;
  if (!upstream) throw new Error("TALIA_UPSTREAM is not set: . scripts/upstream-env.sh");
  const { chromium } = createRequire(join(upstream, "apps/web/package.json"))("playwright");
  const cache = process.env.PLAYWRIGHT_BROWSERS_PATH ?? join(homedir(), ".cache/ms-playwright");
  const newest = readdirSync(cache)
    .filter((name) => /^chromium_headless_shell-\d+$/.test(name))
    .sort((a, b) => Number(b.split("-").at(-1)) - Number(a.split("-").at(-1)))
    .flatMap((name) => ["linux64", "linux"].map((system) => join(cache, name, `chrome-headless-shell-${system}`, "chrome-headless-shell")))
    .find(existsSync);
  return chromium.launch(newest ? { executablePath: newest } : {});
}

/** A browser signed in to the server, with its clock at the moment of the pictures. */
export async function openWeb({ browser, world, dark, size }) {
  const context = await browser.newContext({
    viewport: size,
    deviceScaleFactor: 2,
    colorScheme: dark ? "dark" : "light",
    reducedMotion: "reduce",
    locale: "en-US",
    timezoneId: "UTC",
  });
  const page = await context.newPage();
  await page.clock.setFixedTime(NOW);
  await page.goto(`${world.origin}/pair#token=${await world.pairingToken()}`);
  await page.locator('[data-workspace-area="sidebar"]').first().waitFor({ timeout: 30_000 });
  return { context, page };
}

/** Opens a thread, does `prepare`, and says what the page shows. */
export async function drawWeb({ page, world, thread, expect, prepare, out, name }) {
  await page.goto(`${world.origin}/${world.environment.environmentId}/${thread}`);
  await page.getByText(expect).first().waitFor({ timeout: 30_000 });
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(1_500);
  await prepare?.(page);
  await page.mouse.move(0, 0);
  await page.waitForTimeout(800);
  const picture = join(out, `${name}-web.png`);
  await page.screenshot({ path: picture, animations: "disabled", caret: "hide" });
  return { picture, seen: await page.evaluate(collect) };
}

/** Runs in the page. */
function collect() {
  const width = innerWidth;
  const height = innerHeight;
  const paint = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  paint.canvas.width = paint.canvas.height = 1;
  /** Any CSS colour as [r, g, b, a], a from 0 to 1. */
  const rgba = (color) => {
    paint.clearRect(0, 0, 1, 1);
    paint.fillStyle = "rgba(0,0,0,0)";
    paint.fillStyle = color;
    paint.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = paint.getImageData(0, 0, 1, 1).data;
    return [r, g, b, Math.round((a / 255) * 1000) / 1000];
  };
  const opacity = (element) => {
    let value = 1;
    for (let e = element; e; e = e.parentElement) value *= Number(getComputedStyle(e).opacity);
    return value;
  };
  /** What an element's ancestors leave of a box. */
  const clipped = (element, box) => {
    let [x1, y1, x2, y2] = [Math.max(0, box.left), Math.max(0, box.top), Math.min(width, box.right), Math.min(height, box.bottom)];
    for (let e = element; e && e !== document.body; e = e.parentElement) {
      const style = getComputedStyle(e);
      if (style.overflowX === "visible" && style.overflowY === "visible") continue;
      const own = e.getBoundingClientRect();
      [x1, y1, x2, y2] = [Math.max(x1, own.left), Math.max(y1, own.top), Math.min(x2, own.right), Math.min(y2, own.bottom)];
      if (style.position === "fixed") break;
    }
    return x2 - x1 > 1 && y2 - y1 > 1 ? [x1, y1, x2 - x1, y2 - y1] : null;
  };
  const union = (a, b) => {
    if (!a) return b;
    const x = Math.min(a[0], b[0]);
    const y = Math.min(a[1], b[1]);
    return [x, y, Math.max(a[0] + a[2], b[0] + b[2]) - x, Math.max(a[1] + a[3], b[1] + b[3]) - y];
  };
  const seen = (element) => element.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  const nameOf = (element) => {
    const role = element.getAttribute("role") ?? element.tagName.toLowerCase();
    const label = element.getAttribute("aria-label") ?? element.getAttribute("data-workspace-area") ?? element.getAttribute("data-testid") ?? element.getAttribute("data-slot") ?? "";
    return label ? `${role} "${label}"` : role;
  };
  const metrics = (style) => {
    paint.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    return paint.measureText("Hxg");
  };

  // Text: every line of every text node, gathered by the block it is in.
  const blocks = new Map();
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const element = node.parentElement;
    // Drawn words are SVG too: a project's monogram.
    if (!node.data || !element || element.closest("script, style, noscript") || (element.closest("svg") && !element.closest("text")) || !seen(element)) continue;
    let block = element;
    while (block.parentElement && /^(inline|contents)$/.test(getComputedStyle(block).display)) block = block.parentElement;
    // White space at the edge of a node still parts its words from the neighbour's.
    if (!node.data.trim()) {
      if (blocks.has(block)) blocks.get(block).space = true;
      continue;
    }
    const range = document.createRange();
    let box = null;
    let text = "";
    let lines = 0;
    let lastTop = null;
    for (const word of node.data.matchAll(/\S+\s*/g)) {
      range.setStart(node, word.index);
      range.setEnd(node, word.index + word[0].trimEnd().length);
      const rect = range.getClientRects()[0];
      const left = rect && clipped(element, rect);
      if (!left) continue;
      if (lastTop === null || Math.abs(rect.top - lastTop) > 3) lines += 1;
      lastTop = rect.top;
      box = union(box, left);
      text += word[0];
    }
    if (!box) continue;
    const style = getComputedStyle(element);
    if (style.textTransform === "uppercase") text = text.toUpperCase();
    // SVG text is painted with `fill`.
    const paints = element instanceof SVGElement ? style.fill : style.color;
    const entry = blocks.get(block) ?? { text: "", box: null, lines: 0, parts: [], space: false };
    if (entry.space || /^\s/.test(node.data)) entry.text = entry.text && `${entry.text.trimEnd()} `;
    entry.space = false;
    const first = range.getClientRects()[0];
    entry.parts.push({ words: text, length: text.length, style, paints, element, top: box[1], ascent: metrics(style).fontBoundingBoxAscent, first });
    entry.text += text;
    entry.lines = Math.max(entry.lines, lines, box && entry.box ? Math.round(union(entry.box, box)[3] / Math.max(1, box[3])) : 1);
    entry.box = union(entry.box, box);
    blocks.set(block, entry);
  }
  const texts = [];
  for (const [block, entry] of blocks) {
    // The colour most of the letters have. Highlighted code has no one colour to compare.
    const letters = new Map();
    for (const part of entry.parts) letters.set(part.paints, (letters.get(part.paints) ?? 0) + part.length);
    const [ink, most] = [...letters].sort((a, b) => b[1] - a[1])[0];
    const main = entry.parts.filter((part) => part.paints === ink).reduce((a, b) => (b.length > a.length ? b : a));
    const mixed = most < 0.7 * entry.parts.reduce((sum, part) => sum + part.length, 0);
    const color = rgba(main.paints);
    color[3] *= opacity(main.element);
    const top = entry.parts.reduce((a, b) => (b.top < a.top ? b : a));
    texts.push({
      text: entry.text.replace(/\s+/g, " ").trim(),
      rect: entry.box,
      baseline: top.top + top.ascent,
      size: parseFloat(main.style.fontSize),
      weight: Number(main.style.fontWeight),
      family: main.style.fontFamily,
      color,
      mixed,
      // The words and colours of highlighted code, for whoever picks the app's.
      tokens: block.closest("pre") ? entry.parts.map((part) => [part.words.trim(), part.paints]) : undefined,
      where: nameOf(block.closest("[data-workspace-area]") ?? block) + " " + nameOf(block),
      order: texts.length,
    });
  }

  // Words that are not text nodes: placeholders, and `::before` of an empty editor.
  for (const element of document.body.querySelectorAll("*")) {
    let words = "";
    let from = null;
    if ((element.tagName === "TEXTAREA" || element.tagName === "INPUT") && element.placeholder && !element.value) {
      words = element.placeholder;
      from = getComputedStyle(element, "::placeholder");
    } else {
      const before = getComputedStyle(element, "::before");
      const content = /^"(.*[\p{L}\p{N}].*)"$/u.exec(before.content)?.[1];
      if (content) [words, from] = [content, before];
    }
    if (!words || !seen(element)) continue;
    const style = getComputedStyle(element);
    const box = element.getBoundingClientRect();
    const x = box.left + parseFloat(style.paddingLeft) + parseFloat(style.borderLeftWidth);
    const lineHeight = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.4;
    const inner = element.tagName === "INPUT" ? (box.height - lineHeight) / 2 : parseFloat(style.paddingTop) + parseFloat(style.borderTopWidth);
    paint.font = `${from.fontStyle} ${from.fontWeight} ${from.fontSize} ${from.fontFamily}`;
    const measured = paint.measureText(words);
    const rect = clipped(element, { left: x, top: box.top + inner, right: x + Math.min(measured.width, box.right - x), bottom: box.top + inner + lineHeight });
    if (!rect) continue;
    const color = rgba(from.color);
    color[3] *= opacity(element) * Number(from.opacity || 1);
    const ascent = measured.fontBoundingBoxAscent;
    const descent = measured.fontBoundingBoxDescent;
    texts.push({
      text: words,
      rect,
      baseline: rect[1] + (lineHeight - ascent - descent) / 2 + ascent,
      size: parseFloat(from.fontSize),
      weight: Number(from.fontWeight),
      family: from.fontFamily,
      color,
      where: nameOf(element.closest("[data-workspace-area]") ?? element) + " placeholder",
      order: texts.length,
    });
  }

  // Boxes: what is painted or has a name.
  const boxes = [];
  for (const element of document.body.querySelectorAll("*")) {
    if (element.closest("svg") && element.tagName !== "svg") continue;
    if (!seen(element)) continue;
    const style = getComputedStyle(element);
    const fill = rgba(style.backgroundColor);
    const border = parseFloat(style.borderTopWidth) > 0 || parseFloat(style.borderBottomWidth) > 0;
    const named = element.hasAttribute("role") || element.hasAttribute("aria-label") || element.hasAttribute("data-slot") || element.hasAttribute("data-testid") || element.hasAttribute("data-workspace-area");
    const shadow = style.boxShadow !== "none";
    if (!(fill[3] > 0 || border || shadow || named || element.tagName === "svg" || element.tagName === "BUTTON")) continue;
    const rect = clipped(element.parentElement ?? element, element.getBoundingClientRect());
    if (!rect) continue;
    boxes.push({
      rect,
      name: element.tagName === "svg" ? `icon ${element.getAttribute("class")?.match(/lucide-[a-z0-9-]+/)?.[0] ?? ""}`.trim() : nameOf(element),
      words: (element.innerText ?? "").replace(/\s+/g, " ").trim().slice(0, 40),
      fill,
      radius: parseFloat(style.borderTopLeftRadius) || 0,
      border: border ? rgba(style.borderBottomWidth !== "0px" ? style.borderBottomColor : style.borderTopColor) : null,
      shadow: shadow ? style.boxShadow : null,
      area: element.getAttribute("data-workspace-area"),
    });
  }
  return { texts, boxes };
}
