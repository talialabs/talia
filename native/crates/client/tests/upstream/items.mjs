// Writes expected/items.json: which parts the web app's details card shows and in what order, from
// its own code, for made-up settings. Needs `. scripts/upstream-env.sh`, then `node items.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:apps/web/src/components/chat/threadDetailsItems.ts`],
  { encoding: "utf8" },
);

// What the file imports: the move of dnd-kit, and a message as its own text.
const stubs = `const arrayMove = (array, from, to) => {
  const next = array.slice();
  next.splice(to < 0 ? next.length + to : to, 0, next.splice(from, 1)[0]);
  return next;
};
const msg = (first) => {
  if (Array.isArray(first)) return first.join("");
  return typeof first === "string" ? first : (strings) => strings.join("");
};
`;

const SAVED = [
  {},
  { gitActions: true },
  { gitActions: false },
  { environment: false },
  { environment: true, workspace: false },
  { repositories: false, gitActions: true },
  { tasks: true, usage: false, machineLoad: true },
  { gitActions: false, repositories: true, changes: false },
];
const CHANGES = [
  ["environment", false],
  ["environment", true],
  ["workspace", false],
  ["gitActions", true],
  ["gitActions", false],
  ["repositories", false],
  ["repositories", true],
  ["tasks", true],
  ["tasks", false],
  ["usage", false],
];
const ORDERS = [
  [],
  ["tasks", "environment"],
  ["usage", "nope", "usage", "context"],
  ["context", "usage"],
  ["servers", "tasks", "environment", "workspace"],
  ["workspace"],
];
const MOVES = [
  [[], "context", "environment"],
  [[], "environment", "context"],
  [[], "tasks", "servers"],
  [["context", "usage"], "context", "usage"],
  [["workspace", "environment"], "workspace", "environment"],
];

const dir = mkdtempSync(join(tmpdir(), "items-"));
try {
  writeFileSync(join(dir, "items.ts"), stubs + source.replaceAll(/^import .*\n/gm, ""));
  const web = await import(join(dir, "items.ts"));
  const item = (id) => web.THREAD_DETAILS_ITEMS.find((one) => one.id === id);
  const settings = (saved, order = []) => ({ threadDetailsItems: saved, threadDetailsOrder: order });
  const expected = {
    items: web.THREAD_DETAILS_ITEMS.map((one) => [one.id, one.label, one.defaultVisible]),
    blocks: web.THREAD_DETAILS_BLOCKS.map((one) => [one.id, one.label]),
    visibility: SAVED.map((saved) => {
      const shown = web.resolveThreadDetailsVisibility(settings(saved));
      return {
        saved,
        shown,
        isDefault: web.isDefaultThreadDetailsVisibility(shown),
        changes: CHANGES.map(([id, on]) => ({
          id,
          on,
          saved: web.setThreadDetailsItem(settings(saved), item(id), on),
        })),
      };
    }),
    orders: ORDERS.map((saved) => ({ saved, order: web.resolveThreadDetailsOrder(settings({}, saved)) })),
    moves: MOVES.map(([saved, id, target]) => ({
      saved,
      id,
      target,
      moved: web.moveThreadDetailsBlock(web.resolveThreadDetailsOrder(settings({}, saved)), id, target),
    })),
  };
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/items.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
