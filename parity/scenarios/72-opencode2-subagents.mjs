// A subagent of OpenCode 2: its own thread below the one that called it, what
// it was told and what it did, a question of its own that the person answers
// in the calling thread, a message and a page it shows from inside a script, and
// its report on the call.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

const card = (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === "approval_request" &&
  item.event.payload.status === "waiting";

export default {
  title: "a subagent of opencode 2",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  // What talia does not offer yet of OpenCode 2; take each out as it is built.
  unbuilt: Object.fromEntries(
    [
      "supportsActiveSteering",
      "canReadThreadSnapshot",
      "canRollbackThread",
      "canForkThread",
      "canForkFromTurn",
      "providerCanRollbackConversation",
      "providerRollbackReturnsSnapshot",
      "providerCanReadConversationSnapshot",
      "canWaitForSubagents",
      "supportsBackgroundWait",
    ].map((key) => [key, "not built"]),
  ),
  agent: "opencode2",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: {
    // talia offers no feedback tool, so upstream's agents are offered none here.
    agentFeedback: { mode: "off" },
    providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2" } } },
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });

    await sendMessage(t, threadId, "first", "PARITY DELEGATE the look");
    const asked = await thread.waitFor(card, "the subagent's question");
    await t.settle();
    await t.dispatch("accept", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId: asked.event.payload.requestId,
      decision: "accept",
    });
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await thread.close();

    const projection = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    for (const subagent of projection?.subagents ?? []) {
      await t.call("the subagent's thread", "orchestration.getThreadProjection", {
        threadId: subagent.childThreadId,
      });
    }
    recordOpencode2(t);
  },
};
