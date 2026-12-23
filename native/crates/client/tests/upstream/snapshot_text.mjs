// Writes expected/snapshot_text.json: what the desktop app reads of made-up windows (which window
// it takes for the captured one, the element tree and the plain text it puts on the picture) and
// what the web app does to the tree's frames when the picture is made smaller. Both run from
// upstream's own code. Needs `. scripts/upstream-env.sh`, then `node snapshot_text.mjs`.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const PIN = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = "apps/desktop/src/snapShot/SnapShotAccessibility.ts";
// The files are imported from the checkout, so they must be the pinned ones.
execFileSync("git", ["-C", upstream, "diff", "--exit-code", "--quiet", PIN, "--",
  "apps/desktop/src/snapShot", "apps/web/src/lib/snapShotSource.ts",
  "packages/contracts/src/chatAttachment.ts"]);
const from = (path) => import(pathToFileURL(join(upstream, path)).href);
const { readAccessibleWindowContextWithApp } = await from(read);
const { resizeSnapShotSource } = await from("apps/web/src/lib/snapShotSource.ts");

let seed = 7;
const random = (most) => {
  seed = (seed * 48271) % 2147483647;
  return seed % most;
};
const pick = (list) => list[random(list.length)];
const WORDS = ["Notes", "Shopping", "milk", " eggs ", "a\0b", "", "  ", "🙂 ok", "line\nbreak",
  "\uFEFFmarked\u00a0", "Send", "Send", "quote \" and \\"];
const words = () => pick(WORDS);
const frame = () => pick([
  undefined,
  { x: 100 + random(900), y: 50 + random(600), width: random(300), height: random(80) },
  { x: 100, y: 50, width: 800, height: 500 },
  { x: -40, y: 20.5, width: 2000, height: 40.25 },
  { x: 130, y: 200, width: 40, height: 1 },
  { x: 150, y: 200, width: 60, height: 1 },
  { x: 500, y: 60, width: 1, height: 90 },
]);
function element(depth) {
  const one = { role: pick(["group", "group", "group", "button", "static_text", ""]) };
  if (!random(3)) one.name = words();
  if (!random(3)) one.value = pick([words(), one.name ?? "v"]);
  if (!random(6)) one.description = pick([words(), one.name ?? "d", one.value ?? "d"]);
  const bounds = frame();
  if (bounds) one.bounds = bounds;
  if (!random(9)) one.focused = true;
  if (!random(9)) one.selected = true;
  if (!random(9)) one.enabled = pick([true, false]);
  if (!random(9)) one.expanded = pick([true, false]);
  if (!random(9)) one.busy = true;
  if (!random(9)) one.checked = pick(["on", "off", "mixed", "maybe"]);
  if (!random(7)) one.actions = pick([["press"], ["press", "press", "show-menu"], [""]]);
  one.children = depth < 3 ? Array.from({ length: random(4) }, () => element(depth + 1)) : [];
  return one;
}
const fake = (spec) => ({
  ...spec,
  children: async () => spec.children.map(fake),
  tree: async () => spec,
});

const BOUNDS = { x: 100, y: 50, width: 800, height: 500 };
async function ask(windows, { title, sourceTitle, bundle, image }) {
  const App = {
    byPid: async () => ({ children: async () => windows.map(fake) }),
    list: async () => [],
  };
  const read = await readAccessibleWindowContextWithApp(App, {
    active: { title, bounds: BOUNDS, owner: { processId: 7, bundleId: bundle } },
    platform: "darwin",
    sourceTitle,
    imageSize: { width: image[0], height: image[1] },
  });
  return read ?? null;
}

const cases = [];
async function add(windows, about = {}) {
  const captured = { title: "Notes", sourceTitle: "Notes", bundle: "test.Notes",
    image: [1600, 1000], ...about };
  cases.push({ windows, ...captured, expected: await ask(windows, captured) });
}
const window = (name, more = {}) => ({ role: "window", name, bounds: BOUNDS, children: [], ...more });

// Which window is the captured one.
const said = (text) => [{ role: "static_text", value: text, children: [] }];
const CHROME = "com.google.Chrome";
for (let i = 0; i < 60; i++) {
  const name = () => pick(["Notes", " Notes ", "Other", "", "Notes - Google Chrome",
    "Notes - Google Chrome – Work", "Notes - Google Chrome — Home", "Notes - Google Chromex",
    "Notes - Chromium", "Notes - Google Chrome - "]);
  const windows = Array.from({ length: 1 + random(3) }, (_, at) => window(name(), {
    ...(random(4) ? {} : { active: true }),
    bounds: pick([BOUNDS, BOUNDS, { ...BOUNDS, x: 102 }, { ...BOUNDS, width: 803 }]),
    children: said(`window ${at}`),
  }));
  await add(windows, {
    title: pick(["Notes", ""]),
    bundle: pick([CHROME, `${CHROME}.beta`, `${CHROME}.other`, "org.chromium.Chromium", "a.b"]),
  });
}
// What is read of it.
for (let i = 0; i < 50; i++) {
  await add([window("Notes", { children: [element(0), element(0)] })], {
    image: pick([[1600, 1000], [800, 500], [1201, 333]]),
  });
}
// Each string's own limit, at half a character.
const long = (n) => "x".repeat(n - 1) + "🙂tail";
await add([window("Notes", { children: [
  { role: "r".repeat(120), name: long(1000), value: long(8000), description: long(2000),
    actions: Array.from({ length: 40 }, (_, i) => `do-${i}`), children: [] },
] })]);
// More than a tree may hold: the plain text goes instead, or the start of the tree.
const many = (text) => Array.from({ length: 300 }, (_, i) =>
  ({ role: "static_text", value: text(i), bounds: { x: 101, y: 51 + i, width: 90, height: 20 },
    children: [] }));
await add([window("Notes", { children: many((i) => `row ${i} of the list, with some words`) })]);
await add([window("Notes", { children: many(() => "") })]);
await add([window("Notes", { children: [
  { role: "text_area", value: "y".repeat(40000), children: [] },
  { role: "static_text", value: "after", children: [] },
] })]);

const resized = [];
for (const [to, at] of [[[800, 500], 62], [[799, 333], 63], [[1600, 1000], 64], [[1, 1], 65]]) {
  const source = { kind: "snap-shot", ...cases[at].expected };
  const out = resizeSnapShotSource(source, { width: to[0], height: to[1] });
  resized.push({ source, to, expected: out === source ? null : out });
}

writeFileSync(
  new URL("expected/snapshot_text.json", import.meta.url),
  `${JSON.stringify({ cases, resized })}\n`,
);
