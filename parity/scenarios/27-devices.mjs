// The Device panel's calls on a machine without any phone or simulator tool:
// what it is told, and what is refused. Nothing is installed or started.
export default {
  title: "devices without tools",
  priority: 3,
  covers: ["setting:enableDeviceSupport", "setting:deviceOnboardingCompleted"],
  async run(t) {
    await t.connect();
    const devices = await t.subscribe("device state", "subscribeDeviceState", {});
    await devices.waitFor(() => true, "the first state");
    const call = (label, method, input) => t.call(label, method, input);
    const phone = { threadId: "parity-thread", deviceId: "emulator-5554", platform: "android" };
    await call("list while off", "device.list", {});
    await call("look at the tools", "device.list", { inspectOnly: true });
    await call("open an emulator", "device.open", phone);
    await call("open a simulator", "device.open", { ...phone, platform: "ios" });
    await call("details while off", "device.detail", { deviceId: "x" });
    await call("an unknown host", "device.detail", { hostId: "nowhere", deviceId: "x" });
    await call("an action while off", "device.action", { deviceId: "x", type: "shake" });
    await call("shut down while off", "device.shutdown", { deviceId: "x", platform: "android" });
    await call("close nothing", "device.close", { threadId: "parity-thread" });
    await call("enable", "device.configure", { enabled: true });
    await call("list", "device.list", {});
    await call("retry", "device.list", { retryHostId: "local" });
    await call("the wizard is done", "device.configure", { onboardingCompleted: true });
    await call("open with support on", "device.open", phone);
    await call("disable", "device.configure", { enabled: false });
    await devices.waitFor((state) => state.hostStatus === "disabled" && state.onboardingCompleted, "off again");
    await devices.close();
  },
};
