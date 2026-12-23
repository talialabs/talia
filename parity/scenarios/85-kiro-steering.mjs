// A message sent into a running turn of Kiro: queued with Kiro's own request
// and read in the turn that runs, or sent after it when Kiro drops it. Also a
// Stop right after a prompt, which Kiro would drop.
import { openThread, runIs, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "steering Kiro",
  priority: 2,
  agent: "kiro",
  model: { instanceId: "kiro", model: "default" },
  settings: {
    providerInstances: { kiro: { driver: "kiro", enabled: true, config: { binaryPath: "kiro" } } },
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const holding = async (run) => {
      await thread.waitFor(
        (item) => JSON.stringify(item).includes("Working.") && JSON.stringify(item).includes(`ordinal:${run}`),
        "the reply so far",
      );
      await t.settle();
    };
    const steered = async (name, words, run) => {
      await sendMessage(t, threadId, name, "PARITY HOLD please");
      await holding(run);
      await sendMessage(t, threadId, `${name}-steer`, words);
    };

    await steered("read", "and be quick", 1);
    await turnEnds(thread, "completed", 1);
    await t.settle();

    await steered("lost", "LOSE this one", 2);
    await turnEnds(thread, "completed", 2);
    await turnEnds(thread, "completed", 3);
    await t.settle();

    await sendMessage(t, threadId, "slow", "PARITY SLOW please");
    const running = await thread.waitFor(runIs("running", 4), "the fourth run");
    // The prompt is with Kiro, which has yet to show that it runs it.
    await thread.waitFor((item) => JSON.stringify(item).includes("Think it over"), "Kiro's plan");
    await t.settle();
    await t.dispatch("stop", {
      type: "run.interrupt",
      commandId: t.id("stop"),
      threadId,
      runId: running.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 4);
    await t.settle();

    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
