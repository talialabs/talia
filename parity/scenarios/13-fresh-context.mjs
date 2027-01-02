// A message that starts a new conversation in the same thread, and one after it,
// whose answer is streamed a paragraph at a time.
import { openThread, sendMessage, turnIsKept } from "./shared/flows.mjs";

export default {
  title: "a fresh context",
  priority: 1,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const turns = [["PARITY hello"], ["PARITY hello", { freshContext: true }], ["PARITY PARAGRAPHS"]];
    for (const [at, [text, more = {}]] of turns.entries()) {
      await sendMessage(t, threadId, `message-${at + 1}`, text, more);
      await turnIsKept(thread, "completed", at + 1);
      await t.settle();
    }
    await thread.close();
    await t.call("projection", "orchestration.getThreadProjection", { threadId });
  },
};
