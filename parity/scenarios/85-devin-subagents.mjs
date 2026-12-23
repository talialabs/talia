// Devin's subagents, one that ends in its turn and one that works on after it,
// a reply that a subagent's words come into, and a skill named with `$`.
import { DEVIN, runCompletes } from "./shared/devin.mjs";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "an ACP agent's subagents and skills (Devin)",
  priority: 2,
  agent: "devin",
  model: { instanceId: "devin", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { devin: DEVIN } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "crew", "PARITY CREW");
    await runCompletes(t, thread, 1);
    await sendMessage(t, threadId, "skill", "please $review this, not $status");
    await runCompletes(t, thread, 2);
    await sendMessage(t, threadId, "command", "$review the last change");
    await runCompletes(t, thread, 3);
    await sendMessage(t, threadId, "late", "PARITY LATE");
    await turnEnds(thread, "completed", 4);
    await thread.waitFor(
      (item) =>
        item.kind === "event" &&
        item.event.type === "subagent.updated" &&
        item.event.payload.status === "failed",
      "the end of the subagent that worked on",
    );
    await t.settle();
    await thread.close();
    await t.call("projection", "orchestration.getThreadProjection", { threadId });
  },
};
