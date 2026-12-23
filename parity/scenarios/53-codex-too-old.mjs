// A Codex older than 0.149.0, which upstream's manifest rates broken: the
// provider list warns of it, and a message gets the refusal instead of a turn.
import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "a codex that is too old",
  priority: 2,
  codex: true,
  // Upstream takes the first checkpoint in a child of the run's start
  // (`RunExecutionService.forkBaseline`), which is interrupted when the refused
  // session ends that start before git is done. talia finishes it.
  racingRefs: { "/ordinal/0": "upstream writes it only when git is quicker than the refusal" },
  async run(t) {
    await t.connect();
    const old = { name: "FAKE_CODEX_VERSION", value: "0.148.0", sensitive: false };
    await t.call("an old codex", "server.updateSettings", {
      patch: { providerInstances: { codex: { driver: "codex", enabled: true, environment: [old] } } },
    });
    await t.settle(3000);
    // Codex's entry alone: the list also shows providers talia does not have.
    const list = await t.call("the list", "server.refreshProviders", { instanceId: "codex" }, { recorded: false });
    const codex = list.value.providers.find((it) => it.instanceId === "codex");
    const { version, status, compatibilityAdvisory } = codex;
    t.record("codex in the list", { version, status, message: codex.message ?? null, compatibilityAdvisory });
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "failed", 1);
    await t.settle();
    await thread.close();
  },
};
