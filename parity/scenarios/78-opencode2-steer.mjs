// A message sent into a running turn of OpenCode 2: read in the execution that
// runs, or by one after it, which the turn waits for. Also what OpenCode was
// asked for it.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

export default {
  title: "steering opencode 2",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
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
    let waiting = 0;
    const steer = async (name, words, run) => {
      await sendMessage(t, threadId, name, words);
      waiting += 1;
      await thread.waitFor(
        (item) => JSON.stringify(item).includes("Waiting for more.") && JSON.stringify(item).includes(`ordinal:${run}`),
        "the reply so far",
      );
      await t.settle();
      await sendMessage(t, threadId, `${name}-steer`, "and be quick");
      await turnEnds(thread, "completed", run);
      await t.settle();
    };
    await steer("now", "PARITY WAIT for me", 1);
    await steer("later", "PARITY WAIT LATE for me", 2);
    await thread.close();
    recordOpencode2(t);
  },
};
