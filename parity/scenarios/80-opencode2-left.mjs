// What an OpenCode 2 agent leaves running after its turn, and what a person sees
// of it: a shell whose row goes on and says how it ends, one that the agent waits
// for and only a person can end, a subagent that asks a question after the turn
// that called it, Stop, and what is found running after a restart, where the
// scripts can at first not be listed.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { openThread, sendMessage, turnIsKept, watchThread } from "./shared/flows.mjs";
import { recordOpencode2 } from "./shared/opencode2.mjs";

const itemIs = (type, status) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === status;

export default {
  title: "what opencode 2 leaves running",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run" },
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
    let watched = thread;
    let runs = 0;
    const ended = async (status = "completed") => {
      runs += 1;
      await turnIsKept(watched, status, runs);
      await t.settle();
    };
    const sandbox = dirname(t.project);
    const wake = (word) => writeFileSync(join(sandbox, "opencode2.wake"), word);
    const more = async () => {
      wake("output");
      // Running shells are read every two seconds.
      await new Promise((resolve) => setTimeout(resolve, 3000));
      await t.settle();
    };

    await sendMessage(t, threadId, "shell", "PARITY SHELL BACKGROUND");
    await ended();
    await more();
    wake("shell");
    await ended();

    await sendMessage(t, threadId, "awaited", "PARITY SHELL BACKGROUND AWAIT PERSON");
    await ended();
    wake("shell");
    await ended();

    await sendMessage(t, threadId, "asks", "PARITY DELEGATE BACKGROUND ASKS");
    await ended();
    wake("subagent");
    const asked = await watched.waitFor(itemIs("approval_request", "waiting"), "the subagent's question");
    await t.settle();
    await t.dispatch("accept", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId: asked.event.payload.requestId,
      decision: "accept",
    });
    await ended();

    // Stop ends what runs beside the turn, whoever left it there.
    await sendMessage(t, threadId, "left", "PARITY SHELL BACKGROUND");
    await ended();
    await sendMessage(t, threadId, "left too", "PARITY SCRIPT BACKGROUND");
    await ended();
    await sendMessage(t, threadId, "left also", "PARITY DELEGATE BACKGROUND");
    await ended();
    await sendMessage(t, threadId, "hold", "PARITY HOLD");
    const holds = (item) => JSON.stringify(item).includes("Holding until interrupted.");
    await watched.waitFor(holds, "the reply so far");
    await t.settle();
    const projection = await t.call("thread before stop", "orchestration.getThreadProjection", { threadId });
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: projection.runs.at(-1).id,
    });
    await ended("interrupted");

    await sendMessage(t, threadId, "shell again", "PARITY SHELL BACKGROUND");
    await ended();
    await sendMessage(t, threadId, "script", "PARITY SCRIPT BACKGROUND");
    await ended();
    await thread.close();

    // Both reads of the first load fail.
    writeFileSync(join(sandbox, "opencode2.deaf"), "2");
    await t.restart();
    await t.connect("reconnect");
    watched = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY hello after");
    await ended();
    wake("shell");
    await ended();
    wake("script");
    await ended();
    await watched.close();

    const whole = await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    for (const subagent of whole?.subagents ?? []) {
      await t.call("the subagent's thread", "orchestration.getThreadProjection", {
        threadId: subagent.childThreadId,
      });
    }
    recordOpencode2(t);
  },
};
