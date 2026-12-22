// Claude takes long to connect to its MCP servers, or dies before it is ready:
// what shows meanwhile, Stop during it, and that the next message works.
import { createProject, createThread, eventOf, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const connecting = (item) => JSON.stringify(item).includes('"startupPhase":"mcp"');

export default {
  title: "a slow or failed start",
  priority: 1,
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const open = async (name) => {
      const threadId = await createThread(t, projectId, { name });
      return { threadId, thread: await watchThread(t, threadId, `thread ${name}`) };
    };

    const slow = await open("slow");
    t.startClaude("hangs");
    await sendMessage(t, slow.threadId, "slow", "PARITY hello slowly");
    await slow.thread.waitFor(connecting, "the CLI to connect");
    await t.settle();
    t.startClaude(null);
    await turnEnds(slow.thread, "completed", 1);
    await slow.thread.close();

    const stopped = await open("stopped");
    t.startClaude("hangs");
    await sendMessage(t, stopped.threadId, "stopped", "PARITY hello never");
    const created = await stopped.thread.waitFor(eventOf("run.created"), "the run");
    await stopped.thread.waitFor(connecting, "the CLI to connect");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId: stopped.threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(stopped.thread, "interrupted", 1);
    await t.settle();
    t.startClaude(null);
    await sendMessage(t, stopped.threadId, "after-stop", "PARITY hello again");
    await turnEnds(stopped.thread, "completed", 2);
    await stopped.thread.close();

    const died = await open("died");
    t.startClaude("dies");
    await sendMessage(t, died.threadId, "died", "PARITY hello nobody");
    await turnEnds(died.thread, "failed", 1);
    await t.settle();
    t.startClaude(null);
    await sendMessage(t, died.threadId, "after-death", "PARITY hello again");
    await turnEnds(died.thread, "completed", 2);
    await t.settle();
    await died.thread.close();
  },
};
