// Runs tasks through upstream's own ScheduledTaskService and writes down, per
// step, what it asked of the launch and of the thread, and the rows of
// `scheduled_tasks` afterwards. Run by regenerate.sh, on stdin, in upstream's
// apps/server:
//
//   node --input-type=module - <out.json> < runs.mjs
//
// The task service is real, over upstream's test harness. The launch of a new
// thread and the send into an existing one are replaced by replies the step
// names; a send also writes the run and the message a real one would leave, so
// that the service follows them as it would.
import * as NodeFS from "node:fs";

import {
  EventId,
  MessageId,
  OrchestrationV2ConversationMessage,
  OrchestrationV2Run,
  OrchestrationV2TurnItem,
  ProjectId,
  RunId,
  ThreadId,
  TurnItemId,
} from "@t3tools/contracts";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Logger from "effect/Logger";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import { provideDeterministicTestRuntime } from "./testkit/DeterministicRuntime.ts";
import { makeMessage, makeRun, makeThread } from "./testkit/PersistenceFixtures.ts";
import {
  makeScheduledTaskServiceLayer,
  makeStubLaunchResult,
} from "./testkit/ScheduledTaskHarness.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import * as ScheduledTaskService from "./src/scheduledTasks/ScheduledTaskService.ts";

const [out] = process.argv.slice(2);

const hour = 3_600_000;
const base = {
  title: "Morning report",
  prompt: "Summarise what changed.",
  enabled: true,
  schedule: { type: "interval", everyMs: hour },
  projectId: "project-a",
  workspaceStrategy: { type: "root" },
  modelSelection: { instanceId: "codex", model: "gpt-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
};
const at = (day, time) => `2026-05-${String(day).padStart(2, "0")}T${time}:00.000Z`;
const id = (name) => `scheduled-task:${name}`;
const save = (name, extra = {}, when) => ({
  op: "upsert",
  input: { commandId: name, ...base, ...extra },
  at: when,
});
const tick = (when, reply = {}) => ({ op: "tick", at: when, ...reply });
const runNow = (name, when, reply = {}) => ({ op: "runNow", id: id(name), at: when, ...reply });
const finish = (name, fired, status, when) => ({
  op: "finish",
  id: id(name),
  fired,
  status,
  at: when,
});
const hold = (name, fired, when) => ({ op: "finish", id: id(name), fired, held: true, at: when });
const pause = (name, when) => ({
  op: "setEnabled",
  input: { id: id(name), enabled: false },
  at: when,
});
// The prompt the timed or manual run at `when` sends.
const fired = (name, when, trigger = "scheduled") =>
  `scheduled-task-message:${id(name)}:${Date.parse(when)}:${trigger}`;
// Writes the turn item of a steered prompt as read.
const read = (fired, when) => ({ op: "read", fired, at: when });
// Only time passes.
const later = (when) => ({ op: "advance", at: when });
const launched = (thread) => ({ launch: { thread } });
const launchFails = (error) => ({ launch: { error } });
const sent = (delivery) => ({ send: { delivery } });
const sendFails = (error) => ({ send: { error } });

const gated = { type: "existing_worktree", worktreePath: "/", branch: "main" };

const threads = [
  { id: "thread-1", projectId: "project-a" },
  { id: "thread-2", projectId: "project-a" },
  { id: "thread-new", projectId: "project-a" },
  { id: "thread-fresh", projectId: "project-a" },
];

const scenarios = [
  {
    name: "new threads",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("every", { threadMode: "new_thread" }),
      tick(at(1, "08:30")),
      tick(at(1, "09:00")),
      // Nothing is due again yet.
      tick(at(1, "09:00")),
      // Late: the next slot keeps the cadence.
      tick(at(1, "10:20")),
      // Run now starts a fresh interval.
      runNow("every", at(1, "10:40")),
      tick(at(1, "11:40"), launchFails("Could not create the worktree.")),
      // Several intervals late: one run.
      tick(at(1, "17:05")),
      pause("every", at(1, "17:10")),
      tick(at(2, "09:00")),
      runNow("every", at(2, "09:30")),
    ],
  },
  {
    name: "one time",
    zone: "Europe/Berlin",
    start: at(1, "08:00"),
    steps: [
      save("once", { schedule: { type: "once", runAt: at(1, "09:00") } }),
      tick(at(1, "09:00")),
      tick(at(1, "10:00")),
      save("fails", { schedule: { type: "once", runAt: at(2, "09:00") } }, at(1, "10:00")),
      tick(at(2, "09:01"), launchFails("No provider is signed in.")),
      tick(at(3, "09:00")),
    ],
  },
  {
    name: "missed",
    zone: "Europe/Berlin",
    start: at(1, "05:00"),
    steps: [
      save("daily", { schedule: { type: "fixed_time", timeOfDay: "09:00" } }),
      save("often", { schedule: { type: "interval", everyMs: hour } }),
      // Two days late, outside the grace of today's slot.
      tick(at(3, "12:00")),
      // Late within the grace.
      tick(at(4, "07:05")),
      // Two days late, within the grace of today's slot.
      tick(at(6, "07:09")),
    ],
  },
  {
    name: "first run binds",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("kept", { threadMode: "continue" }),
      tick(at(1, "09:00"), launched("thread-new")),
      tick(at(1, "10:00"), sent("started")),
      finish("kept", fired("kept", at(1, "10:00")), "completed", at(1, "10:05")),
      save("lost", { threadMode: "continue" }, at(1, "10:10")),
      // The thread is gone before the binding lands, so the task goes too.
      tick(at(1, "11:10"), { ...launched("thread-nobody"), ...sent("started") }),
      save("failed", { threadMode: "continue" }, at(1, "11:20")),
      tick(at(1, "12:20"), { ...launchFails("No such project."), ...sent("started") }),
    ],
  },
  {
    name: "queued behind a busy thread",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("bound", { threadId: "thread-1", sendMode: "queue" }),
      tick(at(1, "09:00"), sent("queued")),
      tick(at(1, "10:00")),
      hold("bound", fired("bound", at(1, "09:00")), at(1, "10:30")),
      tick(at(1, "11:00")),
      finish("bound", fired("bound", at(1, "09:00")), "running", at(1, "11:30")),
      finish("bound", fired("bound", at(1, "09:00")), "completed", at(1, "11:40")),
      tick(at(1, "12:00"), sent("queued")),
      finish("bound", fired("bound", at(1, "12:00")), "cancelled", at(1, "12:10")),
      tick(at(1, "13:00"), sendFails("The provider is turned off.")),
      runNow("bound", at(1, "13:10"), sent("queued")),
      // Run now does not look for the waiting copy.
      runNow("bound", at(1, "13:20"), sent("queued")),
    ],
  },
  {
    name: "how a turn ends",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("bound", { threadId: "thread-2" }),
      tick(at(1, "09:00"), sent("started")),
      finish("bound", fired("bound", at(1, "09:00")), "failed", at(1, "09:05")),
      tick(at(1, "10:00"), sent("started")),
      finish("bound", fired("bound", at(1, "10:00")), "interrupted", at(1, "10:05")),
      tick(at(1, "11:00"), sent("started")),
      finish("bound", fired("bound", at(1, "11:00")), "rolled_back", at(1, "11:05")),
      tick(at(1, "12:00"), sent("started")),
      finish("bound", fired("bound", at(1, "12:00")), "completed", at(1, "12:05")),
      save(
        "single",
        { threadId: "thread-2", schedule: { type: "once", runAt: at(1, "14:00") } },
        at(1, "12:10"),
      ),
      // The next run of "bound" is due as well.
      tick(at(1, "14:00"), sent("started")),
      // A one-time task whose turn completed is removed.
      finish("single", fired("single", at(1, "14:00")), "completed", at(1, "14:05")),
      save(
        "broken",
        { threadId: "thread-2", schedule: { type: "once", runAt: at(1, "16:00") } },
        at(1, "14:10"),
      ),
      pause("bound", at(1, "14:10")),
      tick(at(1, "16:00"), sent("started")),
      finish("broken", fired("broken", at(1, "16:00")), "failed", at(1, "16:05")),
    ],
  },
  {
    name: "steering",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("steers", { threadId: "thread-1", sendMode: "auto" }),
      tick(at(1, "09:00"), sent("started")),
      // Joins the turn that runs.
      tick(at(1, "10:00"), sent("started")),
      finish("steers", fired("steers", at(1, "10:00")), "completed", at(1, "10:05")),
      tick(at(1, "11:00"), sent("queued")),
      // No running turn would take the waiting copy, so it keeps waiting.
      tick(at(1, "12:00")),
      finish("steers", fired("steers", at(1, "11:00")), "completed", at(1, "12:05")),
    ],
  },
  {
    name: "steered prompts",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("steered", { threadId: "thread-1", sendMode: "auto" }),
      tick(at(1, "09:00"), sent("started")),
      tick(at(1, "10:00"), sent("steered")),
      // The agent has not read it, so no second copy is sent.
      tick(at(1, "11:00")),
      finish("steered", fired("steered", at(1, "09:00")), "completed", at(1, "11:05")),
      // Nothing came of it.
      later(at(1, "11:06")),
      tick(at(1, "12:00"), sent("started")),
      tick(at(1, "13:00"), sent("steered")),
      read(fired("steered", at(1, "13:00")), at(1, "13:05")),
      tick(at(1, "14:00"), sent("steered")),
      read(fired("steered", at(1, "14:00")), at(1, "14:05")),
      finish("steered", fired("steered", at(1, "12:00")), "completed", at(1, "14:10")),
    ],
  },
  {
    name: "gate scripts",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("passes", { workspaceStrategy: gated, gateScript: "exit 0", threadMode: "new_thread" }),
      save("skips", { workspaceStrategy: gated, gateScript: "exit 1", threadMode: "new_thread" }),
      tick(at(1, "09:00")),
      // Run now does not ask the script.
      runNow("skips", at(1, "09:10")),
      tick(at(1, "10:10")),
    ],
  },
  {
    name: "fresh session",
    zone: "UTC",
    start: at(1, "08:00"),
    steps: [
      save("fresh", { threadId: "thread-fresh", threadMode: "fresh_session", sendMode: "auto" }),
      tick(at(1, "09:00"), sent("started")),
      finish("fresh", fired("fresh", at(1, "09:00")), "completed", at(1, "09:05")),
      tick(at(1, "10:00"), sent("queued")),
      tick(at(1, "11:00")),
    ],
  },
];

const errorOf = (cause) => {
  const failure = Cause.squash(cause);
  return { error: failure.message, ...(failure.taskId ? { taskId: failure.taskId } : {}) };
};
const encodeRun = Schema.encodeSync(OrchestrationV2Run);
const encodeMessage = Schema.encodeSync(OrchestrationV2ConversationMessage);
const encodeItem = Schema.encodeSync(OrchestrationV2TurnItem);
const settle = Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 150)));

const run = (scenario) => {
  let timer;
  let sink;
  let reply = {};
  let calls = [];
  const runs = new Map();
  const items = new Map();
  const ordinals = new Map();
  // The last run started on each thread, which a steer joins.
  const latest = new Map();

  const writeRun = (record, type, eventId) =>
    sink
      .write({
        events: [
          {
            id: EventId.make(eventId),
            type,
            threadId: record.threadId,
            runId: record.id,
            occurredAt: record.requestedAt,
            payload: record,
          },
        ],
      })
      .pipe(Effect.orDie);

  const layer = makeScheduledTaskServiceLayer({
    // The scripts of the scenarios say only how they exit.
    processRunner: {
      run: (input) =>
        Effect.succeed({
          code: Number(input.args[0].slice("exit ".length)),
          timedOut: false,
          stdout: "",
          stderr: "",
          stdoutTruncated: false,
          stderrTruncated: false,
        }),
    },
    scheduler: {
      register: (name, effect) =>
        Effect.sync(() => {
          if (name === "scheduled-tasks") timer = effect;
        }),
    },
    decorateLaunch: (real) => ({
      ...real,
      launch: (input) =>
        Effect.suspend(() => {
          calls.push({ launch: input });
          const wanted = reply.launch ?? { thread: "thread-new" };
          return wanted.error
            ? Effect.fail(new Error(wanted.error))
            : Effect.succeed(makeStubLaunchResult(ThreadId.make(wanted.thread), input));
        }),
    }),
    decorateThreadManagement: (real) => ({
      ...real,
      sendToThread: (input) =>
        Effect.gen(function* () {
          const wanted = reply.send;
          if (wanted === undefined || wanted.error) {
            calls.push({ send: input });
            return yield* Effect.fail(new Error(wanted?.error ?? "No reply was planned."));
          }
          const now = yield* DateTime.now;
          if (wanted.delivery === "steered") {
            const target = runs.get(latest.get(input.threadId));
            const message = makeMessage(input.threadId, MessageId.make(input.messageId), now, {
              role: "user",
              runId: target.id,
              text: input.text,
              scheduledTaskId: input.scheduledTaskId,
              createdBy: input.createdBy,
              creationSource: input.creationSource,
            });
            const item = {
              id: TurnItemId.make(`turn-item:message:${encodeURIComponent(input.messageId)}`),
              threadId: input.threadId,
              runId: target.id,
              nodeId: null,
              providerThreadId: null,
              providerTurnId: null,
              nativeItemRef: null,
              parentItemId: null,
              ordinal: items.size,
              status: "pending",
              title: null,
              startedAt: now,
              completedAt: null,
              updatedAt: now,
              type: "user_message",
              messageId: message.id,
              inputIntent: "steer",
              text: input.text,
              attachments: [],
              createdBy: input.createdBy,
              creationSource: input.creationSource,
            };
            items.set(input.messageId, item);
            calls.push({ send: input, message: encodeMessage(message), item: encodeItem(item) });
            yield* sink
              .write({
                events: [
                  {
                    id: EventId.make(`message:${input.messageId}`),
                    type: "message.updated",
                    threadId: input.threadId,
                    runId: target.id,
                    occurredAt: now,
                    payload: message,
                  },
                  {
                    id: EventId.make(`item:${input.messageId}`),
                    type: "turn-item.updated",
                    threadId: input.threadId,
                    runId: target.id,
                    occurredAt: now,
                    payload: item,
                  },
                ],
              })
              .pipe(Effect.orDie);
            return { delivery: "steered" };
          }
          const runId = RunId.make(`run:${input.messageId}`);
          const ordinal = (ordinals.get(input.threadId) ?? 0) + 1;
          ordinals.set(input.threadId, ordinal);
          const record = makeRun(input.threadId, runId, now, {
            userMessageId: input.messageId,
            status: wanted.delivery === "queued" ? "queued" : "running",
            ordinal,
          });
          const message = makeMessage(input.threadId, MessageId.make(input.messageId), now, {
            role: "user",
            runId,
            text: input.text,
            scheduledTaskId: input.scheduledTaskId,
            createdBy: input.createdBy,
            creationSource: input.creationSource,
          });
          runs.set(input.messageId, record);
          latest.set(input.threadId, input.messageId);
          calls.push({ send: input, run: encodeRun(record), message: encodeMessage(message) });
          yield* writeRun(record, "run.created", `created:${runId}`);
          yield* sink
            .write({
              events: [
                {
                  id: EventId.make(`message:${input.messageId}`),
                  type: "message.updated",
                  threadId: input.threadId,
                  runId,
                  occurredAt: now,
                  payload: message,
                },
              ],
            })
            .pipe(Effect.orDie);
          return { delivery: wanted.delivery };
        }),
    }),
  });

  return Effect.gen(function* () {
    yield* TestClock.setTime(Date.parse(scenario.start));
    sink = yield* EventSink.EventSinkV2;
    const sql = yield* SqlClient.SqlClient;
    for (const thread of threads) {
      const now = yield* DateTime.now;
      const threadId = ThreadId.make(thread.id);
      yield* sink.write({
        events: [
          {
            id: EventId.make(`seed:${thread.id}`),
            type: "thread.created",
            threadId,
            occurredAt: now,
            payload: makeThread(threadId, now, { projectId: ProjectId.make(thread.projectId) }),
          },
        ],
      });
    }
    const service = yield* ScheduledTaskService.ScheduledTaskService;
    const steps = [];
    for (const step of scenario.steps) {
      if (step.at) yield* TestClock.setTime(Date.parse(step.at));
      reply = { launch: step.launch, send: step.send };
      calls = [];
      let written;
      const call = {
        upsert: () => service.upsert(step.input),
        setEnabled: () => service.setEnabled(step.input),
        tick: () => timer,
        runNow: () => service.runNow({ id: step.id }),
        finish: () =>
          Effect.gen(function* () {
            const previous = runs.get(step.fired);
            const now = yield* DateTime.now;
            const record = {
              ...previous,
              ...(step.held
                ? { queueHeld: true }
                : {
                    status: step.status,
                    queueHeld: false,
                    startedAt: now,
                    completedAt: step.status === "running" ? null : now,
                  }),
            };
            runs.set(step.fired, record);
            written = encodeRun(record);
            yield* writeRun(record, "run.updated", `finish:${step.fired}:${now.epochMilliseconds}`);
          }),
        advance: () => Effect.void,
        read: () =>
          Effect.gen(function* () {
            const now = yield* DateTime.now;
            const item = {
              ...items.get(step.fired),
              status: "completed",
              completedAt: now,
              updatedAt: now,
            };
            items.set(step.fired, item);
            written = encodeItem(item);
            yield* sink
              .write({
                events: [
                  {
                    id: EventId.make(`read:${step.fired}`),
                    type: "turn-item.updated",
                    threadId: item.threadId,
                    runId: item.runId,
                    occurredAt: now,
                    payload: item,
                  },
                ],
              })
              .pipe(Effect.orDie);
          }),
      }[step.op]();
      const exit = yield* Effect.exit(call);
      // The runs and the watches go on beside the call.
      yield* settle;
      const answer = Exit.isSuccess(exit)
        ? step.op === "runNow"
          ? { dispatchFailed: exit.value.dispatchFailed }
          : null
        : errorOf(exit.cause);
      steps.push({
        ...step,
        answer,
        calls,
        ...(written === undefined ? {} : { written }),
        rows: yield* sql`SELECT * FROM scheduled_tasks ORDER BY task_id`,
      });
    }
    return { ...scenario, threads, steps };
  }).pipe(Effect.provide(layer));
};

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
console.log(`runs: ${results.map((r) => `${r.name} ${r.steps.length} steps`).join(", ")}`);
process.exit(0);
