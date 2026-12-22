// Messages of an OpenCode thread are taken back, and the conversation is
// copied: both take a fork of OpenCode's session that ends before the turn to
// forget. Also what OpenCode was asked for it.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, runIs, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/** The forks and the rules OpenCode was asked for. */
function asked(t) {
  const path = join(dirname(t.project), "opencode.log");
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .filter((entry) => /\/fork$/.test(entry.path ?? "") || entry.method === "PATCH")
    .map(({ pid: _pid, ...entry }) => entry);
}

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
  title: "undo and forks of an opencode thread",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const first = await say(t, thread, threadId, "plum", "PARITY plum", 1);
    const second = await say(t, thread, threadId, "fig", "PARITY fig", 2);
    await say(t, thread, threadId, "kiwi", "PARITY kiwi", 3);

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

    const undone = thread.waitFor(runIs("rolled_back", 3), "the third run to be taken back");
    await t.dispatch("undo", {
      type: "checkpoint.rollback",
      commandId: t.id("undo"),
      threadId,
      scopeId: second.checkpoint.scopeId,
      checkpointId: second.checkpoint.id,
      restoreFiles: false,
    });
    await undone;
    await t.settle();
    await say(t, thread, threadId, "after", "PARITY after the undo", 4);
    await thread.close();
    t.record("what opencode was asked", asked(t));
  },
};
