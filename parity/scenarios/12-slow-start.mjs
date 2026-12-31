// Claude takes long to connect to its MCP servers: what shows meanwhile, Stop
// during it, and that the next message works.
import { createProject, createThread, eventOf, sendMessage, turnEnds, turnIsKept, watchThread } from "./shared/flows.mjs";

const connecting = (item) => JSON.stringify(item).includes('"startupPhase":"mcp"');

export default {
  title: "a slow start",
  priority: 1,
  racing: {
    "provider-session.updated":
      "the session manager stores what the starting agent reports while the run's start stores its own events",
  },
  // Seen once in CI, a node and its message with one write less each, and not again in 160 runs on
  // a busy machine.
  uncounted: "the writer keeps one of the two writes of a thing that wait for it together, by how busy the machine is",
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
    t.startClaude("connects");
    await turnIsKept(slow.thread, "completed", 1);
    await t.settle();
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
    t.startClaude("connects");
    await sendMessage(t, stopped.threadId, "after-stop", "PARITY hello again");
    await turnIsKept(stopped.thread, "completed", 2);
    await t.settle();
    await stopped.thread.close();
  },
};
