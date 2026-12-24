// As 88-claude-killed, with Codex. Its turn that is killed has a command that
// is still running, which is noted as lost; even so nothing goes on by itself.
import { killed, settledThread } from "./shared/killed.mjs";
import { sendMessage } from "./shared/flows.mjs";

export default {
  title: "codex's process is killed in a turn, and after one that left a command running",
  priority: 1,
  codex: true,
  racing: {
    "provider-session.updated": "written by the session's own writer beside the events of a turn",
    "provider-thread.updated": "written by the adapter beside the events of the run's end",
  },
  racingNodeEnds: "the release of the session ends the lost command's node, unless the run ended the command first",
  uncounted: "the end of that node is an event of its own",
  racingRequests: {
    "thread/backgroundTerminals/list": "asked by the server itself as the turn ends",
    "thread/sample": "asked by the server itself as the turn ends",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread, ends, stands } = await settledThread(t);
    const kill = () => killed(t, "codex.log", (entry) => entry.method === "turn/start");

    await sendMessage(t, threadId, "leave", "PARITY LEAVE a build");
    await ends("completed", 1);
    await stands("the command runs");
    kill();
    await ends("completed", 2);
    await stands("went on by itself");
    await t.codexReceived(
      (entry) => entry.method === "turn/start" && JSON.stringify(entry).includes("the agent runtime process exited"),
      "word of the lost command",
    );

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    await thread.waitFor((item) => JSON.stringify(item).includes("Holding until interrupted."), "the reply so far");
    await sendMessage(t, threadId, "queued", "PARITY hello queued", {
      explicitQueue: true,
      dispatchMode: { type: "queue_after_active" },
    });
    await t.settle();
    kill();
    await ends("failed", 3);
    await stands("the turn failed");
    await thread.close();
  },
};
