// Writes expected/tidy-selection.json: random presses on the redesigned web app's own selection store
// (`threadSelectionStore.ts`), each with what is selected after it. Needs `. scripts/upstream-env.sh`,
// then `node tidy.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const WALKS = 40;
const STEPS = 25;
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const scratch = mkdtempSync(join(tmpdir(), "talia-tidy-"));
writeFileSync(
  join(scratch, "store.ts"),
  read("apps/web/src/threadSelectionStore.ts").replace(
    'import { create } from "zustand";',
    `const create = <T>(make: any) => {
       let state: any;
       const set = (change: any) => {
         const next = typeof change === "function" ? change(state) : change;
         if (next !== state) state = { ...state, ...next };
       };
       state = make(set, () => state);
       return { getState: () => state as T };
     };`,
  ),
);
const { useThreadSelectionStore: store } = await import(join(scratch, "store.ts"));

// A small generator with a seed: the same walks every time.
let seed = 1;
const random = () => {
  seed = (seed * 48271) % 2147483647;
  return seed / 2147483647;
};
const below = (n) => Math.floor(random() * n);
const pick = (list) => list[below(list.length)];

const order = ["a", "b", "c", "d", "e", "f"];
// "x" is a thread the list does not show.
const threads = [...order, "x"];
const after = () => {
  const { selectedThreadKeys, anchorThreadKey } = store.getState();
  return { picked: [...selectedThreadKeys].sort(), anchor: anchorThreadKey };
};
const walks = [];
for (let walk = 0; walk < WALKS; walk += 1) {
  store.getState().clearSelection();
  const steps = [];
  for (let step = 0; step < STEPS; step += 1) {
    const open = random() < 0.5 ? null : pick(order);
    const thread = pick(threads);
    const which = random();
    let press;
    if (which < 0.5) {
      press = ["toggle", thread, open];
      store.getState().toggleThread(thread, open);
    } else if (which < 0.85) {
      press = ["range", thread, open];
      store.getState().rangeSelectTo(thread, order, open);
    } else if (which < 0.92) {
      press = ["clear", null, null];
      store.getState().clearSelection();
    } else {
      press = ["remove", thread, null];
      store.getState().removeFromSelection([thread]);
    }
    steps.push({ press, after: after() });
  }
  walks.push(steps);
}
rmSync(scratch, { recursive: true });

const out = new URL("./expected/tidy-selection.json", import.meta.url);
mkdirSync(new URL("./expected/", import.meta.url), { recursive: true });
writeFileSync(out, `${JSON.stringify({ order, walks })}\n`);
