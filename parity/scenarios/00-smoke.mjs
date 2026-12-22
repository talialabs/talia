// The first path a talia server has to carry, as the web app walks it: pair,
// create a project and a thread, send a message, let claude call one tool,
// press Stop, restart the server and read the thread again.
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "pair, one tool call, Stop, restart, read again",
  priority: 1,
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the turn that is stopped" },
  async run(t) {
    await t.signIn({ recorded: true });
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "write", "PARITY WRITE a file, then PARITY HOLD");
    await thread.waitFor(
      (item) => JSON.stringify(item).includes("Holding until interrupted."),
      "the reply after the tool call",
    );
    // The web app's Stop button.
    await t.dispatch("stop", { type: "thread.stop", commandId: t.id("stop"), threadId });
    await turnEnds(thread, "interrupted", 1);
    // A restart in the middle of the capture makes it run twice, or not.
    await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await thread.close();

    await t.restart();
    await t.http("session after restart", { path: "/api/auth/session" });
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await again.close();
    await t.call("projection after restart", "orchestration.getThreadProjection", { threadId });
  },
};
