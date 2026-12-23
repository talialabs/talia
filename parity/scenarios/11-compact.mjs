// A conversation is made shorter: by `/compact`, by Claude itself and by an
// attempt of Claude's that fails; and what a client sees of it that comes later.
import { createThread, eventOf, openThread, sendMessage, synchronized, threadPayload, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "compaction",
  priority: 1,
  // What fills the context window, which the redesign's meter shows and empties
  // at a compaction. The pinned app has no such key.
  adds: { breakdown: "the redesign records it with a turn's token usage (ClaudeAdapter.ts)" },
  async run(t) {
    await t.connect();
    const { projectId, threadId, thread } = await openThread(t);
    const turns = ["PARITY hello", "/compact", "PARITY COMPACT and go on", "PARITY COMPACT, PARITY REFUSED"];
    for (const [at, text] of turns.entries()) {
      await sendMessage(t, threadId, `message-${at + 1}`, text);
      await turnEnds(thread, "completed", at + 1);
      if (at === 0) await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
      await t.settle();
    }
    await thread.close();

    const emptyId = await createThread(t, projectId, { name: "empty" });
    const empty = await watchThread(t, emptyId, "an empty thread");
    await sendMessage(t, emptyId, "too-early", "/compact");
    await turnEnds(empty, "failed");
    await t.settle();
    await empty.close();

    const read = async (label) => {
      const again = await t.subscribe(`thread, ${label}`, "orchestration.subscribeThread", threadPayload(threadId));
      await again.waitFor(synchronized, "synchronized");
      await again.close();
      await t.call(`projection, ${label}`, "orchestration.getThreadProjection", { threadId });
    };
    await read("reloaded");
    await t.restart();
    await t.connect("reconnect");
    await read("after a restart");
  },
};
