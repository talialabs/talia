// The message the user of a thread of Pi may send next. Pi predicts nothing
// itself, so a copy of the session is asked, with a guard that blocks its
// tools and the live session's id for its cache.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

/** What the copy of the session was started with and asked. */
function copied(t) {
  const path = join(dirname(t.project), "pi.log");
  if (!existsSync(path)) return [];
  const entries = readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const copies = new Set(entries.filter((entry) => entry.guarded !== undefined).map((entry) => entry.pid));
  return entries.filter((entry) => copies.has(entry.pid)).map(({ pid: _pid, ...entry }) => entry);
}

export default {
  title: "a suggestion of the next message from a thread of pi",
  priority: 3,
  agent: "pi",
  model: { instanceId: "pi", model: "anthropic/claude-parity" },
  settings: {
    providerInstances: { pi: { driver: "pi", enabled: true, config: {} } },
    textGenerationModelSelection: { instanceId: "pi", model: "anthropic/claude-parity" },
    promptSuggestionsEnabled: true,
  },
  racing: {
    "provider-session.updated": "written by the session as it opens while the run's start stores its own events",
    "thread.metadata-updated": "the title is written by a pi of its own while the run stores its events",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const suggestion = await t.subscribe("suggestion", "orchestration.subscribePromptSuggestion", { threadId });
    await sendMessage(t, threadId, "first", "PARITY hello", { titleSeed: "Parity thread" });
    await turnEnds(thread, "completed", 1);
    await suggestion.waitFor((item) => item?.text === "Run the tests next.", "a suggestion");
    await thread.waitFor((item) => JSON.stringify(item).includes("A title from Pi"), "the title");
    await t.settle();
    t.record("what the copy was asked", copied(t));
    await suggestion.close();
    await thread.close();
  },
};
