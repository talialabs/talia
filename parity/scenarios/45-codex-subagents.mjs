// Subagents of Codex: one with a tool call of its own, one whose subagent asks
// the person, one that is spoken to again, before and after a restart, and a Stop
// that ends one with its turn.
import { eventOf, openThread, sendMessage, subagentsSettle, turnEnds, watchThread } from "./shared/flows.mjs";

const waits = (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === "approval_request" &&
  item.event.payload.status === "waiting";
const works = (title) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === "subagent" &&
  item.event.payload.title === title;

export default {
  title: "subagents of codex",
  priority: 1,
  codex: true,
  racing: {
    "provider-session.updated": "written by the session that opens again while the run's start stores its own events",
    "thread.settled": "written by its own reader of the events",
    "thread.unsettled": "written by that reader too, when a settled subagent is spoken to again",
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    await sendMessage(t, threadId, "spawn", "PARITY SPAWN one");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    const row = (item) => works(null)(item) && item.event.payload.status === "completed";
    const { childThreadId } = (await thread.waitFor(row, "the subagent's end")).event.payload;
    const child = await watchThread(t, childThreadId);
    await t.settle();
    await child.close();

    await sendMessage(t, threadId, "nest", "PARITY NEST two");
    const asked = await thread.waitFor(waits, "a request for approval");
    await t.settle();
    await t.dispatch("accept the command", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId: asked.event.payload.requestId,
      decision: "accept",
    });
    await turnEnds(thread, "completed", 2);
    await t.settle();
    // Both subagents of this turn must be settled before one is spoken to again:
    // that one is unsettled, and the number of events would differ else.
    await subagentsSettle(t);

    await sendMessage(t, threadId, "again", "PARITY AGAIN please");
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();
    await t.restart();
    await t.connect("reconnect");
    const later = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY AGAIN after a restart");
    await turnEnds(later, "completed", 4);
    await t.settle();

    await sendMessage(t, threadId, "crew", "PARITY CREW of two");
    const created = await later.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 5,
      "the fifth run",
    );
    const busy = (item) => works("/root/crew")(item) && item.event.payload.progress !== undefined;
    await later.waitFor(busy, "the crew at work");
    await t.settle();
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(later, "interrupted", 5);
    await t.settle();
    await later.close();
  },
};
