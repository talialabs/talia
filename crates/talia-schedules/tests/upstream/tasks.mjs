// Runs saves, pauses and deletes through upstream's own ScheduledTaskService
// and writes down, per step, the answer and the rows of `scheduled_tasks`
// afterwards. Run by regenerate.sh, on stdin, in upstream's apps/server:
//
//   node --input-type=module - <out.json> < tasks.mjs
//
// The services are those of upstream's own test harness
// (`testkit/ScheduledTaskHarness.ts`): the real task service over the real
// orchestrator on an in-memory database. Nothing ticks, so nothing runs.
import * as NodeFS from "node:fs";

import { EventId, ProjectId, ThreadId } from "@t3tools/contracts";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Logger from "effect/Logger";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import { provideDeterministicTestRuntime } from "./testkit/DeterministicRuntime.ts";
import { makeThread } from "./testkit/PersistenceFixtures.ts";
import { makeScheduledTaskServiceLayer } from "./testkit/ScheduledTaskHarness.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import * as ScheduledTaskService from "./src/scheduledTasks/ScheduledTaskService.ts";

const [out] = process.argv.slice(2);

const base = {
  title: "Morning report",
  prompt: "Summarise what changed.",
  enabled: true,
  schedule: { type: "interval", everyMs: 3_600_000 },
  projectId: "project-a",
  workspaceStrategy: { type: "root" },
  modelSelection: { instanceId: "codex", model: "gpt-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
};
const task = (commandId, extra = {}) => ({ commandId, ...base, ...extra });
const upsert = (input, at) => ({ op: "upsert", input, at });
const toggle = (id, enabled, at) => ({ op: "setEnabled", input: { id, enabled }, at });
const id = (commandId) => `scheduled-task:${commandId}`;
const fixed = (timeOfDay, weekdays) => ({
  type: "fixed_time",
  timeOfDay,
  ...(weekdays === undefined ? {} : { weekdays }),
});
const once = (runAt) => ({ type: "once", runAt });

const threads = [
  { id: "thread-1", projectId: "project-a" },
  { id: "thread-2", projectId: "project-a" },
  { id: "thread-b", projectId: "project-b" },
  { id: "thread-archived", projectId: "project-a", archived: true },
  { id: "thread-deleted", projectId: "project-a", deleted: true },
];

const scenarios = [
  {
    name: "schedules",
    zone: "Europe/Berlin",
    start: "2026-03-28T08:00:00.000Z",
    steps: [
      upsert(task("interval")),
      upsert(task("short", { schedule: { type: "interval", everyMs: 60_000 } })),
      upsert(task("fixed", { schedule: fixed("02:30") })),
      upsert(task("weekdays", { schedule: fixed("9:05", [1, 3, 1]) })),
      upsert(task("once", { schedule: once("2026-03-29T02:30:00+02:00") })),
      upsert(task("past", { schedule: once("2026-03-28T07:59:59Z") })),
      upsert(task("past-off", { enabled: false, schedule: once("2026-03-28T07:00:00Z") })),
      toggle(id("past-off"), true),
      upsert(task("off", { enabled: false })),
      toggle(id("off"), true, "2026-03-28T08:10:00.000Z"),
      toggle(id("off"), true, "2026-03-28T08:20:00.000Z"),
      toggle(id("off"), false),
      toggle(id("nobody"), true),
      // A title edit keeps the pending run; the same time written otherwise too.
      upsert(task("interval", { title: "Renamed" }), "2026-03-28T08:30:00.000Z"),
      upsert(task("weekdays", { schedule: fixed("09:05", [3, 1]) })),
      upsert(task("interval", { schedule: { type: "interval", everyMs: 7_200_000 } })),
      // Past its time, an unchanged one-time task can still be edited.
      upsert(
        task("once", { title: "Late", schedule: once("2026-03-29T00:30:00Z") }),
        "2026-03-29T05:00:00.000Z",
      ),
      upsert(task("once", { schedule: once("2026-03-29T00:31:00Z") })),
      upsert(task("missing", { requireExisting: true })),
      upsert(task("interval", { requireExisting: true, prompt: "Again." })),
      { op: "delete", input: { id: id("short") } },
      { op: "delete", input: { id: id("short") } },
      { op: "list" },
    ],
  },
  {
    name: "destinations",
    zone: "America/New_York",
    start: "2026-10-31T12:00:00.000Z",
    steps: [
      upsert(task("gone", { threadId: "thread-gone" })),
      upsert(task("deleted", { threadId: "thread-deleted" })),
      upsert(task("archived", { threadId: "thread-archived" })),
      upsert(task("elsewhere", { threadId: "thread-b" })),
      upsert(task("new-anyway", { threadId: "thread-gone", threadMode: "new_thread" })),
      upsert(task("bound", { threadId: "thread-1", sendMode: "auto" })),
      upsert(task("fresh", { threadId: "thread-2", threadMode: "fresh_session" })),
      upsert(task("unbound-continue", { threadMode: "continue" })),
      // Saying nothing about thread, mode or send mode keeps them.
      upsert(task("bound", { title: "Still bound" })),
      upsert(task("bound", { sendMode: "queue" })),
      upsert(task("bound", { unbindThread: true })),
      upsert(task("bound", { threadId: "thread-2" })),
      upsert(task("bound", { threadMode: "new_thread" })),
      upsert(task("plain")),
      upsert(task("plain", { threadId: "thread-1" })),
      // Moving the task to another project leaves the thread.
      upsert(task("plain", { projectId: "project-b" })),
      upsert(task("fresh", { gateScript: "test -f ready" })),
      upsert(task("fresh", { title: "Gated still" })),
      upsert(task("fresh", { gateScript: null })),
      upsert(task("bound-b", { projectId: "project-b", threadId: "thread-b" })),
      upsert(task("bound-b2", { projectId: "project-b", threadId: "thread-b" })),
      { op: "deleteForThread", threadId: "thread-b" },
      { op: "deleteForThread", threadId: "thread-nobody" },
      upsert(task("provenance", { createdBy: "agent", creationSource: "mcp" })),
      upsert(task("provenance", { createdBy: "user" })),
      upsert(task("chosen", { id: "my-task" })),
      upsert(
        task("strategy", {
          workspaceStrategy: { type: "worktree", baseRef: "main", startFromOrigin: true },
        }),
      ),
      upsert(
        task("existing", {
          workspaceStrategy: {
            type: "existing_worktree",
            worktreePath: "/work/tree",
            branch: "feature",
          },
          modelSelection: {
            instanceId: "codex",
            model: "gpt-5",
            options: [{ id: "reasoningEffort", value: "high" }],
          },
          runtimeMode: "approval-required",
          interactionMode: "plan",
        }),
      ),
    ],
  },
];

const errorOf = (cause) => {
  const failure = Cause.squash(cause);
  return { error: failure.message, ...(failure.taskId ? { taskId: failure.taskId } : {}) };
};

const rows = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  return yield* sql`SELECT * FROM scheduled_tasks ORDER BY task_id`;
});

const seed = (thread) =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const now = yield* DateTime.now;
    const threadId = ThreadId.make(thread.id);
    yield* sink.write({
      events: [
        {
          id: EventId.make(`seed:${thread.id}`),
          type: "thread.created",
          threadId,
          occurredAt: now,
          payload: makeThread(threadId, now, {
            projectId: ProjectId.make(thread.projectId),
            ...(thread.archived ? { archivedAt: now } : {}),
            ...(thread.deleted ? { deletedAt: now } : {}),
          }),
        },
      ],
    });
  });

const run = (scenario) =>
  Effect.gen(function* () {
    yield* TestClock.setTime(Date.parse(scenario.start));
    for (const thread of threads) yield* seed(thread);
    const service = yield* ScheduledTaskService.ScheduledTaskService;
    const steps = [];
    for (const step of scenario.steps) {
      if (step.at) yield* TestClock.setTime(Date.parse(step.at));
      const call = {
        upsert: () => service.upsert(step.input),
        setEnabled: () => service.setEnabled(step.input),
        delete: () => service.delete(step.input),
        deleteForThread: () => service.deleteForThread(ThreadId.make(step.threadId)),
        list: () => service.list(),
      }[step.op]();
      const exit = yield* Effect.exit(call);
      const answer = Exit.isSuccess(exit) ? (exit.value ?? null) : errorOf(exit.cause);
      steps.push({ ...step, answer, rows: yield* rows });
    }
    return { ...scenario, threads, steps };
  }).pipe(
    Effect.provide(
      makeScheduledTaskServiceLayer({ scheduler: { register: () => Effect.void } }),
    ),
  );

const results = [];
for (const scenario of scenarios) {
  process.env.TZ = scenario.zone;
  results.push(
    await Effect.runPromise(
      run(scenario).pipe(
        Effect.scoped,
        Effect.provide(Logger.layer([])),
        provideDeterministicTestRuntime,
      ),
    ),
  );
}
NodeFS.writeFileSync(out, `${JSON.stringify(results, null, 1)}\n`);
console.log(`tasks: ${results.map((r) => `${r.name} ${r.steps.length} steps`).join(", ")}`);
