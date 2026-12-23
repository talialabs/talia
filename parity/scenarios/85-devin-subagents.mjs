// Devin's subagents, one that ends in its turn and one that works on after it,
// a reply that a subagent's words come into, and a skill named with `$`.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const DEVIN = {
  driver: "acpRegistry",
  enabled: true,
  config: { source: "registry", agentId: "devin", commandPath: "devin" },
};

export default {
  title: "an ACP agent's subagents and skills (Devin)",
  priority: 2,
  agent: "devin",
  model: { instanceId: "devin", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { devin: DEVIN } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    // With its checkpoint: a message sent while that is taken is queued by one server and starts a
    // run on the other.
    const ends = async (run) => {
      await turnEnds(thread, "completed", run);
      const taken = (item) =>
        item.kind === "event" &&
        item.event.type === "checkpoint.captured" &&
        item.event.runId?.endsWith(`:ordinal:${run}`);
      await thread.waitFor(taken, `the checkpoint of run ${run}`);
      await t.settle();
    };
    await sendMessage(t, threadId, "crew", "PARITY CREW");
    await ends(1);
    await sendMessage(t, threadId, "skill", "please $review this, not $status");
    await ends(2);
    await sendMessage(t, threadId, "command", "$review the last change");
    await ends(3);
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
