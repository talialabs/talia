// What the UI asks of the server itself while it loads.
export default {
  title: "server config and environment",
  priority: 1,
  async run(t) {
    await t.connect();
    const config = await t.subscribe("config stream", "subscribeServerConfig", {});
    await config.waitFor((item) => item.type === "snapshot", "the snapshot");
    await config.close();
    await t.call("get config", "server.getConfig", {});
    await t.call("report client activity", "server.reportClientActivity", {
      clientId: "parity-client",
      clientKind: "web",
      visible: true,
      focused: true,
      recentlyInteracted: true,
      appState: "active",
      scopes: [],
      observedAt: t.now(),
    });
    const access = await t.subscribe("auth access", "subscribeAuthAccess", {});
    await access.waitFor(() => true, "the snapshot");
    await access.close();
    const clones = await t.subscribe("project clones", "subscribeProjectClones", {});
    await clones.waitFor(() => true, "the list");
    await clones.close();
  },
};
