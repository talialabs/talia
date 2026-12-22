// Messages of a Codex thread are taken back: Codex forgets the turns, also
// after a restart, when it has to load the thread for that.
import { eventOf, openThread, runIs, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/** A turn and the checkpoint after it. */
async function say(t, stream, threadId, name, text, ordinal) {
  await sendMessage(t, threadId, name, text);
  await turnEnds(stream, "completed", ordinal);
  const captured = eventOf("checkpoint.captured");
  const after = (item) => captured(item) && item.event.payload.appRunOrdinal === ordinal;
  const { payload } = (await stream.waitFor(after, `the checkpoint after run ${ordinal}`)).event;
  await t.settle();
  return payload;
}

async function undo(t, stream, threadId, name, checkpoint, ordinal) {
  const undone = stream.waitFor(runIs("rolled_back", ordinal), `run ${ordinal} to be taken back`);
  await t.dispatch(`undo ${name}`, {
    type: "checkpoint.rollback",
    commandId: t.id(`undo-${name}`),
    threadId,
    scopeId: checkpoint.scopeId,
    checkpointId: checkpoint.id,
    restoreFiles: false,
  });
  await undone;
  await t.settle();
}

export default {
  title: "a codex thread forgets what is taken back",
  priority: 2,
  codex: true,
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const first = await say(t, thread, threadId, "plum", "The password is PLUM", 1);
    const second = await say(t, thread, threadId, "fig", "The password is FIG", 2);
    await say(t, thread, threadId, "kiwi", "The password is KIWI", 3);
    await undo(t, thread, threadId, "the third", second, 3);
    await say(t, thread, threadId, "recall", "PARITY RECALL", 4);
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await undo(t, again, threadId, "the rest", first, 2);
    await say(t, again, threadId, "recall-again", "PARITY RECALL", 5);
    await again.close();
  },
};
