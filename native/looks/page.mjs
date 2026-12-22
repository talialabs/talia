// The pages for a person: per scene the two pictures and their difference, and every difference in
// one table, the most noticeable first.
import { writeFileSync } from "node:fs";
import { basename, join } from "node:path";

import { hex } from "./compare.mjs";

const escape = (text) => String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const short = (text, most = 64) => (text.length > most ? `${text.slice(0, most - 1)}…` : text);
const signed = (value) => (value > 0 ? `+${value}` : `${value}`);
const swatch = (rgb) => `<span class="swatch" style="background:${hex(rgb)}"></span>${hex(rgb)}`;
const at = (rect) => rect.map((v) => Math.round(v * 10) / 10).join(", ");

// A row's score says how much a person would notice it. It is a rule of thumb that orders the
// table, nothing more: how far, over how many words, how strong a change.

/** What a pair of texts can differ in. `measure` is null where it does not. */
const TRAITS = [
  {
    // Offsets gather when they are within a few points of each other, the others when equal.
    measure: (p) => (Math.abs(p.dx) > 4 ? p.dx : null),
    name: (value) => `x ${signed(Math.round(value))}`,
    together: (n, p) => Math.min(200, Math.min(Math.abs(p.dx), 60) + n * 6),
    alone: (p) => (Math.abs(p.dx) > 1 ? Math.min(Math.abs(p.dx), 60) : 0),
    note: (p) => (Math.abs(p.dx) > 1 ? `x ${signed(p.dx)}` : null),
  },
  {
    measure: (p) => (p.dcolour > 8 ? `colour ${hex(p.colours[0])} → ${hex(p.colours[1])}` : null),
    together: (n, p) => Math.min(120, (n * p.dcolour) / 12),
    alone: (p) => p.dcolour / 6,
    note: (p) => (p.dcolour > 8 ? `colour ${hex(p.colours[0])} → ${hex(p.colours[1])}` : null),
  },
  {
    measure: (p) => (p.dweight !== 0 ? `weight ${p.web.weight} → ${p.app.weight}` : null),
    together: (n, p) => Math.min(80, (n * Math.abs(p.dweight)) / 40),
    alone: (p) => Math.abs(p.dweight) / 25,
    note: (p) => (p.dweight !== 0 ? `weight ${p.web.weight} → ${p.app.weight}` : null),
  },
  {
    measure: (p) => (Math.abs(p.dsize) > 0.2 ? `size ${p.web.size} → ${p.app.size}` : null),
    together: (n, p) => Math.min(120, n * Math.abs(p.dsize) * 6),
    alone: (p) => Math.abs(p.dsize) * 8,
    note: (p) => (Math.abs(p.dsize) > 0.2 ? `size ${p.web.size} → ${p.app.size}` : null),
  },
];

/** From this many texts on, a difference they share is one row and not many. */
const MANY = 4;

const side = (rect) => (rect[0] < 190 ? "sidebar" : "conversation");
const words = (list, most = 6) => `${list.slice(0, most).map((t) => `“${short(t, 28)}”`).join(", ")}${list.length > most ? ` and ${list.length - most} more` : ""}`;

/** The pairs that differ in one trait, on one side of the window, gathered by how they differ. */
function gathered(pairs, trait) {
  const groups = [];
  const found = pairs.flatMap((pair) => {
    const value = trait.measure(pair);
    return value === null ? [] : [{ pair, value, at: side(pair.web.rect) }];
  });
  found.sort((a, b) => a.at.localeCompare(b.at) || (typeof a.value === "number" ? a.value - b.value : a.value.localeCompare(b.value)));
  for (const item of found) {
    const group = groups.at(-1);
    const last = group?.at(-1);
    const same = last && last.at === item.at && (typeof item.value === "number" ? item.value - last.value <= 4 : item.value === last.value);
    if (same) group.push(item);
    else groups.push([item]);
  }
  return groups;
}

/** The rows of what many texts share, and which of each pair's traits they cover. */
function shared(pairs) {
  const rows = [];
  const covered = new Map();
  TRAITS.forEach((trait, at) => {
    for (const group of gathered(pairs, trait)) {
      if (group.length < MANY) continue;
      const list = group.map((item) => item.pair);
      for (const pair of list) covered.set(pair, (covered.get(pair) ?? new Set()).add(at));
      const middle = group[Math.floor(group.length / 2)];
      const name = trait.name ? trait.name(middle.value) : middle.value;
      rows.push({ score: Math.round(trait.together(list.length, middle.pair) * 10) / 10, kind: "many texts", what: `${list.length} texts: ${name}`, where: middle.at, notes: words(list.map((p) => p.web.text)) });
    }
  });
  return { rows, covered };
}

/** Texts only one side has, gathered where they stand together: a missing panel is one row. */
function clusters(only) {
  const gap = ([ax, ay, aw, ah], [bx, by, bw, bh]) => Math.max(bx - ax - aw, ax - bx - bw, by - ay - ah, ay - by - bh);
  const found = [];
  for (const text of only) {
    const near = found.filter((group) => group.side === text.side && group.list.some((other) => side(other.rect) === side(text.rect) && gap(other.rect, text.rect) < 56));
    const group = { side: text.side, list: [...near.flatMap((g) => g.list), text] };
    for (const old of near) found.splice(found.indexOf(old), 1);
    found.push(group);
  }
  return found.map(({ side: one, list }) => {
    const covered = list.reduce((sum, t) => sum + t.rect[2] * t.rect[3], 0);
    const left = Math.min(...list.map((t) => t.rect[0]));
    const top = Math.min(...list.map((t) => t.rect[1]));
    const score = Math.round(Math.min(170, 15 + Math.sqrt(covered) / 3 + list.length * 7) * 10) / 10;
    return { score, kind: `only ${one}`, what: words(list.map((t) => t.text)), where: `${side(list[0].rect)}, from ${Math.round(left)}, ${Math.round(top)}`, notes: list.length === 1 ? `${list[0].size}px/${list[0].weight}; ${list[0].where}` : `${list.length} texts; ${list[0].where}` };
  });
}

/** All differences of a scene as rows with a score, the highest first. */
export function ranking({ texts, pixels, boxes }) {
  const { rows, covered } = shared(texts.pairs);
  for (const pair of texts.pairs) {
    const notes = [];
    const skip = covered.get(pair) ?? new Set();
    let score = 0;
    if (pair.how !== "same") {
      notes.push(`words differ: app says “${short(pair.app.text, 40)}”`);
      score += 12;
    }
    TRAITS.forEach((trait, at) => {
      if (skip.has(at) || !trait.note(pair)) return;
      notes.push(trait.note(pair));
      score += trait.alone(pair);
    });
    if (Math.abs(pair.dstep) > 1) {
      notes.push(`y step ${signed(pair.dstep)}`);
      score += Math.min(Math.abs(pair.dstep), 60);
    }
    if (Math.abs(pair.dw) > 1) {
      notes.push(`width ${signed(pair.dw)}`);
      score += Math.min(Math.abs(pair.dw), 60) * 0.3;
    }
    if (notes.length === 0) continue;
    const letters = Math.min(2, 0.5 + pair.web.text.length / 20);
    rows.push({ score: Math.round(score * letters * 10) / 10, kind: "text", what: `“${short(pair.web.text)}”`, where: pair.web.where, notes: notes.join("; ") });
  }
  rows.push(...clusters(texts.only));
  for (const found of pixels.areas) {
    const contrast = Math.max(...[0, 1, 2].map((c) => Math.abs(found.colours[0][c] - found.colours[1][c])));
    const score = Math.round(Math.min(120, Math.sqrt(found.pixels / 4)) * Math.min(1.5, 0.5 + contrast / 60) * 10) / 10;
    rows.push({ score, kind: "area", what: `web: ${found.web} · app: ${found.app}`, where: `at ${at(found.rect)}`, notes: `${Math.round(found.pixels / 4)} pt² differ; web ${swatch(found.colours[0])} app ${swatch(found.colours[1])}`, html: true });
  }
  for (const box of boxes.filter((b) => b.off)) {
    const moved = box.web && box.app ? box.web.rect.reduce((sum, v, i) => sum + Math.min(40, Math.abs(v - box.app.rect[i])), 0) : 40;
    const describe = (one) => (one ? `${at(one.rect)} r${one.radius} ${hex(one.fill)}` : "—");
    rows.push({ score: Math.round((8 + moved / 2) * 10) / 10, kind: "box", what: box.name, where: `web ${describe(box.web)} · app ${describe(box.app)}`, notes: box.notes.join("; ") });
  }
  return rows.sort((a, b) => b.score - a.score);
}

const STYLE = `
body{font:13px/1.45 system-ui,sans-serif;margin:24px;background:#fff;color:#111}
h1{font-size:19px;margin:0 0 4px} h2{font-size:15px;margin:24px 0 8px}
.row{display:grid;grid-template-columns:repeat(3,1fr);gap:10px}
figure{margin:0} figcaption{font-weight:600;margin-bottom:4px}
img{width:100%;border:1px solid #ccc;display:block}
table{border-collapse:collapse;width:100%;margin-top:8px}
th,td{border-bottom:1px solid #e3e3e3;padding:3px 8px;text-align:left;vertical-align:top}
th{position:sticky;top:0;background:#fff}
td:first-child,th:first-child{text-align:right;font-variant-numeric:tabular-nums}
.swatch{display:inline-block;width:10px;height:10px;border:1px solid #999;margin-right:3px;vertical-align:-1px}
.blink{position:relative;max-width:1360px} .blink img+img{position:absolute;inset:0;opacity:0} .blink:hover img+img{opacity:1}
`;

const page = (title, body) => `<!doctype html><meta charset="utf-8"><title>${escape(title)}</title><style>${STYLE}</style>${body}`;

/** Writes `<name>.html` beside the pictures. */
export function writeScene(folder, scene) {
  const { name, title, pictures, numbers } = scene;
  const figure = (caption, file) => `<figure><figcaption>${caption}</figcaption><a href="${basename(file)}"><img src="${basename(file)}" loading="lazy"></a></figure>`;
  const rows = ranking(scene)
    .map((row) => `<tr><td>${row.score}</td><td>${row.kind}</td><td>${escape(row.what)}</td><td>${escape(row.where)}</td><td>${row.html ? row.notes : escape(row.notes)}</td></tr>`)
    .join("");
  writeFileSync(
    join(folder, `${name}.html`),
    page(
      title,
      `<p><a href="index.html">All scenes</a></p><h1>${escape(title)}</h1>
<p><b>${numbers.outside} %</b> of the pixels outside text differ. <b>${numbers.off}</b> of ${numbers.pairs} texts that both sides have are off by more than 1 point. ${numbers.onlyWeb} texts only the web app has, ${numbers.onlyApp} only the native app.</p>
<div class="row">${figure("Web", pictures.web)}${figure("Native", pictures.app)}${figure("Difference (red), text covered (violet)", pictures.diff)}</div>
<h2>Web and native in one place: point at it to see the native one</h2>
<div class="blink"><img src="${basename(pictures.web)}" loading="lazy"><img src="${basename(pictures.app)}" loading="lazy"></div>
<h2>With the text covered, as compared</h2>
<div class="row">${figure("Web", pictures.coveredWeb)}${figure("Native", pictures.coveredApp)}</div>
<h2>Differences, the most noticeable first</h2>
<p>Places and sizes are in points, x of a text's left edge, y of its first baseline; “y step” is how far the offset grew since the text above it.</p>
<table><tr><th>Score</th><th>Kind</th><th>What</th><th>Where</th><th>Difference</th></tr>${rows}</table>`,
    ),
  );
}

export function writeIndex(folder, scenes, about) {
  const rows = scenes
    .map((s) => `<tr><td>${s.numbers.outside}</td><td>${s.numbers.off} / ${s.numbers.pairs}</td><td>${s.numbers.onlyWeb}</td><td>${s.numbers.onlyApp}</td><td><a href="${s.name}.html">${escape(s.title)}</a></td></tr>`)
    .join("");
  writeFileSync(
    join(folder, "index.html"),
    page(
      "The native app beside the web app",
      `<h1>The native app beside the web app</h1><p>${escape(about)}</p>
<table><tr><th>Pixels outside text that differ, %</th><th>Texts off by &gt; 1 pt</th><th>Only web</th><th>Only native</th><th>Scene</th></tr>${rows}</table>`,
    ),
  );
}
