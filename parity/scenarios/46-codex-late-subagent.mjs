// A subagent of Codex that ends after its turn: Codex does not say so to the
// turn, so the server asks for one that reads the result.
import { openThread, sendMessage, subagentsSettle, turnEnds } from "./shared/flows.mjs";

const why = "the end of the subagent is stored while the turn it asks for starts";

export default {
  title: "a codex subagent that ends after its turn",
  priority: 1,
  codex: true,
  racing: {
    "provider-session.updated": why,
    "provider-thread.updated": why,
    "provider-turn.updated": why,
    "node.updated": why,
    "subagent.updated": why,
    "turn-item.updated": why,
    "thread.settled": "written by its own reader of the events",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "outlive", "PARITY OUTLIVE me");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    t.releaseCodex();
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await subagentsSettle(t);
    await thread.close();
  },
};
