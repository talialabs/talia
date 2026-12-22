// What makes Claude start a turn by itself: a command left in the background
// that ends, a Monitor's line, a wakeup it scheduled and a scheduled job. The
// thread lists each while it waits, and after a restart Claude is told which of
// them the server took with it.
//
// Upstream writes the events around the end of such a turn from several places
// at once, in an order of the moment's. So what is compared is the thread as it
// stands after each step, not the events on the way there.
import { createProject, createThread, sendMessage, synchronized, threadPayload, turnEnds } from "./shared/flows.mjs";

export default {
  title: "turns Claude starts by itself",
  priority: 1,
  // Both write the thread of the provider as a turn ends.
  racing: {
    "provider-session.updated": "written by the session's own writer beside the events of a turn",
    "provider-thread.updated": "written by the adapter beside the events of the run's end",
  },
  async run(t) {
    await t.connect();
    const threadId = await createThread(t, await createProject(t));
    const watch = () =>
      t.subscribe("watch", "orchestration.subscribeThread", threadPayload(threadId), { recorded: false });
    let thread = await watch();
    let turns = 0;
    const stands = async (label) => {
      await turnEnds(thread, "completed", ++turns);
      await t.settle(2000);
      const now = await t.subscribe(label, "orchestration.subscribeThread", threadPayload(threadId));
      await now.waitFor(synchronized, "synchronized");
      await now.close();
    };
    const ask = async (name, text) => {
      await sendMessage(t, threadId, name, text);
      await stands(`after ${name}`);
    };
    const woken = async (label) => {
      t.releaseClaude();
      await stands(label);
    };

    // The restart comes early: a pairing link it writes is compared by the
    // minutes since the run began.
    await ask("a job", "PARITY CRON");
    await woken("the job ran");
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    thread = await watch();
    await ask("after the restart", "PARITY hello after");
    await t.claudeReceived((entry) => entry.prompt?.includes("Scheduled job"), "word of the lost job");

    await ask("a command", "PARITY BACKGROUND");
    await woken("the command ended");
    await ask("a monitor", "PARITY MONITOR");
    // While the Monitor still runs, upstream leaves the thread "active" or
    // "idle" after its line, from one run to the next: not compared.
    t.releaseClaude();
    await turnEnds(thread, "completed", ++turns);
    await t.settle(2000);
    await woken("the monitor ended");
    await ask("a wakeup", "PARITY WAKEUP");
    await woken("the wakeup");
    await thread.close();
  },
};
