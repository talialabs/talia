// A tool that needs permission: asked, allowed once, asked again, refused.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

// The card, not the runtime request: it is the last of the three the server
// records, and what the user answers.
const card = (seen) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === "approval_request" &&
  item.event.payload.status === "waiting" &&
  !seen.has(item.event.payload.requestId);

export default {
  title: "approval",
  priority: 1,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const seen = new Set();
    for (const [index, decision] of ["accept", "decline"].entries()) {
      await sendMessage(t, threadId, decision, `PARITY TOOL, to ${decision}`);
      const asked = await thread.waitFor(card(seen), "a permission request");
      seen.add(asked.event.payload.requestId);
      await t.dispatch(`${decision} the tool`, {
        type: "runtime-request.respond",
        commandId: t.id(decision),
        threadId,
        requestId: asked.event.payload.requestId,
        decision,
      });
      await turnEnds(thread, "completed", index + 1);
      // A message sent while the checkpoint is taken is queued by one server and starts a run on the other,
      // whichever is faster at it.
      const taken = (item) => eventOf("checkpoint.captured")(item) && item.event.runId?.endsWith(`:ordinal:${index + 1}`);
      await thread.waitFor(taken, "the checkpoint of the run");
    }
    const command = thread.items.find(
      (item) => item.kind === "event" && item.event.payload?.type === "command_execution",
    );
    if (command) {
      const output = await t.subscribe("command output", "orchestration.subscribeCommandOutput", {
        threadId,
        itemId: command.event.payload.id,
      });
      await output.waitFor(() => true, "the output");
      await output.close();
    }
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
