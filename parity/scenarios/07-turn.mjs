// A conversation: the first message as a new draft sends it (launchThread),
// a follow-up, and reading the result back.
import { createProject, eventOf, sendMessage, synchronized, threadPayload, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "a turn against claude",
  priority: 1,
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const threadId = t.id("thread");
    await t.call("launch thread", "orchestration.launchThread", {
      commandId: t.id("launch"),
      creationSource: "web",
      threadId,
      projectId,
      title: "Say hello",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
      initialMessage: { messageId: t.id("message-1"), text: "PARITY hello, PARITY WAIT", attachments: [] },
    });
    // Subscribe while claude has the prompt and has said nothing yet.
    await t.claudeReceived((entry) => entry.prompt?.includes("PARITY hello"), "the first prompt");
    await t.settle();
    const thread = await watchThread(t, threadId);
    t.releaseClaude();
    // A message sent before the run has quite ended joins it, or not, depending
    // on which is faster.
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await sendMessage(t, threadId, "write", "PARITY WRITE a file");
    await turnEnds(thread, "completed", 2);
    // The second run's, not the first's: a message sent while it is taken is queued by one server
    // and starts a run on the other, on a busy machine.
    const taken = (item) => eventOf("checkpoint.captured")(item) && item.event.runId?.endsWith(":ordinal:2");
    await thread.waitFor(taken, "the checkpoint of the second run");

    await sendMessage(t, threadId, "plan", "PARITY PLAN the work");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    const attached = thread.items.find(eventOf("provider-session.attached"));
    if (attached) {
      await t.dispatch("detach the session", {
        type: "provider-session.detach",
        commandId: t.id("detach"),
        threadId,
        providerSessionId: attached.event.payload.id,
      });
    }
    await thread.close();

    // A link to a file of the thread's folder, and what it serves.
    const link = await t.call("asset link", "assets.createUrl", {
      resource: { _tag: "media-file", threadId, path: "logo.svg" },
    });
    if (link.ok) await t.http("asset", { path: link.value.relativeUrl });

    const reloaded = await t.subscribe("thread, reloaded", "orchestration.subscribeThread", threadPayload(threadId));
    await reloaded.waitFor(synchronized, "synchronized");
    await reloaded.close();
    const projection = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    const item = projection.value?.turnItems?.[0];
    if (item) await t.call("a turn item", "orchestration.getTurnItem", { threadId, itemId: item.id });
    await t.http("thread snapshot", {
      path: `/api/orchestration/threads/${threadId}/bounded`,
      headers: { "x-t3-orchestration-protocol": "2" },
    });
  },
};
