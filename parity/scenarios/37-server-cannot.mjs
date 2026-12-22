// What a server started by hand cannot do: update itself, commit a desktop
// app's update, read a password manager it has no driver for and, without the
// relay client, say that it is there. Installing the relay client is left out:
// upstream would fetch it from the network.

export default {
  title: "what a server started by hand cannot do",
  priority: 3,
  async run(t) {
    await t.connect();
    await t.call("update", "server.updateServer", { targetVersion: "9.9.9" });
    const progress = await t.subscribe("update with progress", "server.updateServerWithProgress", {
      targetVersion: "9.9.9",
    });
    await progress.close();
    await t.call("commit a desktop update", "server.commitDesktopUpdate", { requestId: "parity-commit" });
    await t.call("a secret of no provider", "server.checkSecretSource", {
      source: { provider: "parity-vault", reference: "op://parity/item/field" },
    });
    await t.call("the relay client", "cloud.getRelayClientStatus", {});
  },
};
