// A worktree that could not be made, and the user's Retry of it: the run waits
// for its folder again, and its message goes out when the worktree is there.
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createProject, eventOf, threadPayload, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "a worktree that failed is tried again",
  priority: 2,
  // Two threads' sessions are written by their own writers.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of a turn" },
  // What the redesigned web app and the native one send with a retried message,
  // to show it once. The pinned upstream drops it.
  adds: { retryOfRunId: "a newer upstream records it (Orchestrator.ts:9436 of 6deba9acf3)" },
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    // git makes no branch for the first worktree, which fails it before anything
    // is checked out. A hook that fails after the checkout would leave the
    // worktree and its branch behind, and upstream could not make them again.
    const hooks = join(t.project, ".git", "hooks");
    const once = join(t.project, ".git", "failed-once");
    mkdirSync(hooks, { recursive: true });
    const hook = `#!/bin/sh
[ "$1" = prepared ] && grep -q refs/heads/parity/retried && [ ! -e "${once}" ] || exit 0
touch "${once}"
exit 1
`;
    writeFileSync(join(hooks, "reference-transaction"), hook, { mode: 0o755 });
    const threadId = t.id("thread");
    // A launch answers while the preparation runs, so what its answer holds is
    // chance; the thread tells what became of it.
    const unrecorded = { recorded: false };
    const launch = {
      creationSource: "web",
      projectId,
      title: "Say hello",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
    };
    await t.call("launch thread", "orchestration.launchThread", {
      ...launch,
      commandId: t.id("launch"),
      threadId,
      // A branch of its own name, so that neither server makes one up.
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "parity/retried" },
      initialMessage: { messageId: t.id("message-1"), text: "PARITY hello", attachments: [] },
    }, unrecorded);
    // How many events come before a subscription is chance until the run has failed.
    const early = await t.subscribe("watch", "orchestration.subscribeThread", threadPayload(threadId), {
      recorded: false,
    });
    await early.waitFor((item) => JSON.stringify(item).includes("Workspace preparation failed"), "the failure");
    await early.close();
    await t.settle();
    const thread = await watchThread(t, threadId);
    const retry = {
      type: "prepared-run.retry",
      commandId: t.id("retry"),
      threadId,
      runId: `run:thread:${encodeURIComponent(threadId)}:ordinal:1`,
    };
    await t.dispatch("retry the preparation", retry);
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await t.dispatch("retry what has run", { ...retry, commandId: t.id("retry-again") });
    await t.dispatch("send it again as a retry", {
      type: "message.dispatch",
      commandId: t.id("send-again"),
      createdBy: "user",
      creationSource: "web",
      threadId,
      messageId: t.id("message-again"),
      retryOfRunId: retry.runId,
      text: "PARITY hello",
      attachments: [],
      dispatchMode: { type: "start_immediately" },
    });
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await thread.close();

    // A preparation the user stopped is tried again too, once its checkout is
    // gone. The hook keeps the checkout going until then.
    const checkedOut = join(t.project, ".git", "checked-out-once");
    writeFileSync(
      join(hooks, "post-checkout"),
      `#!/bin/sh
[ -e "${checkedOut}" ] && exit 0
touch "${checkedOut}"
exec sleep 30
`,
      { mode: 0o755 },
    );
    const stoppedId = t.id("stopped-thread");
    await t.call("launch a thread to stop", "orchestration.launchThread", {
      ...launch,
      commandId: t.id("launch-stopped"),
      threadId: stoppedId,
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "parity/stopped" },
      initialMessage: { messageId: t.id("message-2"), text: "PARITY hello", attachments: [] },
    }, unrecorded);
    for (let waited = 0; !existsSync(checkedOut) && waited < 200; waited++) await t.settle(100);
    await t.dispatch("stop the preparation", { type: "thread.stop", commandId: t.id("stop"), threadId: stoppedId });
    await t.settle(2000);
    const stopped = await watchThread(t, stoppedId, "stopped thread");
    // Resume while the worktree is still missing: the thread goes on only after
    // its folder is there, so the continuation waits in the queue, held.
    await t.dispatch("resume what was stopped", {
      type: "message.dispatch",
      commandId: t.id("resume"),
      createdBy: "user",
      creationSource: "web",
      threadId: stoppedId,
      messageId: t.id("message-3"),
      manualContinuationOfRunId: `run:thread:${encodeURIComponent(stoppedId)}:ordinal:1`,
      text: "Continue where you left off.",
      attachments: [],
      dispatchMode: { type: "start_immediately" },
    });
    await t.settle();
    await t.dispatch("retry what was stopped", {
      type: "prepared-run.retry",
      commandId: t.id("retry-stopped"),
      threadId: stoppedId,
      runId: `run:thread:${encodeURIComponent(stoppedId)}:ordinal:1`,
    });
    await turnEnds(stopped, "completed", 1);
    await stopped.waitFor(eventOf("checkpoint.captured"), "the checkpoint of the run that was stopped");
    await t.settle();
    await t.dispatch("release what waited", { type: "queue.resume", commandId: t.id("release"), threadId: stoppedId });
    await turnEnds(stopped, "completed", 2);
    await t.settle();
    await stopped.close();
  },
};
