// An ACP agent of version 2: terminals of its own, a command it leaves running
// behind its turn, work it takes up by itself, and a subagent in a session of
// its own.
import { join } from "node:path";

import { openThread, sendMessage, turnIsKept } from "./shared/flows.mjs";

const AGENT = {
  driver: "acpRegistry",
  displayName: "Version two",
  config: {
    source: "local",
    commandPath: process.execPath,
    commandArgs: [join(import.meta.dirname, "../fake-acp2/agent.mjs")],
  },
};

export default {
  title: "an ACP agent of version 2 and what it does by itself",
  priority: 2,
  model: { instanceId: "second", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { second: AGENT } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    let turns = 0;
    const say = async (id, words) => {
      await sendMessage(t, threadId, id, words);
      await turnIsKept(thread, "completed", ++turns);
      await t.settle();
    };

    await say("terminal", "PARITY TERMINAL please");
    await say("leave", "PARITY LEAVE please");
    await t.settle(4000);
    await say("after-leave", "and after that");
    await say("wake", "PARITY WAKE please");
    await turnIsKept(thread, "completed", ++turns);
    await t.settle();
    await say("child", "PARITY CHILD please");
    await t.settle(4000);
    await say("after-child", "and after the reader");

    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
