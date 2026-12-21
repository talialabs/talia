// Reading and changing settings: the answer, the config stream's update and
// what is written to settings.json.
export default {
  title: "settings",
  priority: 1,
  covers: [
    "setting:providerInstances",
    "setting:providerInstances.*.driver",
    "setting:providerInstances.*.enabled",
    "setting:providerInstances.*.environment",
    "setting:providerInstances.*.config",
    "setting:providerInstances.*.config[claudeAgent].autoCompactWindow",
    "setting:providerInstances.*.config[claudeAgent].binaryPath",
    "setting:providerInstances.*.config[claudeAgent].customModels",
    "setting:providerInstances.*.config[claudeAgent].enabled",
    "setting:providerInstances.*.config[claudeAgent].homePath",
    "setting:providerInstances.*.config[claudeAgent].idleCompaction",
    "setting:providerInstances.*.config[claudeAgent].launchArgs",
    "setting:responseStreamingMode",
    "setting:defaultModelSelection",
    "setting:defaultRuntimeMode",
    "setting:textGenerationModelSelection",
  ],
  async run(t) {
    await t.connect();
    const config = await t.subscribe("config stream", "subscribeServerConfig", {});
    await config.waitFor((item) => item.type === "snapshot", "the snapshot");
    await t.call("get settings", "server.getSettings", {});
    const patch = {
      defaultModelSelection: t.model,
      defaultRuntimeMode: "approval-required",
      responseStreamingMode: "paragraph",
      textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
      providerInstances: {
        claudeAgent: {
          driver: "claudeAgent",
          enabled: true,
          environment: [{ name: "PARITY", value: "1", sensitive: false }],
          config: {
            enabled: true,
            binaryPath: "claude",
            homePath: "",
            autoCompactWindow: "300000",
            idleCompaction: "default",
            customModels: ["claude-parity-1"],
            launchArgs: "--verbose",
          },
        },
      },
    };
    await t.call("update settings", "server.updateSettings", { patch });
    await config.waitFor((item) => item.type === "settingsUpdated", "the settings update");
    await config.close();
    await t.call("settings after the update", "server.getSettings", {});
  },
};
