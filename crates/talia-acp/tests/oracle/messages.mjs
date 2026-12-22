// Runs upstream's ACP adapter on turns of protocol version 2 with whole
// messages, and records the items each turn ends with.
import { writeFileSync } from "node:fs";
import * as nodePath from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const { ProviderDriverKind, ProviderInstanceId, ProviderSessionId, ThreadId } =
  await bare("@t3tools/contracts");
const { resolveSelfInvocation } = await bare("@t3tools/shared/nodeRuntime");
const { makeAcpAdapter, AcpProviderCapabilities } = await load(
  "packages/provider-acp/src/server/adapter.ts",
);
const { makeFakeAcpRuntime, defaultAcpInitializeResult } = await load(
  "packages/provider-acp/src/testing.ts",
);
const AdapterHarness = await load("packages/provider-testing/src/adapterHarness.ts");

const whole = (sessionUpdate) => (messageId, content) => ({
  sessionUpdate,
  messageId,
  ...(content === undefined ? {} : { content }),
});
const chunk = (sessionUpdate) => (text, messageId) => ({
  sessionUpdate,
  ...(messageId === undefined ? {} : { messageId }),
  content: { type: "text", text },
});
const text = (value) => ({ type: "text", text: value });
const agent = whole("agent_message");
const thought = whole("agent_thought");
const user = whole("user_message");
const said = chunk("agent_message_chunk");
const thinking = chunk("agent_thought_chunk");

// "$PROMPT" stands for the content of the prompt as the agent got it.
const cases = {
  "a whole message": [agent("m1", [text("The reply.")])],
  "a whole thought and a whole message": [
    thought("t1", [text("Hm.")]),
    agent("m1", [text("Yes.")]),
  ],
  "blocks are joined": [
    agent("m1", [
      text("One"),
      { type: "resource_link", uri: "file:///a.txt", name: "a.txt" },
      { type: "image", mimeType: "image/png", data: "aGk=" },
    ]),
  ],
  "replaces what chunks of the message said": [
    said("stale", "answer"),
    thinking("Thinking", "thought"),
    agent("answer", [text("fresh ")]),
    thinking(" more", "thought"),
    said("tail", "answer"),
  ],
  "after a chunk of another message": [said("first", "a"), agent("b", [text("second")])],
  "after a chunk without an id": [said("first"), agent("b", [text("second")])],
  "null clears and no content keeps": [
    said("partial", "a"),
    agent("a", null),
    thought("t1", [text("kept")]),
    thought("t1"),
  ],
  "the prompt said back is not shown": [
    user("echo", "$PROMPT"),
    agent("m1", [text("Done.")]),
    user("echo", [text("changed")]),
  ],
  "a message of the user that is not the prompt": [
    user("u2", [text("From elsewhere")]),
    agent("m1", [text("Ok.")]),
  ],
  "the same message twice": [agent("m1", [text("A")]), agent("m1", [text("AB")])],
};

// With `followAgentWorkState`, as upstream has it for the agents of the registry:
// no message of the user is shown in a turn, whatever it says.
const following = {
  "the echo with something added": [
    user("echo", "$ANNOTATED"),
    agent("m1", [text("Done.")]),
  ],
  "a message of the user of the agent's own": [
    user("u2", [text("From elsewhere")]),
    said("Ok.", "m1"),
  ],
};
const idle = { sessionUpdate: "state_update", state: "idle", stopReason: "end_turn" };
const annotated = (prompt) =>
  prompt.map((block) => ({ ...block, annotations: { audience: ["user"] } }));

const run = (updates, follows) =>
  Effect.gen(function* () {
    const instanceId = ProviderInstanceId.make("acp-test");
    const adapter = yield* makeAcpAdapter({
      instanceId,
      selfInvocation: yield* resolveSelfInvocation(),
      ...(follows ? { continuationRequests: { offer: () => Effect.void } } : {}),
      flavor: {
        followAgentWorkState: follows,
        driver: ProviderDriverKind.make("acp-test"),
        capabilities: AcpProviderCapabilities,
        makeRuntime: (runtimeInput) =>
          Effect.gen(function* () {
            const fake = yield* makeFakeAcpRuntime({
              sessionId: "native-1",
              initializeResult: defaultAcpInitializeResult({ protocolVersion: 2 }),
              onPrompt: (payload, _options, controller) =>
                Effect.gen(function* () {
                  for (const update of follows ? [...updates, idle] : updates) {
                    const said =
                      update.content === "$PROMPT"
                        ? payload.prompt
                        : update.content === "$ANNOTATED"
                          ? annotated(payload.prompt)
                          : update.content;
                    yield* controller.emitSessionUpdate(
                      said === undefined ? update : { ...update, content: said },
                    );
                  }
                  return { stopReason: "end_turn" };
                }),
            });
            yield* Effect.addFinalizer(() => fake.controller.close());
            return fake.attach(runtimeInput);
          }),
      },
    });
    const harness = yield* AdapterHarness.open(adapter, {
      threadId: ThreadId.make("thread-acp-test"),
      providerSessionId: ProviderSessionId.make("provider-session-acp-test"),
      modelSelection: { instanceId, model: "default" },
      runtimeMode: "full-access",
      interactionMode: "default",
    });
    const thread = yield* harness.ensureThread();
    yield* thread.turn("go");
    // The last state of each item, in the order they appeared.
    const items = new Map();
    for (const event of harness.eventsOf("turn_item.updated")) {
      items.set(event.turnItem.id, event.turnItem);
    }
    return [...items.values()]
      .filter((item) => "text" in item)
      .map((item) => [item.type, item.text, item.status]);
  });

const layer = AdapterHarness.testLayer();
const recorded = [];
const all = [
  ...Object.entries(cases).map((one) => [...one, false]),
  ...Object.entries(following).map((one) => [...one, true]),
];
for (const [name, updates, follows] of all) {
  const items = await Effect.runPromise(
    run(updates, follows).pipe(Effect.scoped, Effect.provide(layer)),
  );
  recorded.push({ name, follows, updates, items });
}
writeFileSync(
  nodePath.join(crate, "tests/fixtures/messages.json"),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
process.exit(0);
