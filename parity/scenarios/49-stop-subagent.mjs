// Stop on one subagent, as the side pane sends it: Claude's own subagent is
// told to stop, and the turn that started it goes on.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "stop one subagent",
  priority: 1,
  racing: {
    "provider-session.updated": "written by the session's own writer beside the events of the turn",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "an agent", "PARITY AGENT, PARITY HOLD");
    const running = (item) => eventOf("subagent.updated")(item) && item.event.payload.status === "running";
    const agent = (await thread.waitFor(running, "the subagent at work")).event.payload;
    await t.settle();
    const status = () => thread.items.filter(eventOf("subagent.updated")).at(-1).event.payload.status;
    if (status() !== "running") throw new Error(`the subagent ended before the Stop: ${status()}`);
    await t.dispatch("stop the subagent", {
      type: "subagent.stop",
      commandId: t.id("stop-subagent"),
      threadId,
      runId: agent.runId,
      subagentId: agent.id,
    });
    // Without this the agent may have ended by itself, and the Stop meant nothing.
    await t.claudeReceived((entry) => entry.control === "stop_task", "word to stop the subagent");
    await turnEnds(thread, "completed", 1);
    // The checkpoint of the run comes a while after it.
    await thread.waitFor((item) => eventOf("turn-item.updated")(item) && item.event.payload.type === "checkpoint", "the checkpoint");
    await t.settle();
    if (!["interrupted", "cancelled"].includes(status())) throw new Error(`the subagent was not stopped: ${status()}`);
    await thread.close();
  },
};
