// Compaction in the background (Labs) for a thread of OpenCode: near the point
// where OpenCode compacts by itself, a copy of the session is compacted while
// the turn still runs, `/compact` moves the thread onto it, and messages from
// before the compaction can still be taken back. Also what OpenCode was asked.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, runIs, sendMessage, turnEnds } from "./shared/flows.mjs";

/** The system prompt from what it says of the harness on: see 51. */
const system = (text) =>
  `${text.split("\n").find((line) => line.startsWith("#"))}\n${text.slice(text.indexOf("<runtime_info>"))}`;

/** The requests that change something, without what differs between servers. */
function asked(t) {
  const path = join(dirname(t.project), "opencode.log");
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    // `/mcp` carries the token of this run.
    .filter((entry) => entry.method && entry.method !== "GET" && entry.path !== "/mcp")
    .map(({ pid: _pid, ...entry }) =>
      entry.body?.system ? { ...entry, body: { ...entry.body, system: system(entry.body.system) } } : entry,
    );
}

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

export default {
  title: "background compaction of an opencode thread",
  priority: 3,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: {
    backgroundCompactionEnabled: true,
    providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } },
  },
  covers: ["setting:backgroundCompactionEnabled"],
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const hello = await say(t, thread, threadId, "hello", "PARITY hello", 1);
    // Reports a context close to the compaction point, and ends once the copy
    // is compacted.
    await say(t, thread, threadId, "big", "PARITY BIG", 2);
    await sendMessage(t, threadId, "compact", "/compact");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await say(t, thread, threadId, "after", "PARITY hello again", 4);

    const undone = thread.waitFor(runIs("rolled_back", 4), "the runs from before and after the compaction to be taken back");
    await t.dispatch("undo", {
      type: "checkpoint.rollback",
      commandId: t.id("undo"),
      threadId,
      scopeId: hello.scopeId,
      checkpointId: hello.id,
      restoreFiles: false,
    });
    await undone;
    await t.settle();
    await say(t, thread, threadId, "undone", "PARITY after the undo", 5);
    await thread.close();
    t.record("what opencode was asked", asked(t));
  },
};
