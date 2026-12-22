// `/goal` in a thread of Codex: a goal that goes on in turns of its own, one
// that is stopped, one Codex leaves lying, and what the command answers.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const says = (text) => (item) =>
  eventOf("turn-item.updated")(item) &&
  item.event.payload.type === "assistant_message" &&
  item.event.payload.text === text;

export default {
  title: "goals of codex",
  priority: 1,
  codex: true,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    let runs = 0;
    const command = async (name, text, status = "completed") => {
      await sendMessage(t, threadId, name, text);
      const run = await turnEnds(thread, status, ++runs);
      await t.settle();
      return run;
    };
    await command("none", "/goal");
    await command("nothing to go on with", "/goal resume");
    await command("nothing to clear", "/goal clear");
    await command("reach", "/goal PARITY GOAL 3");
    await command("reached", "/goal");
    await command("too long", `/goal ${"x".repeat(4001)}`, "failed");

    await sendMessage(t, threadId, "held", "/goal PARITY GOAL HOLD");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === runs + 1,
      "its run",
    );
    const runId = created.event.payload.id;
    await thread.waitFor((item) => says("Step 2.")(item) && item.event.payload.runId === runId, "the second step");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId,
    });
    await turnEnds(thread, "interrupted", ++runs);
    await t.settle();
    await command("a message meanwhile", "PARITY hello");
    await command("paused", "/goal");
    await command("clear", "/goal clear");

    // Codex does nothing more: after five seconds the goal pauses.
    await command("left", "/goal PARITY GOAL REST");
    await command("pause", "/goal pause");
    await thread.close();
  },
};
