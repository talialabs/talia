// The two subscriptions every page holds: the sidebar's shell and the open
// thread, live and reloaded, and the HTTP snapshots a client resumes from.
import { createProject, createThread, SHELL, synchronized, threadPayload, watchThread } from "./shared/flows.mjs";

export default {
  title: "shell and thread subscriptions",
  priority: 1,
  async run(t) {
    await t.connect();
    const shell = await t.subscribe("shell, empty", "orchestration.subscribeShell", SHELL);
    await shell.waitFor(synchronized, "synchronized");
    const projectId = await createProject(t);
    await shell.waitFor((item) => JSON.stringify(item).includes(projectId), "the new project");
    await t.settle();
    const threadId = await createThread(t, projectId);
    await shell.waitFor((item) => JSON.stringify(item).includes(threadId), "the new thread");
    await shell.close();

    const thread = await watchThread(t, threadId);
    await t.dispatch("visit", {
      type: "thread.visit",
      commandId: t.id("visit"),
      threadId,
      visitedAt: "2026-01-02T00:00:00.000Z",
    });
    await thread.close();

    const reloaded = await t.subscribe("shell, reloaded", "orchestration.subscribeShell", SHELL);
    await reloaded.waitFor(synchronized, "synchronized");
    await reloaded.close();
    const resumed = await t.subscribe("thread, resumed", "orchestration.subscribeThread", {
      ...threadPayload(threadId),
      afterSequence: 0,
    });
    await resumed.waitFor(synchronized, "synchronized");
    await resumed.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    await t.call("a thread that is not there", "orchestration.getThreadProjection", { threadId: "parity-none" });

    await t.http("shell snapshot", { path: "/api/orchestration/shell" });
    await t.http("thread snapshot", { path: `/api/orchestration/threads/${threadId}` });
    await t.http("bounded snapshot", { path: `/api/orchestration/threads/${threadId}/bounded` });
    await t.http("thread history", { path: `/api/orchestration/threads/${threadId}/history` });
    await t.http("transcript", { path: `/api/orchestration/threads/${threadId}/transcript` });
    await t.http("shell snapshot, signed out", { path: "/api/orchestration/shell", auth: false });
    await t.http("web app", { path: "/" });
  },
};
