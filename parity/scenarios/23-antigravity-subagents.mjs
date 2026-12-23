// Subagents of Antigravity: each is shown as a thread and a task of its own,
// and none is left working when the turn that started it is over.
import { antigravity } from "./shared/antigravity.mjs";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  ...antigravity,
  title: "subagents on antigravity",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "agents", "PARITY AGENTS please");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await thread.close();
    const projection = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    const subagents = projection.value?.subagents ?? [];
    for (const [at, { childThreadId }] of subagents.entries()) {
      const label = `subagent ${at + 1}'s thread`;
      await t.call(label, "orchestration.getThreadProjection", { threadId: childThreadId });
      await t.call(`what the helpers of ${label} did`, "orchestration.getNativeChildWork", { threadId: childThreadId });
    }
    await t.call("helpers of the thread itself", "orchestration.getNativeChildWork", { threadId });
    await t.call("helpers of a thread that is not there", "orchestration.getNativeChildWork", { threadId: "parity-none" });
  },
};
