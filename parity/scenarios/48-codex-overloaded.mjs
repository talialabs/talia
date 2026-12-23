// Codex gives turns up because its model is overloaded: the server asks again
// after a while, and a Stop ends the wait.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const waits = (item) =>
  eventOf("turn-item.updated")(item) &&
  item.event.payload.type === "error" &&
  item.event.payload.status === "running";

export default {
  title: "an overloaded codex",
  priority: 1,
  codex: true,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "twice", "PARITY OVERLOAD 2 times");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    await sendMessage(t, threadId, "stopped", "PARITY OVERLOAD 1 time");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 2,
      "the second run",
    );
    const runId = created.event.payload.id;
    await thread.waitFor((item) => waits(item) && item.event.payload.runId === runId, "its wait");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId,
    });
    await turnEnds(thread, "interrupted", 2);
    await t.settle();

    await sendMessage(t, threadId, "next", "PARITY next");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
  },
};
