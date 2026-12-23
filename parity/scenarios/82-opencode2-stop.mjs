// Stop with OpenCode 2 ends what runs beside the turn, whoever left it there: a
// shell, a script and a subagent of earlier turns. The next message is answered.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, runIs, sendMessage, turnIsKept } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

// Upstream against itself has another order each time.
const twoWriters = "Stop is told by the session's own writer and by the run's, each in its own order";

export default {
  title: "stop what opencode 2 left running",
  priority: 2,
  racing: Object.fromEntries(
    ["provider-session.updated", "provider-thread.updated", "node.updated", "turn-item.updated", "subagent.updated"].map(
      (type) => [type, twoWriters],
    ),
  ),
  agent: "opencode2",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: {
    // talia offers no feedback tool, so upstream's agents are offered none here.
    agentFeedback: { mode: "off" },
    providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2" } } },
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    let runs = 0;
    const ended = async (status = "completed") => {
      runs += 1;
      await turnIsKept(thread, status, runs);
      await t.settle();
    };
    for (const what of ["SHELL", "SCRIPT", "DELEGATE"]) {
      await sendMessage(t, threadId, what.toLowerCase(), `PARITY ${what} BACKGROUND`);
      await ended();
    }
    // The subagent begins after its caller's turn.
    writeFileSync(join(dirname(t.project), "opencode2.wake"), "begin");
    await new Promise((resolve) => setTimeout(resolve, 1500));
    await t.settle();
    await sendMessage(t, threadId, "hold", "PARITY HOLD");
    await thread.waitFor((item) => JSON.stringify(item).includes("Holding until interrupted."), "the reply so far");
    const run = await thread.waitFor(runIs("running", runs + 1), "the run to stop");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: run.event.payload.id,
    });
    await ended("interrupted");
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await ended();
    await thread.close();

    const whole = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    for (const subagent of whole?.subagents ?? []) {
      await t.call("the subagent's thread", "orchestration.getThreadProjection", {
        threadId: subagent.childThreadId,
      });
    }
    recordOpencode2(t);
  },
};
