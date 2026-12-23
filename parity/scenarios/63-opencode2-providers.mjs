// What the provider list says about an OpenCode 2: its version, login state and
// models, in a project and outside one, a server somebody else runs, and the
// lists published again once OpenCode says they changed.
import { rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

/** The entry without what changes from run to run. */
function entry(value) {
  const found = value?.providers?.find((provider) => provider.instanceId === "opencode");
  if (!found) return null;
  const { checkedAt: _checkedAt, versionAdvisory, usageLimits, workspaceSnapshots, ...rest } = found;
  const { checkedAt: _advised, ...advisory } = versionAdvisory ?? {};
  const { checkedAt: _read, ...limits } = usageLimits ?? {};
  const folders = workspaceSnapshots?.map(({ checkedAt: _scanned, ...folder }) => folder);
  return {
    ...rest,
    ...(versionAdvisory ? { versionAdvisory: advisory } : {}),
    ...(usageLimits ? { usageLimits: limits } : {}),
    ...(folders ? { workspaceSnapshots: folders } : {}),
  };
}

export default {
  title: "opencode 2 in the provider list",
  priority: 2,
  agent: "opencode2",
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2" } } } },
  async run(t) {
    await t.connect();
    const look = async (label, payload = {}) => {
      // Of the answer only this entry: the list also holds agents that talia
      // shows otherwise on purpose.
      const asked = { instanceId: "opencode", omitProviders: true, ...payload };
      const answer = await t.call(`${label}: asked`, "server.refreshProviders", asked, { recorded: false });
      t.record(`${label}: answered`, entry(answer.value));
      const config = await t.subscribe(label, "subscribeServerConfig", {}, { recorded: false });
      const { config: current } = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
      t.record(label, entry(current));
      await config.close();
    };
    const change = async (label, config) => {
      await t.call(`${label}: saved`, "server.updateSettings", {
        patch: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2", ...config } } } },
      });
      await t.settle(1500);
      await look(label);
    };

    await look("installed");
    await look("in the project", { cwd: t.project });
    writeFileSync(join(t.project, "opencode.jsonc"), "{}");
    await look("a project with models of its own", { cwd: t.project, workspaceSnapshotsOnDemand: true });
    rmSync(join(t.project, "opencode.jsonc"));
    await change("with models of its own", {
      customModels: ["local/mine", { slug: "anthropic/claude-parity", name: "My Claude" }],
    });
    // The models listed before stay listed where upstream keeps them.
    await change("no server there", { serverUrl: "http://127.0.0.1:9" });
    await change("no such program", { binaryPath: join(dirname(t.home), "nowhere", "opencode2") });
    await change("on again", {});

    // OpenCode finishes discovering and says so: the models, and the commands
    // and skills of the folder, are published again without anybody asking.
    await look("before discovery ends", { cwd: t.project });
    const updates = await t.subscribe("discovery", "subscribeServerConfig", {}, { recorded: false });
    await updates.waitFor((item) => item.type === "snapshot", "the snapshot");
    writeFileSync(join(dirname(t.project), "opencode2-discovered"), "");
    const republished = (item) => {
      const found = entry(item.config ?? item.payload);
      const folder = found?.workspaceSnapshots?.find((one) => one.cwd === t.project);
      return (
        found?.models.some((model) => model.slug === "opencode/late-parity") &&
        folder?.skills.some((skill) => skill.name === "parity-late") &&
        folder.slashCommands.some((command) => command.name === "late") &&
        // The folder's models are the machine's again, so it lists none.
        folder.models === undefined
      );
    };
    const told = await updates.waitFor(republished, "the lists published again");
    t.record("discovery ended", entry(told.config ?? told.payload));
    await updates.close();
  },
};
