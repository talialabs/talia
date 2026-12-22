// Subagents of OpenCode's task tool: each a thread of its own below the one
// that called it, with what it was told and what it said. What one asks is
// asked in the thread it works for.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

// The card, not the runtime request: it is the last of the records.
const card = (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === "approval_request" &&
  item.event.payload.status === "waiting";

export default {
  title: "subagents of opencode",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    await sendMessage(t, threadId, "first", "PARITY TASK for a helper");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    await sendMessage(t, threadId, "asking", "PARITY TASK ASKING for a helper");
    const asked = await thread.waitFor(card, "the helper's request");
    await t.settle();
    const { requestId } = asked.event.payload;
    await t.dispatch("accept", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId,
      decision: "accept",
    });
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await thread.close();
  },
};
