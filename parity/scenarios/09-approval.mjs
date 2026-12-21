// A tool that needs permission: asked, allowed once, asked again, refused.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const pending = (seen) => (item) =>
  item.kind === "event" &&
  item.event.type === "runtime-request.updated" &&
  item.event.payload.status === "pending" &&
  !seen.has(item.event.payload.id);

export default {
  title: "approval",
  priority: 1,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const seen = new Set();
    for (const [index, decision] of ["accept", "decline"].entries()) {
      await sendMessage(t, threadId, decision, `PARITY TOOL, to ${decision}`);
      const asked = await thread.waitFor(pending(seen), "a permission request");
      seen.add(asked.event.payload.id);
      await t.dispatch(`${decision} the tool`, {
        type: "runtime-request.respond",
        commandId: t.id(decision),
        threadId,
        requestId: asked.event.payload.id,
        decision,
      });
      await turnEnds(thread, "completed", index + 1);
    }
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
