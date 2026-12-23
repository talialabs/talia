// Runs upstream's `IdleCompactionService` over made-up threads with its clock in
// hand, and writes down what it sends, when, and what it reads. Everything here
// is invented.
//
//   . scripts/upstream-env.sh
//   node crates/talia-settlement/tests/upstream/idle.mjs
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { Contracts, DateTime, Deferred, Effect, Layer, load, Queue, run, Schema, Stream, TestClock } from "./lib.mjs";

const IdleCompactionService = await load("src/orchestration-v2/IdleCompactionService.ts");
const { OrchestratorV2 } = await load("src/orchestration-v2/Orchestrator.ts");
const { ProjectionStoreV2 } = await load("src/orchestration-v2/ProjectionStore.ts");
const { BackgroundCompactions } = await load("src/orchestration-v2/BackgroundCompactionService.ts");
const { ServerSettingsService } = await load("src/serverSettings.ts");
const { ScheduledTaskService } = await load("src/scheduledTasks/ScheduledTaskService.ts");

const NOW = Date.parse("2026-06-10T12:00:00.000Z");
const MINUTE = 60_000;
const at = (minutes = 0) => new Date(NOW + minutes * MINUTE).toISOString();

const selection = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
const thread = (over = {}) => ({
  id: "thread:idle",
  projectId: "project:idle",
  title: "Idle thread",
  createdBy: "user",
  creationSource: "web",
  providerInstanceId: "claudeAgent",
  modelSelection: selection,
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  activeProviderThreadId: "provider-thread:1",
  lineage: { rootThreadId: "thread:idle", parentThreadId: null, relationshipToParent: null },
  forkedFrom: null,
  createdAt: at(-1),
  updatedAt: at(),
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  lastVisitedAt: at(),
  deletedAt: null,
  ...over,
});
const theRun = (n = 1, over = {}) => ({
  id: `run:${n}`,
  threadId: "thread:idle",
  ordinal: n,
  providerInstanceId: "claudeAgent",
  modelSelection: selection,
  providerThreadId: "provider-thread:1",
  userMessageId: `message:${n}`,
  rootNodeId: `node:${n}`,
  activeAttemptId: null,
  status: "completed",
  requestedAt: at(-1),
  startedAt: at(-1),
  completedAt: at(),
  checkpointId: "checkpoint:1",
  contextHandoffId: null,
  ...over,
});
const message = (n = 1, over = {}) => ({
  id: `message:${n}`,
  threadId: "thread:idle",
  runId: `run:${n}`,
  nodeId: `node:${n}`,
  role: "user",
  text: "Explain this code",
  attachments: [],
  streaming: false,
  createdBy: "user",
  creationSource: "web",
  createdAt: at(-1),
  updatedAt: at(-1),
  ...over,
});
const providerThread = (over = {}) => ({
  id: "provider-thread:1",
  driver: "claudeAgent",
  providerInstanceId: "claudeAgent",
  providerSessionId: null,
  appThreadId: "thread:idle",
  ownerNodeId: "node:1",
  nativeThreadRef: null,
  nativeConversationHeadRef: null,
  status: "idle",
  firstRunOrdinal: 1,
  lastRunOrdinal: 1,
  handoffIds: [],
  forkedFrom: null,
  pendingBackgroundTasks: [],
  createdAt: at(-1),
  updatedAt: at(),
  ...over,
});
/** `expires` is minutes from now. */
const providerTurn = (expires = 10, usedTokens = 250_000, n = 1) => ({
  id: `provider-turn:${n}`,
  providerThreadId: "provider-thread:1",
  nodeId: `node:${n}`,
  runAttemptId: null,
  nativeTurnRef: null,
  ordinal: n,
  status: "completed",
  startedAt: at(-1),
  completedAt: at(),
  tokenUsage: {
    usedTokens,
    ...(expires === null ? {} : { promptCacheExpiresAt: at(expires) }),
    updatedAt: at(n - 1),
  },
});

const records = (over = {}) => ({
  thread: thread(),
  runs: [theRun()],
  messages: [message()],
  providerThreads: [providerThread()],
  providerTurns: [providerTurn()],
  runtimeRequests: [],
  turnItems: [],
  contextTransfers: [],
  ...over,
});

const task = (nextRunAt, over = {}) => ({
  id: "scheduled-task:1",
  enabled: true,
  threadId: "thread:idle",
  threadMode: "continue",
  nextRunAt,
  ...over,
});
const scheduled = { messages: [message(1, { scheduledTaskId: "scheduled-task:1" })] };

const complete = (n = 1) => ({ complete: n });
const advance = (minutes) => ({ advance: minutes });
const before = { idleCompaction: "beforeCacheExpires" };
const onReturn = { idleCompaction: "onReturn" };
const instance = (idleCompaction, over = {}) => ({
  providerInstances: {
    claudeAgent: { driver: "claudeAgent", enabled: true, config: { idleCompaction }, ...over },
  },
});
const waited = [complete(), advance(7), advance(2), advance(60)];

const cases = [
  { name: "waits-for-the-window", settings: before },
  { name: "window-already-open", settings: before, records: records({ providerTurns: [providerTurn(1)] }) },
  { name: "on-return", settings: onReturn },
  { name: "off", settings: { idleCompaction: "off" } },
  { name: "legacy-switch-on", settings: { compactIdleThreads: true } },
  { name: "legacy-mode", settings: { compactIdleThreads: "beforeCacheExpires" } },
  { name: "instance-says-before", settings: { ...onReturn, ...instance("beforeCacheExpires") } },
  { name: "instance-says-off", settings: { ...before, ...instance("off") } },
  { name: "instance-says-default", settings: { ...before, ...instance("default") } },
  { name: "instance-disabled", settings: { ...before, ...instance("default", { enabled: false }) } },
  {
    name: "project-disabled",
    settings: {
      ...before,
      projectSettingsOverrides: {
        "project:idle": { providerInstances: { claudeAgent: { enabled: false } } },
      },
    },
  },
  {
    name: "not-claude",
    settings: before,
    records: records({ thread: thread({ providerInstanceId: "codex" }) }),
  },
  { name: "small-context", settings: before, records: records({ providerTurns: [providerTurn(10, 150_000)] }) },
  { name: "cache-expired", settings: before, records: records({ providerTurns: [providerTurn(-1)] }) },
  { name: "cache-unknown", settings: before, records: records({ providerTurns: [providerTurn(null)] }) },
  {
    name: "capture-unsettled",
    settings: before,
    capture: true,
    records: records({ runs: [theRun(1, { checkpointId: null })] }),
  },
  {
    name: "no-checkpoint-settled",
    settings: before,
    records: records({ runs: [theRun(1, { checkpointId: null })] }),
  },
  { name: "task-after-the-cache", settings: onReturn, records: records(scheduled), task: task(at(30)) },
  { name: "task-before-the-cache-ends", settings: onReturn, records: records(scheduled), task: task(at(5)) },
  { name: "task-in-new-threads", settings: onReturn, records: records(scheduled), task: task(at(30), { threadMode: "new-thread" }) },
  { name: "task-turned-off", settings: onReturn, records: records(scheduled), task: task(at(30), { enabled: false }) },
  { name: "task-of-another-thread", settings: onReturn, records: records(scheduled), task: task(at(30), { threadId: "thread:other" }) },
  { name: "task-gone", settings: onReturn, records: records(scheduled), task: null },
  { name: "task-off-mode", settings: { idleCompaction: "off" }, records: records(scheduled), task: task(at(30)) },
  { name: "task-before-mode", settings: before, records: records(scheduled), task: task(at(30)) },
  {
    name: "newer-run-meanwhile",
    settings: before,
    steps: [
      complete(1),
      advance(1),
      {
        records: records({
          runs: [theRun(1), theRun(2)],
          messages: [message(1), message(2)],
          providerTurns: [providerTurn(), providerTurn(20, 250_000, 2)],
        }),
      },
      advance(9),
      advance(10),
      advance(30),
    ],
  },
  {
    name: "earlier-run-reports-again",
    settings: before,
    records: records({ runs: [theRun(1), theRun(2)], messages: [message(1), message(2)] }),
    steps: [complete(2), advance(1), complete(1), advance(8), advance(30)],
  },
  {
    name: "completes-twice",
    settings: before,
    steps: [complete(), advance(3), complete(), advance(10), advance(30)],
  },
  // A copy compacted in the background answers this /compact: it waits for one being made.
  {
    name: "waits-for-a-copy",
    settings: before,
    copy: true,
    steps: [complete(), advance(8), advance(1), { copyReady: true }, advance(60)],
  },
  {
    name: "copy-not-ready-when-the-cache-expires",
    settings: before,
    copy: true,
    steps: [complete(), advance(8), advance(3), { copyReady: true }, advance(60)],
  },
  {
    name: "settled-while-waiting",
    settings: before,
    steps: [
      complete(),
      advance(1),
      { records: records({ thread: thread({ settledOverride: "settled", settledAt: at(1) }) }) },
      advance(30),
    ],
  },
];

const codec = (schema) => Schema.decodeUnknownSync(Schema.toCodecJson(schema));
const decoders = {
  thread: codec(Contracts.OrchestrationV2AppThread),
  runs: codec(Contracts.OrchestrationV2Run),
  messages: codec(Contracts.OrchestrationV2ConversationMessage),
  providerThreads: codec(Contracts.OrchestrationV2ProviderThread),
  providerTurns: codec(Contracts.OrchestrationV2ProviderTurn),
  runtimeRequests: codec(Contracts.OrchestrationV2RuntimeRequest),
  turnItems: codec(Contracts.OrchestrationV2TurnItem),
  contextTransfers: codec(Contracts.OrchestrationV2ContextTransfer),
};
const decoded = (value) =>
  Object.fromEntries(
    Object.entries(value).map(([name, rows]) => [
      name,
      name === "thread" ? decoders.thread(rows) : rows.map((row) => decoders[name](row)),
    ]),
  );
const decodeSettings = codec(Contracts.ServerSettings);

const settle = Effect.forEach(Array.from({ length: 100 }), () => Effect.yieldNow, { discard: true });

async function record({ name, settings, records: given = records(), task: found, capture, copy, steps = waited }) {
  const sent = [];
  const reads = [];
  let current = decoded(given);
  const json = { records: given, steps };
  await run(
    Effect.gen(function* () {
      const events = yield* Queue.unbounded();
      // A copy that is still being made, until a step says it is ready.
      let held = copy === true ? yield* Deferred.make() : undefined;
      const elapsed = Effect.map(DateTime.now, (now) => DateTime.toEpochMillis(now) - NOW);
      const stubs = Layer.mergeAll(
        Layer.succeed(OrchestratorV2, {
          streamReactorEvents: () => Stream.fromQueue(events),
          hasUnsettledCheckpointCapture: () => Effect.succeed(capture === true),
          dispatch: (command) =>
            Effect.map(elapsed, (ms) => {
              sent.push({ ms, command });
            }),
        }),
        Layer.succeed(ProjectionStoreV2, {
          getThread: () => Effect.sync(() => current.thread),
          getMessagesById: (_, ids) =>
            Effect.sync(() => new Map(current.messages.filter((m) => ids.includes(m.id)).map((m) => [m.id, m]))),
          getThreadRecords: (_, fields, filter) =>
            Effect.sync(() => {
              reads.push([fields, filter]);
              return current;
            }),
        }),
        Layer.succeed(ServerSettingsService, {
          getSettings: Effect.succeed(decodeSettings(settings)),
        }),
        Layer.succeed(ScheduledTaskService, { findSettled: () => Effect.succeed(found ?? null) }),
        Layer.succeed(BackgroundCompactions, {
          settled: () =>
            Effect.suspend(() =>
              held === undefined ? Effect.succeed(false) : Deferred.await(held).pipe(Effect.as(true)),
            ),
        }),
      );
      yield* Effect.gen(function* () {
        yield* TestClock.setTime(NOW);
        const service = yield* IdleCompactionService.make;
        yield* service.start();
        for (const step of steps) {
          if (step.complete !== undefined) {
            const completed = current.runs.find((candidate) => candidate.ordinal === step.complete);
            yield* Queue.offer(events, { type: "run.updated", threadId: current.thread.id, payload: completed });
          } else if (step.records !== undefined) {
            current = decoded(step.records);
          } else if (step.copyReady !== undefined) {
            const ready = held;
            held = undefined;
            yield* Deferred.succeed(ready, undefined);
          } else {
            yield* settle;
            yield* TestClock.adjust(step.advance * MINUTE);
          }
          yield* settle;
        }
      }).pipe(Effect.scoped, Effect.provide(stubs));
    }).pipe(Effect.provide(TestClock.layer())),
  );
  return { name, settings, task: found ?? null, capture: capture === true, copy: copy === true, ...json, sent, reads };
}

const recorded = [];
for (const one of cases) recorded.push(await record(one));
const folder = NodePath.join(import.meta.dirname, "../fixtures");
NodeFS.writeFileSync(
  NodePath.join(folder, "idle.json"),
  `${JSON.stringify({ now: NOW, cases: recorded }, null, 1)}\n`,
);
for (const one of recorded) console.log(`${one.name}: ${one.sent.map((s) => s.ms / MINUTE).join(", ") || "-"}`);
process.exit(0);
