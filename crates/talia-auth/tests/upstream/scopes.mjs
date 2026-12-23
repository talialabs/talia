// The scopes each method needs, asked of upstream's own authorization layer:
// it is given a session with no scopes, then the scope it misses, and so on
// until it lets the call through.
// `null` means upstream could not decode the payload and never reached a rule.

const id = (text) => `scope-case-${text}`;
const script = { id: "s", name: "Build", command: "make", icon: "play", runOnWorktreeCreate: false };
const reference = { provider: "vault", reference: "op://a/b" };

/** `[method key, payload, note]`; payloads are what a client sends. */
const payloads = [
  ["serverUpdateSettings", { patch: {} }, "empty patch"],
  ["serverUpdateSettings", { patch: { enableAssistantStreaming: true } }],
  ["serverUpdateSettings", { patch: { autoUpdateProviders: true } }],
  ["serverUpdateSettings", { patch: { providers: {} } }],
  ["serverUpdateSettings", { patch: { providerInstances: {} } }],
  ["serverUpdateSettings", { patch: { usageLimitSources: {} } }],
  ["serverUpdateSettings", { patch: { textGenerators: {} } }],
  ["serverUpdateSettings", { patch: { mcpServers: {} } }],
  ["serverUpdateSettings", { patch: { autoUpdateProviders: true, enableAssistantStreaming: true } }],
  ["serverUpdateSettings", { patch: { requireConnectDeviceApproval: true } }],
  ["serverUpdateSettings", { patch: { enablePreviewTunnel: true } }],
  ["serverUpdateSettings", { patch: { enablePreviewTunnel: true, autoUpdateProviders: true, enableAssistantStreaming: true } }],
  ["serverUpdateSettings", { patch: { secretProviders: { vault: null } } }, "a secret provider removed"],
  ["serverUpdateSettings", { patch: { secretProviders: {} } }],
  ["serverUpdateSettings", { patch: { defaultProjectScripts: [] } }],
  ["serverUpdateSettings", { patch: { projectScriptOverrides: { p: [] } } }],
  ["serverUpdateSettings", { patch: { projectScriptOverrides: { p: null } } }, "an override removed"],
  ["serverUpdateSettings", { patch: { projectSettingsOverrides: { p: { defaultProjectScripts: [] } } } }],
  ["serverUpdateSettings", { patch: { projectSettingsOverrides: { p: {} } } }],
  ["serverUpdateSettings", { patch: { projectSettingsOverrides: { p: null } } }],
  ["serverUpdateSettings", { patch: { projectSettingsOverrides: { p: { mcpServers: { a: { enabled: false } } } } } }, "an inherited server switched off"],
  ["serverUpdateSettings", { patch: { projectSettingsOverrides: { p: { mcpServers: { a: { transport: { type: "stdio", command: "x", args: [], env: [] }, enabled: true } } } } } }, "a project's own server"],
  ["serverUpdateSettings", { patch: { removeProjectMcpServer: { projectId: "p", name: "a" } } }],
  ["serverUpdateSettings", { patch: {}, providerInstanceMutation: { operation: "remove", instanceId: "codex-2" } }],
  ["serverUpdateSettings", { patch: { enableAssistantStreaming: true }, providerInstanceMutation: { operation: "remove", instanceId: "codex-2" } }],
  ["serverUpdateSettings", { patch: 5 }, "not a patch"],
  ["serverUpdateSettings", null, "nothing"],
  ["serverRetryResourceTelemetry", {}],
  ["serverCheckSecretSource", {}],
  ["guestShareCreate", {}],

  ["assetsCreateUrl", { resource: { _tag: "workspace-file", threadId: id("t"), path: "a.png" } }],
  ["assetsCreateUrl", { resource: { _tag: "media-file", threadId: id("t"), path: "a.png" } }],
  ["assetsCreateUrl", { resource: { _tag: "draft-workspace-file", cwd: "/tmp", path: "a.png" } }],
  ["assetsCreateUrl", { resource: { _tag: "attachment", attachmentId: "a" } }],
  ["assetsCreateUrl", { resource: { _tag: "tool-output-image", threadId: id("t"), itemId: "i", index: 0 } }],
  ["assetsCreateUrl", { resource: { _tag: "project-favicon", cwd: "/tmp" } }],
  ["assetsCreateUrl", { resource: { _tag: "native-app-icon", app: { _tag: "app-path", path: "/Applications/A.app" } } }],
  ["assetsCreateUrl", { resource: { _tag: "native-app-icon", app: { _tag: "app-id", appId: "com.example.a" } } }],
  ["assetsCreateUrl", { resource: { _tag: "native-app-icon", app: { _tag: "display-name", displayName: "A" } } }],
  ["assetsCreateUrl", { resource: { _tag: "environment-theme-background", themeId: "theme" } }],
  ["assetsCreateUrl", { resource: { _tag: "github-media", cwd: "/tmp", url: "https://example.com/a.png" } }],
  ["assetsCreateUrl", { resource: { _tag: "new-kind" } }],
  ["assetsCreateUrl", {}],

  ["deviceSimlockIdentity", {}],
  ["deviceSimlockIdentity", { hostId: "h", token: reference }, "with a reference"],
  ["deviceEasAccount", {}],
  ["deviceEasAccount", { token: reference }, "with a reference"],
  ["deviceEasAccount", { token: "text" }],
  ["serverListTextGeneratorModels", { apiKey: reference }, "with a reference"],
  ["serverListTextGeneratorModels", { deep: [{ apiKey: reference }] }, "with a nested reference"],
  ["serverListTextGeneratorModels", {}],
  ["secretsAnswerRequest", { threadId: "t", turnItemId: "i", answer: { type: "save", secret: "x" } }],
  ["secretsAnswerRequest", { threadId: "t", turnItemId: "i", answer: { type: "save", values: { provider: "a", reference: "b" } } }, "values named like a reference"],
  ["secretsAnswerRequest", { threadId: "t", turnItemId: "i", answer: { type: "decline" } }],
  ["secretsAnswerRequest", { threadId: "t", turnItemId: "i", answer: { type: "reference", reference } }],
  ["secretsAnswerRequest", {}],
  ["secretsStorePasted", { threadId: "t", value: "x" }],
  ["secretsStorePasted", { threadId: "t", reference }],
  ["secretsStorePasted", {}],

  ["projectsMutate", { type: "project.create", commandId: "c", projectId: "p", title: "P", workspaceRoot: "/tmp" }],
  ["projectsMutate", { type: "project.create", commandId: "c", projectId: "p", title: "P", workspaceRoot: "/tmp", scripts: [script] }],
  ["projectsMutate", { type: "project.update", commandId: "c", projectId: "p", title: "P" }],
  ["projectsMutate", { type: "project.update", commandId: "c", projectId: "p", scripts: [] }],
  ["projectsMutate", { type: "project.delete", commandId: "c", projectId: "p" }],
  ["projectsMutate", { type: "project.unknown" }],
  ["projectsMutate", {}],

  ["gitPreparePullRequestThread", { cwd: "/tmp", reference: "1", mode: "local" }],
  ["gitPreparePullRequestThread", { cwd: "/tmp", reference: "1", mode: "local", threadId: "t" }],
  ["gitPreparePullRequestThread", { cwd: "/tmp", reference: "1", mode: "worktree" }],
  ["gitPreparePullRequestThread", { cwd: "/tmp", reference: "1", mode: "worktree", threadId: "t" }],
  ["gitPreparePullRequestThread", {}],
  ["gitRunStackedAction", { actionId: "a", cwd: "/tmp", action: "commit", threadId: "t" }],
  ["gitRunStackedAction", { actionId: "a", cwd: "/tmp", action: "create_pr" }],
  ["gitRunStackedAction", { actionId: "a", cwd: "/tmp", action: "create_pr", threadId: "t" }],
  ["gitRunStackedAction", { actionId: "a", cwd: "/tmp", action: "commit_push_pr", threadId: "t" }],
  ["gitRunStackedAction", {}],
  ["peerLinksPairLink", { environmentId: "e", access: "read-only" }],
  ["peerLinksPairLink", { environmentId: "e", access: "auto" }],
  ["peerLinksPairLink", { environmentId: "e", access: "full-access" }],
  ["peerLinksPairLink", { environmentId: "e", access: "root" }],

  ["dispatchCommand", { type: "message.dispatch", text: "hello", attachments: [] }],
  ["dispatchCommand", { type: "message.dispatch", text: " /LogOut\n", attachments: [] }],
  ["dispatchCommand", { type: "message.dispatch", text: "/logout", attachments: [{ type: "image" }] }, "with an attachment it is a prompt"],
  ["dispatchCommand", { type: "message.dispatch", text: "/logout now", attachments: [] }],
  ["dispatchCommand", { type: "queued-run.edit", text: "/logout", attachments: [] }],
  ["dispatchCommand", { type: "queued-run.edit", text: "/logout" }, "decided where the queue is known"],
  ["dispatchCommand", { type: "delegated_task.request", task: "/logout" }],
  ["dispatchCommand", { type: "delegated_task.request", task: "do it" }],
  ["dispatchCommand", { type: "thread.archive" }],
  ["launchThread", { initialMessage: { text: "/logout", attachments: [] } }],
  ["launchThread", { initialMessage: { text: "hello", attachments: [] } }],
  ["launchThread", {}],
];

export const recordScopes = async ({ importFile, importPackage }) => {
  const Effect = await importPackage("effect/Effect");
  const Schema = await importPackage("effect/Schema");
  const contracts = await importFile("packages/contracts/src/index.ts");
  const RpcAuthorization = await importFile("apps/server/src/auth/RpcAuthorization.ts");
  const names = { ...contracts.WS_METHODS, ...contracts.ORCHESTRATION_V2_WS_METHODS };

  const requiredScopes = (method, payload) => {
    const held = [];
    for (;;) {
      const outcome = Effect.runSync(
        Effect.gen(function* () {
          const authorize = yield* contracts.RpcScopeAuthorization;
          return yield* Effect.flip(authorize(Effect.succeed("allowed"), { rpc: { _tag: method }, payload }));
        }).pipe(
          Effect.catch(() => Effect.succeed(undefined)),
          Effect.provide(RpcAuthorization.layer(held)),
        ),
      );
      if (outcome === undefined) return held;
      held.push(outcome.requiredPermission);
    }
  };
  const firstError = (method) =>
    Effect.runSync(
      Effect.gen(function* () {
        const authorize = yield* contracts.RpcScopeAuthorization;
        return yield* Effect.flip(authorize(Effect.succeed("allowed"), { rpc: { _tag: method }, payload: undefined }));
      }).pipe(Effect.provide(RpcAuthorization.layer([]))),
    );
  const encodeError = Schema.encodeSync(Schema.toCodecJson(contracts.EnvironmentAuthorizationError));

  const table = Object.entries(RpcAuthorization.RPC_REQUIRED_SCOPES).toSorted(([a], [b]) => (a < b ? -1 : 1));
  const errors = {};
  for (const scope of contracts.AuthEnvironmentScope.literals) {
    const method = table.find(([, required]) => required === scope)?.[0];
    if (method === undefined) continue;
    try {
      errors[scope] = encodeError(firstError(method));
    } catch {
      // The first method of this scope reads its payload; another scope's error has the same shape.
    }
  }

  const known = new Set(Object.values(names));
  return {
    methods: Object.fromEntries(table),
    unruled: [...known].filter((method) => !(method in RpcAuthorization.RPC_REQUIRED_SCOPES)),
    withoutPayload: Object.fromEntries(
      table.map(([method]) => {
        try {
          return [method, requiredScopes(method, undefined)];
        } catch {
          return [method, null];
        }
      }),
    ),
    standard: contracts.AuthStandardClientScopes,
    administrative: contracts.AuthAdministrativeClientScopes,
    responses: Object.fromEntries(
      contracts.AuthEnvironmentScope.literals.map((scope) => [scope, contracts.authScopeRequiredResponse(scope)]),
    ),
    errors,
    cases: payloads.map(([key, payload, note]) => {
      const method = names[key];
      if (method === undefined) throw new Error(`No method ${key}`);
      try {
        return { method, payload, note, scopes: requiredScopes(method, payload) };
      } catch {
        return { method, payload, note, scopes: null };
      }
    }),
  };
};
