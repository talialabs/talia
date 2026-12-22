// A thread of Codex: a question, a command, a steer, a Stop, and the next turn
// after it.
import { createProject, eventOf, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "turns against codex",
  priority: 1,
  codex: true,
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const threadId = t.id("thread");
    await t.call("launch thread", "orchestration.launchThread", {
      commandId: t.id("launch"),
      creationSource: "web",
      threadId,
      projectId,
      title: "Run it",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
      initialMessage: { messageId: t.id("message-1"), text: "PARITY RUN a command, PARITY WAIT", attachments: [] },
    });
    // Subscribe while codex has the prompt and has said nothing yet.
    await t.codexReceived((entry) => entry.method === "turn/start", "the first turn");
    await t.settle();
    const thread = await watchThread(t, threadId);
    t.releaseCodex();
    await turnEnds(thread, "completed", 1);
    await t.settle();

    await sendMessage(t, threadId, "steered", "PARITY STEER me");
    await thread.waitFor((item) => JSON.stringify(item).includes("Waiting for more."), "the reply so far");
    await t.settle();
    await sendMessage(t, threadId, "steer", "and be quick");
    await turnEnds(thread, "completed", 2);
    await t.settle();

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 3,
      "the third run",
    );
    await thread.waitFor((item) => JSON.stringify(item).includes("Holding until interrupted."), "the reply so far");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 3);
    await t.settle();

    await sendMessage(t, threadId, "fail", "PARITY FAIL now");
    await turnEnds(thread, "failed", 4);
    await t.settle();
    await thread.close();
  },
};
