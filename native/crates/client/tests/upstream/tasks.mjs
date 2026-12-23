// Writes expected/tasks.json: which task list the web app's details card shows, from its own
// code, for made-up plans and runs. Needs `. scripts/upstream-env.sh`, then `node tasks.mjs`.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const source = readFileSync(join(process.env.TALIA_UPSTREAM, "apps/web/src/session-logic.ts"), "utf8");

// From the set of statuses to the end of the function: the file imports much that is not needed.
const from = source.indexOf("const TASK_LIST_LIVE_RUN_STATUSES");
const to = source.indexOf("\n}\n", source.indexOf("export function findLatestTaskList")) + 3;
if (from < 0 || to < 3) throw new Error("findLatestTaskList is not where it was");

const step = (id, status, more = {}) => ({ id, text: `Step ${id}`, status, ...more });
const list = (id, runId, steps, more = {}) => ({
  id,
  runId,
  kind: "todo_list",
  status: "active",
  steps,
  ...more,
});
const run = (id, ordinal, status) => ({ id, ordinal, status });
const two = [step("a", "completed", { durationMs: 1500 }), step("b", "running")];

const CASES = [
  ["no plans", [], [run("r1", 1, "running")]],
  ["a proposed plan only", [{ id: "p", runId: "r1", kind: "proposed_plan", status: "active", markdown: "x" }], [run("r1", 1, "running")]],
  ["a list of the run at work", [list("l", "r1", two)], [run("r1", 1, "running")]],
  ["a list of an ended run", [list("l", "r1", two)], [run("r1", 1, "completed")]],
  ["an empty list", [list("l", "r1", [])], [run("r1", 1, "running")]],
  ["a list put aside", [list("l", "r1", two, { status: "superseded" })], [run("r1", 1, "running")]],
  [
    "the newer run's, whatever the order",
    [list("new", "r2", [step("n", "pending")]), list("old", "r1", two)],
    [run("r1", 1, "completed"), run("r2", 2, "running")],
  ],
  [
    "of one run, the later",
    [list("first", "r1", two), list("second", "r1", [step("s", "pending")])],
    [run("r1", 1, "running")],
  ],
  ["a run that is not known", [list("l", "gone", two)], [run("r1", 1, "completed")]],
  ["no run at all", [list("l", null, two)], [run("r1", 1, "completed")]],
  [
    "updated by the run at work",
    [list("l", "r1", two, { reportedByRunId: "r2" })],
    [run("r1", 1, "completed"), run("r2", 2, "waiting")],
  ],
  [
    "updated by a run that ended, while another works",
    [list("l", "r1", two, { reportedByRunId: "r1" })],
    [run("r1", 1, "completed"), run("r2", 2, "running")],
  ],
  [
    "of an older server, while a run works",
    [list("l", "r1", two)],
    [run("r1", 1, "completed"), run("r2", 2, "queued")],
  ],
];

const dir = mkdtempSync(join(tmpdir(), "tasks-"));
try {
  writeFileSync(join(dir, "tasks.ts"), source.slice(from, to));
  const web = await import(join(dir, "tasks.ts"));
  const expected = CASES.map(([name, plans, runs]) => ({
    name,
    plans,
    runs,
    steps: web.findLatestTaskList({ plans, runs })?.steps ?? null,
  }));
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/tasks.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
