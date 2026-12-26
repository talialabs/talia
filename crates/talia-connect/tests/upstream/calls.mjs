// The requests of routes.mjs, and what a check of the tunnel can find.

const READ = "relay:read";
const WRITE = "relay:write";
const CONFIGURE = "relay:configure";
const ALL = [READ, WRITE, CONFIGURE];
const NONE = ["orchestration:read"];
const json = { "content-type": "application/json" };
const runToken = Buffer.from(
  JSON.stringify({ a: "account", t: "tunnel-1", s: "c2VjcmV0" }),
).toString("base64");

export async function calls({ ask, service, serviceKey, revoke, tunnel }) {
  const post = (name, body, more = {}) => ({
    path: `/api/connect/${name}`,
    scopes: ALL,
    headers: json,
    body: typeof body === "string" ? body : JSON.stringify(body),
    ...more,
  });
  const bare = (name, more = {}) => ({ path: `/api/connect/${name}`, scopes: ALL, ...more });
  const get = (more = {}) => bare("link-state", { method: "GET", ...more });
  const state = (note, more) => ask(`state: ${note}`, get(more));

  const proof = {
    challenge: "challenge",
    relayIssuer: service,
    endpoint: {
      httpBaseUrl: "http://127.0.0.1:9",
      wsBaseUrl: "ws://127.0.0.1:9",
      providerKind: "cloudflare_tunnel",
    },
    origin: { localHttpHost: "elsewhere.example", localHttpPort: 9 },
  };
  const at = (more) => ({ ...proof, endpoint: { ...proof.endpoint, ...more } });
  const from = (more) => ({ ...proof, origin: { ...proof.origin, ...more } });
  const runtime = {
    providerKind: "cloudflare_tunnel",
    connectorToken: runToken,
    tunnelId: "tunnel-1",
    tunnelName: "recorded",
  };
  const config = {
    relayUrl: service,
    relayIssuer: service,
    cloudUserId: "user_recorded",
    environmentCredential: "the-credential",
    cloudMintPublicKey: serviceKey,
    endpointRuntime: runtime,
  };
  const only = { ...config, endpointRuntime: null };
  const preferences = { publishAgentActivity: true };
  const routes = [
    post("link-proof", proof),
    post("relay-config", config),
    get(),
    bare("reachability"),
    bare("unlink"),
    post("preferences", preferences),
    post("live-activity-preference", { liveActivitiesEnabled: true }),
  ];

  // Who may.
  for (const route of routes) {
    await ask(`nobody: ${route.path}`, { ...route, scopes: null });
    await ask(`no scope: ${route.path}`, { ...route, scopes: NONE });
  }
  await ask("nobody, nonsense", post("link-proof", "{", { scopes: null }));
  await ask("no scope, nonsense", post("link-proof", "{", { scopes: NONE }));
  for (const [route, scopes] of [
    [routes[0], [READ, WRITE]],
    [routes[1], [READ, WRITE]],
    [routes[2], [WRITE, CONFIGURE]],
    [routes[3], [WRITE, CONFIGURE]],
    [routes[4], [READ, CONFIGURE]],
    [routes[5], [READ, CONFIGURE]],
    [routes[6], [READ, CONFIGURE]],
  ]) {
    await ask(`all but its own scope: ${route.path}`, { ...route, scopes });
  }
  await state("never linked");
  await state("never linked, for one who may only read", { scopes: [READ] });
  await state("never linked, for one who may not write", { scopes: [READ, CONFIGURE] });
  await state("never linked, for one who may not configure", { scopes: [READ, WRITE] });

  // What is none of the requests.
  const { relayIssuer: _, ...unnamed } = proof;
  for (const [note, body] of [
    ["nothing", ""],
    ["a list", []],
    ["null", "null"],
    ["no issuer", unnamed],
    ["a number for a text", { ...proof, challenge: 1 }],
    ["an address of spaces", at({ httpBaseUrl: "  " })],
    ["another kind", at({ providerKind: "other" })],
    ["port 0", from({ localHttpPort: 0 })],
    ["port 65536", from({ localHttpPort: 65_536 })],
    ["half a port", from({ localHttpPort: 1.5 })],
    ["a port as text", from({ localHttpPort: "9" })],
    ["no host", from({ localHttpHost: "" })],
  ]) {
    await ask(`proof: ${note}`, post("link-proof", body));
  }
  await ask("proof: text", post("link-proof", proof, { headers: { "content-type": "text/plain" } }));
  const { endpointRuntime: __, ...unsaid } = config;
  const { cloudUserId: ___, ...unowned } = config;
  for (const [note, body] of [
    ["nothing said of a tunnel", unsaid],
    ["no account", unowned],
    ["an empty run token", { ...config, endpointRuntime: { ...runtime, connectorToken: " " } }],
    ["an empty id", { ...config, endpointRuntime: { ...runtime, tunnelId: "" } }],
    ["another kind", { ...config, endpointRuntime: { ...runtime, providerKind: "other" } }],
  ]) {
    await ask(`config: ${note}`, post("relay-config", body));
  }
  for (const [note, body] of [
    ["nothing", {}],
    ["a text", { publishAgentActivity: "true" }],
    ["null", { publishAgentActivity: null }],
  ]) {
    await ask(`preferences: ${note}`, post("preferences", body));
  }
  await ask("live activities: nothing", post("live-activity-preference", {}));

  // The proof.
  await ask("proof: a tunnel", post("link-proof", proof));
  await ask("proof: none", post("link-proof", at({ providerKind: "manual" })));
  await ask("proof: a tunnel of T3", post("link-proof", at({ providerKind: "t3_relay" })));
  await ask(
    "proof: spaces, slashes and more",
    post("link-proof", {
      more: 1,
      ...at({ wsBaseUrl: " ws://127.0.0.1:9 ", httpBaseUrl: "http://127.0.0.1:9 ", more: 1 }),
      relayIssuer: ` ${service}// `,
      challenge: " challenge ",
    }),
  );

  // Addresses, in what may be the only secure ones.
  for (const [note, more] of [
    ["plain HTTP", { relayUrl: "http://connect.example" }],
    ["plain HTTP on this machine", { relayUrl: "http://127.0.0.1:8787" }],
    ["plain HTTP on localhost", { relayUrl: "http://localhost:8787" }],
    ["a path", { relayUrl: `${service}/v1` }],
    ["a user", { relayUrl: "https://me@connect.example" }],
    ["a query", { relayUrl: `${service}/?x` }],
    ["a fragment", { relayUrl: `${service}/#x` }],
    ["none", { relayUrl: "connect.example" }],
    ["a file", { relayUrl: "file:///etc" }],
    ["an issuer over plain HTTP", { relayIssuer: "http://connect.example" }],
    ["an empty issuer", { relayIssuer: "" }],
  ]) {
    await ask(`address: ${note}`, post("relay-config", { ...config, ...more }, { strict: true }));
  }
  const wrong = { environmentCredential: " ", cloudUserId: " ", cloudMintPublicKey: "" };
  await ask("config: all is wrong", post("relay-config", { ...config, ...wrong }));
  await ask(
    "config: the account and the key are wrong",
    post("relay-config", { ...config, ...wrong, environmentCredential: "x" }),
  );
  await ask("config: a key that is none", post("relay-config", { ...config, cloudMintPublicKey: "x" }));
  for (const providerKind of ["manual", "t3_relay"]) {
    await ask(
      `config: a tunnel of the kind ${providerKind}`,
      post("relay-config", { ...config, endpointRuntime: { ...runtime, providerKind } }),
    );
  }
  await state("after all of that");

  // What may be left out may be null.
  const ready = [{ body: { status: "ready" } }];
  await ask(
    "config: an issuer that is null",
    post("relay-config", { ...config, relayIssuer: null }, { service: ready }),
  );
  await state("an issuer that is null");
  await ask(
    "config: an id that is null",
    post("relay-config", {
      ...config,
      endpointRuntime: { ...runtime, tunnelId: null, tunnelName: null },
    }),
  );
  await state("a tunnel without an id");
  await ask("unlink: a tunnel without an id", bare("unlink"));

  // Without a link.
  await ask("preferences: not linked", post("preferences", preferences));
  await ask(
    "preferences: to hold is null",
    post("preferences", { publishAgentActivity: true, holdWebhooksWhileOffline: null }),
  );
  await ask(
    "preferences: not linked, to hold",
    post("preferences", { publishAgentActivity: false, holdWebhooksWhileOffline: true }),
  );
  await state("not linked, and what was wanted");
  const live = post("live-activity-preference", { liveActivitiesEnabled: true });
  await ask("live activities: not linked", live);
  await ask("unlink: not linked", bare("unlink"));
  await state("nothing is left");

  // Without a tunnel.
  await ask("config: no tunnel", post("relay-config", only));
  await state("no tunnel");
  await ask("preferences: publish", post("preferences", preferences));
  await ask(
    "preferences: hold",
    post(
      "preferences",
      { publishAgentActivity: true, holdWebhooksWhileOffline: true },
      { service: [{ body: { holdWebhooksWhileOffline: true } }] },
    ),
  );
  const down = { status: 503, body: "a page" };
  await ask(
    "preferences: the service is away",
    post(
      "preferences",
      { publishAgentActivity: false, holdWebhooksWhileOffline: false },
      { service: [down] },
    ),
  );
  await state("as before that");
  await ask("live activities: on", { ...live, service: [{ body: { ok: true } }] });
  await ask(
    "live activities: off",
    post(
      "live-activity-preference",
      { liveActivitiesEnabled: false },
      { service: [{ body: { ok: false } }] },
    ),
  );
  await ask("live activities: the service is away", { ...live, service: [down] });

  // With a tunnel, in place of that.
  await ask("config: a tunnel", post("relay-config", config, { service: ready }));
  await state("a tunnel");
  tunnel(
    {
      pid: 4242,
      readyConnections: 4,
      hostname: "prod-0123456789.connect.example",
      origin: "http://127.0.0.1:3773",
      protocol: "quic",
    },
    {
      status: "reachable",
      checkedAt: "2026-01-02T03:04:05.678Z",
      readyConnections: 4,
      protocol: "quic",
    },
  );
  await state("a tunnel that is open");
  await ask("reachability: open", bare("reachability"));
  await ask(
    "config: another account",
    post("relay-config", { ...config, cloudUserId: "user_other" }, { service: ready }),
  );
  await state("a tunnel that is open still");
  tunnel(null, null);
  await ask(
    "config: the same account, whose key has its lines as text",
    post(
      "relay-config",
      { ...config, cloudMintPublicKey: serviceKey.replaceAll("\n", "\\n"), relayIssuer: undefined },
      { service: ready },
    ),
  );
  revoke();
  await state("revoked");
  await ask("live activities: revoked", live);
  await ask(
    "config: another account, in place of the revoked link",
    post("relay-config", { ...config, cloudUserId: "user_other" }, { service: ready }),
  );
  await state("the other account");
  await ask("unlink", bare("unlink"));
  await state("unlinked");

  // What the service says to the new link.
  const said = (tag, code, more) => ({ _tag: tag, code, traceId: "trace-1", ...more });
  const unknown = said("RelayAuthInvalidError", "auth_invalid", { reason: "not_authorized" });
  for (const [note, answers] of [
    ["does not know it", [{ status: 401, body: unknown }]],
    ["wants another tunnel", [{ body: { status: "recovery_required" } }]],
    ["forbids it", [{ status: 403, body: "a page" }]],
    ["does not take it", [{ status: 400, body: "a page" }]],
    ["is away", [down, down, down]],
    ["is away twice", [down, down, ...ready]],
  ]) {
    await ask(`service: ${note}`, post("relay-config", config, { service: answers }));
    await state(`the service ${note}`);
    await ask(`unlink: the service ${note}`, bare("unlink"));
  }
}

/** `ReachabilityFacts`, each kind with each other. */
export function facts() {
  const connector = (readyConnections) => ({
    pid: 4242,
    readyConnections,
    hostname: "prod-0123456789.connect.example",
    origin: "http://127.0.0.1:3773",
    protocol: "quic",
  });
  const none = { connector: null, endpoint: null, edgeReachable: null, exitNode: null };
  const endpoints = [
    null,
    { kind: "status", status: 200 },
    { kind: "status", status: 404 },
    { kind: "status", status: 502 },
    { kind: "status", status: 530 },
    { kind: "status", status: 530, cloudflareError: "1033" },
    { kind: "status", status: 530, cloudflareError: "1016" },
    { kind: "status", status: 530, cloudflareError: "1000" },
    { kind: "dns_failed" },
    { kind: "dns_failed", existsPublicly: true },
    { kind: "dns_failed", existsPublicly: false },
    { kind: "timeout" },
    { kind: "network_error" },
    { kind: "network_unreachable" },
  ];
  return [
    { managedTunnelConfigured: false, ...none },
    { managedTunnelConfigured: true, ...none },
    ...endpoints.flatMap((endpoint) =>
      [connector(4), connector(0)].flatMap((one) =>
        [null, false, true].map((edgeReachable) => ({
          managedTunnelConfigured: true,
          connector: one,
          endpoint,
          edgeReachable,
          exitNode: null,
        })),
      ),
    ),
  ];
}
