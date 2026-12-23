// A goal of OpenCode 2: the turn that sets it stays open from one execution to
// the next until the goal is reached. One that is paused without a word lets the
// turn go once OpenCode is asked. Then the goal is shown, paused and cleared.
import { openThread, sendMessage, turnIsKept } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

export default {
  title: "a goal of opencode 2",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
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
    const say = async (name, text) => {
      await sendMessage(t, threadId, name, text);
      runs += 1;
      await turnIsKept(thread, "completed", runs);
      await t.settle();
    };
    await say("goal", "/goal Write proof.txt");
    await say("quietly", "/goal Write it QUIETLY");
    await say("show", "/goal");
    await say("clear", "/goal clear");
    await say("after", "PARITY hello after");
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    recordOpencode2(t);
  },
};
