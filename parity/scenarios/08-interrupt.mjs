// Stopping a turn that is running, then ending the session with thread.stop.
import { eventOf, openThread, sendMessage, turnEnds, turnIsKept } from "./shared/flows.mjs";

export default {
  title: "interrupt a turn",
  priority: 1,
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the turn that is stopped" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    const created = await thread.waitFor(eventOf("run.created"), "the run");
    await thread.waitFor((item) => JSON.stringify(item).includes("Holding until interrupted."), "the reply so far");
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 1);
    await sendMessage(t, threadId, "after", "PARITY hello again");
    // Without its checkpoint the records may be read before it is taken.
    await turnIsKept(thread, "completed", 2);
    await t.dispatch("stop", { type: "thread.stop", commandId: t.id("stop"), threadId });
    await thread.close();
  },
};
