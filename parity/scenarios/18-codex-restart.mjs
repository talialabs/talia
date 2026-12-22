// A thread of Codex goes on in Codex after the server was restarted.
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "a codex thread after a restart",
  priority: 1,
  codex: true,
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "before", "PARITY hello before");
    await turnEnds(thread, "completed", 1);
    await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await t.settle();
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(again, "completed", 2);
    await again.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await t.settle();
    await again.close();
  },
};
