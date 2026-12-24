// The two subscriptions every page holds: the sidebar's shell and the open
// thread, live and reloaded, and the HTTP snapshots a client resumes from.
import { createProject, createThread, SHELL, synchronized, threadPayload, watchThread } from "./shared/flows.mjs";
import { slowLookup } from "./shared/slow-lookup.mjs";

export default {
  title: "shell and thread subscriptions",
  priority: 1,
  async run(t) {
    slowLookup(t);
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

    const headers = { "x-t3-orchestration-protocol": "2" };
    const snapshot = `/api/orchestration/threads/${threadId}`;
    await t.http("shell snapshot", { path: "/api/orchestration/shell", headers });
    await t.http("thread snapshot", { path: snapshot, headers });
    await t.http("bounded snapshot", { path: `${snapshot}/bounded`, headers });
    // No history lies behind so short a thread: the answer to a cursor it never gave.
    await t.http("thread history", { path: `${snapshot}/history?cursor=parity`, headers });
    await t.http("thread history, no cursor", { path: `${snapshot}/history`, headers });
    await t.http("transcript", { path: `${snapshot}/transcript`, headers });
    await t.http("shell snapshot, signed out", { path: "/api/orchestration/shell", headers, auth: false });
    await t.http("shell snapshot, no protocol", { path: "/api/orchestration/shell" });
  },
};
