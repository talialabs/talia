// MCP servers that Claude cannot use: which ones the app shows as broken, and
// when it stops to.
import { createProject, createThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const server = (name) => ({
  enabled: true,
  transport: { type: "http", url: `http://127.0.0.1:9/${name}`, headers: [] },
});
const named = (...names) => Object.fromEntries(names.map((name) => [name, server(name)]));

export default {
  title: "MCP servers that do not start",
  priority: 1,
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const mcpServers = named("works", "failed-one", "failed-two", "needs-auth-one", "late-failed-one");
    const inProject = named("failed-in-project");
    await t.call("add the servers", "server.updateSettings", {
      patch: { mcpServers, projectSettingsOverrides: { [projectId]: { mcpServers: inProject } } },
    });
    const threadId = await createThread(t, projectId);
    const thread = await watchThread(t, threadId);
    const config = await t.subscribe("config stream", "subscribeServerConfig", {}, { recorded: false });
    const failures = (item) => {
      const claude = item.payload?.providers?.find(({ instanceId }) => instanceId === "claudeAgent");
      return claude?.mcpStartupFailures ?? [];
    };
    // The whole config is compared in 02-server-config; here only what failed.
    const shown = async (label, names) => {
      const wanted = [...names].sort().join();
      const found = (item) => failures(item).map(({ name }) => name).sort().join() === wanted;
      t.record(label, failures(await config.waitFor(found, label)));
      await t.settle();
      t.record(`${label}, a moment later`, failures(config.items.findLast(({ type }) => type === "providerStatuses")));
    };

    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    const first = ["failed-one", "failed-two", "needs-auth-one", "failed-in-project", "failed-own"];
    await shown("what did not start", first);

    // One server was still starting: the next turn asks again.
    await sendMessage(t, threadId, "second", "PARITY hello again");
    await turnEnds(thread, "completed", 2);
    await shown("the late one too", [...first, "late-failed-one"]);

    // What the user changes or switches off is no longer shown.
    const changed = { ...server("failed-two"), enabled: false };
    await t.call("change the servers", "server.updateSettings", {
      patch: { mcpServers: { "failed-one": null, "failed-two": changed }, disabledAgentMcpServers: ["failed-own"] },
    });
    await shown("what is left after the change", ["needs-auth-one", "failed-in-project", "late-failed-one"]);
    await config.close();
    await thread.close();
  },
};
