// Claude over ACP: it is asked for version 2 of the protocol, and its `Agent`
// and `Task` calls are subagents.
import { join } from "node:path";

import { openThread, sendMessage, turnIsKept } from "./shared/flows.mjs";

const AGENT = {
  driver: "acpRegistry",
  displayName: "Claude over ACP",
  config: {
    source: "local",
    commandPath: join(import.meta.dirname, "../fake-acp2/claude-agent-acp"),
  },
};

export default {
  title: "Claude over ACP and its subagents",
  priority: 2,
  model: { instanceId: "claudeAcp", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { claudeAcp: AGENT } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    let turns = 0;
    const say = async (id, words) => {
      await sendMessage(t, threadId, id, words);
      await turnIsKept(thread, "completed", ++turns);
      await t.settle();
    };

    await say("tasks", "PARITY TASKS please");
    await say("after", "and after the tasks");

    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
