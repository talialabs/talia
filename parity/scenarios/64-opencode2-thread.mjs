// A thread of OpenCode 2: a streamed answer with its reasoning, a command with
// its output, a Stop, a failed turn, a compaction, an approval and a question,
// a message and a page shown from inside a script, and the thread going on after
// the server was restarted. Also what OpenCode was asked to do all along.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/** The requests that change something, without what differs between servers. */
function asked(t) {
  const path = join(dirname(t.project), "opencode2.log");
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    // The instructions name tools talia does not have yet. Of T3's own server,
    // which carries the token of this run, the shape of each addition counts.
    .filter((entry) => entry.method && entry.method !== "GET" && !/\/instructions\//.test(entry.path))
    .filter((entry) => !/\/mcp\//.test(entry.path) || entry.method === "PUT")
    .map(({ pid: _pid, ...entry }) => (/\/mcp\//.test(entry.path) ? { ...entry, body: shape(entry.body) } : entry));
}

/** What a value holds, without what it says. */
const shape = (value) =>
  typeof value === "object" && value !== null
    ? Object.fromEntries(Object.entries(value).map(([key, inner]) => [key, shape(inner)]))
    : typeof value;

const card = (type) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting";

export default {
  title: "turns against opencode 2",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  // What talia does not offer yet of OpenCode 2; take each out as it is built.
  unbuilt: Object.fromEntries(
    [
      "supportsActiveSteering",
      "canReadThreadSnapshot",
      "canRollbackThread",
      "canForkThread",
      "canForkFromTurn",
      "providerCanRollbackConversation",
      "providerRollbackReturnsSnapshot",
      "providerCanReadConversationSnapshot",
      "canWaitForSubagents",
      "supportsBackgroundWait",
    ].map((key) => [key, "not built"]),
  ),
  agent: "opencode2",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2" } } } },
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

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 3,
      "the third run",
    );
    await said(thread, "Holding until interrupted.");
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 3);
    await t.settle();

    await sendMessage(t, threadId, "fail", "PARITY FAIL now");
    await turnEnds(thread, "failed", 4);
    await t.settle();

    await sendMessage(t, threadId, "compact", "/compact");
    await turnEnds(thread, "completed", 5);
    await t.settle();

    // A mode that asks: a command is approved and a question is answered.
    await t.dispatch("ask from here on", {
      type: "thread.runtime-mode.set",
      commandId: t.id("approval-required"),
      threadId,
      runtimeMode: "approval-required",
    });
    const respond = async (type, name, answer) => {
      const asked = await thread.waitFor(card(type), type);
      await t.settle();
      await t.dispatch(name, {
        type: "runtime-request.respond",
        commandId: t.id(name),
        threadId,
        requestId: asked.event.payload.requestId,
        ...answer(asked.event.payload),
      });
    };
    await sendMessage(t, threadId, "approve", "PARITY RUN another command");
    await respond("approval_request", "accept", () => ({ decision: "accept" }));
    await turnEnds(thread, "completed", 6);
    await t.settle();
    await sendMessage(t, threadId, "question", "PARITY ASK me");
    await respond("user_input_request", "answer", ({ questions: [first] }) => ({
      answers: { [first.id]: first.options[0].label },
    }));
    await turnEnds(thread, "completed", 7);
    await t.settle();
    await sendMessage(t, threadId, "script", "PARITY SCRIPT");
    await turnEnds(thread, "completed", 8);
    await t.settle();
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(again, "completed", 9);
    await t.settle();
    await again.close();
    t.record("what opencode was asked", asked(t));
  },
};
