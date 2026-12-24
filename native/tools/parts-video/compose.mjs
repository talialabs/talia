// One video per change: ours on the left, the web app's on the right, the same moment of each,
// slowed down, with the measured times and distances under them.
//
//   node compose.mjs --ours <directory> --web <directory> --out <directory> [--slow 10]
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { openBrowser } from "./cdp.mjs";
import { fontFaces } from "./fonts.mjs";
import { series, table } from "./measure.mjs";

const { values } = parseArgs({
  options: {
    ours: { type: "string" },
    web: { type: "string" },
    out: { type: "string" },
    scene: { type: "string", default: "threads" },
    slow: { type: "string", default: "10" },
  },
});
const scene = JSON.parse(
  readFileSync(new URL(`scenes/${values.scene}.json`, import.meta.url), "utf8"),
);
const read = (folder) =>
  existsSync(join(folder, "measured.json"))
    ? JSON.parse(readFileSync(join(folder, "measured.json"), "utf8"))
    : [];
const sides = [
  { name: "talia (ours)", folder: values.ours, changes: read(values.ours), dash: "" },
  { name: "web app", folder: values.web, changes: read(values.web), dash: "4 3" },
];
const COLOURS = ["#1b6ac9", "#c2410c", "#15803d", "#7e22ce", "#be185d", "#0f766e", "#a16207"];
const width = scene.width * 2 + 120;
const chart = 150;

const html = (change, lines) => `<!doctype html><meta charset="utf-8"><style>
${fontFaces()}
body{margin:0;padding:16px 40px;background:#fff;color:#171717;font:13px Inter,system-ui,sans-serif;width:${width - 80}px}
h1{font-size:15px;margin:0 0 10px}
.sides{display:flex;gap:40px}
.sides div{width:${scene.width}px}
h2{font-size:13px;margin:0 0 6px}
img{width:${scene.width}px;height:${scene.height}px;border:1px solid #d4d4d4;display:block}
table{border-collapse:collapse;margin-top:8px;font-size:11.5px;font-variant-numeric:tabular-nums;width:100%}
td,th{border-bottom:1px solid #e5e5e5;padding:2px 6px;text-align:right}
td:first-child,th:first-child{text-align:left}
svg{display:block;margin-top:8px;font-size:10px}
</style>
<h1>${change.what} · <span id="clock"></span> · slowed ${values.slow}×</h1>
<div class="sides">${sides.map((side, at) => `<div><h2>${side.name}</h2><img id="side${at}"></div>`).join("")}</div>
${lines}
<script>
window.show = async (pictures, clock, x) => {
  document.getElementById("clock").textContent = clock;
  for (const line of document.querySelectorAll(".cursor")) { line.setAttribute("x1", x); line.setAttribute("x2", x); }
  await Promise.all(pictures.map(async (data, at) => {
    if (!data) return;
    const img = document.getElementById("side" + at);
    img.src = "data:image/png;base64," + data;
    await img.decode();
  }));
  await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
};
window.size = () => Math.ceil(document.body.getBoundingClientRect().height);
</script>`;

/** The two charts (place, visibility) and the table of one change. */
function figures(change, frames) {
  const left = 44;
  const wide = width - 80 - left - 4;
  const times = frames.find(Boolean).map((one) => one.at);
  const end = times.at(-1);
  const x = (at) => left + (Math.max(at, 0) / end) * wide;
  const rows = frames.map((list) => (list ? table(list) : []));
  const names = [...new Set(rows.flat().map((one) => one.name))];
  const colour = (name) => COLOURS[names.indexOf(name) % COLOURS.length];
  const graph = (label, high, value) => {
    let out = `<svg width="${width - 80}" height="${chart}"><text x="0" y="11">${label}</text>`;
    for (let at = 0; at <= end; at += 50) {
      out += `<line x1="${x(at)}" x2="${x(at)}" y1="16" y2="${chart - 14}" stroke="#eee"/><text x="${Math.min(x(at) - 8, width - 80 - 34)}" y="${chart - 3}">${at} ms</text>`;
    }
    out += `<text x="0" y="24">${Math.round(high)}</text><text x="0" y="${chart - 16}">0</text>`;
    frames.forEach((list, side) => {
      if (!list) return;
      for (const one of series(list)) {
        if (!names.includes(one.name)) continue;
        const points = one.points
          .filter((point) => point.at >= 0 && value(point) !== null)
          .map((point) => `${x(point.at).toFixed(1)},${(chart - 18 - (value(point) / high) * (chart - 38)).toFixed(1)}`);
        out += `<polyline fill="none" stroke="${colour(one.name)}" stroke-width="1.6" stroke-dasharray="${sides[side].dash}" points="${points.join(" ")}"/>`;
      }
    });
    return `${out}<line class="cursor" y1="16" y2="${chart - 14}" stroke="#171717"/></svg>`;
  };
  const tops = frames.filter(Boolean).flat().flatMap((frame) => frame.rows.map((one) => one.top + 1));
  const cell = (row, key, unit = "") =>
    row === undefined || row[key] === null ? "–" : `${Math.round(row[key])}${unit}`;
  const lines = names.map((name) => {
    const [ours, web] = rows.map((list) => list.find((one) => one.name === name));
    const [id, ...rest] = name.split(" ");
    const title = [scene.titles[id][1], ...rest].join(" ");
    return `<tr><td style="color:${colour(name)}">${title}</td>${[ours, web]
      .map((row) => `<td>${cell(row, "first")}</td><td>${cell(row, "last")}</td><td>${cell(row, "far")}</td>`)
      .join("")}</tr>`;
  });
  return {
    x,
    markup: `${graph(scene.chart ?? "place, points: top of a row, left of a knob or a message (solid ours, dashed web)", Math.max(...tops), (p) => p.top)}
${graph("opacity", 1, (p) => p.opacity)}
<table><tr><th>row</th><th colspan="3">ours: first · last change (ms) · goes (pt)</th><th colspan="3">web: first · last change (ms) · goes (pt)</th></tr>${lines.join("")}</table>`,
  };
}

/** A side's picture, which has to be the scene's size: any other would be drawn stretched. */
function picture(path) {
  const data = readFileSync(path);
  const [wide, high] = [data.readUInt32BE(16), data.readUInt32BE(20)];
  if (wide !== scene.width * 2 || high !== scene.height * 2) {
    throw new Error(`${path} is ${wide}x${high}, not ${scene.width * 2}x${scene.height * 2}`);
  }
  return data.toString("base64");
}

mkdirSync(values.out, { recursive: true });
const browser = await openBrowser();
const work = mkdtempSync(join(tmpdir(), "parts-video-frames-"));
try {
  for (const change of scene.steps) {
    const frames = sides.map((side) => side.changes.find((one) => one.id === change.id)?.frames);
    const count = frames[1].length;
    if (frames[0] && frames[0].length !== count) {
      throw new Error(`${change.id}: ${frames[0].length} frames of ours, ${count} of the web's`);
    }
    const asked = sides[0].changes.find((one) => one.id === change.id)?.asked;
    const drawn = figures(change, frames);
    if (asked !== undefined) {
      drawn.markup += `<p style="margin:6px 0 0;color:${asked === 0 ? "#15803d" : "#b91c1c"}">ours, a second after the movement ended: ${asked} frames still asked for</p>`;
    }
    const tab = await browser.page(html(change, drawn.markup), width, 1400);
    const high = await tab.evaluate("window.size()");
    const sized = await browser.page(html(change, drawn.markup), width, high + (high % 2));
    const pictures = [];
    for (let at = 0; at < count; at++) {
      const moment = frames[1][at].at;
      const shown = sides.map((side) => {
        const path = join(side.folder, change.id, `${String(at).padStart(3, "0")}.png`);
        return existsSync(path) ? picture(path) : "";
      });
      const clock = moment < 0 ? "before" : `${String(Math.round(moment)).padStart(3, " ")} ms`;
      await sized.evaluate(`window.show(${JSON.stringify(shown)}, ${JSON.stringify(clock)}, ${drawn.x(moment)})`);
      const path = join(work, `${change.id}-${at}.png`);
      writeFileSync(path, await sized.picture());
      pictures.push(path);
    }
    const order = join(work, change.id);
    mkdirSync(order);
    // Each moment for one frame of the video; the state before and after for a second and a half.
    const rate = Math.round(1000 / (frames[1][2].at - frames[1][1].at) / Number(values.slow));
    const held = Math.round(rate * 1.5);
    const shown = [
      ...Array(held).fill(pictures[0]),
      ...pictures.slice(1),
      ...Array(held).fill(pictures.at(-1)),
    ];
    shown.forEach((path, at) => copyFileSync(path, join(order, `${String(at).padStart(4, "0")}.png`)));
    const video = join(values.out, `${values.scene}-${change.id}.mp4`);
    execFileSync("ffmpeg", [
      "-v", "error", "-y", "-framerate", String(rate), "-i", join(order, "%04d.png"),
      "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2", "-r", "30", "-pix_fmt", "yuv420p", video,
    ]);
    copyFileSync(pictures[Math.floor(count / 3)], video.replace(/mp4$/, "png"));
    writeFileSync(
      video.replace(/mp4$/, "json"),
      `${JSON.stringify({ ...Object.fromEntries(sides.map((side, at) => [side.name, frames[at] ? table(frames[at]) : null])), "frames ours asks for at rest": asked ?? null }, null, 1)}\n`,
    );
    console.log(video);
  }
} finally {
  rmSync(work, { recursive: true, force: true });
  await browser.close();
}
