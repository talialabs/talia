// Records into tests/fixtures/managed.json what upstream's provider list says
// about an account whose login the server keeps (`CodexManagedProvider.ts`,
// `CodexChatGptModels.ts`). Nothing is downloaded and no `codex` runs: where
// one would start, starting it fails. `tests/it/managed.rs` compares.
import * as fs from "node:fs";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Layer = await bare("effect/Layer");
const PlatformError = await bare("effect/PlatformError");
const { HttpClient, HttpClientResponse } = await bare("effect/http");
const { ChildProcessSpawner } = await bare("effect/process");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const { EnvironmentId, ProviderInstanceId } = await bare("@t3tools/contracts");
const HostProcess = await bare("@t3tools/shared/HostProcess");
const IdAllocator = await bare("@t3tools/provider-core/server/IdAllocator");
const Mcp = await bare("@t3tools/provider-core/server/McpProviderSessions");
const Latest = await bare("@t3tools/provider-core/server/ProviderLatestVersions");
const Loggers = await bare("@t3tools/provider-core/server/ProviderEventLoggers");
const server = (path) => load(`apps/server/src/${path}`);
const Secrets = await server("auth/ServerSecretStore.ts");
const Background = await server("background/BackgroundPolicy.ts");
const Power = await server("background/HostPowerMonitor.ts");
const Config = await server("config.ts");
const Environment = await server("environment/ServerEnvironment.ts");
const Support = await server("orchestration-v2/Adapters/CodexAdapterSupport.ts");
const Ports = await server("preview/PortScanner.ts");
const { chatGptModels } = await server("provider/CodexChatGptModels.ts");
const Installation = await server("provider/CodexInstallation.ts");
const Broker = await server("provider/CodexManagedTokenBroker.ts");
const Manifest = await server("provider/ModelManifest.ts");
const Credentials = await server("provider/ProviderCredentialStore.ts");
const HostLive = await server("provider/ProviderHostLive.ts");
const { makeManagedCodexProvider } = await server("provider/Drivers/CodexManagedProvider.ts");
const { CodexDriver } = await server("provider/Drivers/CodexDriver.ts");
const ResetCredits = await server("provider/resetCreditCoordinator.ts");
const Settings = await server("serverSettings.ts");

const levels = (...efforts) => efforts.map((effort) => ({ effort, description: `${effort}!` }));
const listed = (slug, more = {}) => ({
  slug,
  display_name: `${slug} of the account`,
  visibility: "list",
  default_reasoning_level: "high",
  supported_reasoning_levels: levels("low", "high"),
  ...more,
});
const option = (id) => ({
  id,
  label: id,
  type: "select",
  options: [{ id: "one", label: "One", isDefault: true }],
  currentValue: "one",
});
const native = [
  {
    slug: "known",
    name: "Known to Codex",
    isCustom: false,
    isDefault: true,
    supportsAudioInput: true,
    capabilities: { optionDescriptors: [option("reasoningEffort")] },
  },
  { slug: "bare", name: "Bare", isCustom: false, capabilities: null },
  { slug: "not-listed", name: "Gone", isCustom: false, capabilities: null },
];
const catalogs = [
  { models: [] },
  {
    models: [
      listed("newer"),
      listed("hidden", { visibility: "hide" }),
      listed("known"),
      listed("bare"),
      listed("plain", { default_reasoning_level: null, supported_reasoning_levels: null }),
      listed("half", { default_reasoning_level: undefined }),
      listed("gpt-6-astra", { supported_reasoning_levels: levels("medium", "high", "xhigh") }),
      listed("none", { supported_reasoning_levels: [] }),
    ],
    more: 1,
  },
  { models: [listed("hidden", { visibility: "hide", display_name: "" })] },
  { models: [listed("known"), { slug: "known" }] },
  { models: [listed("known", { default_reasoning_level: "" })] },
  { models: [listed("known", { supported_reasoning_levels: [{ effort: "" }] })] },
  { data: [] },
];
const http = (status, body) =>
  HttpClient.make((request) =>
    Effect.sync(() =>
      HttpClientResponse.fromWeb(request, new Response(JSON.stringify(body), { status })),
    ),
  );
const models = [];
for (const catalog of catalogs) {
  const result = await Effect.runPromise(
    chatGptModels("token", native).pipe(
      Effect.provideService(HttpClient.HttpClient, http(200, catalog)),
      Effect.match({ onSuccess: (value) => value, onFailure: () => null }),
    ),
  );
  models.push({ catalog, models: result });
}

const login = {
  clientId: "oaiapp_test",
  accessToken: "kept-access",
  refreshToken: "kept-refresh",
  expiresAt: 4_102_444_800_000,
  earliestRefreshAt: null,
  scopes: ["chatgpt.tokens.use.direct"],
  subject: "user-1",
  email: "someone@example.test",
};
const listing = { models: [listed("newer")] };
const cases = [
  ["nothing installed", { login }],
  ["signed out", { version: "0.156.1" }],
  ["not shared", { version: "0.156.1", login: { ...login, scopes: ["openid"] } }],
  ["not shared, without an email", { version: "0.156.1", login: { ...login, scopes: [], email: null } }],
  ["no list of models", { version: "0.156.1", login, status: 500 }],
  ["codex does not start", { version: "0.156.1", login, status: 200 }],
  ["without an email", { version: "0.156.1", login: { ...login, email: " " }, status: 200 }],
  ["disabled", { version: "0.156.1", login, enabled: false }],
];
const spawner = ChildProcessSpawner.make(() =>
  Effect.fail(
    PlatformError.badArgument({ module: "ChildProcessSpawner", method: "spawn", description: "no" }),
  ),
);
const statuses = [];
for (const [name, { version, login: saved, status, enabled = true }] of cases) {
  const id = ProviderInstanceId.make("codex-work");
  const executable = {
    executablePath: "/opt/codex",
    managedVersionDirectory: null,
    source: "local",
    version,
  };
  const none = Effect.fail(
    new Installation.CodexInstallationError({ operation: "resolve", detail: "none" }),
  );
  const deps = Config.layerTest(process.cwd(), { prefix: "talia-managed-" }).pipe(
    Layer.provideMerge(IdAllocator.layer),
    Layer.provideMerge(Mcp.layer),
    Layer.provideMerge(Ports.layerTest),
    Layer.provideMerge(
      Layer.succeed(Support.CodexAppServerClientFactory, { open: () => Effect.die("no session") }),
    ),
    Layer.provideMerge(
      Layer.succeed(Broker.CodexManagedTokenBroker, {
        endpoint: Effect.succeed("/nowhere"),
        awaitIdle: Effect.void,
      }),
    ),
    Layer.provideMerge(
      Layer.succeed(Environment.ServerEnvironmentIdentity, {
        getEnvironmentId: Effect.succeed(EnvironmentId.make("here")),
      }),
    ),
    Layer.provideMerge(
      Background.layer.pipe(Layer.provide(Layer.effect(Power.HostPowerMonitor, Power.make()))),
    ),
    Layer.provideMerge(Settings.layerTest({ enableProviderUpdateChecks: false })),
    Layer.provideMerge(Manifest.layerTest),
    Layer.provideMerge(ResetCredits.layerTest),
    Layer.provideMerge(
      Layer.succeed(Loggers.ProviderEventLoggers, Loggers.NoOpProviderEventLoggers),
    ),
    Layer.provideMerge(Latest.layer),
    Layer.provideMerge(Layer.succeed(HttpClient.HttpClient, http(status ?? 500, listing))),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
  );
  const all = HostLive.layer.pipe(
    Layer.provideMerge(
      Installation.CodexInstallation.layer.pipe(
        Layer.provide(Layer.succeed(HostProcess.Environment, {})),
      ),
    ),
    Layer.provideMerge(Secrets.layer),
    Layer.provideMerge(deps),
  );
  const snapshot = await Effect.gen(function* () {
    const { stateDir } = yield* Config.ServerConfig;
    if (saved) {
      const store = yield* Credentials.make("codex-chatgpt", id);
      yield* store.set(new TextEncoder().encode(JSON.stringify(saved)));
    }
    const installation = yield* Installation.CodexInstallation;
    const instance = yield* makeManagedCodexProvider({
      instanceId: id,
      displayName: undefined,
      accentColor: undefined,
      enabled,
      environment: [],
      config: {
        ...CodexDriver.defaultConfig(),
        setupMode: "managed",
        homePath: `${stateDir}/shared`,
        customModels: ["mine"],
      },
    }).pipe(
      Effect.provideService(Installation.CodexInstallation, {
        ...installation,
        resolve: () => (version ? Effect.succeed(executable) : none),
        acquire: () => (version ? Effect.succeed(executable) : none),
      }),
      Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner),
    );
    const found = yield* instance.snapshot.refresh;
    return JSON.parse(JSON.stringify(found).replaceAll(stateDir, "$STATE"));
  }).pipe(Effect.scoped, Effect.provide(all), Effect.runPromise);
  statuses.push({ name, version: version ?? null, login: saved ?? null, status, enabled, snapshot });
}
fs.writeFileSync(
  `${crate}tests/fixtures/managed.json`,
  `${JSON.stringify({ native, models, listing, statuses }, null, 1)}\n`,
);
process.exit(0);
