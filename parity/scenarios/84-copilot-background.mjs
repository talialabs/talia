// What GitHub Copilot does beside a turn: an async shell holds its prompt and
// the turn ends when it says it is idle, a background agent that finishes wakes
// the thread, and after it compacted the instructions are said again.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const COPILOT = {
  driver: "acpRegistry",
  enabled: true,
  config: { source: "local", commandPath: "copilot" },
};

export default {
  title: "an ACP agent beside its turns (Copilot)",
  priority: 2,
  agent: "copilot",
  model: { instanceId: "copilot", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { copilot: COPILOT } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    let turns = 0;
    const say = async (id, words) => {
      await sendMessage(t, threadId, id, words);
      await turnEnds(thread, "completed", ++turns);
      await t.settle();
    };

    await say("first", "PARITY WHAT first");
    await say("held", "PARITY HOLD please");
    await say("after-held", "PARITY WHAT after the held prompt");
    await say("compact", "PARITY COMPACT please");
    await say("after-compaction", "PARITY WHAT after the compaction");
    await say("wake", "PARITY WAKE please");
    await turnEnds(thread, "completed", ++turns);
    await t.settle();

    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
