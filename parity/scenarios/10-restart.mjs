// The server restarts under a conversation: what a reloading client sees, and
// that the conversation goes on where it was.
import { eventOf, openThread, sendMessage, SHELL, synchronized, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "restart and reload",
  priority: 1,
  // As in 12 and 18: seen on GitHub, between upstream and talia.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "before", "PARITY hello before");
    await turnEnds(thread, "completed", 1);
    // A restart in the middle of the capture makes it run twice, or not.
    await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await thread.close();

    await t.restart();
    await t.http("session after restart", { path: "/api/auth/session" });
    await t.connect("reconnect");
    const shell = await t.subscribe("shell after restart", "orchestration.subscribeShell", SHELL);
    await shell.waitFor(synchronized, "synchronized");
    await shell.close();
    const again = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(again, "completed", 2);
    await again.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await again.close();
  },
};
