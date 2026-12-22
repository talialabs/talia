// A worktree that could not be made, and the user's Retry of it: the run waits
// for its folder again, and its message goes out when the worktree is there.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createProject, threadPayload, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "a worktree that failed is tried again",
  priority: 2,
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
    await t.call("launch thread", "orchestration.launchThread", {
      commandId: t.id("launch"),
      creationSource: "web",
      threadId,
      projectId,
      title: "Say hello",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      // A branch of its own name, so that neither server makes one up.
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "parity/retried" },
      initialMessage: { messageId: t.id("message-1"), text: "PARITY hello", attachments: [] },
    });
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
    await thread.close();
  },
};
