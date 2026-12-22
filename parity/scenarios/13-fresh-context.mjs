// A message that starts a new conversation in the same thread, and one after it.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "a fresh context",
  priority: 1,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const turns = [{}, { freshContext: true }, {}];
    for (const [at, more] of turns.entries()) {
      await sendMessage(t, threadId, `message-${at + 1}`, "PARITY hello", more);
      await turnEnds(thread, "completed", at + 1);
      if (at === 0) await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
      await t.settle();
    }
    await thread.close();
    await t.call("projection", "orchestration.getThreadProjection", { threadId });
  },
};
