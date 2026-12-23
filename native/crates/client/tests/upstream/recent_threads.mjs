// Writes expected/recent_threads.json: what the redesigned web app's recent-thread switcher lists
// and does (`recentThreadVisits.logic.ts`, `recentThreadSwitcher.logic.ts`). Needs
// `. scripts/upstream-env.sh`, then `node recent_threads.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { maxBuffer: 1 << 28 }).toString("utf8");
const here = (path) => new URL(path, import.meta.url);
const base = "apps/web/src/components/recentThreads/";

const dir = mkdtempSync(join(tmpdir(), "recent-threads-"));
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  for (const name of ["recentThreadVisits.logic", "recentThreadSwitcher.logic"]) {
    writeFileSync(join(dir, `${name}.ts`), read(`${base}${name}.ts`).replace(/import type [^;]*;\n/g, ""));
  }
  const { recentThreadList } = await import(join(dir, "recentThreadVisits.logic.ts"));
  const { openSwitcher, updateSwitcher, switcherKeyEvent } = await import(join(dir, "recentThreadSwitcher.logic.ts"));

  const names = (from, count) => Array.from({ length: count }, (_, at) => `t${from + at}`);
  const lists = [
    { visits: [], visible: [], fill: [] },
    { visits: ["t2", "gone", "t1"], visible: names(1, 4), fill: [["t4", 5], ["t3", 9], ["t1", 20], ["hidden", 30]] },
    { visits: names(1, 12), visible: names(1, 14), fill: [["t14", 1], ["t13", 2]] },
    { visits: ["t1"], visible: names(1, 14), fill: names(2, 13).map((key, at) => [key, at % 3]) },
    { visits: [], visible: names(1, 3), fill: [["t2", 0], ["t1", 0], ["t2", 7], ["t3", 0]] },
  ].map((given) => {
    const made = recentThreadList(
      given.visits,
      new Set(given.visible),
      given.fill.map(([key, recentUse]) => ({ key, recentUse })),
    );
    return { ...given, keys: made.keys, own: made.ownCount };
  });

  const opens = [];
  for (const count of [0, 1, 2, 4]) {
    for (const backwards of [false, true]) {
      for (const covered of [false, true]) {
        for (const ownCount of [0, 1, 2, count]) {
          const order = names(1, count);
          const made = openSwitcher(order, { backwards, covered, ownCount });
          opens.push({ order, backwards, covered, own: ownCount, highlight: made.state?.highlight ?? null });
        }
      }
    }
  }

  const events = [
    { type: "tab", backwards: false },
    { type: "tab", backwards: true },
    { type: "show" },
    { type: "commit" },
    { type: "choose", index: 0 },
    { type: "choose", index: 2 },
    { type: "choose", index: 9 },
    { type: "cancel" },
  ];
  const updates = [];
  for (const covered of [false, true]) {
    for (const highlight of [0, 1, 2]) {
      for (const event of events) {
        const state = { order: names(1, 3), highlight, shown: false, covered };
        const made = updateSwitcher(state, event);
        updates.push({
          covered,
          highlight,
          event: event.type,
          back: event.backwards ?? null,
          index: event.index ?? null,
          next: made.state && { highlight: made.state.highlight, shown: made.state.shown },
          to: made.switchTo,
        });
      }
    }
  }

  const keys = [];
  for (const key of ["Escape", "Tab", "Enter", "a"]) {
    for (const ctrlKey of [false, true]) {
      for (const shiftKey of [false, true]) {
        for (const command of [null, "thread.recent.next", "thread.recent.previous", "thread.next"]) {
          const made = switcherKeyEvent({ key, ctrlKey, shiftKey }, command);
          keys.push({ key, ctrl: ctrlKey, shift: shiftKey, command, event: made?.type ?? null, back: made?.backwards ?? null });
        }
      }
    }
  }

  mkdirSync(here("./expected/"), { recursive: true });
  const table = (rows) => `[\n${rows.map((row) => JSON.stringify(row)).join(",\n")}\n]`;
  writeFileSync(
    here("./expected/recent_threads.json"),
    `{"lists":${table(lists)},\n"opens":${table(opens)},\n"updates":${table(updates)},\n"keys":${table(keys)}}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
