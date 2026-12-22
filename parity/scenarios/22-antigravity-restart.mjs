// The server restarts under a conversation with Antigravity, which goes on.
import { antigravity } from "./shared/antigravity.mjs";
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  ...antigravity,
  title: "restart under antigravity",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "before", "PARITY hello before");
    await turnEnds(thread, "completed", 1);
    await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await t.settle();
    await thread.close();
    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY RECALL it");
    await turnEnds(again, "completed", 2);
    await again.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await t.settle();
    await again.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
