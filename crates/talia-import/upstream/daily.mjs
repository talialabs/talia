// A day's use of an imported home: what upstream's server and talia do with the
// same clicks on the same threads.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import { createThread, eventOf, sendMessage, threadPayload, watchThread } from "../../../parity/scenarios/shared/flows.mjs";

const ENDS = ["completed", "failed", "cancelled", "interrupted"];

/** Sends `text` and gives the turn's end, with what the agent answered. */
async function converse(t, thread, threadId, name, text) {
  await sendMessage(t, threadId, name, text);
  return end(thread, t.id(`message-${name}`));
}

async function end(thread, messageId) {
  const ended = await thread.waitFor(
    (item) => eventOf("run.updated")(item) && item.event.payload.userMessageId === messageId && ENDS.includes(item.event.payload.status),
    `the end of the turn of ${messageId}`,
  );
  const run = ended.event.payload;
  const items = thread.items.filter((item) => eventOf("turn-item.updated")(item) && item.event.payload.runId === run.id);
  const latest = Object.values(Object.fromEntries(items.map(({ event }) => [event.payload.id, event.payload])));
  const failure = latest.find((item) => item.failure)?.failure;
  return {
    run,
    shown: {
      status: run.status,
      answer: latest.filter((item) => item.type === "assistant_message").map((item) => item.text),
      ...(failure ? { failure: { code: failure.code, message: failure.message } } : {}),
    },
  };
}

/** `seen` gets, by step, what a person would see; it must be the same on both servers. */
export const daily = (sandbox, seen) => ({
  title: "a day's use",
  async run(t) {
    const file = () => readFileSync(join(sandbox.project, "parity.txt"), "utf8");
    const status = (folder) => execFileSync("git", ["status", "--porcelain"], { cwd: folder, env: sandbox.env, encoding: "utf8" });
    await t.connect();
    const projection = async (threadId) => (await t.call(`projection of ${threadId}`, "orchestration.getThreadProjection", { threadId })).value;

    const long = t.id("long");
    const thread = await watchThread(t, long, "long");
    const before = await projection(long);
    seen["a long thread opens"] = {
      runs: before.runs.length,
      items: before.turnItems.length,
      sent: thread.items.length > 0,
      messages: before.messages.map((message) => message.text),
    };
    const recalled = await converse(t, thread, long, "recall", "PARITY RECALL");
    seen["the agent knows what was said before"] = recalled.shown;

    await thread.waitFor((item) => eventOf("checkpoint.captured")(item) && item.event.payload.runId === recalled.run.id, "its checkpoint");
    const kept = file();
    const written = await converse(t, thread, long, "undone", "PARITY WRITE a file that is undone");
    await thread.waitFor((item) => eventOf("checkpoint.captured")(item) && item.event.payload.runId === written.run.id, "its checkpoint");
    seen["a message is answered"] = { ...written.shown, wrote: file() !== kept };

    // The last turn, then more, back to one that ran before the import.
    const now = await projection(long);
    for (const [step, ordinal] of [["one turn", recalled.run.ordinal], ["to a turn from before the import", before.runs.length - 4]]) {
      const checkpoint = now.checkpoints.find((entry) => entry.appRunOrdinal === ordinal);
      const from = thread.items.length;
      const answer = await t.dispatch(`undo ${step}`, {
        type: "checkpoint.rollback",
        commandId: t.id(`undo-${ordinal}`),
        threadId: long,
        scopeId: checkpoint.scopeId,
        checkpointId: checkpoint.id,
        restoreFiles: true,
      });
      if (answer.ok) {
        await thread.waitFor(
          (item) =>
            thread.items.indexOf(item) >= from &&
            ((eventOf("run.updated")(item) && item.event.payload.ordinal === ordinal + 1 && item.event.payload.status === "rolled_back") ||
              item.event?.payload?.rollbackFailure),
          "the undone turns",
        );
      }
      const after = await projection(long);
      seen[`undo ${step}`] = {
        ok: answer.ok,
        left: after.runs.filter((run) => run.status !== "rolled_back").length,
        failure: after.thread.rollbackFailure ?? null,
        file: file(),
        files: status(sandbox.project),
      };
    }
    seen["a message after that"] = (await converse(t, thread, long, "after-undo", "PARITY RECALL")).shown;
    await thread.close();

    const launched = t.id("launched");
    const launch = await t.call("launch", "orchestration.launchThread", {
      commandId: t.id("launch"),
      creationSource: "web",
      threadId: launched,
      projectId: t.id("project"),
      title: "In a new worktree",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "t3/launched" },
      initialMessage: { messageId: t.id("message-launched"), text: "PARITY WRITE a file", attachments: [] },
    });
    if (launch.ok) {
      const there = await t.subscribe("launched", "orchestration.subscribeThread", threadPayload(launched));
      const { shown } = await end(there, t.id("message-launched"));
      const { thread: made } = await projection(launched);
      seen["a thread in a new worktree"] = {
        ...shown,
        branch: made.branch,
        inTheHome: made.worktreePath?.startsWith(join(sandbox.base, "worktrees")),
        files: made.worktreePath && status(made.worktreePath),
      };
      await there.close();
    } else seen["a thread in a new worktree"] = launch.exit;

    const tree = await watchThread(t, t.id("tree"), "tree");
    seen["a thread in an old worktree"] = (await converse(t, tree, t.id("tree"), "tree-again", "PARITY RECALL")).shown;
    await tree.close();

    const gone = await watchThread(t, t.id("gone"), "gone");
    seen["a thread whose worktree is gone"] = (await converse(t, gone, t.id("gone"), "gone-again", "PARITY hello")).shown;
    await gone.close();

    const fresh = await createThread(t, t.id("project"), { name: "fresh" });
    const watched = await watchThread(t, fresh, "fresh");
    seen["a new thread"] = (await converse(t, watched, fresh, "fresh", "PARITY hello")).shown;
    await watched.close();
  },
});
