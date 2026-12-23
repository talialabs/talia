// Runs upstream's `BackgroundCompactionService` over made-up events, with a
// session that compacts as each case says, and writes down after every step
// what the session was asked and what the server holds. Everything here is
// invented.
//
//   . scripts/upstream-env.sh
//   node crates/talia-settlement/tests/upstream/background.mjs
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { Contracts, Effect, Layer, load, Option, Queue, run, Schema, Stream } from "./lib.mjs";

const Service = await load("src/orchestration-v2/BackgroundCompactionService.ts");
const { ProjectionStoreV2 } = await load("src/orchestration-v2/ProjectionStore.ts");
const { ProviderSessionManagerV2 } = await load("src/orchestration-v2/ProviderSessionManager.ts");
const { ServerSettingsService } = await load("src/serverSettings.ts");

const { ClaudeProviderCapabilities: capabilities } = await load(
  "src/orchestration-v2/Adapters/ClaudeAdapterSupport.ts",
);
const Deferred = await load("node_modules/effect/dist/Deferred.js");

const NOW = "2026-06-10T12:00:00.000Z";
const THREAD = "thread:background";
const selection = { instanceId: "claudeAgent", model: "claude-haiku-4-5" };
const otherSelection = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

const nativeRef = (nativeId) => ({ driver: "claudeAgent", nativeId, strength: "strong" });
const providerThread = (over = {}) => ({
  id: "provider-thread:1",
  driver: "claudeAgent",
  providerInstanceId: "claudeAgent",
  providerSessionId: "provider-session:1",
  appThreadId: THREAD,
  ownerNodeId: null,
  nativeThreadRef: nativeRef("native-source"),
  nativeConversationHeadRef: null,
  status: "idle",
  firstRunOrdinal: 1,
  lastRunOrdinal: 2,
  handoffIds: [],
  forkedFrom: null,
  pendingBackgroundTasks: [],
  createdAt: NOW,
  updatedAt: NOW,
  ...over,
});
const theRun = (n = 2, over = {}) => ({
  id: `run:${n}`,
  threadId: THREAD,
  ordinal: n,
  providerInstanceId: "claudeAgent",
  modelSelection: selection,
  providerThreadId: "provider-thread:1",
  userMessageId: `message:${n}`,
  rootNodeId: `node:${n}`,
  activeAttemptId: `attempt:${n}`,
  status: "running",
  requestedAt: NOW,
  startedAt: NOW,
  completedAt: null,
  checkpointId: null,
  contextHandoffId: null,
  ...over,
});
const attempt = (n = 2) => ({
  id: `attempt:${n}`,
  runId: `run:${n}`,
  attemptOrdinal: 1,
  rootNodeId: `node:${n}`,
  providerInstanceId: "claudeAgent",
  providerThreadId: "provider-thread:1",
  providerTurnId: "provider-turn:2",
  reason: "initial",
  status: "running",
  startedAt: NOW,
  completedAt: null,
});
const records = (over = {}) => ({
  runs: [theRun()],
  attempts: [attempt()],
  providerThreads: [providerThread()],
  ...over,
});

let events = 0;
const event = (type, payload, over = {}) => ({
  event: { id: `event:${++events}`, type, threadId: THREAD, occurredAt: NOW, ...over, payload },
});
/** The usage of the running turn. `limit` null leaves the point to the session. */
const usage = (used, { limit = 100_000, turn = 2, input, output, attempt: n = 2, run = true } = {}) =>
  event(
    "provider-turn.updated",
    {
      id: `provider-turn:${turn}`,
      providerThreadId: "provider-thread:1",
      nodeId: `node:${n}`,
      runAttemptId: `attempt:${n}`,
      nativeTurnRef: null,
      ordinal: turn,
      status: "running",
      startedAt: NOW,
      completedAt: null,
      tokenUsage: {
        usedTokens: used,
        ...(limit === null ? {} : { autoCompactThreshold: limit }),
        ...(input === undefined ? {} : { inputTokens: input }),
        ...(output === undefined ? {} : { outputTokens: output }),
        updatedAt: NOW,
      },
    },
    run ? { runId: `run:${n}` } : {},
  );
const turnOver = (turn = 2) =>
  event("provider-turn.updated", {
    id: `provider-turn:${turn}`,
    providerThreadId: "provider-thread:1",
    nodeId: `node:${turn}`,
    runAttemptId: `attempt:${turn}`,
    nativeTurnRef: null,
    ordinal: turn,
    status: "completed",
    startedAt: NOW,
    completedAt: NOW,
  });
const threadUpdated = (over) => event("provider-thread.updated", providerThread(over));
const session = (status, id = "provider-session:1") =>
  event("provider-session.updated", {
    id,
    driver: "claudeAgent",
    providerInstanceId: "claudeAgent",
    status,
    cwd: "/tmp/work",
    model: "claude-haiku-4-5",
    capabilities,
    createdAt: NOW,
    updatedAt: NOW,
    lastError: null,
  });
const detached = (id = "provider-session:1") =>
  event("provider-session.detached", { providerSessionId: id, detachedAt: NOW });
const compactionItem = (status = "running", turn = null) =>
  event("turn-item.updated", {
    id: "item:compaction",
    threadId: THREAD,
    runId: "run:2",
    nodeId: "node:2",
    providerThreadId: "provider-thread:1",
    providerTurnId: turn === null ? null : `provider-turn:${turn}`,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status,
    title: "Compacting context",
    startedAt: NOW,
    completedAt: status === "running" ? null : NOW,
    updatedAt: NOW,
    type: "compaction",
    driver: "claudeAgent",
  });

const wait = { wait: true };
const settle = Effect.forEach(Array.from({ length: 100 }), () => Effect.yieldNow, { discard: true });
const finish = (outcome) => ({ finish: outcome });
const change = (over) => ({ records: records(over) });
const setting = (on) => ({ settings: on });
const session_ = (over = {}) => ({ prepares: true, unpinned: false, threshold: null, ...over });

const due = usage(70_000);
const cases = [
  { name: "below-the-point", steps: [usage(60_000)] },
  { name: "near-the-point", steps: [usage(70_000), usage(80_000)] },
  { name: "point-unknown", steps: [usage(70_000, { limit: null })] },
  { name: "point-of-the-session", session: session_({ threshold: 100_000 }), steps: [usage(70_000, { limit: null }), usage(80_000, { limit: null })] },
  { name: "session-cannot", session: session_({ prepares: false }), steps: [due, usage(80_000), usage(90_000)] },
  { name: "session-cannot-point-unknown", session: session_({ prepares: false }), steps: [usage(70_000, { limit: null }), usage(80_000, { limit: null })] },
  { name: "session-cannot-then-changes", session: session_({ prepares: false }), steps: [due, { session: session_() }, usage(80_000), session("ready"), usage(90_000)] },
  { name: "setting-off", settings: false, steps: [due] },
  { name: "run-over", steps: [change({ runs: [theRun(2, { status: "completed", completedAt: NOW })] }), due] },
  { name: "another-attempt", steps: [change({ runs: [theRun(2, { activeAttemptId: "attempt:9" })] }), due] },
  { name: "run-of-the-attempt", steps: [usage(70_000, { run: false })] },
  { name: "turned-off-while-ready", steps: [due, setting(false), usage(80_000)] },
  { name: "turned-off-while-preparing", prepare: "wait", steps: [due, setting(false), finish("ok")] },
  { name: "turned-on-again", steps: [due, setting(false), setting(true), usage(80_000)] },
  { name: "finishes-later", prepare: "wait", steps: [due, usage(80_000), finish("ok")] },
  { name: "no-cut", prepare: "none", steps: [usage(70_000, { input: 70_000 }), usage(71_000, { input: 70_000 }), usage(72_000, { input: 71_000 })] },
  { name: "no-cut-totals-only", prepare: "none", steps: [usage(70_000), usage(70_500, { output: 500 }), usage(71_000, { output: 500 })] },
  { name: "no-cut-then-another-attempt", prepare: "none", steps: [due, change({ runs: [theRun(3)], attempts: [attempt(3)] }), usage(70_000, { attempt: 3, turn: 3 })] },
  { name: "failed", prepare: "fail", steps: [usage(70_000, { input: 70_000 }), usage(90_000, { input: 90_000 }), change({ runs: [theRun(3)], attempts: [attempt(3)] }), usage(90_000, { attempt: 3, turn: 3 })] },
  { name: "pinned-head", session: session_({ unpinned: true }), steps: [change({ providerThreads: [providerThread({ nativeConversationHeadRef: nativeRef("head") })] }), due, usage(80_000), threadUpdated({ nativeConversationHeadRef: nativeRef("head") }), usage(81_000), change({}), threadUpdated({}), usage(82_000)] },
  { name: "head-without-pinning", steps: [change({ providerThreads: [providerThread({ nativeConversationHeadRef: nativeRef("head") })] }), due] },
  { name: "head-pinned-later", session: session_({ unpinned: true }), steps: [due, threadUpdated({ nativeConversationHeadRef: nativeRef("head") })] },
  { name: "native-compaction-drops", steps: [due, compactionItem("running", 2), usage(80_000), turnOver(2), usage(80_000)] },
  { name: "native-compaction-of-no-turn", steps: [due, compactionItem("completed"), usage(80_000)] },
  { name: "failed-native-compaction", steps: [compactionItem("failed", 2), due] },
  { name: "run-interrupted", steps: [due, event("run.updated", theRun(2, { status: "interrupted", completedAt: NOW }))] },
  { name: "run-rolled-back", steps: [due, event("run.updated", theRun(2, { status: "rolled_back", completedAt: NOW }))] },
  { name: "run-completed-keeps", steps: [due, event("run.updated", theRun(2, { status: "completed", completedAt: NOW }))] },
  { name: "next-run-keeps", steps: [due, event("run.created", theRun(3))] },
  { name: "next-run-other-model", steps: [due, event("run.created", theRun(3, { modelSelection: otherSelection }))] },
  { name: "native-thread-moved", steps: [due, threadUpdated({ nativeThreadRef: nativeRef("native-other") })] },
  { name: "session-detached", steps: [due, detached()] },
  { name: "another-session-detached", steps: [due, detached("provider-session:9")] },
  { name: "session-stopped", steps: [due, session("stopped")] },
  { name: "session-ready-keeps", steps: [due, session("ready")] },
  { name: "dropped-while-preparing", prepare: "wait", steps: [due, detached(), finish("ok"), usage(80_000), finish("ok")] },
];

const codec = (schema) => Schema.decodeUnknownSync(Schema.toCodecJson(schema));
const decodeEvent = codec(Contracts.OrchestrationV2DomainEvent);
const decoders = {
  runs: codec(Contracts.OrchestrationV2Run),
  attempts: codec(Contracts.OrchestrationV2RunAttempt),
  providerThreads: codec(Contracts.OrchestrationV2ProviderThread),
};
const decoded = (value) =>
  Object.fromEntries(
    Object.entries(value).map(([name, rows]) => [name, rows.map((row) => decoders[name](row))]),
  );

async function record({ name, steps, settings = true, prepare = "ok", session: given = session_() }) {
  let current = decoded(records());
  let how = given;
  let enabled = settings;
  let asked = [];
  let gets = 0;
  let copies = 0;
  const waiting = [];
  const observed = [];
  await run(
    Effect.gen(function* () {
      const queue = yield* Queue.unbounded();
      const changes = yield* Queue.unbounded();
      const copy = () => {
        copies++;
        return {
          nativeThreadId: `copy:${copies}`,
          sourceNativeThreadId: "native-source",
          cutPoint: "cut",
          afterTokenCount: 8_000,
        };
      };
      const outcome = (what) =>
        what === "fail"
          ? Effect.fail(new Error("the agent did not compact"))
          : Effect.sync(() => (what === "none" ? null : copy()));
      const prepareCompaction = () =>
        Effect.suspend(() => {
          asked.push("prepare");
          if (prepare !== "wait") return outcome(prepare);
          return Effect.gen(function* () {
            const released = yield* Deferred.make();
            waiting.push(released);
            const what = yield* Deferred.await(released).pipe(
              Effect.onInterrupt(() => Effect.sync(() => asked.push("cancelled"))),
            );
            return yield* outcome(what);
          });
        });
      const runtime = () => ({
        compactionRequiresUnpinnedHead: how.unpinned,
        compactionThreshold: () => Effect.succeed(how.threshold ?? undefined),
        discardPreparedCompaction: (prepared) =>
          Effect.sync(() => asked.push(`discard ${prepared.nativeThreadId}`)),
        applyPreparedCompaction: () => Effect.succeed(null),
        ...(how.prepares ? { prepareCompaction } : {}),
      });
      const stubs = Layer.mergeAll(
        Layer.succeed(ProjectionStoreV2, {
          getRun: (_, id) => Effect.sync(() => current.runs.find((row) => row.id === id)),
          getThreadRecords: () => Effect.sync(() => current),
        }),
        Layer.succeed(ProviderSessionManagerV2, {
          get: () => Effect.sync(() => (gets++, Option.some(runtime()))),
        }),
        Layer.succeed(ServerSettingsService, {
          streamChanges: Stream.fromQueue(changes),
          getSettings: Effect.sync(() => ({ backgroundCompactionEnabled: enabled })),
        }),
        Service.layer,
      );
      yield* Effect.gen(function* () {
        const service = yield* Service.make;
        const held = yield* Service.BackgroundCompactions;
        yield* service.start(Stream.fromQueue(queue));
        yield* settle;
        for (const step of steps) {
          if (step.event !== undefined) {
            yield* Queue.offer(queue, decodeEvent(step.event));
          } else if (step.records !== undefined) {
            current = decoded(step.records);
          } else if (step.session !== undefined) {
            how = step.session;
          } else if (step.settings !== undefined) {
            enabled = step.settings;
            yield* Queue.offer(changes, { backgroundCompactionEnabled: enabled });
          } else {
            const released = waiting.pop();
            if (released !== undefined) yield* Deferred.succeed(released, step.finish);
          }
          yield* settle;
          const ready = yield* held.ready("provider-thread:1");
          observed.push({
            asked: asked.sort(),
            gets,
            held: yield* held.has("provider-thread:1"),
            ready: ready?.prepared.nativeThreadId ?? null,
          });
          asked = [];
        }
      }).pipe(Effect.scoped, Effect.provide(stubs));
    }),
  );
  return { name, settings, prepare, session: given, steps, observed };
}

const recorded = [];
for (const one of cases) recorded.push(await record(one));
const folder = NodePath.join(import.meta.dirname, "../fixtures");
NodeFS.writeFileSync(
  NodePath.join(folder, "background.json"),
  `${JSON.stringify({ records: records(), cases: recorded }, null, 1)}\n`,
);
for (const one of recorded) {
  const asked = one.observed.map((step) => step.asked.join("+") || "-").join(" | ");
  console.log(`${one.name}: ${asked}`);
}
process.exit(0);
