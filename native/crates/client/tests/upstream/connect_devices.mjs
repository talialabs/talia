// Writes expected/connect_devices.json: what the web app's own code says of devices that came in
// through the cloud account: their name, their line, which of them a client has not announced yet,
// and what one notice about several servers names. Needs `. scripts/upstream-env.sh`, then
// `node connect_devices.mjs`.
import { readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";

const upstream = process.env.TALIA_UPSTREAM;
const source = (path) => readFileSync(join(upstream, path), "utf8");

const plain = (text) => stripTypeScriptTypes(text).replaceAll(/^export /gm, "").replace(/^import .*$/m, "");
const { unseenConnectDevices, mergeUnseenConnectDevices } = new Function(
  `${plain(source("packages/client-runtime/src/connectDeviceNotices.ts"))}
  return { unseenConnectDevices, mergeUnseenConnectDevices };`)();

const logic = source("apps/web/src/components/settings/ConnectionsSettings.logic.ts");
const take = (name) => plain(logic.match(new RegExp(`^export function ${name}\\([\\s\\S]*?^\\}`, "m"))[0]);
const { connectDeviceName, describeConnectDeviceClient } = new Function("msg", "mSource",
  `${take("connectDeviceName")}\n${take("describeConnectDeviceClient")}
  return { connectDeviceName, describeConnectDeviceClient };`)((words) => words, (words) => words);

const CLIENTS = [
  undefined,
  {},
  { label: "Phone", os: "iOS", browser: "Safari", ipAddress: "192.0.2.14" },
  { label: "iOS", os: "iOS", ipAddress: "192.0.2.14" },
  { os: "Linux", browser: "Firefox" },
  { browser: "Firefox" },
  { ipAddress: "192.0.2.9" },
];
const device = (key, at, client) => ({
  proofKeyThumbprint: key, verificationCode: `CODE-${key}`, approvedAt: at,
  ...(client ? { client } : {}),
});
const asRead = (one) => ({ ...one, approvedAt: { epochMilliseconds: Date.parse(one.approvedAt) } });
const T = ["2026-12-21T10:00:00.000Z", "2026-12-21T11:00:00.000Z", "2026-12-21T12:00:00.000Z"];
const LISTS = [[], [device("a", T[0])], [device("a", T[0]), device("b", T[2]), device("c", T[1])]];
const SEEN = [undefined, 0, Date.parse(T[0]), Date.parse(T[1]), Date.parse(T[2]), Date.parse(T[2]) + 1];

const phone = (ipAddress) => ({ label: "Phone", os: "iOS", ...(ipAddress ? { ipAddress } : {}) });
const HOSTS = [
  [],
  [[], []],
  [[device("p", T[1], phone("192.0.2.1"))], [device("p", T[2], phone("192.0.2.2")), device("l", T[2])]],
  [[device("p", T[1], phone("192.0.2.1"))], [], [device("p", T[2], phone("192.0.2.1"))]],
  [[device("p", T[1], phone("192.0.2.1"))], [device("p", T[2])]],
  [[device("p", T[1])], [device("p", T[2], phone("192.0.2.1"))]],
  [[device("p", T[1], phone())], [device("p", T[2], phone("192.0.2.1"))]],
];

writeFileSync(new URL("expected/connect_devices.json", import.meta.url), `${JSON.stringify({
  names: CLIENTS.map((client) => ({
    client: client ?? null,
    name: connectDeviceName({ client }),
    line: describeConnectDeviceClient({ client }),
  })),
  unseen: LISTS.flatMap((devices) => SEEN.map((seen) => {
    const { unseen, newest } = unseenConnectDevices(devices.map(asRead), seen);
    return { devices, seen: seen ?? null, unseen: unseen.map((one) => one.proofKeyThumbprint), newest };
  })),
  merged: HOSTS.map((hosts) => {
    const merged = mergeUnseenConnectDevices(hosts.map((unseen, at) => ({ at, unseen: unseen.map(asRead) })));
    return {
      hosts,
      reached: merged.hosts.map((host) => host.at),
      devices: merged.devices.map((one) => [one.proofKeyThumbprint, describeConnectDeviceClient(one)]),
    };
  }),
}, null, 1)}\n`);
