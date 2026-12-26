// Writes expected/routes_found.json: what upstream's own code makes of the addresses that a machine
// tells itself while it is reached over the account (`mergeLearnedRoutes`), and what is left of them
// without that way. Needs `. scripts/upstream-env.sh`, then `node routes_found.mjs`. Its modules are
// imported from the checkout, where nothing is written; no address is called.
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const file = (path) => import(pathToFileURL(join(upstream, path)).href);
const runtime = createRequire(join(upstream, "packages/client-runtime/package.json"));

await file("packages/shared/src/testing/i18n.ts");
const Option = await import(pathToFileURL(runtime.resolve("effect/Option")).href);
const connection = "packages/client-runtime/src/connection";
const routes = await file(`${connection}/routes.ts`);
const catalog = await file(`${connection}/catalog.ts`);
const model = await file(`${connection}/model.ts`);

const environmentId = "environment-1";
const CONNECT = "connect";
const SSH = "ssh";
const base = { environmentId, label: "Desk" };

/** A saved way by its address; `connect` and `ssh` have none. */
function route(address) {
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
const learned = (one) => Option.getOrNull(one.profile)?.learned === true;
const address = (one) =>
  one.target._tag === "RelayConnectionTarget"
    ? CONNECT
    : (Option.getOrNull(one.profile)?.httpBaseUrl ?? one.target.connectionId).replace(/\/+$/, "");
const entryOf = (all) => ({ target: all[0].target, profile: all[0].profile, alternateRoutes: all.slice(1) });
const shown = (one) => ({
  address: address(one),
  found: learned(one),
  kind: routes.connectionRouteKind(one),
  label: routes.connectionRouteLabelText(one),
});

const LAN = "http://192.168.1.10:3773";
const LAN_2 = "http://10.0.0.7:3773";
const TAILNET = "https://desk.tail1234.ts.net";
const VPN = "http://100.80.1.2:3773";
const PUBLIC = "https://desk.example.com";
const lan = (httpBaseUrl) => ({ httpBaseUrl, kind: "lan" });
const tailnet = (httpBaseUrl) => ({ httpBaseUrl, kind: "tailnet" });

// The saved ways, then what the machine tells one after the other, and over which way it is reached.
const CASES = [
  [[CONNECT], [[lan(LAN)]]],
  [[CONNECT], [[lan(LAN), lan(LAN_2), tailnet(VPN), tailnet(TAILNET)]]],
  [[CONNECT], [[tailnet(TAILNET), tailnet(VPN), lan(LAN_2), lan(LAN)]]],
  [[CONNECT], [[lan(VPN)], [tailnet(VPN)]]],
  [[CONNECT], [[lan(LAN), lan(LAN_2)], [lan(LAN_2)]]],
  [[CONNECT], [[lan(LAN_2)], [lan(LAN), lan(LAN_2)]]],
  [[CONNECT], [[lan(LAN)], []]],
  [[CONNECT], [[lan(`${LAN}/`), lan(`${LAN}/some/path?x=1`), lan("HTTP://192.168.1.10:3773")]]],
  [[CONNECT], [[{ httpBaseUrl: "https://desk.example.com:443" }, { httpBaseUrl: "http://10.0.0.7:80/" }]]],
  [[CONNECT], [[lan("http://127.0.0.1:3773"), lan("http://localhost:3773"), lan("http://[::1]:3773"),
    lan("http://127.9.9.9:3773"), lan("ftp://192.168.1.10"), lan("no address"), lan("")]]],
  [[LAN, CONNECT], [[lan(LAN), lan(LAN_2)]], CONNECT],
  [[LAN, CONNECT], [[lan(LAN_2), tailnet(TAILNET)]], CONNECT],
  [[CONNECT, LAN], [[lan(LAN_2), tailnet(TAILNET)]], CONNECT],
  [[LAN, PUBLIC, SSH, CONNECT], [[tailnet(VPN), lan(LAN_2), { httpBaseUrl: "https://other.example.com" }]], CONNECT],
  [[SSH, CONNECT], [[lan(LAN)]], SSH],
  [[SSH, CONNECT], [[lan(LAN)]], CONNECT],
];
const cases = CASES.map(([saved, told, over = CONNECT]) => {
  let all = saved.map(route);
  const steps = told.map((reported) => {
    const activeRoute = all.find((one) => address(one) === over);
    const next = routes.mergeLearnedRoutes({ entry: entryOf(all), activeRoute, reported, allowInsecure: true });
    all = next ?? all;
    return { told: reported, news: next !== null, routes: all.map(shown) };
  });
  const connect = all.find((one) => address(one) === CONNECT);
  const left = routes.routesAfterRemoving(all, routes.connectionRouteId(connect.target)).map(shown);
  return { saved, over, steps, left };
});

writeFileSync(
  new URL("expected/routes_found.json", import.meta.url),
  `${JSON.stringify({ cases }, null, 2)}\n`,
);
