// Writes tests/fixtures/subagents.json: what upstream's Kiro adapter shows of a
// subagent that still works when its turn completes, and when a message takes
// the turn's place.
import * as fs from "node:fs";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Schema = await bare("effect/Schema");
const { ProviderInstanceId, ProviderSessionId, ThreadId } = await bare("@t3tools/contracts");
const { resolveSelfInvocation } = await bare("@t3tools/shared/nodeRuntime");
const { makeKiroAdapter } = await load("packages/provider-kiro/src/server/adapter.ts");
const { KiroSettings } = await load("packages/provider-kiro/src/settings.ts");
const { makeFakeAcpRuntime, defaultAcpInitializeResult } = await load(
  "packages/provider-acp/src/testing.ts",
);
const AdapterHarness = await load("packages/provider-testing/src/adapterHarness.ts");
const AcpSchema = await load("packages/effect-acp/src/schema.ts");

const decoded = Schema.decodeUnknownSync(AcpSchema.SessionUpdate);
const subtask = (kind) => ({ kiro: { agentSubtaskId: "sub-1", ...(kind ? { kind } : {}) } });
const invoke = (sessionUpdate, more) => ({
  sessionUpdate,
  toolCallId: "call-1",
  _meta: subtask("agent-subtask"),
  ...more,
});
const starts = invoke("tool_call", {
  title: "invoke_sub_agent",
  kind: "other",
  status: "in_progress",
  rawInput: { name: "reader", prompt: "Read the notes." },
});
const says = (text) => ({
  sessionUpdate: "agent_message_chunk",
  messageId: "m1",
  content: { type: "text", text },
  _meta: subtask(),
});
const ends = invoke("tool_call_update", { status: "completed", rawOutput: "Found it." });

// Each turn: what the agent says in it, whether a message takes its place, and
// what it says after that and before its answer.
const cases = [
  { name: "completed", turns: [{ updates: [starts, says("Looking. ")] }, { updates: [says("Still. "), ends] }] },
  { name: "replaced", turns: [{ updates: [starts, says("Looking. ")], replaced: true }, { updates: [says("Still. "), ends] }] },
  { name: "stopped", turns: [{ updates: [starts, says("Looking. ")], stopped: true }, { updates: [] }] },
];

const run = ({ turns }) =>
  Effect.gen(function* () {
    const instanceId = ProviderInstanceId.make("kiro");
    let turn = 0;
    let reached = Promise.withResolvers();
    let cancelled = Promise.withResolvers();
    const adapter = yield* makeKiroAdapter({
      instanceId,
      settings: Schema.decodeUnknownSync(KiroSettings)({}),
      environment: {},
      selfInvocation: yield* resolveSelfInvocation(),
      makeRuntime: (runtimeInput) =>
        Effect.gen(function* () {
          const fake = yield* makeFakeAcpRuntime({
            sessionId: "native-1",
            onCancel: () => Effect.sync(() => cancelled.resolve()),
            initializeResult: defaultAcpInitializeResult({ protocolVersion: 1 }),
            onPrompt: (_payload, _options, controller) =>
              Effect.gen(function* () {
                const { updates, replaced, stopped } = turns[turn++];
                for (const update of updates) yield* controller.emitSessionUpdate(decoded(update), "native-1");
                if (!replaced && !stopped) return { stopReason: "end_turn" };
                reached.resolve();
                yield* Effect.promise(() => cancelled.promise);
                return { stopReason: "cancelled" };
              }),
          });
          yield* Effect.addFinalizer(() => fake.controller.close());
          return fake.attach(runtimeInput);
        }),
    });
    const harness = yield* AdapterHarness.open(adapter, {
      threadId: ThreadId.make("thread-1"),
      providerSessionId: ProviderSessionId.make("session-1"),
      modelSelection: { instanceId, model: "auto" },
      runtimeMode: "full-access",
      interactionMode: "default",
      cwd: "/work",
    });
    const thread = yield* harness.ensureThread();
    const rest = Effect.promise(() => new Promise((done) => setTimeout(done, 450)));
    const subagents = new Map();
    const words = new Map();
    const seen = [];
    let after = 0;
    for (const { replaced, stopped } of turns) {
      reached = Promise.withResolvers();
      cancelled = Promise.withResolvers();
      const handle = yield* thread.startTurn("go");
      if (replaced || stopped) {
        yield* Effect.promise(() => reached.promise);
        yield* rest;
        yield* handle.interrupt({ requestRuntimeRestart: stopped === true });
      }
      const terminal = yield* handle.awaitTerminal();
      yield* rest;
      const events = harness.events();
      for (const event of events.slice(after)) {
        if (event.type === "subagent.updated") {
          subagents.set(event.subagent.id, [event.subagent.status, event.subagent.result]);
        }
        const item = event.type === "turn_item.updated" ? event.turnItem : undefined;
        if (item?.type === "assistant_message" && item.threadId !== "thread-1") words.set(item.id, item.text);
      }
      after = events.length;
      seen.push({ ended: terminal.status, subagents: [...subagents.values()], words: [...words.values()] });
    }
    return seen;
  });

const layer = AdapterHarness.testLayer();
const recorded = [];
for (const each of cases) {
  const seen = await Effect.runPromise(run(each).pipe(Effect.scoped, Effect.provide(layer)));
  recorded.push({ ...each, seen });
}
fs.writeFileSync(path.join(crate, "tests/fixtures/subagents.json"), `${JSON.stringify(recorded, null, 1)}\n`);
for (const { name, seen } of recorded) console.log(name, JSON.stringify(seen));
process.exit(0);
