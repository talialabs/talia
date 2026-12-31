// Writes expected/routes.json: what upstream's own code calls the ways to a machine, how it orders
// them, and which one its driver tries when. Needs `. scripts/upstream-env.sh`, then
// `node routes.mjs`. Its modules are imported from the checkout, where nothing is written; no
// address is called. It takes a minute: the driver's clock is the real one. The driver is the pin's
// with one newer change, 03c098d65: a silent home address does not hold back a farther one that has
// answered. Once the pin has it, `newer` finds nothing to replace, says so, and can go.
import { mkdirSync, writeFileSync } from "node:fs";
import { createRequire, registerHooks } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const file = (path) => import(pathToFileURL(join(upstream, path)).href);
const runtime = createRequire(join(upstream, "packages/client-runtime/package.json"));
const pack = (name) => import(pathToFileURL(runtime.resolve(name)).href);

const NEWER = [
  [
    `const ROUTE_CHECK_HEAD_START_MS = 500;
`,
    `const ROUTE_CHECK_HEAD_START_MS = 500;
const NEARBY_ROUTE_GRACE_MS = 100;
`,
  ],
  [
    `    const silent: Array<{`,
    `    const isNearby = routes.map((route) => {
      const kind = connectionRouteKind(route);
      return kind === "loopback" || kind === "lan";
    });
    const nearbyHeadStart =
      headStart === undefined || !isNearby.includes(false)
        ? headStart
        : yield* Effect.raceAll(
            checks
              .filter((_, index) => !isNearby[index])
              .map((check) =>
                Fiber.join(check).pipe(Effect.filterOrFail((answer) => answer === "answered")),
              ),
          ).pipe(
            Effect.andThen(Effect.sleep(NEARBY_ROUTE_GRACE_MS)),
            Effect.catch(() => Effect.never),
            Effect.raceFirst(Fiber.join(headStart)),
            Effect.forkChild,
          );
    const silent: Array<{`,
  ],
  [
    `      if (end - start === 1) {`,
    `      const patience = isNearby[start] ? nearbyHeadStart : headStart;
      if (end - start === 1) {`,
  ],
  [`const check = yield* headStart === undefined`, `const check = yield* patience === undefined`],
  [
    `Effect.raceFirst(checked, Fiber.join(headStart).pipe(`,
    `Effect.raceFirst(checked, Fiber.join(patience).pipe(`,
  ],
  [
    `Fiber.join(headStart!).pipe(Effect.as({ _tag: "HeadStartExpired" as const }))`,
    `Fiber.join(patience!).pipe(Effect.as({ _tag: "HeadStartExpired" as const }))`,
  ],
];
function newer(source) {
  for (const [before, after] of NEWER) {
    if (source.split(before).length !== 2) throw new Error(`not once in driver.ts: ${before}`);
    source = source.replace(before, () => after);
  }
  return source;
}
registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    if (!url.endsWith("/client-runtime/src/connection/driver.ts")) return loaded;
    return { ...loaded, source: newer(String(loaded.source)) };
  },
});

await file("packages/shared/src/testing/i18n.ts");
const Effect = await pack("effect/Effect");
const Option = await pack("effect/Option");
const HttpClient = await pack("effect/http/HttpClient");
const HttpClientResponse = await pack("effect/http/HttpClientResponse");
const connection = "packages/client-runtime/src/connection";
const routes = await file(`${connection}/routes.ts`);
const catalog = await file(`${connection}/catalog.ts`);
const model = await file(`${connection}/model.ts`);
const driver = await file(`${connection}/driver.ts`);
const { ConnectionResolver } = await file(`${connection}/resolver.ts`);
const { RpcSessionFactory } = await file("packages/client-runtime/src/rpc/session.ts");
const { RemoteEnvironmentAuthorization } = await file("packages/client-runtime/src/authorization/service.ts");

const environmentId = "environment-1";
const CONNECT = "connect";
const SSH = "ssh";

/** A way by its address; `connect` and `ssh` have none. */
function route(address) {
  const base = { environmentId, label: "Desk" };
  if (address === CONNECT) {
    return { target: new model.RelayConnectionTarget(base), profile: Option.none() };
  }
  const connectionId = address;
  if (address === SSH) {
    return { target: new model.SshConnectionTarget({ ...base, connectionId }), profile: Option.none() };
  }
  return {
    target: new model.BearerConnectionTarget({ ...base, connectionId }),
    profile: Option.some(
      new catalog.BearerConnectionProfile({
        ...base,
        connectionId,
        httpBaseUrl: address,
        wsBaseUrl: address.replace(/^http/, "ws"),
      }),
    ),
  };
}
const address = (one) => (one.target._tag === "RelayConnectionTarget" ? CONNECT : one.target.connectionId);

const LAN = "http://192.168.1.10:3773";
const LAN_2 = "http://10.0.0.7:3773";
const TAILNET = "https://desk.tail1234.ts.net";
const VPN = "http://100.80.1.2:3773";
const PUBLIC = "https://desk.example.com";
const HERE = "http://127.0.0.1:3773";
const NAMED = [
  LAN, TAILNET, "http://desk.tail1234.ts.net:3773", VPN, PUBLIC, HERE, "http://localhost:3773",
  "http://desk.lan:3773", "http://desk:3773", "http://desk.local:3773", CONNECT, SSH,
];
const names = NAMED.map((one) => ({
  address: one,
  kind: routes.connectionRouteKind(route(one)),
  label: routes.connectionRouteLabelText(route(one)),
}));

const ADDED = [
  [[], LAN],
  [[LAN], CONNECT],
  [[CONNECT], LAN],
  [[SSH], CONNECT],
  [[CONNECT], SSH],
  [[LAN, CONNECT], LAN_2],
  [[LAN, CONNECT], TAILNET],
  [[TAILNET, CONNECT], VPN],
  [[VPN, CONNECT], TAILNET],
  [[LAN, PUBLIC, SSH, CONNECT], TAILNET],
  [[LAN, PUBLIC, SSH, CONNECT], HERE],
  [[LAN, PUBLIC, SSH, CONNECT], PUBLIC],
  [[LAN, CONNECT], LAN],
];
const added = ADDED.map(([saved, one]) => ({
  saved,
  add: one,
  routes: routes.upsertRoute(saved.map(route), route(one)).map(address),
}));

const SIGNED_OUT = [[CONNECT], [LAN, CONNECT], [LAN, SSH, CONNECT], [LAN]];
const signedOut = SIGNED_OUT.map((saved) => ({
  saved,
  routes: routes.routesAfterSignOut(saved.map(route)).map(address),
}));

// How a way fails, by the class talia has for it.
const FAILS = {
  later: () => new model.ConnectionTransientError({ reason: "transport", detail: "later" }),
  refused: () => new model.ConnectionBlockedError({ reason: "configuration", detail: "refused", hop: "server" }),
  "not-taken": () =>
    new model.ConnectionBlockedError({ reason: "authentication", detail: "not-taken", hop: "server" }),
  "by-account": () =>
    new model.ConnectionBlockedError({ reason: "permission", detail: "by-account", hop: "relay" }),
  unsupported: () => new model.ConnectionBlockedError({ reason: "unsupported", detail: "unsupported", hop: "server" }),
};

const descriptor = (id) => ({
  environmentId: id,
  label: "Desk",
  platform: { os: "linux", arch: "x64" },
  serverVersion: "1.0.0",
  capabilities: { repositoryIdentity: true },
});

const ready = (at = 0) => ({ check: at, connect: "up" });
const never = (connect = "later") => ({ check: null, connect });
const fails = (connect, at = 0) => ({ check: at, connect });
const other = (at = 0) => ({ check: at, connect: "up", other: true });
const SCENARIOS = [
  ["one way is not asked before", [[LAN, never("up")]]],
  ["one way that fails", [[LAN, never()]]],
  ["the first that answers", [[LAN, ready()], [CONNECT, ready()]]],
  ["a silent one waits for the head start", [[LAN, never()], [CONNECT, ready()]]],
  ["it answers just in time", [[LAN, ready(300)], [CONNECT, ready()]]],
  ["it answers too late", [[LAN, ready(900)], [CONNECT, ready()]]],
  ["too late, and the account does not work", [[LAN, ready(900)], [CONNECT, fails("later")]]],
  ["never, and the account does not work", [[LAN, never()], [CONNECT, fails("later")]]],
  ["never, and the account refuses", [[LAN, never()], [CONNECT, fails("by-account")]]],
  ["never asked, though it is there", [[LAN, never("up")], [CONNECT, fails("by-account")]]],
  ["another machine is there", [[LAN, other()], [CONNECT, ready()]]],
  ["two share the head start", [[LAN, never()], [TAILNET, never()], [CONNECT, ready()]]],
  ["two of one kind race", [[LAN, never()], [LAN_2, ready(200)], [CONNECT, ready()]]],
  ["the faster of one kind", [[LAN, ready(300)], [LAN_2, ready(100)], [CONNECT, ready()]]],
  ["ssh is before the account", [[LAN, never()], [SSH, ready()], [CONNECT, ready()]]],
  ["ssh does not work", [[SSH, fails("later")], [CONNECT, ready()]]],
  ["the machine refuses the device", [[LAN, fails("not-taken")], [CONNECT, ready()]]],
  ["it refuses, and so does the account", [[LAN, fails("not-taken")], [CONNECT, fails("by-account")]]],
  ["it refuses, and the account fails", [[LAN, fails("not-taken")], [CONNECT, fails("later")]]],
  ["another version ends it", [[LAN, fails("unsupported")], [CONNECT, ready()]]],
  ["a cooled one is last", [[LAN, ready()], [CONNECT, ready()]], { cooled: [LAN] }],
  ["a cooled one after all", [[LAN, ready()], [CONNECT, fails("later")]], { cooled: [LAN] }],
  ["a cooled one after a refusal", [[LAN, ready()], [CONNECT, fails("by-account")]], { cooled: [LAN] }],
  ["all are cooled", [[LAN, ready()], [CONNECT, ready()]], { cooled: [LAN, CONNECT] }],
  ["the silent ones by turns: first", [[LAN, never()], [TAILNET, never()]]],
  ["the silent ones by turns: second", [[LAN, never()], [TAILNET, never()]], { offset: 1 }],
  ["the silent ones by turns: third", [[LAN, never()], [TAILNET, never()]], { offset: 2 }],
  ["silent, silent, refused", [[LAN, never()], [TAILNET, never()], [CONNECT, fails("by-account")]]],
  ["refused, silent, silent", [[LAN, fails("refused")], [TAILNET, never()], [PUBLIC, never()]]],
  ["refused, and the silent one is there", [[LAN, fails("refused")], [TAILNET, never()], [PUBLIC, never("up")]]],
  ["the last one worked", [[LAN, never()], [CONNECT, ready()]], { first: CONNECT }],
  ["the last one fails", [[LAN, ready()], [CONNECT, fails("later")]], { first: CONNECT }],
  ["the last one is refused by the account", [[LAN, ready()], [CONNECT, fails("by-account")]], { first: CONNECT }],
  ["the last one does not answer", [[LAN, ready()], [TAILNET, never()], [CONNECT, ready()]], { first: TAILNET }],
  ["the last one goes before its kind", [[LAN, ready(100)], [LAN_2, ready(300)], [CONNECT, ready()]], { first: LAN_2 }],
  ["the last one waits for no other", [[LAN, never()], [TAILNET, ready(100)], [CONNECT, ready()]], { first: TAILNET }],
  ["a farther one that answered does not wait for home", [[LAN, never()], [TAILNET, ready()], [CONNECT, ready()]]],
  ["nor for the one at home that worked last", [[LAN, never()], [TAILNET, ready(100)], [CONNECT, ready()]], { first: LAN }],
  ["nor for two at home", [[LAN, never()], [LAN_2, ready(900)], [PUBLIC, ready(200)]]],
  ["home is there as soon", [[LAN, ready(100)], [TAILNET, ready(100)], [CONNECT, ready()]]],
  ["home is there later than that", [[LAN, ready(200)], [TAILNET, ready()], [CONNECT, ready()]]],
  ["a farther one that is another machine", [[LAN, ready(300)], [TAILNET, other()], [CONNECT, ready()]]],
  ["a farther one has its whole time", [[TAILNET, ready(300)], [PUBLIC, ready()], [CONNECT, ready()]]],
  ["the late ones as they come", [[LAN, ready(1500)], [TAILNET, ready(900)], [CONNECT, fails("later")]]],
];

// Every delay is a full tenth of a second, and what Node itself takes is less than one.
const tenth = (since) => Math.floor((performance.now() - since + 5) / 100) * 100;

async function play([name, ways, plan = {}]) {
  const by = new Map(ways);
  const tried = [];
  const since = performance.now();
  const attempt = (entry) =>
    Effect.suspend(() => {
      const at = address(entry);
      tried.push({ way: at, after: tenth(since) });
      const { connect } = by.get(at);
      const prepared = { environmentId, label: "Desk", target: entry.target, httpBaseUrl: "http://desk", at };
      return connect === "up" ? Effect.succeed(prepared) : Effect.fail(FAILS[connect]());
    });
  const http = HttpClient.make((request) => {
    const way = by.get(new URL(request.url).origin);
    if (way.check === null) return Effect.never;
    const body = JSON.stringify(descriptor(way.other ? "environment-2" : environmentId));
    const answer = new Response(body, { headers: { "content-type": "application/json" } });
    return Effect.succeed(HttpClientResponse.fromWeb(request, answer)).pipe(Effect.delay(way.check));
  });
  // As `attemptPlan` in the supervisor has it for the route that connected last.
  const order = ways.map(([one]) => one);
  if (plan.first) order.unshift(...order.splice(order.indexOf(plan.first), 1));
  const [first, ...rest] = order.map(route);
  const entry = { ...first, enabled: true, ...(rest.length ? { alternateRoutes: rest } : {}) };
  const said = await Effect.runPromise(
    Effect.gen(function* () {
      const made = yield* driver.make;
      return yield* made.connect(entry, () => Effect.void, {
        cooledDownRouteIds: new Set((plan.cooled ?? []).map((one) => routes.connectionRouteId(route(one).target))),
        silentRouteOffset: plan.offset ?? 0,
        ...(plan.first ? { prioritizedRouteId: routes.connectionRouteId(route(plan.first).target) } : {}),
      });
    }).pipe(
      Effect.scoped,
      Effect.result,
      Effect.provideService(ConnectionResolver, { prepare: attempt }),
      Effect.provideService(RpcSessionFactory, { connect: () => Effect.succeed({ ready: Effect.void }) }),
      Effect.provideService(RemoteEnvironmentAuthorization, {
        rememberCheckedDescriptor: () => Effect.void,
        renewDpopBeforeExpiry: () => Effect.void,
      }),
      Effect.provideService(HttpClient.HttpClient, http),
    ),
  );
  const over = said._tag === "Success"
    ? { up: said.success.prepared.at, notTaken: said.success.refusedRouteIds }
    : { failed: said.failure.detail };
  return { name, ways: ways.map(([way, how]) => ({ way, ...how })), plan, tried, after: tenth(since), ...over };
}

for (const one of SCENARIOS.slice(0, 4)) await play(one);
const attempts = await Promise.all(SCENARIOS.map(play));
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/routes.json", import.meta.url),
  `${JSON.stringify({ names, added, signedOut, attempts }, null, 1)}\n`,
);
process.exit(0);
