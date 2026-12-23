// The event stream of OpenCode 2 breaks: in the middle of a turn that asks for a
// permission meanwhile and goes on, and of one that ends; and between the turns
// while a shell, a subagent and a script run, of which first one ends meanwhile
// and then the others. What was missed is read from OpenCode's history and lists.
// It is over within a minute, when a server first tidies its log.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnIsKept } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

export default {
  title: "opencode 2 is lost and heard again",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: {
    "provider-session.updated": "written by the session's own writer beside the events of the run",
    "provider-thread.updated": "what is found again of a thread, of the row of its shell and of its subagent is written side by side",
  },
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
    let runs = 0;
    const ended = async (status = "completed") => {
      runs += 1;
      await turnIsKept(thread, status, runs);
      await t.settle();
    };
    const sandbox = dirname(t.project);
    const wake = (word) => writeFileSync(join(sandbox, "opencode2.wake"), word);
    let drops = 0;
    /** The server is heard again after one more loss. */
    const heard = async () => {
      drops += 1;
      const file = join(sandbox, "opencode2.heard");
      for (let tries = 0; !existsSync(file) || Number(readFileSync(file, "utf8")) < drops; tries += 1) {
        if (tries === 120) throw new Error(`loss ${drops} was not made up for`);
        await t.settle(500);
      }
      await t.settle();
    };

    await sendMessage(t, threadId, "asks", "PARITY DROP ASK");
    const waits = (item) =>
      item.kind === "event" &&
      item.event.type === "turn-item.updated" &&
      item.event.payload.type === "approval_request" &&
      item.event.payload.status === "waiting";
    const asked = await thread.waitFor(waits, "the question that nobody heard");
    await heard();
    await t.dispatch("accept", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId: asked.event.payload.requestId,
      decision: "accept",
    });
    await ended();

    await sendMessage(t, threadId, "ends", "PARITY DROP FINISHED");
    await ended();
    await heard();

    await sendMessage(t, threadId, "shell", "PARITY SHELL BACKGROUND");
    await ended();
    await sendMessage(t, threadId, "script", "PARITY SCRIPT BACKGROUND");
    await ended();
    await sendMessage(t, threadId, "subagent", "PARITY DELEGATE BACKGROUND KEPT");
    await ended();
    wake("begin");
    await t.settle(1500);
    // Its end is missed, its report is not.
    wake("drop shell");
    await heard();
    await ended();
    // Their reports are missed, and so is what the model says to them.
    wake("drop rest");
    await heard();

    await sendMessage(t, threadId, "after", "PARITY hello after");
    await ended();
    await thread.close();

    const whole = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    for (const subagent of whole?.subagents ?? []) {
      await t.call("the subagent's thread", "orchestration.getThreadProjection", {
        threadId: subagent.childThreadId,
      });
    }
    recordOpencode2(t);
  },
};
