// The tools older models of Codex have for their subagents: a wait for two, one
// that fails, one that is closed, and one that is opened and spoken to again.
import { openThread, sendMessage, subagentsSettle, turnEnds } from "./shared/flows.mjs";

export default {
  title: "the subagent tools of codex",
  priority: 1,
  codex: true,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const turns = [
      ["pair", "PARITY PAIR of them"],
      ["wreck", "PARITY WRECK one"],
      ["close", "PARITY CLOSE one"],
      ["reopen", "PARITY REOPEN it"],
    ];
    for (const [number, [name, text]] of turns.entries()) {
      await sendMessage(t, threadId, name, text);
      await turnEnds(thread, "completed", number + 1);
      await t.settle();
    }
    await subagentsSettle(t);
    await thread.close();
  },
};
