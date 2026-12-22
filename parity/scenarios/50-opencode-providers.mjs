// What the provider list says about OpenCode: installed or not, its version,
// its models and skills, a server somebody else runs, and the words of each
// thing that can be wrong.
import { rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

/** The entry without what changes from run to run. */
function entry(value) {
  const found = value?.providers?.find((provider) => provider.instanceId === "opencode");
  if (!found) return null;
  const { checkedAt: _checkedAt, versionAdvisory, ...rest } = found;
  const { checkedAt: _advised, ...advisory } = versionAdvisory ?? {};
  return { ...rest, ...(versionAdvisory ? { versionAdvisory: advisory } : {}) };
}

export default {
  title: "opencode in the provider list",
  priority: 1,
  agent: "opencode",
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: true, config: {} } } },
  async run(t) {
    await t.connect();
    // Read from the snapshot: the answer of the refresh lists every provider,
    // and talia says of the others that it cannot install or sign them in.
    const look = async (label, payload = {}) => {
      await t.call(`${label}: asked`, "server.refreshProviders", { instanceId: "opencode", omitProviders: true, ...payload });
      const config = await t.subscribe(label, "subscribeServerConfig", {}, { recorded: false });
      const { config: current } = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
      t.record(label, entry(current));
      await config.close();
    };
    const change = async (label, config, enabled = true) => {
      await t.call(`${label}: saved`, "server.updateSettings", {
        patch: { providerInstances: { opencode: { driver: "opencode", enabled, config } } },
      });
      await t.settle(1500);
      await look(label);
    };

    await look("installed");
    await look("in the project", { cwd: t.project });
    const configured = join(t.project, "opencode.jsonc");
    writeFileSync(configured, "{}");
    await look("a project with models of its own", { cwd: t.project, workspaceSnapshotsOnDemand: true });
    rmSync(configured);
    await change("with models of its own", {
      customModels: ["local/mine", { slug: "anthropic/claude-parity", name: "My Claude" }],
    });
    await change("no such program", { binaryPath: join(dirname(t.home), "nowhere", "opencode") });
    await change("no server there", { serverUrl: "http://127.0.0.1:9" });
    await change("not a url", { serverUrl: "ftp://somewhere" });
    await change("off", {}, false);
    await change("on again", {});
  },
};
