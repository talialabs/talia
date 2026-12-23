// Subagents of GitHub Copilot, an agent of the ACP Registry: each has a thread
// of its own with its words, calls, result and end, also one that fails after
// the turn that started it is over.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const COPILOT = {
  driver: "acpRegistry",
  enabled: true,
  config: { source: "local", commandPath: "copilot" },
};

export default {
  title: "an ACP agent's own subagents (Copilot)",
  priority: 2,
  agent: "copilot",
  model: { instanceId: "copilot", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { copilot: COPILOT } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const over = async (task, status) => {
      await thread.waitFor(
        (item) =>
          eventOf("subagent.updated")(item) &&
          item.event.payload.nativeTaskRef?.nativeId === task &&
          item.event.payload.status === status,
        `${task} to be ${status}`,
      );
      await t.settle();
    };

    await sendMessage(t, threadId, "first", "PARITY SUBS please");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    await sendMessage(t, threadId, "late", "PARITY LATE please");
    await turnEnds(thread, "completed", 2);
    await over("task-late", "failed");

    await thread.close();
    const projection = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    for (const subagent of projection?.subagents ?? []) {
      await t.call(`thread of ${subagent.nativeTaskRef.nativeId}`, "orchestration.getThreadProjection", {
        threadId: subagent.childThreadId,
      });
    }
  },
};
