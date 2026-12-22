// Stop on an Antigravity turn that is held open for a command. Its prompt is
// answered, so there is nothing to cancel but what `agy` still runs: it is told
// all the same. The next message starts it anew.
import { antigravity } from "./shared/antigravity.mjs";
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  ...antigravity,
  title: "stop an antigravity turn held by a command",
  priority: 2,
  // The session's writer and the turn's: Stop has something for both.
  racing: { "provider-session.updated": "written beside the events of the turn that Stop ends" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "command", "PARITY LATER please");
    const created = await thread.waitFor(eventOf("run.created"), "the run");
    await thread.waitFor((item) => JSON.stringify(item).includes("It runs in the background."), "the reply so far");
    await t.settle(5000);
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 1);
    await t.claudeReceived((entry) => entry.method === "session/cancel", "the cancel");
    await t.settle();
    await sendMessage(t, threadId, "after", "PARITY RECALL it");
    await turnEnds(thread, "completed", 2);
    // The checkpoint of the turn is taken after it, when the server gets to it.
    await thread.waitFor(
      (item) => eventOf("checkpoint.captured")(item) && item.event.payload.appRunOrdinal === 2,
      "the checkpoint",
    );
    await t.settle();
    await thread.close();
  },
};
