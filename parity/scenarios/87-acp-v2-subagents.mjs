// A subagent of an ACP agent of version 2 across turns: it works on as a message
// takes the turn's place, ends in the next one, is given more once it is over,
// and Stop ends it.
import { join } from "node:path";

import { openThread, runIs, sendMessage } from "./shared/flows.mjs";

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
  title: "subagents of an ACP agent of version 2 across turns",
  priority: 2,
  model: { instanceId: "second", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { second: AGENT } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const said = async (words) => {
      await thread.waitFor((item) => JSON.stringify(item).includes(words), words);
      await t.settle(3000);
    };

    await sendMessage(t, threadId, "helper", "PARITY HELPER please");
    const counting = await thread.waitFor(runIs("running", 1), "the run that counts");
    await said("The helper counts.");
    await sendMessage(t, threadId, "carry", "PARITY CARRY on", {
      dispatchMode: { type: "steer_active", targetRunId: counting.event.payload.id },
    });
    await said("The helper is done.");
    await sendMessage(t, threadId, "more", "PARITY MORE please");
    await said("It counted again.");

    await sendMessage(t, threadId, "again", "PARITY HELPER once more");
    const running = await thread.waitFor(runIs("running", 3), "the run to stop");
    await t.settle(3000);
    await t.dispatch("stop", {
      type: "run.interrupt",
      commandId: t.id("stop"),
      threadId,
      runId: running.event.payload.id,
    });
    await thread.waitFor(runIs("interrupted", 3), "the run to be interrupted");
    await t.settle(3000);

    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
