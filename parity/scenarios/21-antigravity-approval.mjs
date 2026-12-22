// Antigravity asks: permission for a command, given and refused, and a question.
import { antigravity } from "./shared/antigravity.mjs";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const card = (type, seen) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting" &&
  !seen.has(item.event.payload.requestId);

export default {
  ...antigravity,
  title: "antigravity asks",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const seen = new Set();
    for (const [index, decision] of ["accept", "decline"].entries()) {
      await sendMessage(t, threadId, decision, `PARITY TOOL, to ${decision}`);
      const asked = await thread.waitFor(card("approval_request", seen), "a permission request");
      seen.add(asked.event.payload.requestId);
      await t.settle();
      await t.dispatch(`${decision} the tool`, {
        type: "runtime-request.respond",
        commandId: t.id(decision),
        threadId,
        requestId: asked.event.payload.requestId,
        decision,
      });
      await turnEnds(thread, "completed", index + 1);
      await t.settle();
    }
    await sendMessage(t, threadId, "ask", "PARITY ASK me");
    const asked = await thread.waitFor(card("user_input_request", seen), "a question");
    const question = asked.event.payload.questions[0];
    await t.settle();
    await t.dispatch("answer", {
      type: "runtime-request.respond",
      commandId: t.id("answer"),
      threadId,
      requestId: asked.event.payload.requestId,
      answers: { [question.id]: "Blue" },
    });
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
