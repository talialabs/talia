// Writes tests/fixtures/snapshot.json: the provider list entries upstream builds
// from an inspection and what a test session said.
import * as fs from "node:fs";
import { commands, methods, sessions, spawn } from "./cases.mjs";
import { crate, load } from "./upstream.mjs";

const probe = await load("packages/provider-acp-registry/src/server/probe.ts");
const { parseSessionModeState } = await load("packages/provider-acp/src/server/sessionConfig.ts");
const driver = await load("packages/provider-acp-registry/src/server/driver.ts");

const probed = (name, more = {}) => {
  const answer = sessions[name];
  return {
    ...more,
    probe: {
      instanceId: "one",
      ready: true,
      icon: null,
      authMethods: [],
      sessionManagement: {
        canList: true,
        canLoad: true,
        canResume: false,
        canLogout: true,
        canDelete: false,
        canConfigureProviders: true,
      },
      ...probe.normalizeAcpRegistryLiveConfiguration(
        answer.configOptions ?? [],
        parseSessionModeState(answer),
        answer.models,
      ),
    },
    ...probe.normalizeAcpRegistryCommands(commands.mixed),
    answer: name,
  };
};

const settings = {
  enabled: true,
  source: "local",
  agentId: "",
  commandPath: "agent",
  commandArgs: [],
  authMethodId: "",
  distribution: "auto",
  customModels: [],
};
const custom = ["mine", { slug: "a", name: "Renamed" }, { slug: "mine", name: "twice" }, " "];
const ready = { status: "ready", agentId: "agent", version: null, distribution: "local" };
const registryReady = { status: "ready", agentId: "some-agent", version: "2.0", distribution: "npx" };
const signIn = (authMethods, list) => ({
  reason: "authentication_failed",
  message: "The ACP agent could not complete authentication.",
  authMethods: probe.normalizeAcpRegistryAuthMethods(authMethods, list),
});

const cases = {
  unconfigured: { settings: { ...settings, commandPath: "" }, inspection: { status: "unconfigured" } },
  missing: {
    settings,
    inspection: { status: "missing_runner", distribution: "local", runner: "agent", version: null },
  },
  ready: { settings, inspection: ready },
  "custom models without a session": { settings: { ...settings, customModels: custom }, inspection: ready },
  "a session with models": {
    settings: { ...settings, customModels: custom },
    inspection: ready,
    probe: probed("models state", { agentVersion: "1.2.3", supportsAudioInput: true }),
  },
  "a session with options": {
    settings,
    inspection: ready,
    probe: probed("options of every kind"),
  },
  "reasoning per model": {
    settings,
    inspection: ready,
    probe: probed("reasoning levels per model"),
  },
  "a session with modes": { settings, inspection: ready, probe: probed("modes") },
  "a registry agent": {
    settings: { ...settings, source: "registry", agentId: "some-agent", commandPath: "" },
    inspection: registryReady,
  },
  "a failed session": {
    settings,
    inspection: ready,
    probeError: { reason: "probe_failed", message: "The ACP agent could not create a test session." },
  },
  "sign in with the agent": {
    settings,
    inspection: ready,
    probeError: signIn(methods.mixed, spawn),
  },
  "sign in in a terminal": {
    settings: { ...settings, authMethodId: "term" },
    inspection: ready,
    probeError: signIn(methods.mixed, spawn),
  },
  "sign in with a variable": {
    settings: { ...settings, authMethodId: "env" },
    inspection: ready,
    probeError: signIn(methods.mixed, spawn),
  },
};

const out = Object.entries(cases).map(([name, input]) => {
  const { probe: found, ...rest } = input;
  let result;
  let shown;
  if (found !== undefined) {
    const { slashCommands, skills, answer, agentVersion, supportsAudioInput, probe: session } = found;
    result = {
      resolved: {},
      started: {},
      slashCommands,
      skills,
      probe: { ...session, ...(agentVersion ? { agentVersion } : {}) },
      liveConfiguration: { ...session, supportsAudioInput },
      ...(supportsAudioInput ? { supportsAudioInput } : {}),
    };
    shown = { answer, agentVersion: agentVersion ?? null, audio: supportsAudioInput === true };
  }
  const snapshot = driver.buildCheckedAcpRegistrySnapshot({
    instanceId: "one",
    displayName: undefined,
    accentColor: undefined,
    continuationKey: "acpRegistry:instance:one",
    checkedAt: "2026-01-01T00:00:00.000Z",
    ...rest,
    ...(result === undefined ? {} : { probe: result }),
  });
  const { instanceId, driver: kind, checkedAt, ...expected } = snapshot;
  return {
    name,
    settings: input.settings,
    inspection: input.inspection.status,
    failure: input.probeError ?? null,
    session: shown ?? null,
    expected,
  };
});

// What a running session says, laid over an entry that a test session made.
const read = (name) => {
  const answer = sessions[name];
  return probe.normalizeAcpRegistryLiveConfiguration(
    answer.configOptions ?? [],
    parseSessionModeState(answer),
    answer.models,
  );
};
const laid = [
  ["models state", "nothing"],
  ["models state", "modes"],
  ["models state", "options of every kind"],
  ["models state", "a mode option"],
  ["models state", "reasoning levels per model"],
  ["grouped model select", "current model not listed"],
  ["grouped model select", "a mode option"],
  ["options of every kind", "models state"],
  ["options of every kind", "too many options"],
  ["nothing", "grouped model select"],
  ["reasoning levels per model", "reasoning levels per model"],
].map(([before, live]) => {
  const snapshot = driver.buildCheckedAcpRegistrySnapshot({
    instanceId: "one",
    continuationKey: "acpRegistry:instance:one",
    checkedAt: "2026-01-01T00:00:00.000Z",
    settings: { ...settings, customModels: custom },
    inspection: ready,
    probe: {
      resolved: {},
      started: {},
      slashCommands: [],
      skills: [],
      probe: {
        instanceId: "one",
        ready: true,
        icon: null,
        authMethods: [],
        sessionManagement: {},
        ...read(before),
      },
      liveConfiguration: read(before),
    },
  });
  const after = driver.applyAcpRegistryLiveConfiguration(
    snapshot,
    { ...read(live), supportsAudioInput: true },
    custom,
  );
  return { before, live, shown: snapshot.models, expected: after.models };
});

fs.writeFileSync(
  `${crate}tests/fixtures/snapshot.json`,
  `${JSON.stringify({ commands: commands.mixed, sessions, custom, cases: out, laid }, null, 2)}\n`,
);
