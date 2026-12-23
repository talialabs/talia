// Messages of an Antigravity thread are taken back: `agy` cannot forget them, so
// the thread goes on in a new session that is told what is left. Also after a
// restart, and in a copy of the thread.
import { antigravity } from "./shared/antigravity.mjs";
import { eventOf, openThread, runIs, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/** A turn and the checkpoint after it. */
async function say(t, stream, threadId, name, text, ordinal) {
  await sendMessage(t, threadId, name, text);
  const run = await turnEnds(stream, "completed", ordinal);
  const captured = eventOf("checkpoint.captured");
  const after = (item) => captured(item) && item.event.payload.appRunOrdinal === ordinal;
  const { payload } = (await stream.waitFor(after, `the checkpoint after run ${ordinal}`)).event;
  await t.settle();
  return { run, checkpoint: payload };
}

const rollback = (t, threadId, name, checkpoint, restoreFiles) =>
  t.dispatch(`undo ${name}`, {
    type: "checkpoint.rollback",
    commandId: t.id(`undo-${name}`),
    threadId,
    scopeId: checkpoint.scopeId,
    checkpointId: checkpoint.id,
    restoreFiles,
  });

async function undo(t, stream, threadId, name, checkpoint, ordinal) {
  const undone = stream.waitFor(runIs("rolled_back", ordinal), `run ${ordinal} to be taken back`);
  const answer = await rollback(t, threadId, name, checkpoint, false);
  if (!answer.ok) throw new Error(`the undo was refused: ${JSON.stringify(answer.exit)}`);
  await undone;
  await t.settle();
}

export default {
  ...antigravity,
  title: "undo and forks of an antigravity thread",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: {
    "provider-session.updated": "written by the session that opens again while the run's start stores its own events",
    "context-handoff.updated": "written by the run's start, which notes that the agent has the history, while its turn is stored",
  },
  // The lines a file change added and removed, which the redesign shows
  // (talia-timeline, counts.rs). The pinned app has no such keys.
  adds: { additions: "counted for the redesign", deletions: "counted for the redesign" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const first = await say(t, thread, threadId, "plum", "PARITY plum", 1);
    const second = await say(t, thread, threadId, "write", "PARITY WRITE a file", 2);
    await say(t, thread, threadId, "kiwi", "PARITY kiwi", 3);

    const fork = t.id("fork");
    await t.dispatch("fork", {
      type: "thread.fork",
      commandId: t.id("fork-thread"),
      createdBy: "user",
      creationSource: "web",
      sourceThreadId: threadId,
      targetThreadId: fork,
      sourcePoint: { type: "run", runId: second.run.id },
    });
    const forked = await watchThread(t, fork, "the fork");
    await say(t, forked, fork, "in-fork", "PARITY RECALL in the fork", 1);
    await forked.close();

    await undo(t, thread, threadId, "the third", second.checkpoint, 3);
    await say(t, thread, threadId, "recall", "PARITY RECALL", 4);
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    // Files are put back only in a worktree of the thread's own: refused here.
    await rollback(t, threadId, "with its files", first.checkpoint, true);
    await undo(t, again, threadId, "the rest", first.checkpoint, 2);
    await say(t, again, threadId, "recall-again", "PARITY RECALL", 5);
    await again.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
