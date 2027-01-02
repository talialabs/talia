// A thread of Pi: a streamed answer, a command with its output, the other kinds
// of items, an approval, a question, a message taken into a running turn, a Stop
// that is ahead of Pi's own end of the run and one that is behind it, a failed
// turn, a Pi that dies, and the thread going on after the server was restarted.
// Also what Pi was asked to do all along.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, sendMessage, turnIsKept, watchThread } from "./shared/flows.mjs";

const card = (type, seen) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting" &&
  !seen.has(item.event.payload.requestId);

/** The commands of the Pis that held a session: the status checks run beside them. */
function asked(t) {
  const path = join(dirname(t.project), "pi.log");
  if (!existsSync(path)) return [];
  const entries = readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const held = new Set(entries.filter((entry) => entry.start && !entry.ephemeral).map((entry) => entry.pid));
  return entries.filter((entry) => held.has(entry.pid)).map(({ pid: _pid, ...entry }) => entry);
}

export default {
  title: "turns against pi",
  priority: 2,
  agent: "pi",
  model: { instanceId: "pi", model: "anthropic/claude-parity" },
  // A suggestion of the next message is asked of a copy of the session beside
  // the turns that follow, in no fixed order.
  settings: {
    providerInstances: { pi: { driver: "pi", enabled: true, config: {} } },
    promptSuggestionsEnabled: false,
  },
  racing: { "provider-session.updated": "written by the session as it opens while the run's start stores its own events" },
  endedTwice: { command_execution: "the Stop ends Pi, and its adapter and the release of the session both end the command" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const said = async (words) => {
      await thread.waitFor((item) => JSON.stringify(item).includes(words), words);
      await t.settle();
    };
    // Items are listed by the millisecond a server read them in: Pi makes its next
    // call only once what was before it is stored.
    const step = async (before, what) => {
      await thread.waitFor(before, what);
      writeFileSync(join(dirname(t.project), "pi.step"), "");
    };
    const turn = async (name, text, ordinal, { status = "completed", steps = [] } = {}) => {
      await sendMessage(t, threadId, name, text);
      for (const words of steps) await step((item) => JSON.stringify(item).includes(words), words);
      await turnIsKept(thread, status, ordinal);
      await t.settle();
    };
    const seen = new Set();
    const request = async (name, type) => {
      const found = await thread.waitFor(card(type, seen), `the request of ${name}`);
      seen.add(found.event.payload.requestId);
      await t.settle();
      return found.event.payload;
    };
    const respond = (name, requestId, more) =>
      t.dispatch(name, { type: "runtime-request.respond", commandId: t.id(name), threadId, requestId, ...more });

    await turn("first", "PARITY hello", 1);
    await turn("run", "PARITY RUN a command, PARITY STEPS", 2, { steps: ["Running the command."] });
    await turn("items", "PARITY ITEMS, PARITY STEPS", 3, { steps: ["Looking around.", "call-read-", "call-edit-"] });

    for (const [index, decision] of ["accept", "decline"].entries()) {
      await sendMessage(t, threadId, decision, `PARITY ASK, to ${decision}`);
      const { requestId } = await request(decision, "approval_request");
      await respond(`${decision} the command`, requestId, { decision });
      await turnIsKept(thread, "completed", 4 + index);
      await t.settle();
    }

    await sendMessage(t, threadId, "question", "PARITY QUESTION for you");
    const question = await request("the question", "user_input_request");
    await respond("answer the question", question.requestId, { answers: { [question.questions[0].id]: "Blue" } });
    await turnIsKept(thread, "completed", 6);
    await t.settle();

    await sendMessage(t, threadId, "steered", "PARITY STEER me");
    await said("Waiting for a second word.");
    await sendMessage(t, threadId, "steer", "and be quick");
    await turnIsKept(thread, "completed", 7);
    await t.settle();

    // Pi's run ends behind the Stop, which ends Pi before the usage is asked for,
    // and ahead of it, with its usage.
    for (const [ordinal, text] of [[8, "PARITY HOLD, PARITY STEPS"], [9, "PARITY HOLD OUT, PARITY STEPS"]]) {
      await sendMessage(t, threadId, `hold ${ordinal}`, text);
      const created = await thread.waitFor(
        (item) => eventOf("run.created")(item) && item.event.payload.ordinal === ordinal,
        `run ${ordinal}`,
      );
      const ofRun = (type) => (item) =>
        item.kind === "event" &&
        item.event.type === "turn-item.updated" &&
        item.event.payload.runId === created.event.payload.id &&
        item.event.payload.type === type;
      await step(ofRun("assistant_message"), `the words of run ${ordinal}`);
      await thread.waitFor(ofRun("command_execution"), `the command of run ${ordinal}`);
      await t.settle();
      await t.dispatch(`interrupt ${ordinal}`, {
        type: "run.interrupt",
        commandId: t.id(`interrupt-${ordinal}`),
        threadId,
        runId: created.event.payload.id,
      });
      await turnIsKept(thread, "interrupted", ordinal);
      await t.settle();
    }

    await turn("fail", "PARITY FAIL now", 10, { status: "failed" });
    await turn("crash", "PARITY CRASH now", 11, { status: "failed" });
    await turn("again", "PARITY hello again", 12);
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const after = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnIsKept(after, "completed", 13);
    await t.settle();
    await after.close();
    t.record("what pi was asked", asked(t));
  },
};
