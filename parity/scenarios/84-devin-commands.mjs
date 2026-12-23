// Devin, an agent of the ACP Registry that has its client run its commands: in
// a thread that asks, one is allowed, refused, not asked for and stopped, and in
// one with full access they run.
import { openThread, sendMessage, turnEnds, createThread, watchThread } from "./shared/flows.mjs";

const DEVIN = {
  driver: "acpRegistry",
  enabled: true,
  config: { source: "registry", agentId: "devin", commandPath: "devin" },
};

const itemIs = (type, status, seen = new Set()) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === status &&
  !seen.has(item.event.payload.id);

export default {
  title: "an ACP agent's commands, run for it (Devin)",
  priority: 1,
  agent: "devin",
  model: { instanceId: "devin", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { devin: DEVIN } },
  async run(t) {
    await t.connect();
    const { projectId, threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const seen = new Set();
    const answer = async (name, decision) => {
      const asked = await thread.waitFor(itemIs("approval_request", "waiting", seen), "a permission request");
      seen.add(asked.event.payload.id);
      await t.settle();
      await t.dispatch(name, {
        type: "runtime-request.respond",
        commandId: t.id(name),
        threadId,
        requestId: asked.event.payload.requestId,
        decision,
      });
    };

    await sendMessage(t, threadId, "rush", "PARITY RUSH");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    for (const [index, decision] of ["decline", "accept"].entries()) {
      await sendMessage(t, threadId, decision, "PARITY RUN");
      await answer(decision, decision);
      await turnEnds(thread, "completed", index + 2);
      await t.settle();
    }
    // That was for its turn alone.
    await sendMessage(t, threadId, "rush-again", "PARITY RUSH");
    await turnEnds(thread, "completed", 4);
    await t.settle();

    await sendMessage(t, threadId, "hold", "PARITY HOLD");
    await answer("allow it", "accept");
    const running = (item) =>
      itemIs("command_execution", "running")(item) && JSON.stringify(item.event.payload).includes("begun");
    const held = await thread.waitFor(running, "the command to have written");
    await t.dispatch("stop", {
      type: "run.interrupt",
      commandId: t.id("stop"),
      threadId,
      runId: held.event.payload.runId,
    });
    await turnEnds(thread, "interrupted", 5);
    await t.settle();
    // Ended here: at the server's end nothing orders the two threads' sessions.
    const attached = await thread.waitFor(
      (item) => item.kind === "event" && item.event.type === "provider-session.updated",
      "the thread's session",
    );
    await t.dispatch("detach", {
      type: "provider-session.detach",
      commandId: t.id("detach"),
      threadId,
      providerSessionId: attached.event.payload.id,
    });
    await t.settle();
    await thread.close();

    const freeId = await createThread(t, projectId, { name: "free" });
    const free = await watchThread(t, freeId, "free thread");
    for (const [index, name] of ["RUSH", "RUN", "PLAN"].entries()) {
      await sendMessage(t, freeId, `free-${name.toLowerCase()}`, `PARITY ${name}`);
      await turnEnds(free, "completed", index + 1);
      await t.settle();
    }
    await free.close();
    for (const id of [threadId, freeId]) {
      await t.call(`projection of ${id === threadId ? "asking" : "free"}`, "orchestration.getThreadProjection", {
        threadId: id,
      });
    }
  },
};
