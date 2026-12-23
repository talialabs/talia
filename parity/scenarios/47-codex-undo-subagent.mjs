// A message is taken back while a subagent it started still works: the subagent
// is stopped first, and Codex forgets the turn after that.
import { eventOf, openThread, runIs, sendMessage, subagentsSettle, turnEnds } from "./shared/flows.mjs";

const why = "the end of the subagent is stored while the undo goes on";

export default {
  title: "undo while a codex subagent works",
  priority: 2,
  codex: true,
  racing: {
    "provider-session.updated": why,
    "provider-thread.updated": why,
    "provider-turn.updated": why,
    "node.updated": why,
    "subagent.updated": why,
    "turn-item.updated": why,
    "thread.settled": "written by its own reader of the events",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "plum", "The password is PLUM");
    await turnEnds(thread, "completed", 1);
    const captured = eventOf("checkpoint.captured");
    const after = (item) => captured(item) && item.event.payload.appRunOrdinal === 1;
    const { payload } = (await thread.waitFor(after, "the first checkpoint")).event;
    await t.settle();
    await sendMessage(t, threadId, "outlive", "PARITY OUTLIVE me");
    await turnEnds(thread, "completed", 2);
    await t.settle();
    const undone = thread.waitFor(runIs("rolled_back", 2), "the second run to be taken back");
    await t.dispatch("undo", {
      type: "checkpoint.rollback",
      commandId: t.id("undo"),
      threadId,
      scopeId: payload.scopeId,
      checkpointId: payload.id,
      restoreFiles: false,
    });
    await undone;
    await t.settle();
    // Here and not at the end: whether the stopped subagent's thread settles at once or
    // at this look is chance, and the recall's answer counts the event with it.
    await subagentsSettle(t);
    await sendMessage(t, threadId, "recall", "PARITY RECALL");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
  },
};
