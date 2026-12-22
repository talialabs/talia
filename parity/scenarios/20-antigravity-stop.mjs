// A message sent into a running turn, Stop, and the turn after it.
import { antigravity } from "./shared/antigravity.mjs";
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  ...antigravity,
  title: "steer and stop antigravity",
  priority: 2,
  // The session's writer and the turn's: Stop has something for both.
  racing: { "provider-session.updated": "written beside the events of the turn that Stop ends" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "steer", "PARITY STEER me");
    await thread.waitFor((item) => JSON.stringify(item).includes("First I look around."), "the reply so far");
    await t.settle();
    await sendMessage(t, threadId, "more", "look left");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 2,
      "the run",
    );
    await thread.waitFor((item) => JSON.stringify(item).includes("Holding until interrupted."), "the reply so far");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 2);
    await t.settle();
    await sendMessage(t, threadId, "after", "PARITY RECALL it");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
