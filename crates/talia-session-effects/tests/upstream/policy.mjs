// What upstream's RuntimePolicy.layerFromProjectStore answers. tests/it/policy.rs
// gives talia's the same inputs.
import { contracts as C, dep, fake, server, v2 } from "./upstream.mjs";

const Effect = await dep("effect/Effect");
const Layer = await dep("effect/Layer");
const Option = await dep("effect/Option");
const { MinimumLogLevel } = await dep("effect/References");
const Redacted = await dep("effect/Redacted");
const RuntimePolicy = await v2("RuntimePolicy");
const { ProjectStoreV2 } = await v2("ProjectStore");
const { ProviderInstanceRegistry } = await server("provider/ProviderInstanceRegistry");
const { ServerSettingsService } = await server("serverSettings");
const { WorkspaceFolders } = await server("workspace/WorkspaceFolders");
const { AgentSourceControlEnvironment } = await server(
  "sourceControl/AgentSourceControlEnvironment",
);

const project = { projectRoot: "/project-root" };
const tracked = {
  folders: [
    { name: "api", path: "/project-root/api", isGitRepository: true },
    { name: "docs", path: "/elsewhere/docs", isGitRepository: false },
  ],
  extraRoots: ["/elsewhere/docs"],
};
const forge = { GH_TOKEN: "work-token", GH_HOST: "example.test" };
const ceiling = (max) => ({ organization: "Example Corp", max });

const cases = [
  { name: "plain", ...project },
  { name: "plan mode", ...project, interactionMode: "plan", runtimeMode: "approval-required" },
  { name: "worktree", ...project, worktreePath: "/worktrees/one" },
  { name: "worktree of a deleted project", worktreePath: "/worktrees/one" },
  { name: "project not found" },
  { name: "project not readable", projectError: true },
  { name: "tracked folders", ...project, workspace: tracked },
  { name: "tracked folders, not wanted", ...project, workspace: tracked, forge, bare: true },
  { name: "no tracked folders", ...project, workspace: { folders: [], extraRoots: ["/x"] } },
  { name: "tracked folders not readable", ...project, workspaceError: true },
  { name: "forge", ...project, forge },
  { name: "forge, own GH_TOKEN", ...project, forge, instanceEnvironment: ["PATH", "GH_TOKEN"] },
  { name: "forge, own GITHUB_TOKEN", ...project, forge, instanceEnvironment: ["GITHUB_TOKEN"] },
  { name: "forge, other variable", ...project, forge, instanceEnvironment: ["GH_TOKEN_2"] },
  { name: "mode offered", ...project, supported: ["approval-required", "full-access"] },
  {
    name: "mode not offered",
    ...project,
    runtimeMode: "auto-accept-edits",
    supported: ["approval-required", "auto", "full-access"],
  },
  { name: "no modes named", ...project, runtimeMode: "auto", supported: [] },
  ...C.RuntimeMode.literals.flatMap((runtimeMode) =>
    C.RuntimeMode.literals.map((max) => ({
      name: `${runtimeMode} under ${max}`,
      ...project,
      runtimeMode,
      ceiling: ceiling(max),
    })),
  ),
];

const instanceId = C.ProviderInstanceId.make("claude-1");

async function run(input) {
  const services = [
    [
      ProjectStoreV2,
      {
        get: () =>
          input.projectError
            ? Effect.fail(new Error("the disk is gone"))
            : Effect.succeed(
                input.projectRoot === undefined
                  ? Option.none()
                  : Option.some({ workspaceRoot: input.projectRoot }),
              ),
      },
    ],
    [
      ProviderInstanceRegistry,
      {
        getInstance: () =>
          Effect.succeed(
            input.supported === undefined
              ? undefined
              : {
                  snapshot: {
                    getSnapshot: Effect.succeed({ supportedRuntimeModes: input.supported }),
                  },
                },
          ),
      },
    ],
    [
      ServerSettingsService,
      {
        managedPolicy:
          input.ceiling === undefined
            ? undefined
            : {
                organization: input.ceiling.organization,
                lockedSettings: [],
                limits: { maxRuntimeMode: input.ceiling.max },
              },
        getSettings: Effect.succeed({
          providerInstances: {
            [instanceId]: {
              driver: "claudeAgent",
              environment: (input.instanceEnvironment ?? []).map((name) => ({ name, value: "v" })),
            },
          },
        }),
      },
    ],
    [
      WorkspaceFolders,
      {
        forThread: () =>
          input.workspaceError
            ? Effect.fail(new Error("no such folder"))
            : Effect.succeed(input.workspace ?? { folders: [], extraRoots: [] }),
      },
    ],
    [
      AgentSourceControlEnvironment,
      {
        forCheckout: () =>
          Effect.succeed(
            Object.fromEntries(
              Object.entries(input.forge ?? {}).map(([key, value]) => [key, Redacted.make(value)]),
            ),
          ),
      },
    ],
  ];
  const fakes = Layer.mergeAll(
    ...services.map(([tag, methods]) => Layer.succeed(tag, fake(tag.key, methods))),
  );
  const result = await Effect.runPromise(
    Effect.gen(function* () {
      const policy = yield* RuntimePolicy.RuntimePolicyV2;
      return yield* Effect.result(
        policy.resolve({
          thread: {
            id: "thread:1",
            projectId: "project:1",
            worktreePath: input.worktreePath ?? null,
            runtimeMode: input.runtimeMode ?? "full-access",
            interactionMode: input.interactionMode ?? "default",
          },
          modelSelection: { instanceId, model: "claude-test" },
          ...(input.bare ? { includeWorkspace: false } : {}),
        }),
      );
    }).pipe(
      Effect.provide(RuntimePolicy.layerFromProjectStore.pipe(Layer.provide(fakes))),
      Effect.provideService(MinimumLogLevel, "None"),
    ),
  );
  if (result._tag === "Failure")
    return {
      error: result.failure.message,
      aboveCeiling: RuntimePolicy.isRuntimePolicyAboveCeilingError(result.failure),
    };
  const { environment, ...policy } = result.success;
  return {
    policy: {
      ...policy,
      ...(environment === undefined
        ? {}
        : {
            environment: Object.fromEntries(
              Object.entries(environment).map(([key, value]) => [key, Redacted.value(value)]),
            ),
          }),
    },
  };
}

export const record = async () => {
  const recorded = [];
  for (const input of cases) recorded.push({ ...input, upstream: await run(input) });
  return recorded;
};
