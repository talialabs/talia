// The state folders upstream and talia-settings are both given. Every value is
// made up: this repository is public.
//
// A case: `files` are written under the state folder; `projects` and `sessions`
// are rows of the database; `steps` run after the first load: a `payload` of
// `server.updateSettings`, a `project` change, a `clearProject`, or files to
// `write` beside the server. A case says
// `rejected` when upstream is meant to refuse its file; the recorder fails when
// that does not hold, so that a mistake here cannot pass for coverage.

const b64 = (value) => Buffer.from(value, "utf8").toString("base64url");
const json = (value) => `${JSON.stringify(value, null, 2)}\n`;
const settings = (value) => ({ "settings.json": typeof value === "string" ? value : json(value) });
const secret = (name, value) => ({ [`secrets/${name}.bin`]: value });

const envSecret = (instance, name) => `provider-env-${b64(instance)}-${b64(name)}`;
const configSecret = (instance, driver, field) =>
  `provider-config-${b64(instance)}-${b64(driver)}-${b64(field)}`;
const hostSecret = (kind, field, host) =>
  `source-control-${b64(kind)}-${b64(field)}${host === undefined ? "" : `-${b64(host)}`}`;

const REDACTED = "\u2022\u2022\u2022\u2022\u2022\u2022";

/** A file that says something about most parts of the settings. */
const full = {
  favorites: [{ provider: "claudeAgent", model: "claude-opus-5-5" }],
  providerModelPreferences: { claudeAgent: { hiddenModels: ["claude-haiku-5-5"], modelOrder: [] } },
  worktreesDirectory: "  /srv/worktrees  ",
  responseStreamingMode: "turn",
  agentFeedback: { mode: "off" },
  continueThreadsAfterServerUpdate: false,
  requireConnectDeviceApproval: true,
  enableAgentBrowserAccess: false,
  cloudSpeechCredentials: { openai: REDACTED, xai: "", openrouter: "", elevenlabs: "" },
  speechModelId: "example/model",
  defaultRuntimeMode: "auto-accept-edits",
  defaultModelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  projectSettingsFolded: true,
  projectSettingsOverrides: {
    "project-b": { defaultAutoPull: true, enableAgentBrowserAccess: true, defaultProjectScripts: [] },
    "project-a": { defaultRuntimeMode: "approval-required", laterSetting: { kept: true } },
  },
  sidebarAutoSettleAfterDays: 7,
  idleCompaction: "off",
  hiddenThreadTags: ["later", 4, "noise"],
  hideTaggedThreads: true,
  automaticGitFetchInterval: 90000,
  providerHealthRefreshInterval: 600000,
  backgroundActivity: { schemaVersion: 1, profile: "custom", baseProfile: "balanced", overrides: { automaticGitFetchInterval: 90000 } },
  environmentName: "Workshop",
  environmentIcon: "server",
  textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-5-5", options: [{ id: "effort", value: "low" }] },
  branchNamePrefix: "work",
  pullRequestMergeMethod: "squash",
  providerInstances: {
    claudeAgent: {
      driver: "claudeAgent",
      displayName: "Claude",
      accentColor: "#336699",
      environment: [
        { name: "API_KEY", value: "", sensitive: true, valueRedacted: true },
        { name: "PLAIN", value: "visible", sensitive: false },
        { name: "GONE", value: "", sensitive: true, valueRedacted: true },
      ],
      config: { customModels: ["claude-custom"], binaryPath: "/opt/claude" },
    },
    "open-code": {
      driver: "opencode",
      enabled: true,
      config: { serverUrl: "http://127.0.0.1:4096", serverPassword: REDACTED },
    },
    "newer-driver": { driver: "somethingNew", config: { anything: [1, 2, { deep: true }] } },
  },
  observability: {
    otlpTracesUrl: "https://user:pass@collector.example/v1/traces?token=abc",
    otlpMetricsUrl: "http://collector.example/v1/metrics",
    otlpLogsUrl: "",
  },
  sourceControlHosts: {
    github: { tokens: { "GitHub.Example.com ": REDACTED, "ghe.example.com": "" }, signIns: {} },
    bitbucket: { email: "someone@example.com", accessToken: REDACTED, apiToken: "" },
    later: { anything: 1 },
  },
  offeredSourceControlProviders: { github: false },
  usageLimitSources: {
    proxy: { kind: "cliproxy", url: "http://127.0.0.1:8317", managementKey: REDACTED },
    web: { kind: "http", url: "https://limits.example", managementKey: "" },
  },
  textGenerators: {
    local: { kind: "openaiCompatible", baseUrl: "http://127.0.0.1:11434/v1", apiKey: REDACTED, model: "small" },
  },
  easDeviceHosts: [{ kind: "eas", id: "eas-1", label: "Expo", accessToken: REDACTED }],
  simlockDeviceHosts: [{ kind: "simlock", id: "eas-1", label: "Lock", gatewayUrl: "https://sim.example", agentToken: REDACTED }],
  secretProviders: {
    vault: { kind: "one_password", label: "Vault", config: { account: "example" } },
    future: { kind: "from-a-newer-version", label: "Later", config: { token: "not-a-real-token" } },
  },
  usageHistoryRetentionDays: "unlimited",
  usagePriceOverrides: { "claude-opus-5-5": { inputCostPerMillionTokens: 1, outputCostPerMillionTokens: 2.5 } },
  usageModelAliases: { " old-name ": "new-name" },
  disabledSkills: ["review"],
};

const fullSecrets = {
  ...secret(envSecret("claudeAgent", "API_KEY"), "not-a-real-api-key"),
  ...secret(configSecret("open-code", "opencode", "serverPassword"), "not-a-real-password"),
  ...secret("voice-cloud-openai", "not-a-real-voice-key"),
  ...secret(hostSecret("github", "tokens", "github.example.com"), "not-a-real-host-token"),
  ...secret(hostSecret("bitbucket", "accessToken"), "not-a-real-bitbucket-token"),
  ...secret(`usage-limit-source-${b64("proxy")}`, "not-a-real-management-key"),
  ...secret(`text-generator-${b64("local")}-${b64("apiKey")}`, "not-a-real-generator-key"),
  ...secret(`device-host-${b64("eas-1")}-${b64("accessToken")}`, "not-a-real-access-token"),
  ...secret(`simlock-device-host-${b64("eas-1")}-${b64("agentToken")}`, "not-a-real-agent-token"),
};

const load = (name, value, more = {}) => ({ name, files: { ...settings(value), ...(more.files ?? {}) }, projects: more.projects, sessions: more.sessions });
const refused = (name, value, more) => ({ ...load(name, value, more), rejected: true });

const patch = (value) => ({ payload: { patch: value } });
const mutate = (mutation, value = {}) => ({ payload: { patch: value, providerInstanceMutation: mutation } });
const edited = (name, value, steps, more) => ({ ...load(name, value, more), steps });

const selection = (instanceId, model, options) => ({ instanceId, model, ...(options ? { options } : {}) });
const script = (id) => ({ id, name: id, command: `run ${id}`, icon: "play", runOnWorktreeCreate: false });

/** Changes of a file whose secrets are stored. */
const secretSteps = [
  // What a client echoes of the redacted form.
  patch({
    cloudSpeechCredentials: { openai: REDACTED, xai: "new-not-a-real-xai-key", openrouter: "", elevenlabs: "" },
    observability: {
      otlpTracesUrl: "https://REDACTED:REDACTED@collector.example/v1/traces?token=REDACTED",
      otlpMetricsUrl: "http://collector.example/v1/metrics",
      otlpLogsUrl: "http://logs.example",
    },
  }),
  patch({
    providerInstances: {
      claudeAgent: {
        driver: "claudeAgent",
        environment: [
          { name: "API_KEY", value: "", sensitive: true, valueRedacted: true },
          { name: "PLAIN", value: "changed", sensitive: false },
          { name: "NEW", value: "not-a-real-new-value", sensitive: true },
          { name: "EMPTIED", value: "", sensitive: true },
          { name: "NEVER_STORED", value: "", sensitive: true, valueRedacted: true },
        ],
      },
      "open-code": { driver: "opencode", config: { serverUrl: "http://127.0.0.1:4096/", serverPassword: REDACTED } },
    },
  }),
  patch({ providerInstances: { "open-code": { driver: "opencode", config: { serverUrl: "http://127.0.0.1:5000", serverPassword: REDACTED } } } }),
  patch({ usageLimitSources: { proxy: { kind: "cliproxy", url: "http://127.0.0.1:8317/", managementKey: REDACTED } } }),
  patch({ usageLimitSources: { proxy: { kind: "cliproxy", url: "http://127.0.0.1:9000", managementKey: REDACTED }, web: null } }),
  patch({ textGenerators: { local: { update: { kind: "openaiCompatible", baseUrl: "http://127.0.0.1:11434/v1/", apiKey: REDACTED } }, gone: { update: { kind: "anthropic", baseUrl: "http://127.0.0.1:1" } } } }),
  patch({ textGenerators: { local: { kind: "openaiCompatible", baseUrl: "http://127.0.0.1:2/v1", apiKey: REDACTED }, other: { kind: "anthropic", baseUrl: "http://127.0.0.1:1", apiKey: "not-a-real-anthropic-key" } } }),
  patch({ simlockDeviceHosts: [{ kind: "simlock", id: "eas-1", label: "Lock", gatewayUrl: "https://elsewhere.example", agentToken: REDACTED }] }),
  patch({ easDeviceHosts: [] }),
  patch({ sourceControlHosts: { github: { tokens: { "Ghe.Example.com": "not-a-real-ghe-token" } }, bitbucket: { email: "other@example.com" }, gitcafe: { token: "not-a-real-gitcafe-token" } } }),
  patch({ sourceControlHosts: { github: { tokens: {} }, bitbucket: { accessToken: "" } } }),
  patch({ providerInstances: {}, textGenerators: { local: null, other: null } }),
];

// MCP servers: their sensitive values are kept apart under names of their own.
const mcpName = (server, kind, name, owner = "env") => `mcp-${owner}-${b64(server)}-${kind}-${b64(name)}`;
const variable = (name, value, more) => ({ name, value, sensitive: true, ...more });
const saved = (name, more) => variable(name, "", { valueRedacted: true, ...more });
const stdio = (...env) => ({ transport: { type: "stdio", command: "server", args: [], env } });
const clientSecret = (value, more) => ({ value, sensitive: true, ...more });
const http = (headers, secret) => ({
  transport: { type: "http", url: "https://mcp.example", headers, ...(secret ? { oauth: { clientId: "id", clientSecret: secret } } : {}) },
});
const keptSecret = (more) => clientSecret("", { valueRedacted: true, ...more });

const mcpSteps = [
  patch({ mcpServers: {
    tools: stdio(variable("TOKEN", "not-a-real-token"), variable("MODE", "fast", { sensitive: false }), variable("EMPTY", "")),
    remote: http([variable("Authorization", "not-a-real-header")], clientSecret("not-a-real-client-secret")),
  } }),
  patch({ projectSettingsOverrides: { p: { mcpServers: { own: stdio(variable("KEY", "not-a-real-project-key")), tools: { enabled: false } } } } }),
  // What a client echoes back keeps the secrets.
  patch({ mcpServers: { tools: stdio(saved("TOKEN"), variable("MODE", "slow", { sensitive: false })), remote: http([saved("Authorization")], keptSecret()) } }),
  // A rename of a server and of a variable takes the secret along.
  patch({ mcpServers: { tools: null, renamed: stdio(saved("API", { storedAs: { server: "tools", variable: "TOKEN" } })) } }),
  patch({ mcpServers: { other: http([saved("Authorization", { storedAs: { server: "remote", variable: "Authorization" } })], keptSecret({ storedAs: { server: "remote" } })), remote: null } }),
  // Two servers that swap names.
  patch({ mcpServers: {
    renamed: stdio(saved("API", { storedAs: { server: "swapped", variable: "API" } })),
    swapped: stdio(saved("API", { storedAs: { server: "renamed", variable: "API" } })),
  } }),
  patch({ mcpServers: { swapped: stdio(variable("API", "now visible", { sensitive: false }), saved("NEVER_STORED"), saved("GONE", { storedAs: { server: "nowhere", variable: "x" } })) } }),
  patch({ mcpServers: { other: http([variable("Authorization", "not-a-real-second-header")], clientSecret("")) } }),
  patch({ mcpServers: { renamed: null, other: null } }),
  patch({ projectSettingsOverrides: { p: { mcpServers: { own: null } } } }),
];

export const cases = [
  edited("mcp-secrets", {}, mcpSteps),
  edited(
    "mcp-secrets-stored",
    { mcpServers: { a: stdio(saved("TOKEN"), saved("LOST")), b: http([variable("Authorization", "not-a-real-typed-header")]) } },
    [patch({ mcpServers: { a: stdio(saved("TOKEN")) } }), patch({ defaultAutoPull: true })],
    { files: secret(mcpName("a", "env", "TOKEN"), "not-a-real-token") },
  ),
  edited("update-simple", {}, [
    patch({ defaultRuntimeMode: "auto-accept-edits", enableAgentBrowserAccess: false }),
    patch({ defaultRuntimeMode: "full-access" }),
    patch({}),
    patch({ branchNamePrefix: "  x  ", somethingUnknown: 1, defaultTheme: "ignored" }),
  ]),
  {
    name: "update-without-file",
    files: {},
    steps: [
      patch({ worktreesDirectory: "/srv/a" }),
      patch({ worktreesDirectory: "/srv/b" }),
      patch({ worktreesDirectory: "/srv/a" }),
      patch({ worktreesDirectory: "" }),
    ],
  },
  { ...load("update-secrets", full, { files: fullSecrets }), steps: secretSteps },
  edited(
    "update-inline-secrets",
    { providerInstances: { claudeAgent: { driver: "claudeAgent", environment: [{ name: "K", value: "inline-not-a-real-key", sensitive: true }, { name: "L", value: "inline-not-a-real-l", sensitive: true }] } } },
    [
      patch({ providerInstances: { claudeAgent: { driver: "claudeAgent", environment: [{ name: "K", value: "", sensitive: true, valueRedacted: true }, { name: "L", value: "now-visible", sensitive: false }] } } }),
      patch({ providerInstances: { claudeAgent: { driver: "claudeAgent", environment: [{ name: "K", value: "", sensitive: true, valueRedacted: true }, { name: "K", value: "shown", sensitive: false }] } } }),
      patch({ providerInstances: { claudeAgent: { driver: "claudeAgent", environment: [{ name: "K", value: "visible", sensitive: false }] } } }),
    ],
  ),
  edited(
    "update-references",
    {
      secretProviders: { vault: { kind: "one_password", label: "Vault", config: { account: "example" } }, spare: { kind: "one_password", label: "Spare", config: { account: "example" } } },
      cloudSpeechCredentials: { xai: { provider: "vault", reference: "op://a/b/c" }, openai: { provider: "spare", reference: "op://a/b/d" } },
      usageLimitSources: { web: { kind: "http", url: "https://limits.example", managementKey: { provider: "vault", reference: "op://a/b/c" } } },
      sourceControlHosts: { github: { tokens: { "a.example": { provider: "vault", reference: "op://a/b/c" }, "b.example": "inline-not-a-real-token" } } },
    },
    [
      patch({ cloudSpeechCredentials: { xai: REDACTED, openai: REDACTED, openrouter: "", elevenlabs: "" } }),
      patch({ usageLimitSources: { web: { kind: "http", url: "https://limits.example", managementKey: REDACTED } }, sourceControlHosts: { github: { tokens: { "a.example": REDACTED, "b.example": REDACTED } } } }),
      patch({ usageLimitSources: { web: { kind: "http", url: "https://other.example", managementKey: { provider: "vault", reference: "op://a/b/c" } } } }),
      patch({ usageLimitSources: { web: { kind: "http", url: "https://third.example", managementKey: { provider: "vault", reference: "op://a/b/e" } } } }),
      patch({ providerInstances: { claudeAgent: { driver: "claudeAgent", environment: [{ name: "K", value: "not-a-real-value", sensitive: true }] } } }),
      patch({ secretProviders: { vault: null } }),
    ],
  ),
  edited("update-secret-providers", {}, [
    patch({ secretProviders: { vault: { kind: "one_password", label: " Vault ", config: { account: "example.1password.com" } } } }),
    patch({ secretProviders: { bare: { kind: "one_password", label: "Bare", config: {} } } }),
    patch({ secretProviders: { dash: { kind: "one_password", label: "Dash", config: { account: "--vault" } } } }),
    patch({ secretProviders: { odd: { kind: "one_password", label: "Odd", config: { account: 7 } } } }),
    patch({ secretProviders: { vault: { kind: "one_password", label: "Renamed", config: { account: "example.1password.com" } } } }),
    patch({ providerInstances: { claudeAgent: { driver: "claudeAgent", environment: [{ name: "K", value: "", sensitive: true, secret: { provider: "vault", reference: "op://a/b/c" } }] } } }),
    patch({ secretProviders: { vault: null, bare: null } }),
  ]),
  edited("update-unknown-secret-provider", {}, [
    patch({ secretProviders: { x: { kind: "from-a-newer-version", label: "Later", config: {} } } }),
    patch({ secretProviders: { x: null } }),
  ]),
  edited(
    "update-instances",
    {
      favorites: [{ provider: "work", model: "m" }, { provider: "claudeAgent", model: "n" }],
      providerModelPreferences: { work: { hiddenModels: ["a"] }, claudeAgent: { hiddenModels: ["b"] } },
      defaultModelSelection: selection("work", "m"),
      fallbackModelSelection: selection("claudeAgent", "n"),
      reviewGuideModelSelection: selection("work", "m"),
      textGenerationModelSelection: selection("work", "m"),
      providerInstances: { work: { driver: "claudeAgent" }, claudeAgent: { driver: "claudeAgent" } },
      projectSettingsOverrides: {
        p: { providerInstances: { work: { enabled: false }, claudeAgent: { enabled: true } }, defaultModelSelection: selection("work", "m"), textGenerationModelSelection: selection("claudeAgent", "n") },
        q: { sourceControlWriterModelSelection: selection("work", "m") },
      },
    },
    [
      mutate({ operation: "create", instanceId: "personal", instance: { driver: "codex", displayName: " Personal " } }),
      mutate({ operation: "create", instanceId: "personal", instance: { driver: "codex" } }),
      mutate({ operation: "upsert", instanceId: "personal", instance: { driver: "codex", environment: [{ name: "K", value: "not-a-real-value", sensitive: true }] } }, { branchNamePrefix: "both" }),
      mutate({ operation: "remove", instanceId: "claudeAgent" }),
      mutate({ operation: "remove", instanceId: "missing" }),
      mutate({ operation: "remove", instanceId: "work" }),
      mutate({ operation: "remove", instanceId: "personal" }),
    ],
  ),
  edited("update-model-preferences", {}, [
    patch({ setModelFavorites: [{ provider: "codex", model: "a", favorite: false }] }),
    patch({ migrateModelPreferences: { favorites: [{ provider: "codex", model: "old" }], providerModelPreferences: { codex: { hiddenModels: ["h"], modelOrder: ["o"] } } } }),
    patch({ setModelFavorites: [{ provider: "codex", model: "a", favorite: true }, { provider: "codex", model: "a", favorite: true }, { provider: "codex", model: "old", favorite: false }] }),
    patch({ setModelsHidden: [{ provider: "claudeAgent", model: "x", hidden: true }, { provider: "codex", model: "h", hidden: false }, { provider: "codex", model: "z", hidden: true }] }),
    patch({ setProviderModelOrder: { provider: "cursor", modelOrder: [" b ", "a"] } }),
    patch({ migrateModelPreferences: { favorites: [], providerModelPreferences: {} } }),
    patch({ favorites: [], providerModelPreferences: {} }),
  ]),
  edited("update-switches", {}, [
    patch({ revokeCodexMcpToolApprovals: [{ projectId: "p", instanceId: "codex", server: "t3-code", tool: "none" }] }),
    patch({ setAgentMcpServerOff: { name: "a", off: true } }),
    patch({ setAgentMcpServerOff: { name: "a", off: true } }),
    patch({ setAgentMcpServerOff: { name: "b", off: true } }),
    patch({ setAgentMcpServerOff: { name: "a", off: false } }),
    patch({ disabledSkills: ["x", "y"], hiddenThreadTags: ["t"], defaultProjectScripts: [script("s")] }),
    patch({ disabledSkills: [], defaultProjectScripts: [] }),
    patch({ compactIdleThreads: true }),
    patch({ compactIdleThreads: false }),
    patch({ idleCompaction: "off" }),
    patch({ compactIdleThreads: false }),
    patch({ compactIdleThreads: "beforeCacheExpires" }),
    patch({ idleCompaction: "onReturn", compactIdleThreads: true }),
  ]),
  edited("update-cleanup", { storageCleanup: { worktreeAfterDays: 9 } }, [
    patch({ worktreeCleanup: { mode: "custom", rules: { worktreeOnMerge: true } } }),
    patch({ worktreeCleanup: { mode: "custom", rules: { worktreeAfterDays: 3 } } }),
    patch({ worktreeCleanup: { mode: "off" } }),
    patch({ worktreeCleanup: null }),
    patch({ storageCleanup: { worktreeOnDelete: true } }),
  ]),
  edited("update-background", { automaticGitFetchInterval: 90000, backgroundActivityProfile: "performance" }, [
    patch({}),
    patch({ automaticGitFetchInterval: 15000 }),
    patch({ providerHealthRefreshInterval: 120000 }),
    patch({ backgroundActivityProfile: "battery-saver" }),
    patch({ backgroundActivityProfile: "balanced", automaticGitFetchInterval: 1000 }),
    patch({ backgroundActivity: { schemaVersion: 1, profile: "custom", overrides: { pauseWhenOnBattery: true } } }),
    patch({ backgroundActivity: { profile: "performance" } }),
    patch({ backgroundActivity: { schemaVersion: 1, profile: "custom", baseProfile: "performance", overrides: { automaticGitFetchInterval: 15000 } } }),
  ]),
  edited("update-background-legacy-default", { providerHealthRefreshInterval: 60000 }, [patch({ automaticGitFetchInterval: 30000 })]),
  edited("update-text-generation", {}, [
    patch({ textGenerationModelSelection: { options: [{ id: "effort", value: "low" }, { id: "fast", value: true }] } }),
    patch({ textGenerationModelSelection: { options: [{ id: "effort", value: "high" }] } }),
    patch({ textGenerationModelSelection: { model: "other" } }),
    patch({ textGenerationModelSelection: { instanceId: "claudeAgent", options: [{ id: "effort", value: "low" }] } }),
    patch({ textGenerationModelSelection: { options: [] } }),
    patch({ providerInstances: { claudeAgent: { driver: "claudeAgent", enabled: false } } }),
  ]),
  edited(
    "update-projects",
    {
      projectSettingsFolded: true,
      projectSettingsOverrides: {
        a: { defaultAutoPull: true, providerInstances: { codex: { enabled: false } }, laterSetting: 1 },
        b: { defaultRuntimeMode: "approval-required", mcpServers: { s: { transport: { type: "stdio", command: "c" } } } },
      },
    },
    [
      patch({ projectSettingsOverrides: { a: { defaultRuntimeMode: "full-access", unknownNow: 2 }, c: { defaultAutoPull: false } } }),
      patch({ projectSettingsOverrides: { a: { providerInstances: {} }, c: null, d: {} } }),
      patch({ projectAutoPullOverrides: { a: true, e: false }, projectAgentBrowserAccessOverrides: { e: true }, projectScriptOverrides: { a: [script("s")], f: null } }),
      patch({ projectAutoPullOverrides: { a: null, e: null }, projectAgentBrowserAccessOverrides: { e: null }, projectSettingsOverrides: { a: { defaultAutoPull: false } } }),
      patch({ removeProjectMcpServer: { projectId: "b", name: "missing" } }),
      patch({ removeProjectMcpServer: { projectId: "b", name: "s" } }),
      patch({ mcpServers: { one: { transport: { type: "stdio", command: "c", args: ["a"], env: [{ name: "PLAIN", value: "v" }] } }, two: { transport: { type: "http", url: "https://mcp.example" } } } }),
      patch({ mcpServers: { one: null } }),
      patch({ usagePriceOverrides: { m: { inputCostPerMillionTokens: 1, outputCostPerMillionTokens: 2 } }, usageModelAliases: { old: "new" } }),
      patch({ usagePriceOverrides: { m: null }, usageModelAliases: { old: null, other: "name" } }),
    ],
  ),
  edited("project-settings", { projectSettingsFolded: true, projectSettingsOverrides: { kept: { worktreeCleanup: { mode: "off" }, defaultAutoPull: true } } }, [
    { project: { id: "a", scripts: [script("s")], defaultModelSelection: selection("codex", "gpt-6-luna") } },
    { project: { id: "a", defaultThreadEnvMode: "worktree", autoPull: true } },
    { project: { id: "a", defaultModelSelection: null } },
    { project: { id: "a", defaultThreadEnvMode: null, scripts: [] } },
    { project: { id: "empty", defaultThreadEnvMode: null } },
    { clearProject: "kept" },
    { clearProject: "a" },
    { clearProject: "never" },
  ]),
  edited("update-beside-an-edit", { defaultRuntimeMode: "approval-required" }, [
    { write: settings({ defaultRuntimeMode: "auto", branchNamePrefix: "mine" }) },
    patch({ enableAgentBrowserAccess: false }),
    { write: settings('{ "defaultRuntimeMode": "careless" }') },
    patch({ enableAgentBrowserAccess: true }),
    { write: settings("") },
    { write: settings({}) },
    patch({ branchNamePrefix: "again" }),
  ]),
  { ...refused("update-rejected", { defaultRuntimeMode: "careless" }), steps: [patch({ branchNamePrefix: "x" }), { project: { id: "a", autoPull: true } }] },
  edited("update-bad-payload", {}, [
    patch({ defaultRuntimeMode: "careless" }),
    { payload: {} },
    mutate({ operation: "rename", instanceId: "a" }),
  ]),
  { name: "missing", files: {} },
  refused("empty", ""),
  refused("blank", "  \n"),
  load("empty-object", "{}"),
  load("empty-object-newline", "{}\n"),
  refused("not-json", "{ not json"),
  refused("unterminated", '{"defaultRuntimeMode": "full-access"'),
  refused("trailing-text", '{} x'),
  load("comments", '// mine\n{\n  /* block */\n  "enablePreviewTunnel": false, // why\n  "branchNamePrefix": "a//b",\n}\n'),
  refused("array", "[]"),
  refused("number", "5"),
  refused("string", '"settings"'),
  refused("null", "null"),
  refused("wrong-boolean", { enableAgentBrowserAccess: "yes", defaultAutoPull: true }),
  refused("wrong-literal", { defaultRuntimeMode: "careless" }),
  refused("wrong-streaming-mode", { responseStreamingMode: "letters" }),
  refused("wrong-project-streaming-mode", { projectSettingsOverrides: { p: { responseStreamingMode: "letters" } } }),
  refused("wrong-nested", { providerInstances: { claudeAgent: { driver: "claudeAgent", environment: [{ name: "1bad", value: "" }] } } }),
  refused("wrong-instance-id", { providerInstances: { "has space": { driver: "codex" } } }),
  refused("wrong-duration", { automaticGitFetchInterval: "soon" }),
  refused("wrong-legacy-providers", { providers: 5 }),
  refused("wrong-legacy-github", { github: "token" }),
  refused("wrong-mcp", { mcpServers: { a: { transport: { type: "stdio" } } } }),
  load("unknown-keys", { somethingNew: { a: 1 }, projectSettingsOverrides: { p: { future: true, defaultAutoPull: true } }, defaultAutoPull: true }),
  load("defaults-spelled-out", { responseStreamingMode: "paragraph", enableAgentBrowserAccess: true, providerInstances: {}, observability: { otlpTracesUrl: "" } }),
  load("full", full, { files: fullSecrets }),
  load("full-without-secret-files", full),
  load("redaction", {
    observability: {
      otlpTracesUrl: "  https://user@collector.example/v1?a=1&b&c=&=d#frag?x=1",
      otlpMetricsUrl: "custom://name:pass@host/path@not?key=v%20v&other=@",
      otlpLogsUrl: "http:/\\\\user:p@ss@host\\\\path?q=1#",
    },
    secretProviders: {
      vault: { kind: "one_password", label: "Vault", config: { account: "example" } },
      odd: { kind: "one_password", label: "Odd", config: { account: "has space" } },
      later: { kind: "from-a-newer-version", label: "Later", config: { token: "not-a-real-token" } },
    },
    cloudSpeechCredentials: { xai: { provider: "vault", reference: "op://a/b/c" } },
    usageLimitSources: {
      web: { kind: "http", url: "https://limits.example", managementKey: { provider: "vault", reference: "op://a/b/c" } },
      proxy: { kind: "cliproxy", url: "http://127.0.0.1:8317", managementKey: { provider: "vault", reference: "op://a/b/c" }, enabled: false },
    },
    sourceControlHosts: {
      github: { tokens: { "A.example": { provider: "vault", reference: "op://a/b/c" }, "b.example": REDACTED } },
      gitcafe: { token: "inline-not-a-real-token" },
    },
    textGenerators: { g: { kind: "openaiCompatible", baseUrl: "http://127.0.0.1:1", apiKey: { provider: "vault", reference: "op://a/b/c" }, model: "m" } },
    easDeviceHosts: [{ kind: "eas", id: "e", label: "E", accessToken: { provider: "vault", reference: "op://a/b/c" } }],
    simlockDeviceHosts: [{ kind: "simlock", id: "s", label: "S", gatewayUrl: "http://127.0.0.1:4700", agentToken: "inline-not-a-real-token" }],
    providerInstances: {
      anti: { driver: "antigravity", config: { apiKey: "inline-not-a-real-key" } },
      odd: { driver: "somethingNew", config: { apiKey: "not-a-secret-field-here" }, environment: [{ name: "K", value: "shown", sensitive: false, valueRedacted: true }] },
    },
    mcpServers: {
      local: { transport: { type: "stdio", command: "c", args: [], env: [{ name: "A", value: "not-a-real-value", sensitive: true }, { name: "C", value: "", sensitive: true }, { name: "D", value: "shown", valueRedacted: true }] } },
      remote: { transport: { type: "http", url: "https://mcp.example", headers: [{ name: "Authorization", value: "not-a-real-header", sensitive: true }], oauth: { clientId: "id", clientSecret: { value: "not-a-real-secret", sensitive: true } } } },
    },
    projectSettingsOverrides: { p: { mcpServers: { local: { enabled: false }, own: { transport: { type: "stdio", command: "c", args: [], env: [{ name: "A", value: "not-a-real-value", sensitive: true }] } } } } },
  }),
  load("compact-true", { compactIdleThreads: true }),
  load("compact-mode", { compactIdleThreads: "off" }),
  load("compact-both", { compactIdleThreads: true, idleCompaction: "onReturn" }),
  load("token-streaming", { responseStreamingMode: "token", projectSettingsOverrides: { p: { responseStreamingMode: "token" } } }),
  load("instance-flags", {
    providerInstances: {
      a: { driver: "claudeAgent", config: { enabled: false, binaryPath: "/a" } },
      b: { driver: "claudeAgent", enabled: true, config: { enabled: false } },
      c: { driver: "claudeAgent", enabled: false, config: { enabled: true } },
      d: { driver: "claudeAgent", config: { enabled: true } },
      e: { driver: "codex", config: { enabled: "no" } },
      f: { driver: "codex", binaryPath: "/opt/codex" },
      g: { driver: "codex", binaryPath: "/opt/codex", config: { binaryPath: "/kept" } },
      h: { driver: "codex", binaryPath: "/opt/codex", config: null },
      i: { driver: "codex", binaryPath: "/opt/codex", config: [] },
      j: { driver: "codex", binaryPath: 3 },
    },
  }),
  load("display-names", { providerInstances: { cursor: { driver: "cursor", displayName: "Cursor" }, grok: { driver: "grok", displayName: "Grok" }, mine: { driver: "cursor", displayName: "Mine" } } }),
  load("display-names-done", { providerDisplayNamesMigrated: true, providerInstances: { cursor: { driver: "cursor", displayName: "Cursor" } } }),
  load("legacy-providers", {
    providerInstances: { cursor: { driver: "cursor", config: {} }, claudeAgent: { driver: "claudeAgent" } },
    providers: {
      codex: { enabled: true },
      claudeAgent: { binaryPath: "/usr/bin/claude", customModels: ["x"] },
      cursor: { enabled: true, binaryPath: "cursor-agent" },
      opencode: { enabled: false },
      grok: { binaryPath: "/usr/bin/grok" },
      "not a slug": { a: 1 },
      muse: "text",
    },
  }),
  load("legacy-providers-history", { providers: { codex: {}, cursor: { binaryPath: "c" } } }, {
    sessions: [
      { table: "projection_thread_sessions", provider: "cursor", instance: null },
      { table: "provider_session_runtime", provider: "opencode", instance: "opencode" },
    ],
  }),
  load("history-without-legacy", { providerInstances: { cursor: { driver: "cursor", config: {} } } }, {
    sessions: [{ table: "projection_thread_sessions", provider: "cursor", instance: "cursor" }],
  }),
  load("legacy-source-control", {
    github: { tokens: { "github.example.com": REDACTED, "plain.example.com": "inline-not-a-real-token" }, signIns: {} },
    bitbucket: { email: "someone@example.com", accessToken: REDACTED, apiToken: "" },
  }, { files: { ...secret(`github-token-${b64("github.example.com")}`, "not-a-real-old-token"), ...secret("bitbucket-access-token", "not-a-real-old-bitbucket") } }),
  load("inline-secrets", {
    providerInstances: {
      claudeAgent: { driver: "claudeAgent", environment: [
        { name: "API_KEY", value: "inline-not-a-real-key", sensitive: true },
        { name: "PLAIN", value: "visible", sensitive: false },
        { name: "EMPTY", value: "", sensitive: true },
      ] },
    },
    cloudSpeechCredentials: { openai: "inline-not-a-real-voice-key" },
    usageLimitSources: { proxy: { kind: "cliproxy", url: "http://127.0.0.1:8317", managementKey: "inline-not-a-real-key" } },
  }),
  load("mcp-snippets", {
    mcpServers: {
      local: { command: "server", args: ["--a"], env: { MODE: "fast" }, disabled: true },
      remote: { url: "https://mcp.example/mcp", headers: {} },
      other: { serverUrl: "https://mcp.example/other", enabled: false, disabled: true },
    },
  }),
  load("project-fold", {
    projectScriptOverrides: { "project-reset": null, "project-legacy": [] },
    projectAutoPullOverrides: { "project-legacy": false },
    projectAgentBrowserAccessOverrides: { "project-legacy": false },
    projectSettingsOverrides: { "project-row": { defaultAutoPull: false } },
  }, {
    projects: [
      { id: "project-row", model: { instanceId: "codex", model: "gpt-6-luna" }, envMode: "worktree", autoPull: 1, scripts: [] },
      { id: "project-reset", model: null, envMode: "elsewhere", autoPull: 0, scripts: [{ id: "a", name: "A", command: "a", icon: "play", runOnWorktreeCreate: false }] },
      { id: "project-scripts", model: "not json", envMode: "local", autoPull: 0, scripts: [{ id: "b", name: "B", command: "b", icon: "test", runOnWorktreeCreate: true }] },
      { id: "project-deleted", model: null, envMode: "local", autoPull: 1, scripts: [], deleted: true },
    ],
  }),
  load("project-fold-done", { projectSettingsFolded: true }, {
    projects: [{ id: "project-row", model: null, envMode: "worktree", autoPull: 1, scripts: [] }],
  }),
  { name: "project-fold-without-file", files: {}, projects: [{ id: "project-row", model: null, envMode: "worktree", autoPull: 1, scripts: [] }] },
  refused("rejected-keeps-the-file", '{"defaultRuntimeMode": "careless", "compactIdleThreads": true}', {
    projects: [{ id: "project-row", model: null, envMode: "worktree", autoPull: 1, scripts: [] }],
  }),
  // The sweep at start: what is left of the entries of projects that are gone.
  edited("sweep-projects", { projectSettingsFolded: true, projectSettingsOverrides: {
    live: { defaultAutoPull: true },
    "deleted-plain": { defaultAutoPull: true },
    "deleted-cleanup": { worktreeCleanup: { mode: "off" }, defaultAutoPull: true },
    "deleted-swept": { worktreeCleanup: { mode: "off" }, providerInstances: {} },
    unknown: { worktreeCleanup: { mode: "off" } },
  } }, [{ sweep: true }, { sweep: true }], {
    projects: [
      { id: "live", model: null, envMode: "local", autoPull: 0, scripts: [] },
      { id: "deleted-plain", model: null, envMode: "local", autoPull: 0, scripts: [], deleted: true },
      { id: "deleted-cleanup", model: null, envMode: "local", autoPull: 0, scripts: [], deleted: true },
      { id: "deleted-swept", model: null, envMode: "local", autoPull: 0, scripts: [], deleted: true },
    ],
  }),
  edited("sweep-nothing", { projectSettingsFolded: true, projectSettingsOverrides: { live: { defaultAutoPull: true } } }, [{ sweep: true }], {
    projects: [{ id: "live", model: null, envMode: "local", autoPull: 0, scripts: [] }],
  }),
  load("text-generation-off", { providerInstances: { codex: { driver: "codex", enabled: false } } }),
  load("text-generation-custom", { defaultModelSelection: { instanceId: "claudeAgent", model: "claude-custom" }, providerInstances: { codex: { driver: "codex", enabled: false }, claudeAgent: { driver: "claudeAgent", config: { customModels: [{ slug: " claude-custom ", name: "C" }] } } } }),
  load("text-generation-configured", { providerInstances: { codex: { driver: "codex", enabled: false }, claudeAgent: { driver: "claudeAgent", enabled: false }, work: { driver: "claudeAgent" } } }),
  load("text-generation-generator", { textGenerationModelSelection: { instanceId: "local", model: "small" }, textGenerators: { local: { kind: "openaiCompatible", baseUrl: "http://127.0.0.1:1", model: "small" } } }),
  load("text-generation-nothing", { textGenerationModelSelection: { instanceId: "gone", model: "m" }, providerInstances: { codex: { driver: "codex", enabled: false }, claudeAgent: { driver: "claudeAgent", enabled: false }, gone: { driver: "grok" } } }),
];
