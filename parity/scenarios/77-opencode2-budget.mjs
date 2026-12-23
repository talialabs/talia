// The budgets of an OpenCode 2 Console workspace as the provider list shows
// them: the Go plan's windows, a used-up budget with the models it is for, the
// workspace's name and its usage page.
export default {
  title: "the budgets of an opencode 2 workspace",
  priority: 2,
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
  },
};
