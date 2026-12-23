// The budgets of an OpenCode 2 Console workspace as the provider list shows
// them, and a delegated task for a model whose budget is used up: after a turn
// has failed on it, the task is held back instead of started.
import { createProject, createThread, sendMessage, threadPayload } from "./shared/flows.mjs";

const target = { providerInstanceId: "opencode", model: "anthropic/claude-parity" };

export default {
  title: "a used-up budget of opencode 2",
  priority: 2,
  // Upstream against itself differs in this too.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  // What talia does not offer yet of OpenCode 2, as in scenario 64.
  unbuilt: Object.fromEntries(
    [
      "supportsActiveSteering",
      "canReadThreadSnapshot",
      "canRollbackThread",
      "canForkThread",
      "canForkFromTurn",
      "providerCanRollbackConversation",
      "providerRollbackReturnsSnapshot",
      "providerCanReadConversationSnapshot",
      "supportsSubagents",
      "exposesSubagentThreadIds",
      "emitsSubagentLifecycle",
      "canWaitForSubagents",
      "approvalsCanOriginateFromSubagents",
      "supportsBackgroundWait",
    ].map((key) => [key, "not built"]),
  ),
  derived: "the task's thread is named by chance",
  agent: "opencode2",
  settings: {
    providerInstances: {
      opencode: {
        driver: "opencode",
        enabled: true,
        environment: [{ name: "PARITY_CONSOLE", value: "1", sensitive: false }],
        config: { binaryPath: "opencode2" },
      },
    },
  },
  async run(t) {
    await t.connect();
    const asked = { instanceId: "opencode", omitProviders: true };
    await t.call("refresh", "server.refreshProviders", asked, { recorded: false });
    const config = await t.subscribe("config", "subscribeServerConfig", {}, { recorded: false });
    const { config: current } = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
    await config.close();
    const found = current.providers.find((provider) => provider.instanceId === "opencode");
    const { checkedAt: _checkedAt, ...limits } = found?.usageLimits ?? {};
    t.record("the budgets", limits);

    const projectId = await createProject(t);
    // Watched without being recorded: the threads of other scenarios compare
    // what a turn publishes.
    const shown = async (id) => {
      const stream = await t.subscribe("follow", "orchestration.subscribeThread", threadPayload(id), {
        recorded: false,
      });
      const { projection } = await stream.waitFor((item) => item.kind === "snapshot", "the thread");
      await stream.close();
      return projection;
    };
    const until = async (what, look) => {
      for (let tries = 0; tries < 60; tries += 1) {
        const found = await look();
        if (found) return found;
        await t.settle(500);
      }
      throw new Error(`${what} did not come`);
    };
    const runs = async (id) => (await shown(id)).runs.map(({ status }) => status);

    const person = await createThread(t, projectId, { name: "person", model: { instanceId: "opencode", model: target.model } });
    await sendMessage(t, person, "spend", "PARITY QUOTA");
    await until("the failure", async () => (await runs(person)).includes("failed"));
    t.record("the turn that fails on the budget", await runs(person));
    // The reading that names the budget, newer than the failure.
    await t.call("again", "server.refreshProviders", asked, { recorded: false });
    await t.settle(3000);

    const parent = await createThread(t, projectId, { name: "parent" });
    const call = { task: "PARITY SAY done", target };
    await sendMessage(t, parent, "delegate", `PARITY CALL delegate_task ${JSON.stringify(call)}`);
    const child = await until("the task", async () => {
      const [, id] = /childThreadId\\*":\\*"([^"\\]+)/.exec(JSON.stringify(await shown(parent))) ?? [];
      return id;
    });
    await t.settle(5000);
    const held = await shown(child);
    t.record("the task that is held", {
      runs: held.runs.map(({ status }) => status),
      attempts: held.attempts.map(({ status }) => status),
      providerTurns: held.providerTurns.length,
    });
  },
};
