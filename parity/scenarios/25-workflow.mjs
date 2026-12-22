// A workflow Claude runs itself: its card with phases and agents, the script it
// ran, a thread per agent, and the person's Stop. The turn is held, so that no
// wake turn races with what the stop stores; the stop of a workflow that runs
// on by itself is in the replayed recordings and the browser walk.
import { eventOf, openThread, sendMessage, synchronized, threadPayload, turnEnds } from "./shared/flows.mjs";

export default {
  title: "workflow",
  priority: 2,
  racing: {
    "provider-session.updated": "written by the session's own writer beside the events of the workflow",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const stop = (label, subagentId) => t.call(label, "orchestration.stopWorkflow", { threadId, subagentId });
    await stop("stop of a workflow that is not there", t.id("nothing"));
    await sendMessage(t, threadId, "review", "PARITY WORKFLOW please, and PARITY HOLD");
    await thread.waitFor((item) => JSON.stringify(item).includes("The review runs in the background."), "the launch");
    await t.settle();
    const card = thread.items.findLast(
      (item) => eventOf("subagent.updated")(item) && item.event.payload.workflow !== undefined,
    ).event.payload;
    const { scriptPath } = card.workflow.runHandles;
    await t.call("its script", "orchestration.getWorkflowScript", { threadId, scriptPath });
    await stop("stop", card.id);
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await stop("stop of a workflow that ended", card.id);
    for (const [index, member] of card.workflow.agents.entries()) {
      const agent = await t.subscribe(`agent ${index}`, "orchestration.subscribeThread", threadPayload(member.childThreadId));
      await agent.waitFor(synchronized, "synchronized");
      await agent.close();
    }
    await thread.close();
  },
};
