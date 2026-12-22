// Messages of a Pi thread are taken back, also after a restart, when a new Pi
// has to load the session first, and copies of the thread are made up to an
// earlier answer and to the last one. At the end Pi goes back by itself.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, runIs, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/** The Pis that held a session, and what they were asked to do with it. */
function asked(t) {
  const path = join(dirname(t.project), "pi.log");
  if (!existsSync(path)) return [];
  const entries = readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .map(({ pid: _pid, ...entry }) => entry);
  return {
    // Pis started at once come up in either order, also beside what another is asked.
    started: entries
      .filter((entry) => entry.start && !entry.ephemeral)
      .sort((a, b) => String(a.file).localeCompare(String(b.file))),
    commands: entries.map((entry) => entry.command).filter((it) => ["switch_session", "new_session", "fork"].includes(it)),
  };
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
  title: "undo and forks of a pi thread",
  priority: 3,
  agent: "pi",
  model: { instanceId: "pi", model: "anthropic/claude-parity" },
  settings: {
    providerInstances: { pi: { driver: "pi", enabled: true, config: {} } },
    promptSuggestionsEnabled: false,
  },
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const first = await say(t, thread, threadId, "plum", "The password is PLUM", 1);
    const second = await say(t, thread, threadId, "fig", "The password is FIG", 2);
    await say(t, thread, threadId, "kiwi", "The password is KIWI", 3);
    await undo(t, thread, threadId, "the third", second.checkpoint, 3);
    await say(t, thread, threadId, "recall", "PARITY RECALL", 4);

    for (const [name, { run }] of [
      ["early", first],
      ["late", second],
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
      await say(t, stream, fork, `recall-${name}`, "PARITY RECALL", 1);
      await stream.close();
    }
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await undo(t, again, threadId, "the rest", first.checkpoint, 2);
    await say(t, again, threadId, "recall-again", "PARITY RECALL", 5);
    // Pi goes back by itself: the run before this one is no longer part of the conversation.
    const gone = again.waitFor(runIs("rolled_back", 5), "the run Pi went back over");
    await sendMessage(t, threadId, "rewind", "PARITY REWIND");
    await gone;
    await turnEnds(again, "completed", 6);
    await t.settle();
    await again.close();
    t.record("what pi was asked of its sessions", asked(t));
  },
};
