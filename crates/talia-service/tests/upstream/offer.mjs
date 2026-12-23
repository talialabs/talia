// What upstream's own readers of `environment.serverVersion` make of the sentence that talia says
// there while a checked newer release of it waits (`talia 0.4.0 (0.5.0 is ready)`), beside the plain
// version it says at all other times. Each answer is what the reader itself returns:
//   . scripts/upstream-env.sh && node crates/talia-service/tests/upstream/offer.mjs
import { existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createRequire, registerHooks } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = process.env.TALIA_UPSTREAM;
const web = join(root, "apps/web/src");
const APP = JSON.parse(readFileSync(join(root, "apps/web/package.json"), "utf8")).version;

// The strings of `gt-react`, in English: only words come from it.
const words = `
const filled = (value) => (value !== null && typeof value === "object" ? Object.values(value)[0] : value);
export const msg = (text, ...values) =>
  Array.isArray(text) ? text.reduce((all, part, i) => all + part + (i < values.length ? filled(values[i]) : ""), "")
    : typeof text === "string" ? text : msg;
export const part = msg;
export const plural = ({ count }, forms) => (count === 1 ? forms.one : forms.other);
export const mSource = (text) => text;
export const getLocale = () => "en";
export const getMessages = async () => mSource;
`;

// The bundler's part: its `~`, imports without an ending, and `import.meta.env`.
const file = (path) => ["", ".ts", ".tsx", "/index.ts"].map((end) => path + end).find((one) => existsSync(one) && statSync(one).isFile());
registerHooks({
  resolve(name, context, next) {
    if (name === "gt-react") return { url: "words:gt-react", shortCircuit: true };
    const from = context.parentURL?.startsWith("file:") ? dirname(fileURLToPath(context.parentURL)) : web;
    const path = name.startsWith("~/") ? join(web, name.slice(2)) : name.startsWith(".") ? resolve(from, name) : null;
    const found = path && file(path);
    return found ? { url: pathToFileURL(found).href, shortCircuit: true } : next(name, context);
  },
  load(url, context, next) {
    if (url === "words:gt-react") return { format: "module", shortCircuit: true, source: words };
    if (url.endsWith("/apps/web/src/branding.ts"))
      return { format: "module", shortCircuit: true, source: `export const APP_VERSION = ${JSON.stringify(APP)};` };
    return next(url, context);
  },
});
const upstream = (path) => import(pathToFileURL(join(root, path)).href);
const library = (name) => import(pathToFileURL(createRequire(join(root, "packages/client-runtime/package.json")).resolve(name)).href);
// A function that its module keeps to itself, as it stands there.
const { stripTypeScriptTypes } = await import("node:module");
const inner = (path, name, scope) => {
  const text = readFileSync(join(root, path), "utf8").match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0];
  const code = stripTypeScriptTypes(text.replace(/^export /, ""));
  return new Function(...Object.keys(scope), `${code}; return ${name};`)(...Object.values(scope));
};

const Schema = await library("effect/Schema");
const Effect = await library("effect/Effect");
const { ExecutionEnvironmentDescriptor } = await upstream("packages/contracts/src/environment.ts");
const release = await upstream("packages/shared/src/cliRelease.ts");
const skew = await upstream("apps/web/src/versionSkew.ts");
const fleet = await upstream("apps/web/src/components/sidebar/updateEverything.logic.ts");
const branding = await upstream("apps/web/src/branding.logic.ts");
const phone = await upstream("apps/mobile-nitro/src/features/settings/environmentUpdate.logic.ts");
const { orchestrationProtocolCompatibilityError } = await upstream("packages/client-runtime/src/connection/compatibility.ts");
const servers = "packages/client-runtime/src/state/environmentServers.ts";
const state = await upstream("packages/client-runtime/src/state/server.ts");
const resolveServerConfigValue = inner(servers, "resolveServerConfigValue", {});
const updateState = inner("packages/client-runtime/src/state/server.ts", "serverUpdateStateForServerVersion", { IDLE_SERVER_UPDATE_STATE: { status: "idle" } });
const refusedCrossing = inner("apps/web/src/components/ServerUpdateAction.tsx", "refusedCrossing", { crossesReleaseTrack: release.crossesReleaseTrack });
const { ORCHESTRATION_PROTOCOL_VERSION } = await upstream("packages/contracts/src/index.ts");

const newer = APP.replace(/\d+$/, (patch) => String(Number(patch) + 1));
const service = { serverSelfUpdate: "boot-service", serverSelfUpdateProgress: true, serverUpdateStaging: true };
const says = [
  { name: "nothing waits", version: APP, own: {} },
  { name: "a newer one waits", version: "talia 0.4.0 (0.5.0 is ready)", own: service },
  { name: "a newer nightly waits", version: "talia 0.5.0-nightly.20261222.1 (0.5.0-nightly.20261223.1 is ready)", own: service },
];

const outcome = (exit) => (exit._tag === "Success" ? "updated" : (exit.cause.reasons?.[0]?.error?.message ?? String(exit.cause)));
const read = async ({ name, version, own }) => {
  const environment = Schema.decodeUnknownSync(ExecutionEnvironmentDescriptor)({
    environmentId: "here", label: "Here", platform: { os: "linux", arch: "x64" }, serverVersion: version,
    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION, databaseMigration: 1,
    capabilities: { repositoryIdentity: true, serverInstallation: { kind: "talia" }, ...own },
  });
  const config = { environment, settings: {} };
  const machine = {
    environmentId: "here", label: "Here", serverConfig: config, connected: true, hostedByThisApp: false,
    canMaintain: true, updateState: { status: "idle" },
  };
  const selfUpdate = skew.resolveServerSelfUpdateCapability(config);
  const mismatch = skew.resolveServerConfigVersionMismatch(config);
  const live = { source: "live", config: { environment, settings: { live: true } } };
  const failed = { status: "failed", stage: "resuming", fromVersion: version, targetVersion: APP, message: "why" };
  const running = { targetVersion: APP, method: "boot-service", updateId: "one" };
  const back = (status, said, reason) => ({
    version: 1, type: "ready", sequence: 1,
    payload: { at: "2026-12-23T00:00:00.000Z", environment: { ...environment, serverVersion: said },
      updateOutcome: { id: "one", fromVersion: version, targetVersion: APP, status, ...(reason ? { reason } : {}) } },
  });
  const ended = async (event) => outcome(await Effect.runPromiseExit(state.validateServerUpdateReadyEvent(running, event)));
  return {
    name, version, capabilities: own,
    decoded: environment.serverVersion,
    // The web app: the banner, the button and what it asks for, "Update everything", a track switch.
    mismatch: mismatch && { server: mismatch.serverVersion, client: mismatch.clientVersion },
    button: mismatch === null ? "none"
      : selfUpdate === null ? skew.manualServerUpdateCommand(mismatch.clientVersion, environment.capabilities.serverInstallation)
        : refusedCrossing({ selfUpdate, targetVersion: mismatch.clientVersion }, version) ? "other track" : `update to ${mismatch.clientVersion}`,
    everything: fleet.collectServerUpdateTargets([machine], APP),
    everythingWithNewerApp: fleet.collectServerUpdateTargets([machine], newer),
    trackSwitch: fleet.collectChannelSwitchTargets([machine], { channel: "nightly", version: `${newer}-nightly.20261223.1`, databaseMigration: 1 }),
    stage: branding.resolveServerBackedAppStageLabel({ primaryServerVersion: version, fallbackStageLabel: "Alpha" }),
    channel: release.cliReleaseChannelOf(version),
    // Every client: the protocol says who is too old or too new; the config that is live.
    protocol: orchestrationProtocolCompatibilityError(environment)?.message ?? null,
    liveConfigIsUsed: resolveServerConfigValue(live, config) === live.config,
    // When another snapshot in the same connection says something else, the live config is dropped.
    liveConfigAfterAnotherVersion: resolveServerConfigValue(live, { environment: { ...environment, serverVersion: `${version}!` } }) === live.config,
    failureStays: updateState(failed, version).status,
    failureAfterAnotherVersion: updateState(failed, `${version}!`).status,
    committed: await ended(back("committed", APP)),
    committedButStillTheSentence: await ended(back("committed", "talia 0.5.0 (0.6.0 is ready)")),
    rolledBack: await ended(back("rolled-back", version, "talia 0.5.0 did not start.")),
    // The phone app's "Check for updates", with upstream's newest release above this one.
    phone: phone.newerRelease(version, [{ tag_name: `v${newer}` }]) ?? null,
  };
};
const cases = [];
for (const one of says) cases.push(await read(one));
// The plain version of a service that offers updates at all times: the phone would name upstream's.
const always = await read({ name: "", version: APP, own: service });
writeFileSync(join(import.meta.dirname, "offer.json"), `${JSON.stringify({ app: APP, newer, cases, phoneWithoutSentence: always.phone }, null, 1)}\n`);
