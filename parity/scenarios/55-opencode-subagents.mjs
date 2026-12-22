// Subagents of OpenCode's task tool: each a thread of its own below the one
// that called it, with what it was told and what it said. What one asks is
// asked in the thread it works for. Then the turn of one is taken back.
import { eventOf, openThread, runIs, sendMessage, turnEnds } from "./shared/flows.mjs";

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
    const captured = eventOf("checkpoint.captured");
    const after = (item) => captured(item) && item.event.payload.appRunOrdinal === 1;
    const { payload: checkpoint } = (await thread.waitFor(after, "the first checkpoint")).event;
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

    const undone = thread.waitFor(runIs("rolled_back", 2), "the second run to be taken back");
    await t.dispatch("undo", {
      type: "checkpoint.rollback",
      commandId: t.id("undo"),
      threadId,
      scopeId: checkpoint.scopeId,
      checkpointId: checkpoint.id,
      restoreFiles: false,
    });
    await undone;
    await t.settle();
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
  },
};
