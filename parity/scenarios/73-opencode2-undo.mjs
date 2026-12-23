// Messages of an OpenCode 2 thread are taken back, a command among them, and
// the conversation is copied: OpenCode cuts its own session and forks it. Also
// what OpenCode was asked for it.
import { eventOf, openThread, runIs, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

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

export default {
  title: "undo and forks of an opencode 2 thread",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  // What talia does not offer yet of OpenCode 2; take each out as it is built.
  unbuilt: Object.fromEntries(
    ["supportsActiveSteering", "canWaitForSubagents", "supportsBackgroundWait"].map((key) => [key, "not built"]),
  ),
  agent: "opencode2",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: {
    // talia offers no feedback tool, so upstream's agents are offered none here.
    agentFeedback: { mode: "off" },
    providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2" } } },
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const first = await say(t, thread, threadId, "plum", "PARITY plum", 1);
    const second = await say(t, thread, threadId, "fig", "PARITY fig", 2);
    await say(t, thread, threadId, "command", "/parity quince", 3);
    await say(t, thread, threadId, "kiwi", "PARITY kiwi", 4);

    for (const [name, run] of [
      ["early", first.run],
      ["late", second.run],
    ]) {
      const fork = t.id(name);
      await t.dispatch(`fork ${name}`, {
        type: "thread.fork",
        commandId: t.id(`fork-${name}`),
        createdBy: "user",
        creationSource: "web",
        sourceThreadId: threadId,
        targetThreadId: fork,
        sourcePoint: { type: "run", runId: run.id },
      });
      const stream = await watchThread(t, fork, `the ${name} fork`);
      await say(t, stream, fork, `in-${name}`, `PARITY in the ${name} fork`, 1);
      await stream.close();
    }

    const undo = async (name, to, last) => {
      const undone = thread.waitFor(runIs("rolled_back", last), `run ${last} to be taken back`);
      await t.dispatch(name, {
        type: "checkpoint.rollback",
        commandId: t.id(name),
        threadId,
        scopeId: to.checkpoint.scopeId,
        checkpointId: to.checkpoint.id,
        restoreFiles: false,
      });
      await undone;
      await t.settle();
    };
    // To before the command: it and what came after are cut at once.
    await undo("undo", second, 4);
    await say(t, thread, threadId, "after", "PARITY after the undo", 5);
    await undo("undo again", first, 5);
    await say(t, thread, threadId, "again", "PARITY after the second undo", 6);
    await thread.close();
    recordOpencode2(t);
  },
};
