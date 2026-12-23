// Writes expected/browser_float.json: where the web app's `previewMiniPlayerLayout.ts` puts the
// floating browser, and what a drag on its edges makes of it. Needs `. scripts/upstream-env.sh`,
// then `node browser_float.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  [
    "-C",
    process.env.TALIA_UPSTREAM,
    "show",
    `${WEB}:apps/web/src/components/preview/previewMiniPlayerLayout.ts`,
  ],
  { encoding: "utf8", maxBuffer: 1 << 26 },
).replace(/^import[\s\S]*?;\n/gm, "");

const folder = mkdtempSync(join(tmpdir(), "browser-float-"));
const file = join(folder, "layout.ts");
writeFileSync(file, source);
const layout = await import(pathToFileURL(file).href);
rmSync(folder, { recursive: true });

const SOURCE = { width: 320, height: 200 };
const rooms = [
  [1200, 800],
  [640, 700],
  [420, 600],
  [300, 420],
  [900, 330],
];
const composers = (width) => [
  null,
  { left: Math.max(0, (width - 720) / 2), right: Math.min(width, (width + 720) / 2), height: 140 },
  { left: width / 2 - 130, right: width / 2 + 130, height: 260 },
];
const places = [null, [0, 0], [500, 500], [2000, 2000], [180, 420], [40, 60]];
const widths = [null, 250, 320, 520, 900];
const edges = [
  "north",
  "south",
  "west",
  "east",
  "northwest",
  "northeast",
  "southwest",
  "southeast",
];
const drags = [
  [-60, -40],
  [70, 55],
  [500, -500],
];

const cases = [];
for (const [wide, high] of rooms) {
  for (const composer of composers(wide)) {
    for (const at of places) {
      for (const width of widths) {
        const container = { width: wide, height: high };
        const obstacles = { composer, detailsCard: null };
        const frame = layout.resolvePreviewMiniPlayerFrame({
          width,
          position: at && { x: at[0], y: at[1] },
          source: SOURCE,
          container,
          obstacles,
        });
        const one = { room: [wide, high], composer, at, width, frame };
        // A drag from every fifth place is enough.
        if (cases.length % 5 === 0) {
          one.resized = edges.flatMap((direction) =>
            drags.map(([x, y]) => [
              direction,
              x,
              y,
              layout.resizePreviewMiniPlayer({
                start: frame,
                direction,
                delta: { x, y },
                source: SOURCE,
                container,
                obstacles,
              }),
            ]),
          );
        }
        cases.push(one);
      }
    }
  }
}

writeFileSync(
  new URL("expected/browser_float.json", import.meta.url),
  `${JSON.stringify(cases)}\n`,
);
