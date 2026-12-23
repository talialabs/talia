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
  // The reply to the task's result is mostly stored all at once, when the run
  // that takes it is there. Upstream's writer then keeps two or three of the
  // three writes of its end, by how busy the machine is: against itself it
  // differed in two of four runs.
  uncounted: "upstream's writer drops a write that a later one of the same thing overtook while both waited",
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
