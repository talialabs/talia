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

    // What the desktop and mobile apps use instead of the cookie.
    await t.http("socket ticket", { method: "POST", path: "/api/auth/websocket-ticket" });
    await t.http("media ticket", { method: "POST", path: "/api/auth/websocket-ticket/media" });
    const paired = await t.http("another pairing credential", {
      method: "POST",
      path: "/api/auth/pairing-token",
      body: {},
    });
    const token = await t.http("token exchange", {
      method: "POST",
      path: "/oauth/token",
      auth: false,
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({
        grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
        subject_token: paired.body.credential,
        subject_token_type: "urn:t3:params:oauth:token-type:environment-bootstrap",
        requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
      }).toString(),
    });
    await t.http("session by bearer token", {
      path: "/api/auth/session",
      auth: false,
      headers: { authorization: `Bearer ${token.body.access_token}` },
    });
  },
};
