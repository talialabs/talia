// What OpenCode does by itself after its turn, as when a background task has
// ended and it reads the result: a run of its own, and then the thread goes on
// with the next prompt. Also a prompt sent while nothing of it was taken yet.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "a background task of opencode ends",
  priority: 2,
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "first", "PARITY BACKGROUND task");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    // The task ends: OpenCode works with no prompt of anybody's.
    writeFileSync(join(dirname(t.project), "opencode.wake"), "");
    await turnEnds(thread, "completed", 2);
    await t.settle();

    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
  },
};
