// What OpenCode 2 goes on with by itself. A subagent and a script outlast their
// turns; the report of each wakes the model, and what it says is a run of its
// own. A report that a running turn reads is shown there. A prompt that another
// client sends makes a run too. Then the thread goes on with the next prompt.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnIsKept } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

export default {
  title: "opencode 2 goes on by itself",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
  // What talia does not offer yet of OpenCode 2; take each out as it is built.
  unbuilt: Object.fromEntries(
    ["canWaitForSubagents", "supportsBackgroundWait"].map((key) => [key, "not built"]),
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
    const ended = async () => {
      runs += 1;
      await turnIsKept(thread, "completed", runs);
      await t.settle();
    };
    const wake = (word) => writeFileSync(join(dirname(t.project), "opencode2.wake"), word);

    await sendMessage(t, threadId, "subagent", "PARITY DELEGATE BACKGROUND");
    await ended();
    wake("subagent");
    await ended();

    await sendMessage(t, threadId, "script", "PARITY SCRIPT BACKGROUND");
    await ended();
    wake("script");
    await ended();

    await sendMessage(t, threadId, "read", "PARITY SCRIPT BACKGROUND READ");
    await thread.waitFor(
      (item) => JSON.stringify(item).includes("It works on.") && JSON.stringify(item).includes(`ordinal:${runs + 1}`),
      "the reply so far",
    );
    await t.settle();
    wake("script");
    await ended();

    wake("other");
    await ended();

    await sendMessage(t, threadId, "after", "PARITY hello after");
    await ended();
    await thread.close();

    const projection = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    for (const subagent of projection?.subagents ?? []) {
      await t.call("the subagent's thread", "orchestration.getThreadProjection", {
        threadId: subagent.childThreadId,
      });
    }
    recordOpencode2(t);
  },
};
