// A Codex older than 0.149.0, which upstream's manifest rates broken: the
// provider list warns of it, and a message gets the refusal instead of a turn.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "a codex that is too old",
  priority: 2,
  codex: true,
  async run(t) {
    await t.connect();
    const old = { name: "FAKE_CODEX_VERSION", value: "0.148.0", sensitive: false };
    await t.call("an old codex", "server.updateSettings", {
      patch: { providerInstances: { codex: { driver: "codex", enabled: true, environment: [old] } } },
    });
    await t.settle(3000);
    await t.call("the list", "server.refreshProviders", { instanceId: "codex" });
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "failed", 1);
    await t.settle();
    await thread.close();
  },
};
