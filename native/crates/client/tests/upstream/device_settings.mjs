// Writes expected/device-settings.json: how the web app's Devices settings change the list of SSH
// hosts, read a written host, say how a source stands and which version a tool shows, from its own
// code, and the same for the lists of Expo and Simlock hosts. Needs `. scripts/upstream-env.sh`, then `node device_settings.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const show = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });
const between = (source, from, to) => {
  const start = source.indexOf(from);
  const end = source.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`no ${from}`);
  return source.slice(start, end);
};

const require = createRequire(join(upstream, "packages/contracts/package.json"));
const load = (name) => import(pathToFileURL(require.resolve(name)).href);
const Schema = await load("effect/Schema");
const Option = await load("effect/Option");
const Effect = await load("effect/Effect");

const temp = mkdtempSync(join(tmpdir(), "device-settings-"));
const module = async (name, source) => {
  writeFileSync(join(temp, name), source);
  return import(pathToFileURL(join(temp, name)).href);
};

// The list's changes, with its own words for an error.
const logic = await module(
  "hosts.ts",
  show("apps/web/src/components/settings/deviceHostsSettings.logic.ts").replace(
    /import [^;]*;\n/g,
    "",
  ).replace(
    "export interface",
    "const msg = (words: string) => words;\nconst translatableError = (words: string) => new Error(words);\nexport interface",
  ),
);

// The contract of a host, over the upstream's own effect and base schemas.
const base = await import(
  pathToFileURL(join(upstream, "packages/contracts/src/baseSchemas.ts")).href
);
const device = show("packages/contracts/src/device.ts");
const contract = `${between(device, "const ConfiguredDeviceHostId", "export type SshDeviceHostConfig")}`
  .replace("export const SshDeviceHostConfig =", "return")
  .replace(/ as const/g, "");
const schema = new Function(
  "Schema",
  "TrimmedNonEmptyString",
  "PortSchema",
  "DeviceHostId",
  "Effect",
  contract,
)(Schema, base.TrimmedNonEmptyString, base.PortSchema, Schema.String, Effect);
const decode = Schema.decodeUnknownOption(schema);

const host = (id, label, target, extra = {}) => ({ kind: "ssh", id, label, target, ...extra });
const a = host("a", "Attic", "me@attic.test");
const b = host("b", "Barn", "barn", { port: 2222, identityFile: "~/.ssh/barn" });
const c = host("c", "Cellar", "me@attic.test");
const lists = { none: [], two: [a, b], doubled: [a, c] };
const changes = [
  ["none", a, false, null],
  ["two", a, false, null],
  ["two", { ...a, label: "Loft" }, false, a],
  ["two", { ...a, id: "new", target: "other" }, false, a],
  ["two", { ...a, id: "new" }, false, null],
  ["two", host("new", "Shed", "shed"), false, null],
  ["two", { ...b, id: "new", label: "Byre" }, false, null],
  ["two", { ...b, id: "new", port: 22 }, false, null],
  ["two", a, true, null],
  ["two", { ...a, id: "new" }, true, null],
  ["two", host("new", "Shed", "shed"), true, null],
  ["two", { ...a, id: "gone", label: "Loft" }, false, { ...a, id: "gone" }],
  ["two", { ...a, id: "gone" }, false, { ...a, id: "gone", label: "Old" }],
  ["two", host("gone", "Shed", "shed"), false, host("gone", "Shed", "nowhere")],
  ["doubled", a, false, a],
  ["doubled", { ...a, id: "new" }, false, null],
  ["doubled", { ...a, id: "new" }, true, null],
  ["doubled", { ...c, label: "Cave" }, false, c],
];
const updates = changes.map(([list, next, remove, edited]) => {
  const out = { list: lists[list], host: next, remove, edited };
  try {
    out.result = logic.updateDeviceHosts(lists[list], next, remove, edited ?? undefined);
  } catch (error) {
    out.error = error.message;
  }
  return out;
});
const removed = [a, b, { ...a, id: "gone" }, { ...a, id: "gone", label: "Old" }].flatMap((one) =>
  ["none", "two"].map((list) => ({
    list: lists[list],
    original: one,
    removed: logic.deviceHostRemoved([lists[list]], one),
  })),
);

// What the form sends for what was written: name, target, identity file, port.
const written = [
  ["Attic", "me@attic.test", "", ""],
  ["", "attic", "", ""],
  ["  ", "  attic  ", "  ", ""],
  ["  Attic  ", "attic", "  ~/.ssh/attic  ", "22"],
  ["Attic", "", "", ""],
  ["Attic", "   ", "", ""],
  ["Attic", "-oProxyCommand=x", "", ""],
  ["Attic", " -x ", "", ""],
  ["Attic", "me@attic test", "", ""],
  ["Attic", "me@at\ttic", "", ""],
  ["Attic", "attic", "", "0"],
  ["Attic", "attic", "", "1"],
  ["Attic", "attic", "", "65535"],
  ["Attic", "attic", "", "65536"],
  ["Attic", "attic", "", "22.5"],
  ["Attic", "attic", "", "-1"],
];
const parsed = written.map(([name, target, identityFile, port]) => {
  const draft = host("a", name.trim() || target, target, {
    ...(identityFile?.trim() ? { identityFile: identityFile.trim() } : {}),
    ...(port ? { port: Number(port) } : {}),
  });
  return { written: [name, target, identityFile, port], sent: Option.getOrNull(decode(draft)) };
});

// How a source stands.
const sources = show("apps/web/src/components/settings/DeviceSourcesSettings.tsx");
const setup = show("apps/web/src/components/device/DeviceSetup.tsx");
const incomplete = new Function(
  `return ${between(setup, "export const incompleteListings", "export const isAndroid")
    .replace("export const incompleteListings =", "")
    .replace(/status: DeviceServiceState[^,]*,/, "status,")
    .replace(/ as const/g, "")}`,
)();
const hostStatus = new Function(
  "incompleteListings",
  "msg",
  "mSource",
  between(sources, "function hostStatus", "const hostPlatforms")
    .replace(/function hostStatus\([\s\S]*?\): SourceStatus \| undefined \{/, "function hostStatus(state, hostId, resolve = mSource) {")
    + "\nreturn hostStatus;",
)(incomplete, (words) => (typeof words === "string" ? words : (parts) => parts[0]), (words) => words);
const messages = (words) => words;
const statuses = [
  undefined,
  {},
  { status: "disabled" },
  { status: "idle" },
  { status: "installing" },
  { status: "starting", detail: "Starting the hub" },
  { status: "failed", detail: "ssh: no route" },
  { status: "failed" },
  { status: "ready" },
  { status: "ready", incompletePlatforms: ["ios"], detail: "simctl timed out" },
  { status: "ready", incompletePlatforms: ["android"] },
  { status: "ready", incompletePlatforms: ["ios", "android"] },
  { status: "ready", androidDiscoveryIncomplete: true },
  { status: "ready", incompletePlatforms: [], androidDiscoveryIncomplete: true },
].map((status) => {
  const state = { hostStatuses: status?.status ? { one: status } : {} };
  const found = hostStatus(status === undefined ? undefined : state, "one", messages);
  return {
    status: status ?? null,
    shown: found ? [found.tone, found.label, found.detail ?? null] : null,
  };
});

// The version a tool's row shows.
const versions = show("apps/web/src/components/device/DeviceToolVersions.tsx");
const version = new Function(
  "selected",
  `${between(versions, "const version =", "const gt")}\nreturn version ?? null;`,
);
const tool = (running, required, installed) => ({
  runningVersion: running,
  requiredVersion: required,
  installedVersions: installed,
});
const shown = [
  tool("1.2.0", "1.3.0", ["1.3.0"]),
  tool(null, "1.3.0", ["1.3.0", "2.0.0"]),
  tool(null, "1.3.0", ["1.9.0", "1.10.0", "1.2.0"]),
  tool(null, "1.3.0", ["0.9.0-beta.2", "0.9.0-beta.11"]),
  tool(null, "1.3.0", []),
].map((one) => ({ tool: one, shown: version(one) }));

// Expo and Simlock hosts: the list's changes, the words of the limits and the origins taken.
const words = `const mSource = (text) => text;
const msg = (parts, ...values) =>
  String.raw(
    { raw: parts },
    ...values.map((one) => (typeof one === "object" ? Object.values(one)[0] : one)),
  );
const part = msg;
const plural = (of, forms) => (Object.values(of)[0] === 1 ? forms.one : forms.other);
`;
const web = "apps/web/src/components/settings";
const eas = show(`${web}/easDeviceHostsSettings.logic.ts`);
const simlock = show(`${web}/simlockDeviceHostsSettings.logic.ts`);
const expo = await module(
  "eas.ts",
  words +
    between(eas, "export function updateEasDeviceHosts", "/** True once") +
    eas.slice(eas.indexOf("export function easSessionLimits")),
);
const pool = await module(
  "simlock.ts",
  words +
    between(simlock, "export function updateSimlockDeviceHosts", "/** Why the shared") +
    between(simlock, "export function simlockLeaseLimits", "export interface SimlockHost"),
);
const one = (id, accessToken) => ({ kind: "eas", id, label: id, accessToken });
const saved = [one("a", "\u2022\u2022\u2022"), one("b", { provider: "v", reference: "op://v/i/f" })];
const cloud = [];
for (const list of [[], saved]) {
  for (const host of [one("a", ""), one("b", "typed"), one("new", "typed")]) {
    for (const keep of [false, true]) {
      const result = expo.updateEasDeviceHosts(list, host, false, keep);
      cloud.push({ list, host, keep, result });
    }
    cloud.push({ list, host, remove: true, result: pool.updateSimlockDeviceHosts(list, host, true) });
  }
}
const limits = [1, 2].flatMap((count) => {
  const easHost = { maxConcurrentSessions: count, maxSessionMinutes: 30, idleMinutes: 10 };
  const simHost = { maxLeases: count, maxLeaseMinutes: 60 };
  return [
    { kind: "eas", host: easHost, words: expo.easSessionLimits(easHost) },
    { kind: "simlock", host: simHost, words: pool.simlockLeaseLimits(simHost) },
  ];
});
const pattern = /gatewayUrl: TrimmedNonEmptyString\.check\(Schema\.isPattern\(\/(.*)\/\)\)/.exec(device)[1];
const origins = [
  "http://gateway.test",
  "https://gateway.test:4700",
  "https://gateway.test:4700/",
  "https://gateway.test/path",
  "https://gateway.test//",
  "https://",
  "https:///",
  "gateway.test",
  "ftp://gateway.test",
  "https://gate way.test",
  "HTTPS://gateway.test",
].map((url) => ({ url, taken: new RegExp(pattern).test(url) }));

// Whether the server takes two addresses of a gateway as one.
const secrets = show("apps/server/src/settingsSecrets.ts");
const { destination } = await module(
  "destination.ts",
  `export ${between(secrets, "const destination", "/** Per provider driver")}`,
);
const gateways = [
  ["https://gateway.test", "https://gateway.test/"],
  ["https://gateway.test", "HTTPS://Gateway.Test"],
  ["https://gateway.test:443", "https://gateway.test"],
  ["http://gateway.test:80/", "http://gateway.test"],
  ["https://gateway.test:80", "https://gateway.test"],
  ["https://gateway.test:4700", "https://gateway.test"],
  ["http://gateway.test", "https://gateway.test"],
  ["https://gateway.test", "https://other.test"],
].map(([one, other]) => ({ one, other, same: destination(one) === destination(other) }));

rmSync(temp, { recursive: true, force: true });
mkdirSync(new URL("./expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("./expected/device-settings.json", import.meta.url),
  `${JSON.stringify({ updates, removed, parsed, statuses, shown, cloud, limits, origins, gateways }, null, 1)}\n`,
);
