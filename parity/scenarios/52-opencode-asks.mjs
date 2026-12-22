// A thread of OpenCode that has to ask: a command allowed once, allowed for
// good, refused, and stopped while it asks; a question; a message taken into a
// running turn. Also what OpenCode was told of each.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

// The card, not the runtime request: it is the last of the records, and what the
// user answers.
const card = (type, seen) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting" &&
  !seen.has(item.event.payload.requestId);

/** The answers OpenCode got, and the rules its sessions were given. */
function told(t) {
  const path = join(dirname(t.project), "opencode.log");
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .filter((entry) => /^\/(permission|question)\/|\/abort$/.test(entry.path ?? "") || entry.body?.permission)
    .map(({ pid: _pid, ...entry }) => entry);
}

export default {
  title: "approvals, a question and a steer against opencode",
  priority: 1,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
  agent: "opencode",
  model: { instanceId: "opencode", model: "anthropic/claude-parity" },
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const seen = new Set();
    const request = async (name, type) => {
      const asked = await thread.waitFor(card(type, seen), `the request of ${name}`);
      seen.add(asked.event.payload.requestId);
      await t.settle();
      return asked.event.payload;
    };
    const respond = (name, requestId, more) =>
      t.dispatch(name, { type: "runtime-request.respond", commandId: t.id(name), threadId, requestId, ...more });

    for (const [index, decision] of ["accept", "acceptAlways", "decline"].entries()) {
      await sendMessage(t, threadId, decision, `PARITY ASK, to ${decision}`);
      const { requestId } = await request(decision, "approval_request");
      await respond(`${decision} the command`, requestId, { decision });
      await turnEnds(thread, "completed", index + 1);
      await t.settle();
    }

    await sendMessage(t, threadId, "stopped", "PARITY ASK, then Stop");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 4,
      "the fourth run",
    );
    await request("the stopped turn", "approval_request");
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 4);
    await t.settle();

    await sendMessage(t, threadId, "question", "PARITY QUESTION for you");
    const question = await request("the question", "user_input_request");
    await respond("answer the question", question.requestId, { answers: { [question.questions[0].id]: "Blue" } });
    await turnEnds(thread, "completed", 5);
    await t.settle();

    await sendMessage(t, threadId, "steered", "PARITY STEER me");
    await thread.waitFor((item) => JSON.stringify(item).includes("Waiting for more."), "the reply so far");
    await t.settle();
    await sendMessage(t, threadId, "steer", "and be quick");
    await turnEnds(thread, "completed", 6);
    await t.settle();
    await thread.close();
    t.record("what opencode was told", told(t));
  },
};
