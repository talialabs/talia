// An agent that answers nothing any more, neither Stop nor a signal: Force stop
// ends the turn, its processes and nothing else. A message waits behind the
// turn, and one more is sent afterwards.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const isAlive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

export default {
  title: "force stop",
  priority: 1,
  racing: {
    "provider-session.updated":
      "the release stores that the session stopped while the queue starts the message that waited",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const forceStop = (label, more = {}) => t.call(label, "orchestration.forceStopThread", { threadId, ...more });
    await forceStop("force stop of a thread without a run");

    await sendMessage(t, threadId, "deaf", "PARITY DEAF please");
    const created = await thread.waitFor(eventOf("run.created"), "the run");
    const runId = created.event.payload.id;
    await thread.waitFor((item) => JSON.stringify(item).includes("Not listening any more."), "the reply so far");
    const pids = [...new Set(t.claudeLog().filter((entry) => entry.child || entry.prompt).map((entry) => entry.pid))];
    t.record("processes of the agent", pids.map(isAlive));
    await sendMessage(t, threadId, "waiting", "PARITY hello, you waited", {
      explicitQueue: true,
      dispatchMode: { type: "queue_after_active" },
    });
    await t.dispatch("interrupt", { type: "run.interrupt", commandId: t.id("interrupt"), threadId, runId });
    // Stop waits ten seconds for an answer; the user does not.
    await t.settle();
    await forceStop("force stop of a run that is not there", { runId: `${runId}0` });
    await t.settle();

    await forceStop("force stop", { runId });
    await turnEnds(thread, "interrupted", 1);
    await turnEnds(thread, "completed", 2);
    // Meanwhile Stop gave up on the agent that is gone.
    await t.settle(8000);
    t.record("processes left", pids.map(isAlive));
    await sendMessage(t, threadId, "after", "PARITY hello again");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await forceStop("force stop of a turn that ended");
    await t.settle();
    await thread.close();
    await t.call("projection", "orchestration.getThreadProjection", { threadId });
  },
};
