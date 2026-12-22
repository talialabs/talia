// A day's use of an imported home: what upstream's server and talia do with the
// same clicks on the same threads.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { createThread, eventOf, sendMessage, threadPayload, watchThread } from "../../../parity/scenarios/shared/flows.mjs";
import { SECRET } from "./home.mjs";

const ENDS = ["completed", "failed", "cancelled", "interrupted"];

/** Sends `text` and gives the turn's end, with what the agent answered. */
async function converse(t, thread, threadId, name, text) {
  await sendMessage(t, threadId, name, text);
  return end(t, thread, threadId, t.id(`message-${name}`));
}

async function end(t, thread, threadId, messageId) {
  const ended = await thread.waitFor(
    (item) => eventOf("run.updated")(item) && item.event.payload.userMessageId === messageId && ENDS.includes(item.event.payload.status),
    `the end of the turn of ${messageId}`,
  );
  const run = ended.event.payload;
  // The text of an answer is streamed apart from its item; the projection has it whole.
  const { value } = await t.call(`answer to ${messageId}`, "orchestration.getThreadProjection", { threadId });
  const latest = value.turnItems.filter((item) => item.runId === run.id);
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
    const file = (folder) => readFileSync(join(folder, "parity.txt"), "utf8");
    const status = (folder) => execFileSync("git", ["status", "--porcelain"], { cwd: folder, env: sandbox.env, encoding: "utf8" });
    await t.connect();
    const projection = async (threadId) => (await t.call(`projection of ${threadId}`, "orchestration.getThreadProjection", { threadId })).value;

    // Asked for by the import's report; on upstream's server it changes nothing.
    const entered = await t.call("enter the secrets again", "server.updateSettings", {
      patch: {
        mcpServers: {
          tracker: {
            enabled: false,
            transport: {
              type: "http",
              url: "https://mcp.invalid/mcp",
              headers: [{ name: "Authorization", value: SECRET, sensitive: true }],
            },
          },
        },
      },
    });
    seen["a secret of an MCP server is entered again"] = entered.ok
      ? entered.value.mcpServers.tracker.transport.headers
      : { refused: JSON.stringify(entered.exit).slice(0, 300) };

    const long = t.id("long");
    const thread = await watchThread(t, long, "long");
    const before = await projection(long);
    seen["a long thread opens"] = {
      runs: before.runs.length,
      items: before.turnItems.length,
      sent: thread.items.length > 0,
      messages: before.messages.map((message) => message.text),
    };
    /** Back to the end of the turn `ordinal`, with the files or without. */
    const undo = async (watched, threadId, ordinal, restoreFiles, folder) => {
      const checkpoint = (await projection(threadId)).checkpoints.find((entry) => entry.appRunOrdinal === ordinal);
      const from = watched.items.length;
      const answer = await t.dispatch(`undo ${threadId} to ${ordinal}`, {
        type: "checkpoint.rollback",
        commandId: t.id(`undo-${threadId}-${ordinal}-${restoreFiles}`),
        threadId,
        scopeId: checkpoint.scopeId,
        checkpointId: checkpoint.id,
        restoreFiles,
      });
      if (answer.ok) {
        await watched.waitFor(
          (item) =>
            watched.items.indexOf(item) >= from &&
            ((eventOf("run.updated")(item) && item.event.payload.ordinal === ordinal + 1 && item.event.payload.status === "rolled_back") ||
              item.event?.payload?.rollbackFailure),
          "the undone turns",
        );
      }
      const after = await projection(threadId);
      return {
        ...(answer.ok ? { ok: true } : { refused: answer.exit.cause[0]?.error?.message }),
        left: after.runs.filter((run) => run.status !== "rolled_back").length,
        failure: after.thread.rollbackFailure ?? null,
        file: file(folder),
        files: status(folder),
      };
    };
    const checkpointOf = (watched, run) =>
      watched.waitFor((item) => eventOf("checkpoint.captured")(item) && item.event.payload.runId === run.id, "its checkpoint");

    const recalled = await converse(t, thread, long, "recall", "PARITY RECALL");
    seen["the agent knows what was said before"] = recalled.shown;
    await checkpointOf(thread, recalled.run);
    const undone = await converse(t, thread, long, "undone", "PARITY hello, to be undone. The password is badger");
    seen["a message is answered"] = undone.shown;
    await checkpointOf(thread, undone.run);
    seen["undo with files, in the project's own folder"] = await undo(thread, long, recalled.run.ordinal, true, sandbox.project);
    seen["undo one turn"] = await undo(thread, long, recalled.run.ordinal, false, sandbox.project);
    seen["a message after that"] = (await converse(t, thread, long, "after-undo", "PARITY RECALL")).shown;
    seen["undo to a turn from before the import"] = await undo(thread, long, before.runs.length - 4, false, sandbox.project);
    seen["a message after that too"] = (await converse(t, thread, long, "after-undo-2", "PARITY RECALL")).shown;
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
      const { shown } = await end(t, there, launched, t.id("message-launched"));
      const { thread: made } = await projection(launched);
      seen["a thread in a new worktree"] = {
        ...shown,
        branch: made.branch,
        inTheHome: made.worktreePath?.startsWith(join(sandbox.base, "worktrees")),
        files: made.worktreePath && status(made.worktreePath),
      };
      await there.close();
    } else seen["a thread in a new worktree"] = launch.exit;

    const treeId = t.id("tree");
    const folder = (await projection(treeId)).thread.worktreePath;
    const tree = await watchThread(t, treeId, "tree");
    // By hand, so that the file differs from what the agent writes.
    writeFileSync(join(folder, "parity.txt"), "by hand\n");
    const again = await converse(t, tree, treeId, "tree-again", "PARITY RECALL");
    seen["a thread in an old worktree"] = { ...again.shown, file: file(folder) };
    await checkpointOf(tree, again.run);
    const written = await converse(t, tree, treeId, "tree-write", "PARITY WRITE a file that is undone");
    seen["it writes a file"] = { ...written.shown, file: file(folder) };
    await checkpointOf(tree, written.run);
    seen["undo that, with files"] = await undo(tree, treeId, again.run.ordinal, true, folder);
    seen["undo to before the import, with files"] = await undo(tree, treeId, 1, true, folder);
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
