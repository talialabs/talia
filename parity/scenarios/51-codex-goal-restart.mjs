// The server restarts while a goal is at work. Codex goes on with it as soon as
// the thread is loaded, in a turn of nobody's; the run that was cut off takes over.
import { eventOf, openThread, sendMessage, threadPayload, turnIsKept, watchThread } from "./shared/flows.mjs";

const says = (text) => (item) =>
  eventOf("message.updated")(item) && item.event.payload.text === text;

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
    // The run goes on by itself, before or after a client looks. So the look that is
    // compared comes when it has done its step.
    const early = await t.subscribe("the run that goes on", "orchestration.subscribeThread", threadPayload(threadId), { recorded: false });
    const steps = (item) => item.projection?.messages.filter(({ text }) => text === "Step 2.").length;
    await early.waitFor((item) => steps(item) === 2 || says("Step 2.")(item), "its step");
    await early.close();
    await t.settle();
    const { value } = await t.call("projection after restart", "orchestration.getThreadProjection", { threadId });
    const runId = value.runs.find(({ ordinal }) => ordinal === 2).id;
    const again = await watchThread(t, threadId, "thread after restart");
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId,
    });
    await turnIsKept(again, "interrupted", 2);
    await t.settle();
    await again.close();
  },
};
