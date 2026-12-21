// What a browser does first: the environment descriptor, pairing with a
// one-time credential, the session cookie and the socket.
export default {
  title: "connect and sign-in",
  priority: 1,
  async run(t) {
    await t.signIn({ recorded: true });
    await t.http("a used credential again", {
      method: "POST",
      path: "/api/auth/browser-session",
      body: { credential: t.pairingCredential },
      auth: false,
    });
    await t.connect();
    const lifecycle = await t.subscribe("lifecycle", "subscribeServerLifecycle", {});
    await lifecycle.waitFor((item) => item.type === "ready", "the ready event");
    await lifecycle.close();
    await t.call("probe", "server.probe", {});
  },
};
