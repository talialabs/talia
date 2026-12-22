// OpenCode is killed in the middle of a turn: the turn fails, and so does the
// one after it.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

/** The server the scripted opencode last started. */
const serving = (t) =>
  readFileSync(join(dirname(t.project), "opencode.log"), "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .findLast((entry) => entry.start).pid;

export default {
  title: "opencode dies in the middle of a turn",
  priority: 1,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    await thread.waitFor((item) => JSON.stringify(item).includes("Holding until interrupted."), "the reply so far");
    await t.settle();
    process.kill(serving(t), "SIGKILL");
    await turnEnds(thread, "failed", 1);
    await t.settle();
    // Upstream's session still has the dead server, so the next turn fails too.
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(thread, "failed", 2);
    await t.settle();
    await thread.close();
  },
};
