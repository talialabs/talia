// A thread of OpenCode: a streamed answer, a command with its output, the other
// kinds of items, a Stop, a failed turn, and the thread going on after the
// server was restarted. Also what OpenCode was asked to do all along.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/**
 * The system prompt, without the texts about the server's own tools between its
 * first heading and what it says of the harness: they leave out the tools talia
 * does not have yet.
 */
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

export default {
  title: "turns against opencode",
  priority: 1,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const said = async (watched, words) => {
      await watched.waitFor((item) => JSON.stringify(item).includes(words), words);
      await t.settle();
    };

    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    await sendMessage(t, threadId, "run", "PARITY RUN a command");
    await turnEnds(thread, "completed", 2);
    await t.settle();

    await sendMessage(t, threadId, "items", "PARITY ITEMS");
    await turnEnds(thread, "completed", 3);
    await t.settle();

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 4,
      "the fourth run",
    );
    await said(thread, "Holding until interrupted.");
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 4);
    await t.settle();

    await sendMessage(t, threadId, "fail", "PARITY FAIL now");
    await turnEnds(thread, "failed", 5);
    await t.settle();
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(again, "completed", 6);
    await t.settle();
    await again.close();
    t.record("what opencode was asked", asked(t));
  },
};
