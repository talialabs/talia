// Stop on one subagent, as the side pane sends it: Claude's own subagent is
// told to stop, and the turn that started it goes on.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "stop one subagent",
  priority: 1,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "an agent", "PARITY AGENT HOLD");
    const running = (item) => eventOf("subagent.updated")(item) && item.event.payload.status === "running";
    const agent = (await thread.waitFor(running, "the subagent at work")).event.payload;
    await t.settle();
    await t.dispatch("stop the subagent", {
      type: "subagent.stop",
      commandId: t.id("stop-subagent"),
      threadId,
      runId: agent.runId,
      subagentId: agent.id,
    });
    await turnEnds(thread, "completed", 1);
    await thread.close();
  },
};
