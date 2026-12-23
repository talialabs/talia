// Every kind of thing a turn of Codex shows, a proposed plan, and what it asks
// a person.
import { openThread, sendMessage, turnIsKept } from "./shared/flows.mjs";

const card = (type) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting";

export default {
  title: "what codex shows and asks",
  priority: 1,
  codex: true,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    await sendMessage(t, threadId, "items", "PARITY ITEMS of all kinds");
    await turnIsKept(thread, "completed", 1);
    await t.settle();
    await sendMessage(t, threadId, "plan", "PARITY PLAN the work");
    await turnIsKept(thread, "completed", 2);
    await t.settle();

    await sendMessage(t, threadId, "ask", "PARITY ASK first");
    const asked = await thread.waitFor(card("approval_request"), "a request for approval");
    await t.settle();
    await t.dispatch("accept the command", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId: asked.event.payload.requestId,
      decision: "accept",
    });
    await turnIsKept(thread, "completed", 3);
    await t.settle();

    await sendMessage(t, threadId, "question", "PARITY QUESTION for you");
    const question = await thread.waitFor(card("user_input_request"), "a question");
    await t.settle();
    await t.dispatch("answer", {
      type: "runtime-request.respond",
      commandId: t.id("answer"),
      threadId,
      requestId: question.event.payload.requestId,
      answers: { color: "Blue" },
    });
    await turnIsKept(thread, "completed", 4);
    await t.settle();
    await thread.close();
  },
};
