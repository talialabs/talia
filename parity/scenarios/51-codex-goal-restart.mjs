// The server restarts while a goal is at work. Codex goes on with it as soon as
// the thread is loaded, in a turn of nobody's; the run that was cut off takes over.
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const says = (text) => (item) =>
  eventOf("turn-item.updated")(item) &&
  item.event.payload.type === "assistant_message" &&
  item.event.payload.text === text;

export default {
  title: "a goal of codex after a restart",
  priority: 1,
  codex: true,
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "goal", "/goal PARITY GOAL HOLD");
    await thread.waitFor(says("Step 2."), "the second step");
    await t.settle();
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    const isNext = (item) => eventOf("run.updated")(item) && item.event.payload.ordinal === 2;
    const running = await again.waitFor((item) => isNext(item) && item.event.payload.status === "running", "the run that goes on");
    await again.waitFor((item) => says("Step 2.")(item) && item.event.payload.runId === running.event.payload.id, "its step");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: running.event.payload.id,
    });
    await turnEnds(again, "interrupted", 2);
    await t.settle();
    await again.close();
  },
};
