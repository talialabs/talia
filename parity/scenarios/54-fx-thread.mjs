// A thread of fx: the provider list with a folder's skills, a streamed answer, a
// permission, a subagent, a model of another backend, a message into a running
// turn, a Stop, and the thread going on after it in a new process. Also what fx
// was asked to do all along.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

/** What fx was asked, without the text blocks the server puts before the user's. */
function asked(t) {
  const path = join(dirname(t.project), "fx.log");
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .map((entry) =>
      entry.method === "session/prompt"
        ? { ...entry, params: { ...entry.params, prompt: entry.params.prompt.slice(-1) } }
        : entry,
    );
}

export default {
  title: "turns against fx",
  priority: 1,
  agent: "fx",
  model: { instanceId: "fx", model: "default" },
  // talia does not show an ACP agent's suggestions, and so does not ask for them.
  settings: {
    promptSuggestionsEnabled: false,
    providerInstances: { fx: { driver: "fx", enabled: true, config: {} } },
  },
  async run(t) {
    const skill = join(t.project, ".fx", "skills", "parity");
    mkdirSync(skill, { recursive: true });
    writeFileSync(join(skill, "SKILL.md"), "---\nname: parity\ndescription: For the parity run\n---\n");
    await t.connect();
    // The whole list has every other provider in it, so only fx is compared.
    const refreshed = await t.call(
      "fx in this folder",
      "server.refreshProviders",
      { instanceId: "fx", cwd: t.project },
      { recorded: false },
    );
    const { checkedAt: _at, versionAdvisory: _version, ...fx } = refreshed.value.providers.find(
      (provider) => provider.instanceId === "fx",
    );
    t.record("fx in the list", {
      ...fx,
      workspaceSnapshots: fx.workspaceSnapshots?.map(({ checkedAt: _checked, ...rest }) => rest),
    });

    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    await sendMessage(t, threadId, "tool", "PARITY TOOL please");
    const request = await thread.waitFor(
      (item) =>
        eventOf("turn-item.updated")(item) &&
        item.event.payload.type === "approval_request" &&
        item.event.payload.status === "waiting",
      "a permission request",
    );
    await t.settle();
    await t.dispatch("allow the tool", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId: request.event.payload.requestId,
      decision: "accept",
    });
    await turnEnds(thread, "completed", 2);
    await t.settle();

    await sendMessage(t, threadId, "sub", "PARITY SUB please", {
      modelSelection: { instanceId: "fx", model: "codex:gpt-6.1-sol", options: [{ id: "effort", value: "high" }] },
    });
    await turnEnds(thread, "completed", 3);
    await t.settle();

    await sendMessage(t, threadId, "steered", "PARITY STEER the work");
    await thread.waitFor((item) => JSON.stringify(item).includes("fx is working."), "the reply to begin");
    await t.settle();
    await sendMessage(t, threadId, "also", "and this too");
    await turnEnds(thread, "completed", 4);
    await t.settle();

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 5,
      "the fifth run",
    );
    await thread.waitFor((item) => JSON.stringify(item).includes("sleep 600"), "the command");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 5);
    await t.settle();

    await sendMessage(t, threadId, "after", "PARITY hello after");
    await turnEnds(thread, "completed", 6);
    await t.settle();
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
    t.record("what fx was asked", asked(t));
  },
};
