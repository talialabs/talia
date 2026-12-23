// An instance's settings change while its thread is open: idle, with a turn that
// runs, with only a new custom model, and with only a new name. What becomes of
// the process and of the turn.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const fx = (more = {}) => ({ driver: "fx", enabled: true, config: {}, ...more });

/** A variable, which only a new process sees. */
const marked = (value) => [{ name: "PARITY_MARK", value, sensitive: false }];

export default {
  title: "a provider instance's settings change under a thread",
  priority: 2,
  agent: "fx",
  model: { instanceId: "fx", model: "default" },
  settings: { promptSuggestionsEnabled: false, providerInstances: { fx: fx() } },
  racing: { "provider-session.updated": "written by the release beside the events of the run it ends" },
  async run(t) {
    await t.connect();
    const change = async (what, instance) => {
      await t.call(what, "server.updateSettings", { patch: { providerInstances: { fx: instance } } }, { recorded: false });
      await t.settle();
    };
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const ends = async (status, ordinal) => {
      await turnEnds(thread, status, ordinal);
      await t.settle();
    };
    // Closing a process takes each server its own time, and what is sent
    // meanwhile waits for it, so each end is waited for.
    const seen = new Set();
    const stops = async (what) => {
      const stopped = await thread.waitFor(
        (item) =>
          eventOf("provider-session.updated")(item) &&
          item.event.payload.status === "stopped" &&
          !seen.has(item.event.id),
        `the process to end after ${what}`,
      );
      seen.add(stopped.event.id);
      await t.settle();
    };
    const asks = async () => {
      const request = await thread.waitFor(
        (item) =>
          eventOf("turn-item.updated")(item) &&
          item.event.payload.type === "approval_request" &&
          item.event.payload.status === "waiting",
        "a permission request",
      );
      await t.settle();
      return request.event.payload.requestId;
    };

    await sendMessage(t, threadId, "first", "PARITY hello");
    await ends("completed", 1);
    await change("a variable while idle", fx({ environment: marked("1") }));
    await stops("the variable");

    await sendMessage(t, threadId, "after the variable", "PARITY hello again");
    await ends("completed", 2);

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    await thread.waitFor((item) => JSON.stringify(item).includes("sleep 600"), "the command");
    await t.settle();
    await change("a name while a turn runs", fx({ environment: marked("1"), displayName: "Other" }));
    await change("a variable while a turn runs", fx({ environment: marked("2"), displayName: "Other" }));
    await ends("failed", 3);
    await stops("the second variable");

    await sendMessage(t, threadId, "tool", "PARITY TOOL please");
    const requestId = await asks();
    const models = fx({ environment: marked("2"), displayName: "Other", config: { customModels: ["parity-model"] } });
    await change("a custom model while a turn runs", models);
    await t.dispatch("allow the tool", {
      type: "runtime-request.respond",
      commandId: t.id("accept"),
      threadId,
      requestId,
      decision: "accept",
    });
    await ends("completed", 4);
    await stops("the model");

    await sendMessage(t, threadId, "after the model", "PARITY hello after");
    await ends("completed", 5);
    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};
