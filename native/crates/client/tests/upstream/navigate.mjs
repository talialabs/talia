// Writes expected/navigate.json: what the web app's own code asks for when it finds in a thread,
// how it steps and counts, and where its overview of messages puts marks, the pointer and the turn
// being read, for made-up cases. Needs `. scripts/upstream-env.sh`, then `node navigate.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const CHAT = "apps/web/src/components/chat";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });

const pick = (source, names) =>
  names
    .map((name) => {
      const found =
        source.match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m")) ??
        source.match(new RegExp(`^(?:export )?const ${name}\\b[^\\n]*;\\n`, "m"));
      if (!found) throw new Error(`upstream has no ${name}`);
      return found[0];
    })
    .join("\n");

const timeline = read(`${CHAT}/MessagesTimeline.logic.ts`);
const program = `
${pick(read(`${CHAT}/threadFind.ts`), [
  "buildThreadFindInput",
  "clampThreadFindIndex",
  "stepThreadFindIndex",
  "formatThreadFindCount",
])}
${pick(timeline, [
  "TIMELINE_MINIMAP_MIN_MARK_SPACING",
  "resolveTimelineMinimapMarkCount",
  "resolveTimelineMinimapMarkIndex",
  "resolveTimelineMinimapIndexFromPointer",
  "isTimelineMinimapTurnVisible",
  "resolveTimelineMinimapCurrentIndex",
])}
`;

const scratch = mkdtempSync(join(tmpdir(), "talia-navigate-"));
let seed = 1;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const below = (limit) => Math.floor(random() * limit);

try {
  const file = join(scratch, "navigate.ts");
  writeFileSync(file, program);
  const web = await import(file);
  const many = (count, make) => Array.from({ length: count }, make);

  const calls = [
    { theme: "dark", start: undefined, offset: 0, provider: "codex" },
    { theme: "light", start: { entryId: "message-7", occurrence: 2 }, offset: 0, provider: null },
    { theme: "light", start: { entryId: "message-7", occurrence: 0 }, offset: -1, provider: "claude" },
    { theme: "dark", start: undefined, offset: 3, provider: null },
  ].map((given) => ({
    given,
    input: web.buildThreadFindInput({
      threadId: "t1",
      query: "the lamp",
      theme: given.theme,
      start: given.start,
      offset: given.offset,
      skills: [],
      serverSkills: true,
      providerInstanceId: given.provider,
      noneSelectedLabel: "None selected",
    }),
  }));

  const steps = many(200, () => {
    const total = below(9);
    const index = below(12);
    const delta = one([-3, -1, 1, 4]);
    return [
      index,
      total,
      delta,
      web.stepThreadFindIndex(index, total, delta),
      web.formatThreadFindCount(index, total),
    ];
  });

  const marks = many(200, () => {
    const items = 1 + below(600);
    const height = below(5) === 0 ? 0 : below(900) + random();
    const count = web.resolveTimelineMinimapMarkCount(items, height);
    const item = below(items);
    return [items, height, count, item, web.resolveTimelineMinimapMarkIndex(item, items, count)];
  });

  const pointers = many(200, () => {
    const items = below(40);
    const height = below(10) === 0 ? 0 : 1 + below(700);
    const y = below(900) - 100;
    const at = web.resolveTimelineMinimapIndexFromPointer({
      itemCount: items,
      railTop: 0,
      railHeight: height,
      pointerY: y,
    });
    return [items, height, y, at];
  });

  const turns = many(300, () => {
    const rows = [];
    let row = below(4);
    for (let count = below(6); count > 0; count -= 1) {
      rows.push(row);
      row += 1 + below(5);
    }
    const start = below(row + 3);
    // `visibleEnd` is the last row in sight; the app keeps the row after it.
    const end = start + below(6);
    const current = web.resolveTimelineMinimapCurrentIndex({
      visibleStart: start,
      visibleEnd: end,
      rowIndices: rows,
    });
    const visible = rows.map((first, index) =>
      web.isTimelineMinimapTurnVisible(first, rows[index + 1], start, end),
    );
    return [rows, start, end + 1, current, visible];
  });

  const expected = join(import.meta.dirname, "expected");
  mkdirSync(expected, { recursive: true });
  writeFileSync(
    join(expected, "navigate.json"),
    `${JSON.stringify({ calls, steps, marks, pointers, turns })}\n`,
  );
  console.log("navigate.json written");
} finally {
  rmSync(scratch, { recursive: true, force: true });
}

function one(values) {
  return values[below(values.length)];
}
