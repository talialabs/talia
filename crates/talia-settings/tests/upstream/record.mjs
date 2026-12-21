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

const only = process.argv[2] ?? "";

// What the RPC layer sends for `server.getSettings` and in the config stream.
const encodeSettings = Schema.encodeSync(Schema.toCodecJson(contracts.ServerSettings));
const encodeError = Schema.encodeSync(Schema.toCodecJson(contracts.ServerSettingsError));

/** The clients a redacted form is recorded for. */
const clients = {
  old: { secretReferences: false, httpUsageLimitSources: false },
  current: { secretReferences: true, httpUsageLimitSources: true },
};

const forms = (settings) => ({
  settings: encodeSettings(settings),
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

const step = (service, stateDir, action) =>
  Effect.gen(function* () {
    let outcome;
    if (action.write !== undefined) {
      writeState(stateDir, action.write);
      // The watcher reloads after its debounce; a read before it sees the old value.
      yield* Effect.sleep("600 millis");
      outcome = yield* failureOf(service.getSettings);
    } else if (action.mutation !== undefined) {
      outcome = yield* failureOf(service.updateProviderInstance(action.mutation, action.patch ?? {}));
    } else {
      outcome = yield* failureOf(service.updateSettings(action.patch));
    }
    return {
      ...(outcome.error === undefined ? { result: forms(outcome.value) } : { error: outcome.error }),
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
        const steps = [];
        for (const action of testCase.steps ?? []) {
          steps.push({ action, ...(yield* step(service, stateDir, action)) });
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
        if ((refusal !== null) !== (testCase.rejected === true)) {
          const why = refusal === null ? "was accepted" : `was refused: ${refusal.cause.message}`;
          throw new Error(`case ${testCase.name} ${why}`);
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

NodeFS.mkdirSync(expected, { recursive: true });
if (only === "") {
  for (const name of NodeFS.readdirSync(expected)) NodeFS.rmSync(NodePath.join(expected, name));
}
for (const testCase of cases) {
  if (testCase.name.includes(only)) await run(testCase);
}
