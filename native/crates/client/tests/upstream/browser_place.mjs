// Writes expected/browser_place.json: where upstream's annotation puts its panel beside what is
// marked (`positionCompactEditor` and `clampEditorPosition` of `PickPreload.ts`, run as they
// stand). Needs `. scripts/upstream-env.sh`, then `node browser_place.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:apps/desktop/src/preview/PickPreload.ts`],
  { encoding: "utf8" },
);
/** The named inner function of the session, an arrow at two spaces. */
const one = (name) => {
  const found = source.match(new RegExp(`^  const ${name} = [\\s\\S]*?\\n  };\\n`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0];
};

const dir = mkdtempSync(join(tmpdir(), "browser-place-"));
try {
  writeFileSync(
    join(dir, "place.ts"),
    [
      "export function place(bounds: any, size: any, window: any) {",
      "  let at: any = null;",
      "  const editor = { getBoundingClientRect: () => size };",
      "  const getAnnotationBounds = () => bounds;",
      "  let clamp: any;",
      "  const applyEditorPosition = (position: any) => { at = clamp(position.left, position.top); };",
      one("clampEditorPosition"),
      "  clamp = clampEditorPosition;",
      one("positionCompactEditor"),
      "  positionCompactEditor();",
      "  return at;",
      "}",
    ].join("\n"),
  );
  const { place } = await import(join(dir, "place.ts"));
  const panel = [360, 104];
  const rooms = [
    [1000, 700],
    [500, 600],
    [380, 240],
  ];
  const marks = [
    [10, 10, 80, 30],
    [400, 40, 90, 200],
    [600, 500, 300, 150],
    [0, 0, 1000, 700],
    [120, 480, 200, 100],
    [300, 20, 60, 20],
    [-50, 300, 40, 40],
  ];
  const cases = [];
  for (const room of rooms) {
    for (const marked of marks) {
      const [x, y, width, height] = marked;
      const found = place(
        { x, y, width, height },
        { width: panel[0], height: panel[1] },
        { innerWidth: room[0], innerHeight: room[1] },
      );
      cases.push({ marked, panel, room, at: [found.left, found.top] });
    }
  }
  writeFileSync(
    new URL("./expected/browser_place.json", import.meta.url),
    `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
