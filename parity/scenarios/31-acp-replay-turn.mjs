// Upstream's replay agent, added by its command: what the provider list says of
// it, text, tool calls, a diff, a plan, a permission given and refused, a
// question, the thread after a restart of the server, a message sent into a
// running turn, and Stop.
import { openThread, sendMessage, turnEnds, watchThread, eventOf } from "./shared/flows.mjs";
import { played, replay } from "./shared/replay.mjs";

const card = (type, seen) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting" &&
  !seen.has(item.event.payload.requestId);

export default {
  ...replay,
  title: "turns against an added ACP agent",
  priority: 2,
  async run(t) {
    await t.connect();
    // Until the agent has been asked what it offers.
    await t.settle(12000);
    // Only its own entry: the rest of the configuration is scenario 02's.
    const config = await t.subscribe("config", "subscribeServerConfig", {}, { recorded: false });
    const snapshot = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
    await config.close();
    const added = snapshot.config.providers.find((provider) => provider.instanceId === "devReplay");
    t.record("the added agent in the provider list", added, { rows: ["rpc:server.getConfig"] });
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const seen = new Set();
    let run = 0;
    const completes = async () => {
      await turnEnds(thread, "completed", ++run);
      await t.settle();
    };
    const asked = async (type, stream = thread) => {
      const item = await stream.waitFor(card(type, seen), type);
      seen.add(item.event.payload.requestId);
      await t.settle();
      return item.event.payload;
    };
    const respond = (name, requestId, more) =>
      t.dispatch(name, {
        type: "runtime-request.respond",
        commandId: t.id(name),
        threadId,
        requestId,
        ...more,
      });

    // The showcase edits a file, which is asked about.
    await sendMessage(t, threadId, "tour", "show me around");
    const edit = await asked("approval_request");
    await respond("accept the edit", edit.requestId, { decision: "accept" });
    await completes();

    await sendMessage(t, threadId, "write", "write the probe", played("approval"));
    const write = await asked("approval_request");
    await respond("decline the write", write.requestId, { decision: "decline" });
    await completes();

    await sendMessage(t, threadId, "ask", "ask me", played("question"));
    const question = await asked("user_input_request");
    const [first] = question.questions;
    await respond("answer", question.requestId, { answers: { [first.id]: first.options[0].label } });
    await completes();

    await thread.close();
    await t.restart();
    await t.connect("reconnect");
    const again = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "and once more", played("multi-turn"));
    await turnEnds(again, "completed", ++run);
    await again.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    await t.settle();

    // A message while a permission is asked for: the turn starts over with it.
    await sendMessage(t, threadId, "held", "write it again", played("approval"));
    const created = await again.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === run + 1,
      "the run",
    );
    await asked("approval_request", again);
    await sendMessage(t, threadId, "steer", "somewhere else", played("approval"));
    const queued = await again.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === run + 2,
      "the queued run",
    );
    await t.settle();
    await t.dispatch("steer now", {
      type: "queued-message.promote-to-steer",
      commandId: t.id("steer-now"),
      threadId,
      queuedRunId: queued.event.payload.id,
      targetRunId: created.event.payload.id,
    });
    await asked("approval_request", again);
    await t.dispatch("stop", {
      type: "run.interrupt",
      commandId: t.id("stop"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(again, "interrupted", ++run);
    await t.settle();
    await again.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
