// Which window upstream's own code picks (`ActiveWindow.ts`, the macOS half), for windows made
// up here. Run from this folder: `node snapshot_window.mjs > expected/snapshot_window.json`.
import { execFileSync } from "node:child_process";

const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", "6deba9acf3:apps/desktop/src/snapShot/ActiveWindow.ts"],
  { encoding: "utf8" },
);
const from = source.indexOf("  const visible = lookup.windows.filter(");
const to = source.indexOf("  if (!window) return undefined;", from);
const constants = source.match(/^const MAC_[A-Z_]+ = [^;]+;$/gm).join("\n");
const pick = new Function("lookup", `${constants}\n${source.slice(from, to)}\nreturn window;`);

// The same numbers each run.
let seed = 20261223;
const next = (most) => {
  seed = (seed * 48271) % 2147483647;
  return seed % most;
};
const of = (list) => list[next(list.length)];

const cases = [];
for (let n = 0; n < 600; n++) {
  const windows = [];
  for (let id = 1, count = 1 + next(4); id <= count; id++) {
    windows.push({
      id,
      title: of(["", "", "  ", "Window", "Notes"]),
      bounds: {
        x: of([0, 0, 40, 100]),
        y: of([0, 25, 100, 120]),
        width: of([0, 20, 66, 99, 100, 400, 800]),
        height: of([0, 20, 27, 28, 150, 400, 800]),
      },
      alpha: of([0, 1, 1, 1]),
    });
  }
  cases.push({ windows, picked: pick({ windows })?.id ?? null });
}
process.stdout.write(`${JSON.stringify(cases)}\n`);
