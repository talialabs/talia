// Only the agent's process ends, while the server runs on. In the middle of a
// turn: the turn fails, nothing goes on, and what was queued stays queued.
// After a turn that left a command running: the run is noted to have lost it,
// and only if it was waited for, as a `sleep` is, Claude goes on by itself, once.
//
// The end of the process is noticed in several places at once. So what is
// compared is the thread as it stands after each step.
import { killed, settledThread } from "./shared/killed.mjs";
import { sendMessage } from "./shared/flows.mjs";

export default {
  title: "claude's process is killed in a turn, and after one that left a command running",
  priority: 1,
  racing: {
    "provider-session.updated": "written by the session's own writer beside the events of a turn",
    "provider-thread.updated": "written by the adapter beside the events of the run's end",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread, ends, stands } = await settledThread(t);
    const kill = () => killed(t, "claude.log", (entry) => entry.prompt);

    await sendMessage(t, threadId, "background", "PARITY BACKGROUND");
    await ends("completed", 1);
    await stands("the command runs");
    kill();
    await thread.waitFor((item) => item.event?.type === "run.background-work-cancelled", "the lost build");
    await stands("nothing goes on");

    await sendMessage(t, threadId, "sleep", "PARITY BACKGROUND PARITY SLEEP");
    await ends("completed", 2);
    await stands("the sleep runs");
    kill();
    await ends("completed", 3);
    await stands("went on by itself");
    await t.claudeReceived((entry) => entry.prompt?.includes("the agent runtime process exited"), "word of the lost sleep");

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    await thread.waitFor((item) => JSON.stringify(item).includes("Holding until interrupted."), "the reply so far");
    await sendMessage(t, threadId, "queued", "PARITY hello queued", {
      explicitQueue: true,
      dispatchMode: { type: "queue_after_active" },
    });
    await t.settle();
    kill();
    await ends("failed", 4);
    await stands("the turn failed");
    await thread.close();
  },
};
