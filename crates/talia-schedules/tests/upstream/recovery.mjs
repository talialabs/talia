// Leaves rows of `scheduled_tasks` as a stopped server would, starts upstream's
// ScheduledTaskService over the same database and writes down the rows it
// leaves. Run by regenerate.sh, on stdin, in upstream's apps/server:
//
//   node --input-type=module - <out.json> < recovery.mjs
//
// The rows come from upstream's own upsert; only the columns a run writes are
// then set by hand, as `markRunning` and `markCompleted` would.
import * as NodeFS from "node:fs";

import { EventId, ProjectId, ThreadId } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import { provideDeterministicTestRuntime } from "./testkit/DeterministicRuntime.ts";
import { makeThread } from "./testkit/PersistenceFixtures.ts";
import { makeScheduledTaskServiceLayer } from "./testkit/ScheduledTaskHarness.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import * as SqlitePersistence from "./src/persistence/Sqlite.ts";
import * as ScheduledTaskService from "./src/scheduledTasks/ScheduledTaskService.ts";

const [out] = process.argv.slice(2);

const hour = 3_600_000;
const at = (day, time) => `2026-05-${String(day).padStart(2, "0")}T${time}:00.000Z`;
const interval = { type: "interval", everyMs: hour };
const daily = { type: "fixed_time", timeOfDay: "09:00" };
const once = { type: "once", runAt: at(1, "09:00") };

const base = {
  title: "Morning report",
  prompt: "Summarise what changed.",
  enabled: true,
  projectId: "project-a",
  workspaceStrategy: { type: "root" },
  modelSelection: { instanceId: "codex", model: "gpt-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
};

// Each case: a task saved on 1 May at 08:00 and the run it was caught in.
const cases = [];
const caught = (name, schedule, started, extra = {}) =>
  cases.push({ name, schedule, started, ...extra });

for (const [kind, schedule, due] of [
  ["every", interval, at(1, "09:00")],
  ["daily", daily, at(1, "09:00")],
  ["once", once, at(1, "09:00")],
]) {
  caught(`${kind}-unsent`, schedule, due);
  caught(`${kind}-sent`, schedule, due, { receipts: ["scheduled"] });
  caught(`${kind}-asked`, schedule, due, { receipts: ["manual"] });
  caught(`${kind}-refused`, schedule, due, { receipts: ["scheduled"], status: "rejected" });
  caught(`${kind}-early`, schedule, at(1, "08:30"));
  caught(`${kind}-early-sent`, schedule, at(1, "08:30"), { receipts: ["manual"] });
  caught(`${kind}-off`, schedule, due, { columns: { enabled: 0, next_run_at: null } });
}
// An edit during the run already moved the slot on.
caught("every-moved", interval, at(1, "09:00"), {
  receipts: ["scheduled"],
  columns: { next_run_at: at(1, "11:00") },
});
caught("daily-moved", daily, at(1, "08:30"), { columns: { next_run_at: at(2, "09:00") } });
// Started yesterday, still running when today's slot came.
caught("daily-yesterday", daily, at(0 + 1, "07:00"));
// The first run of a continued task made its thread, and the binding was not written.
caught("first-bound", interval, at(1, "09:00"), {
  mode: "continue",
  receipts: ["scheduled"],
  command: "thread.create",
  thread: "made-1",
});
caught("first-bound-manual", interval, at(1, "08:30"), {
  mode: "continue",
  receipts: ["manual"],
  command: "thread.create",
  thread: "made-2",
});
caught("first-deleted", interval, at(1, "09:00"), {
  mode: "continue",
  receipts: ["scheduled"],
  command: "thread.create",
  thread: "made-3",
  deleted: true,
});
caught("first-edited", interval, at(1, "09:00"), {
  mode: "continue",
  receipts: ["scheduled"],
  command: "thread.create",
  thread: "made-4",
  columns: { updated_at: at(1, "09:01") },
});
caught("first-new-thread", interval, at(1, "09:00"), {
  receipts: ["scheduled"],
  command: "thread.create",
  thread: "made-5",
});
caught("broken", interval, at(1, "09:00"), { columns: { schedule_json: "{}" } });
// A turn whose end was still awaited.
caught("followed", interval, at(1, "09:00"), {
  mode: "continue",
  columns: {
    thread_id: "thread-1",
    last_run_status: "succeeded",
    next_run_at: at(1, "10:00"),
    run_count: 1,
    pending_outcome_thread_id: "thread-1",
    pending_outcome_message_id: "message-gone",
  },
});
caught("followed-without-thread", interval, at(1, "09:00"), {
  columns: {
    last_run_status: "succeeded",
    pending_outcome_thread_id: "thread-nobody",
    pending_outcome_message_id: "message-gone",
  },
});

const restarts = [
  { name: "soon", zone: "UTC", now: at(1, "09:05") },
  { name: "the next day", zone: "UTC", now: at(2, "09:05") },
  { name: "long after", zone: "Europe/Berlin", now: at(9, "12:00") },
  { name: "clock set back", zone: "UTC", now: at(1, "08:45") },
];

const settle = Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 300)));
const idle = { register: () => Effect.void };

const record = (restart) =>
  Effect.gen(function* () {
    const context = yield* Layer.build(SqlitePersistence.layerMemory);
    const sql = Context.get(context, SqlClient.SqlClient);
    const server = makeScheduledTaskServiceLayer({ sql, scheduler: idle });
    const receipts = [];
    const threads = [];

    yield* TestClock.setTime(Date.parse(at(1, "08:00")));
    yield* Effect.gen(function* () {
      const sink = yield* EventSink.EventSinkV2;
      const seed = (id, deleted) =>
        Effect.gen(function* () {
          const now = yield* DateTime.now;
          const threadId = ThreadId.make(id);
          yield* sink.write({
            events: [
              {
                id: EventId.make(`seed:${id}`),
                type: "thread.created",
                threadId,
                occurredAt: now,
                payload: makeThread(threadId, now, {
                  projectId: ProjectId.make("project-a"),
                  ...(deleted ? { deletedAt: now } : {}),
                }),
              },
            ],
          });
        });
      yield* seed("thread-1", false);
      const service = yield* ScheduledTaskService.ScheduledTaskService;
      for (const one of cases) {
        yield* service.upsert({
          ...base,
          commandId: one.name,
          schedule: one.schedule,
          threadMode: one.mode ?? "new_thread",
        });
        const id = `scheduled-task:${one.name}`;
        const set = {
          updated_at: one.started,
          last_run_at: one.started,
          last_run_status: "running",
          ...one.columns,
        };
        for (const [column, value] of Object.entries(set)) {
          yield* sql.unsafe(`UPDATE scheduled_tasks SET ${column} = ? WHERE task_id = ?`, [
            value,
            id,
          ]);
        }
        if (one.thread) {
          yield* seed(one.thread, one.deleted);
          threads.push(one.thread);
        }
        for (const trigger of one.receipts ?? []) {
          const receipt = {
            command_id: `scheduled-task:${id}:${Date.parse(one.started)}:${trigger}`,
            aggregate_kind: "thread",
            aggregate_id: one.thread ?? "thread-1",
            command_type: one.command ?? "message.dispatch",
            accepted_at: one.started,
            result_sequence: 1,
            status: one.status ?? "accepted",
            error: null,
          };
          yield* sql`INSERT INTO orchestration_command_receipts ${sql.insert(receipt)}`;
          receipts.push(receipt);
        }
      }
    }).pipe(Effect.provide(Layer.fresh(server)), Effect.scoped);

    const rows = sql`SELECT * FROM scheduled_tasks ORDER BY task_id`;
    const before = yield* rows;
    yield* TestClock.setTime(Date.parse(restart.now));
    const after = yield* Effect.gen(function* () {
      yield* settle;
      return yield* rows;
    }).pipe(
      Effect.provide(Layer.fresh(makeScheduledTaskServiceLayer({ sql, scheduler: idle }))),
      Effect.scoped,
    );
    const stored = yield* sql`SELECT * FROM orchestration_v2_projection_threads ORDER BY thread_id`;
    return { ...restart, receipts, threads: stored, before, after };
  });

const results = [];
for (const restart of restarts) {
  process.env.TZ = restart.zone;
  results.push(
    await Effect.runPromise(
      record(restart).pipe(
        Effect.scoped,
        Effect.provide(Logger.layer([])),
        provideDeterministicTestRuntime,
      ),
    ),
  );
}
NodeFS.writeFileSync(out, `${JSON.stringify(results, null, 1)}\n`);
console.log(`recovery: ${results.map((r) => `${r.name} ${r.before.length} rows`).join(", ")}`);
process.exit(0);
