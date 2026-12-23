// Writes expected/composer_tasks.json: whether the redesigned web app has the line of the agent's
// task list over the message field, and for which list, from its own code (`ChatView`,
// `ChatView.logic.ts`, `session-logic.ts`, `threadExecution.ts`), for made-up turns. Needs
// `. scripts/upstream-env.sh`, then `node composer_tasks.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const pick = (source, names) =>
  names
    .map((name) => {
      const found =
        source.match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m")) ??
        source.match(new RegExp(`^(?:export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"));
      if (!found) throw new Error(`upstream has no ${name}`);
      return found[0].replace(/^export /, "");
    })
    .join("\n");

const state = "packages/client-runtime/src/state";
const execution = read(`${state}/threadExecution.ts`);
const view = read("apps/web/src/components/ChatView.tsx");
// The lines of `ChatView` that choose the list and ask whether it is shown.
const chosen = view.match(/const composerTasks = serverProjection\?\.turnItems\.findLast\([\s\S]*?\n  \);\n/)?.[0];
const asked = view.match(/const showComposerTasks =\n[\s\S]*?\n    \}\);\n/)?.[0];
const activity = view.match(/const composerActivityRunId = [^\n]*;\n/)?.[0];
if (!chosen || !asked || !activity) throw new Error("ChatView does not say it as it did");

const program = `
const DateTime = { toEpochMillis: (at) => Date.parse(at) };
const threadErrorSummary = (failure) => ({ lastErrorClass: failure?.class ?? null });
// What \`summarizeThreadRun\` keeps of a run that is read here.
const summarizeThreadRun = (_projection, run) => ({ ...run, runId: run.id });
${pick(read("packages/shared/src/orchestrationV2ThreadError.ts"), [
  "latestRootProviderFailure",
  "latestRootProviderFailureItem",
  "latestExecutedRun",
  "runRanAfter",
  "usageLimitBlockedRun",
  "usageLimitRunPresentedAsLatest",
  "latestUnheldRun",
  "outlivedBeforeStart",
])}
${pick(execution, [
  "ACTIVITY_RUN_STATUSES",
  "INTERRUPTIBLE_RUN_STATUSES",
  "latestMatchingRun",
  "presentedUsageLimitRun",
  "presentedLatestRun",
  "deriveThreadActivityRun",
])}
${pick(read("apps/web/src/session-logic.ts"), ["isLatestRunSettled"])}
${pick(read("apps/web/src/components/ChatView.logic.ts"), ["shouldShowComposerTasks"])}
export function line(serverProjection, isSendBusy) {
  const activeActivityRun = deriveThreadActivityRun(serverProjection);
  const activeLatestRun = activeActivityRun;
  const newest = latestMatchingRun(serverProjection, (run) => INTERRUPTIBLE_RUN_STATUSES.has(run.status));
  const activeRuntime = { activeRunId: newest?.id ?? null };
  ${activity}
  ${chosen}
  ${asked}
  // The component draws nothing of an empty list.
  return showComposerTasks && composerTasks.steps.length > 0 ? composerTasks.planId : null;
}
`;

const at = (second) => new Date(Date.UTC(2026, 0, 1, 0, 0, second)).toISOString();
const run = (ordinal, status, more = {}) => ({
  id: `r${ordinal}`,
  ordinal,
  status,
  queueHeld: false,
  startedAt: status === "queued" ? null : at(ordinal),
  completedAt: ["completed", "failed", "interrupted", "cancelled", "rolled_back"].includes(status)
    ? at(ordinal + 10)
    : null,
  rootNodeId: `n${ordinal}`,
  ...more,
});
const steps = (...all) => all.map((status, index) => ({ id: `s${index}`, text: `Step ${index}`, status }));
const list = (planId, runId, ...all) => ({ planId, runId, steps: steps(...all) });
const open = ["completed", "running", "pending"];
const done = ["completed", "completed"];

const CASES = [];
const add = (name, runs, items, more = {}) => CASES.push({ name, runs, items, limited: null, sending: false, ...more });

for (const status of ["preparing", "starting", "running", "waiting", "completed", "failed", "interrupted", "cancelled", "rolled_back", "queued"]) {
  add(`open list, ${status}`, [run(1, status)], [list("a", "r1", ...open)]);
  add(`all done, ${status}`, [run(1, status)], [list("a", "r1", ...done)]);
}
add("no list", [run(1, "running")], []);
add("an empty list at work", [run(1, "running")], [list("a", "r1")]);
add("an empty list after", [run(1, "completed")], [list("a", "r1")]);
add("no runs", [], [list("a", "r1", ...open)]);
add("a newer turn without a list", [run(1, "completed"), run(2, "running")], [list("a", "r1", ...open)]);
add("a newer turn, over, without a list", [run(1, "completed"), run(2, "completed")], [list("a", "r1", ...open)]);
add("the newer turn's list", [run(1, "completed"), run(2, "running")], [list("a", "r1", ...open), list("b", "r2", ...done)]);
add("the later of one turn's lists", [run(1, "running")], [list("a", "r1", ...open), list("b", "r1", ...done)]);
add("a queued turn after one at work", [run(1, "running"), run(2, "queued")], [list("a", "r1", ...open)]);
add("a queued turn after one that is over", [run(1, "completed"), run(2, "queued")], [list("a", "r1", ...open)]);
add("a held turn after one that is over", [run(1, "completed"), run(2, "queued", { queueHeld: true })], [list("a", "r1", ...open)]);
add("steered into the turn at work", [run(1, "running"), run(2, "cancelled", { startedAt: null })], [list("a", "r1", ...open)]);
add("steered into a turn that ended later", [run(1, "completed", { completedAt: at(30) }), run(2, "cancelled", { startedAt: null, completedAt: at(20) })], [list("a", "r1", ...open)]);
add("cancelled after the turn before it ended", [run(1, "completed", { completedAt: at(10) }), run(2, "cancelled", { startedAt: null, completedAt: at(20) })], [list("a", "r1", ...open)]);
add("limited, and the next never started", [run(1, "failed"), run(2, "cancelled", { startedAt: null })], [list("a", "r1", ...open)], { limited: "r1" });
add("limited, and the next one waits", [run(1, "failed"), run(2, "queued")], [list("a", "r1", ...open)], { limited: "r1" });
add("limited, and nothing after it", [run(1, "failed")], [list("a", "r1", ...open)], { limited: "r1" });
add("failed otherwise, and the next never started", [run(1, "failed"), run(2, "cancelled", { startedAt: null, completedAt: at(40) })], [list("a", "r1", ...open)]);
add("an older turn still at work", [run(1, "waiting"), run(2, "completed")], [list("a", "r1", ...open), list("b", "r2", ...open)]);
add("sending, the turn over", [run(1, "completed")], [list("a", "r1", ...open)], { sending: true });
add("sending, the turn at work", [run(1, "running")], [list("a", "r1", ...open)], { sending: true });
add("sending, all done at work", [run(1, "running")], [list("a", "r1", ...done)], { sending: true });

const dir = mkdtempSync(join(tmpdir(), "composer-tasks-"));
try {
  writeFileSync(join(dir, "line.ts"), program);
  const web = await import(join(dir, "line.ts"));
  const expected = CASES.map((one) => {
    const turnItems = one.items.map((item) => ({ type: "todo_list", ...item }));
    if (one.limited) {
      const failed = one.runs.find((candidate) => candidate.id === one.limited);
      turnItems.push({
        type: "error",
        status: "failed",
        runId: failed.id,
        nodeId: failed.rootNodeId,
        ordinal: 100,
        id: "e",
        updatedAt: at(50),
        failure: { class: "usage_limit" },
      });
    }
    const shown = web.line({ runs: one.runs, turnItems, providerSessions: [], thread: {} }, one.sending);
    return { ...one, shown };
  });
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/composer_tasks.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
