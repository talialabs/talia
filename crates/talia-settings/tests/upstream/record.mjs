// Runs upstream's own settings service on the state folders of cases.mjs and
// writes what it makes of each to expected/<case>.json. Started by record.sh.
//
// Nothing is written inside the upstream checkout: its modules are imported by
// absolute path, and packages resolve from apps/server's node_modules.

import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { cases } from "./cases.mjs";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const expected = NodePath.join(here, "expected");
const upstream = process.env.TALIA_UPSTREAM;
const server = NodePath.join(upstream, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const Schema = await importPackage("effect/Schema");
const SqlClient = await importPackage("effect/sql/SqlClient");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");

const contracts = await importFile("packages/contracts/src/index.ts");
const ServerConfig = await importFile("apps/server/src/config.ts");
const ServerSettings = await importFile("apps/server/src/serverSettings.ts");
const ServerSecretStore = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const Sqlite = await importFile("apps/server/src/persistence/Sqlite.ts");
const ManagedPolicy = await importFile("apps/server/src/policy/ManagedPolicy.ts");
const ProjectStore = await importFile("apps/server/src/orchestration-v2/ProjectStore.ts");
const { deletedProjectOverridePatch, sweep } = await importFile(
  "apps/server/src/provider/ProjectSettingsOverrideSweep.ts",
);

const only = process.argv[2] ?? "";

// What the RPC layer sends for `server.getSettings` and in the config stream.
const encodeSettings = Schema.encodeSync(Schema.toCodecJson(contracts.ServerSettings));
const encodeError = Schema.encodeSync(Schema.toCodecJson(contracts.ServerSettingsError));

// The payload of `server.updateSettings` as the RPC layer decodes it.
const decodePayload = Schema.decodeUnknownSync(
  Schema.toCodecJson(contracts.WsRpcGroup.requests.get("server.updateSettings").payloadSchema),
);

/** The clients a redacted form is recorded for. */
const clients = {
  old: { secretReferences: false, httpUsageLimitSources: false },
  current: { secretReferences: true, httpUsageLimitSources: true },
};

// The sparse forms, as a client with the current capabilities gets them.
const DIGEST = contracts.SERVER_SETTINGS_DEFAULTS_DIGEST;
const encodeUpdateResult = Schema.encodeSync(
  Schema.toCodecJson(contracts.WsRpcGroup.requests.get("server.updateSettings").successSchema),
);
const redacted = (settings) =>
  ServerSettings.redactServerSettingsForClient(settings, clients.current);

const forms = (settings) => ({
  settings: encodeSettings(settings),
  // `sparseSettings` of the config stream's compact snapshot.
  sparse: contracts.encodeSparseServerSettings(redacted(settings)),
  // The answer of `server.updateSettings` with `sparseResult`.
  sparseAnswer: encodeUpdateResult({ ...redacted(settings), sparseWire: true }),
  clients: Object.fromEntries(
    Object.entries(clients).map(([name, client]) => [
      name,
      encodeSettings(ServerSettings.redactServerSettingsForClient(settings, client)),
    ]),
  ),
});

const writeState = (stateDir, files) => {
  for (const [name, contents] of Object.entries(files)) {
    const path = NodePath.join(stateDir, name);
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.writeFileSync(path, contents);
  }
};

const readState = (stateDir) => {
  const read = (path) => (NodeFS.existsSync(path) ? NodeFS.readFileSync(path, "utf8") : null);
  const secrets = NodePath.join(stateDir, "secrets");
  const names = NodeFS.existsSync(secrets) ? NodeFS.readdirSync(secrets).sort() : [];
  return {
    file: read(NodePath.join(stateDir, "settings.json")),
    secrets: Object.fromEntries(
      names.map((name) => [name.replace(/\.bin$/, ""), read(NodePath.join(secrets, name))]),
    ),
  };
};

const AT = "2026-01-02T03:04:05.678Z";

const insertRows = (testCase) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    for (const project of testCase.projects ?? []) {
      const model =
        project.model === null || typeof project.model === "string"
          ? project.model
          : JSON.stringify(project.model);
      yield* sql`INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json,
          created_at, updated_at, deleted_at, default_model_selection_json, default_thread_env_mode, auto_pull)
        VALUES (${project.id}, ${"Project"}, ${"/repo"}, ${JSON.stringify(project.scripts)}, ${AT}, ${AT},
          ${project.deleted ? AT : null}, ${model}, ${project.envMode}, ${project.autoPull})`;
    }
    for (const [index, session] of (testCase.sessions ?? []).entries()) {
      if (session.table === "projection_thread_sessions") {
        yield* sql`INSERT INTO projection_thread_sessions (thread_id, status, provider_name, updated_at, provider_instance_id)
          VALUES (${`thread-${index}`}, ${"stopped"}, ${session.provider}, ${AT}, ${session.instance})`;
      } else {
        yield* sql`INSERT INTO provider_session_runtime (thread_id, provider_name, adapter_key, status, last_seen_at, provider_instance_id)
          VALUES (${`thread-${index}`}, ${session.provider}, ${session.provider}, ${"stopped"}, ${AT}, ${session.instance})`;
      }
    }
  });

const layerFor = (base) => {
  const layerConfig = ServerConfig.layerTest(base, base);
  return ServerSettings.layer.pipe(
    Layer.provideMerge(ServerSecretStore.layer),
    Layer.provideMerge(ManagedPolicy.layerTest()),
    Layer.provideMerge(ProjectStore.layer),
    Layer.provideMerge(Sqlite.layerMemory),
    Layer.provideMerge(layerConfig),
    Layer.provideMerge(NodeCrypto.layer),
    Layer.provideMerge(NodeServices.layer),
    Layer.provide(Logger.layer([])),
  );
};

/** The wire form of a failed call. */
const failureOf = (effect) =>
  effect.pipe(
    Effect.map((value) => ({ value })),
    Effect.catch((error) => Effect.succeed({ error: encodeError(error) })),
  );

// `ProjectService.ts`'s `saveProjectSettings`: the service is upstream's, the
// few lines that call it are copied, since the project service needs a whole
// server.
const saveProject = (service, { id, ...input }) => {
  const patch = {
    ...(input.scripts === undefined ? {} : { defaultProjectScripts: input.scripts }),
    ...(input.defaultModelSelection == null
      ? {}
      : { defaultModelSelection: input.defaultModelSelection }),
    ...(input.defaultThreadEnvMode == null
      ? {}
      : { defaultThreadEnvMode: input.defaultThreadEnvMode }),
    ...(input.autoPull === undefined ? {} : { defaultAutoPull: input.autoPull }),
  };
  return service.updateProjectSettingsOverrides(
    id,
    (current) => {
      const entry = { ...current, ...patch };
      if (input.defaultModelSelection === null) delete entry.defaultModelSelection;
      if (input.defaultThreadEnvMode === null) delete entry.defaultThreadEnvMode;
      return entry;
    },
    patch,
  );
};

// And its `clearProjectSettingsOverrides`.
const clearProject = (service, projectId) =>
  service.getSettings.pipe(
    Effect.flatMap(({ projectSettingsOverrides }) =>
      service.updateSettings({
        projectSettingsOverrides: {
          [projectId]: deletedProjectOverridePatch(projectSettingsOverrides[projectId]),
        },
      }),
    ),
  );

// What `ws.ts` does with a decoded payload, but for the SSH probe of device hosts.
const update = (service, payload) => {
  const { patch, providerInstanceMutation } = decodePayload(payload);
  return providerInstanceMutation === undefined
    ? service.updateSettings(patch)
    : service.updateProviderInstance(providerInstanceMutation, patch);
};

const step = (service, stateDir, action) =>
  Effect.gen(function* () {
    let outcome;
    if (action.write !== undefined) {
      writeState(stateDir, action.write);
      // The watcher reloads after its debounce; a read before it sees the old value.
      yield* Effect.sleep("600 millis");
      outcome = yield* failureOf(service.getSettings);
    } else if (action.sweep !== undefined) {
      outcome = yield* failureOf(sweep.pipe(Effect.andThen(service.getSettings)));
    } else if (action.project !== undefined) {
      outcome = yield* failureOf(saveProject(service, action.project));
    } else if (action.clearProject !== undefined) {
      outcome = yield* failureOf(clearProject(service, action.clearProject));
    } else {
      outcome = yield* Effect.suspend(() => failureOf(update(service, action.payload))).pipe(
        Effect.catchDefect((defect) => Effect.succeed({ defect: String(defect.message) })),
      );
    }
    return {
      ...(outcome.defect !== undefined
        ? { defect: outcome.defect }
        : outcome.error !== undefined
          ? { error: outcome.error }
          : { result: forms(outcome.value) }),
      ...readState(stateDir),
    };
  });

const run = async (testCase) => {
  const base = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "settings-")));
  const stateDir = NodePath.join(base, "userdata");
  NodeFS.mkdirSync(stateDir, { recursive: true });
  writeState(stateDir, testCase.files);
  const runtime = ManagedRuntime.make(layerFor(base));
  try {
    const record = await runtime.runPromise(
      Effect.gen(function* () {
        yield* insertRows(testCase);
        const service = yield* ServerSettings.ServerSettingsService;
        yield* service.start;
        const loaded = { ...forms(yield* service.getSettings), ...readState(stateDir) };
        const rejected = (yield* ServerSettings.readServerSettingsFileFailure)._tag === "Some";
        if (rejected !== (testCase.rejected === true)) {
          throw new Error(`case ${testCase.name} was ${rejected ? "refused" : "accepted"}`);
        }
        const steps = [];
        // The settings the config stream's client has.
        let sent = redacted(yield* service.getSettings);
        for (const action of testCase.steps ?? []) {
          const done = yield* step(service, stateDir, action);
          if (done.result !== undefined) {
            const next = redacted(yield* service.getSettings);
            done.patched = contracts.diffServerSettingsWire(sent, next);
            sent = next;
          }
          steps.push({ action, ...done });
        }
        // A rejected file shows in the refusal of the next write.
        const failure = yield* ServerSettings.readServerSettingsFileFailure;
        let refusal = null;
        if (failure._tag === "Some") {
          const before = readState(stateDir).file;
          const outcome = yield* failureOf(service.updateSettings({}));
          if (readState(stateDir).file !== before) throw new Error("a rejected file was written");
          refusal = outcome.error;
        }
        return { loaded, steps, refusal };
      }),
    );
    const { name, files, projects, sessions } = testCase;
    const text = JSON.stringify({ name, files, projects, sessions, ...record }, null, 1);
    NodeFS.writeFileSync(
      NodePath.join(expected, `${name}.json`),
      `${text.replaceAll(base, "<base>")}\n`,
    );
  } finally {
    await runtime.dispose();
    NodeFS.rmSync(base, { recursive: true, force: true });
  }
};

NodeFS.writeFileSync(
  NodePath.join(here, "../../src/settings-defaults-digest"),
  `${DIGEST}\n`,
);

// The fields a project's entry may hold; talia keeps its own list.
NodeFS.writeFileSync(
  NodePath.join(here, "override-keys.json"),
  `${JSON.stringify(Object.keys(contracts.ProjectSettingsOverrides.fields), null, 2)}\n`,
);

NodeFS.mkdirSync(expected, { recursive: true });
if (only === "") {
  for (const name of NodeFS.readdirSync(expected)) NodeFS.rmSync(NodePath.join(expected, name));
}
for (const testCase of cases) {
  if (testCase.name.includes(only)) await run(testCase);
}
