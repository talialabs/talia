// Runs upstream's own code and writes down what it makes of how a thread stands
// (expected/phases.json: projectThreadAwarenessV2 and subagentUserWait), and of
// which courses of events it calls an Android phone (expected/courses.json:
// AgentAwarenessRelay on a clock that the script moves, then
// androidAlertForState of its service). Started by record.sh; nothing is written
// inside the upstream checkout.

import * as NodeFS from "node:fs";
import { createRequire, registerHooks } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// The search for files is loaded with the server and not used here. Its library
// is not on every machine.
const SEARCH = "@ff-labs/fff-node";
registerHooks({
  resolve: (name, context, next) =>
    name === SEARCH ? { url: "stub:search", shortCircuit: true } : next(name, context),
  load: (url, context, next) =>
    url === "stub:search"
      ? { format: "commonjs", source: "exports.FileFinder = {};", shortCircuit: true }
      : next(url, context),
});

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const DateTime = await importPackage("effect/DateTime");
const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const Schema = await importPackage("effect/Schema");
const Stream = await importPackage("effect/Stream");
const FetchHttpClient = await importPackage("effect/http/FetchHttpClient");
const TestClock = await importPackage("effect/testing/TestClock");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const Contracts = await importFile("packages/contracts/src/index.ts");
const Awareness = await importFile("packages/shared/src/agentAwareness.ts");
const { androidAlertForState } = await importFile("infra/relay/src/agentActivity/FcmDeliveries.ts");
const Secrets = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const ServerConfig = await importFile("apps/server/src/config.ts");
const EnvironmentKeys = await importFile("apps/server/src/cloud/environmentKeys.ts");
const Config = await importFile("apps/server/src/cloud/config.ts");
const ServerEnvironment = await importFile("apps/server/src/environment/ServerEnvironment.ts");
const Relay = await importFile("apps/server/src/relay/AgentAwarenessRelay.ts");

const NOW = "2026-09-04T12:00:00.000Z";
const START = Date.parse(NOW);
const at = (seconds) => new Date(START + seconds * 1000).toISOString();
const decode = Schema.decodeUnknownSync(Schema.toCodecJson(Contracts.OrchestrationV2ThreadShell));

const top = (id) => ({ rootThreadId: id, parentThreadId: null, relationshipToParent: null });
const below = (parent, more = {}) => ({
  rootThreadId: "one",
  parentThreadId: parent,
  relationshipToParent: "subagent",
  ...more,
});
// What a thread has that says nothing. The tests put the same below what a case
// says, so that the files stay small.
const base = {
  id: "one",
  projectId: "the-project",
  title: "A thread",
  providerInstanceId: "codex",
  modelSelection: { instanceId: "codex", model: "a-model" },
  runtimeMode: "full-access",
  interactionMode: "default",
  worktreePath: null,
  activeProviderThreadId: null,
  lineage: top("one"),
  forkedFrom: null,
  createdBy: "user",
  creationSource: "web",
  activeRunId: null,
  latestVisibleMessage: null,
  hasActionableProposedPlan: false,
  itemCount: 0,
  visibleItemCount: 0,
  lastVisitedAt: null,
  deletedAt: null,
  branch: null,
  linkedPullRequest: null,
  status: "running",
  pendingRuntimeRequest: null,
  pendingBackgroundTasks: [],
  latestRunId: null,
  latestRunRequestedAt: null,
  latestRunStartedAt: null,
  latestRunCompletedAt: null,
  latestUserMessageAt: null,
  createdAt: NOW,
  updatedAt: NOW,
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  snoozedUntil: null,
  snoozedAt: null,
  pinnedAt: null,
};
const shell = (said) => decode({ ...base, ...said });

const task = (kind, more = {}) => ({ taskId: `a-${kind}`, kind, ...more });
const request = (kind, more = {}) => ({ id: `the-${kind}`, kind, createdAt: NOW, ...more });

function phases() {
  const activities = [undefined, "preparing", "starting", "running", "waiting"];
  const statuses = [
    "idle",
    "queued",
    "preparing",
    "starting",
    "running",
    "waiting",
    "completed",
    "interrupted",
    "failed",
    "cancelled",
    "rolled_back",
  ];
  const requests = [
    null,
    request("command"),
    request("file-change"),
    request("permission"),
    request("user_input"),
    request("user_input", { userOnly: true }),
    request("auth_refresh"),
  ];
  const tasks = [
    [],
    [task("subagent")],
    [task("command")],
    [task("monitor")],
    [task("background_task")],
    [task("command", { needsUserAction: true })],
    [
      task("command", { needsUserAction: true, needsUserActionAt: at(1) }),
      task("monitor", { needsUserAction: true, needsUserActionAt: at(2) }),
      task("subagent", { needsUserAction: true, needsUserActionAt: at(2) }),
    ],
  ];
  const lineages = [
    top("one"),
    below("two"),
    below("two", { relationshipToParent: "fork" }),
    { ...top("one"), sideChat: true },
    below("two", { workflowStep: true }),
  ];
  const flags = [
    {},
    { latestRunStopRequested: true },
    { latestRunQuiet: true },
    { latestRunBackgroundWake: true },
    { delegatedFrom: { environmentId: "far", threadId: "far-one", title: "Far" } },
    { settledOverride: "settled" },
    { settledOverride: "active" },
    { creationSource: "provider" },
  ];
  const children = [
    undefined,
    { requestId: "below", updatedAt: at(1) },
    { requestId: "below", updatedAt: at(1), waitsForInput: true },
  ];
  // Everything of three kinds that go together, and the rest as usual.
  const usual = {
    activity: undefined,
    status: "completed",
    request: null,
    tasks: [],
    lineage: lineages[0],
    flags: {},
    child: undefined,
  };
  const kinds = {
    activity: activities,
    status: statuses,
    request: requests,
    tasks,
    lineage: lineages,
    flags,
    child: children,
  };
  const seen = new Set();
  const cases = [];
  const add = (one) => {
    const said = {
      status: one.status,
      ...(one.activity === undefined ? {} : { activityRunStatus: one.activity }),
      ...(one.request === null ? {} : { pendingRuntimeRequest: one.request }),
      ...(one.tasks.length === 0 ? {} : { pendingBackgroundTasks: one.tasks }),
      ...(one.lineage === lineages[0] ? {} : { lineage: one.lineage }),
      ...one.flags,
    };
    const key = JSON.stringify([said, one.child]);
    if (seen.has(key)) return;
    seen.add(key);
    const thread = shell(said);
    const child = one.child && {
      ...one.child,
      updatedAt: DateTime.makeUnsafe(one.child.updatedAt),
    };
    const state = Awareness.projectThreadAwarenessV2({
      environmentId: "here",
      project: { title: "A project" },
      thread,
      pendingSubagentRequest: child ?? null,
    });
    const wait = Awareness.subagentUserWait(thread);
    cases.push({
      thread: said,
      ...(one.child ? { child: one.child.waitsForInput === true ? "input" : "approval" } : {}),
      phase: state?.phase ?? null,
      wait,
    });
  };
  for (const [first, second, third] of [
    ["status", "tasks", "flags"],
    ["status", "request", "child"],
    ["activity", "request", "lineage"],
    ["activity", "status", "flags"],
    ["tasks", "lineage", "flags"],
    ["request", "tasks", "child"],
    ["flags", "child", "lineage"],
  ]) {
    for (const one of kinds[first]) {
      for (const two of kinds[second]) {
        for (const three of kinds[third]) {
          add({ ...usual, [first]: one, [second]: two, [third]: three });
        }
      }
    }
  }
  return cases;
}

const run = (id, seconds, more = {}) => ({
  latestRunId: id,
  latestRunRequestedAt: NOW,
  updatedAt: at(seconds),
  ...more,
});
const runs = (id, seconds) => run(id, seconds, { status: "running", activityRunStatus: "running" });
const ends = (id, seconds, status = "completed", more = {}) =>
  run(id, seconds, { status, latestRunCompletedAt: at(seconds), ...more });
const asks = (id, seconds, asked, kind = "command") => ({
  ...runs(id, seconds),
  pendingRuntimeRequest: request(kind, { id: asked, createdAt: at(seconds) }),
});
const child = (id, seconds, asked, more = {}) => ({
  id,
  title: "Below",
  lineage: below("one"),
  createdBy: "agent",
  creationSource: "mcp",
  ...(asked === null ? runs(`${id}-run`, seconds) : asks(`${id}-run`, seconds, asked)),
  ...more,
});

// `at`: seconds after the start. What changes then: a thread, or null when it
// is deleted.
const courses = [
  {
    name: "it works and finishes",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20) },
    ],
  },
  {
    name: "the next run starts at once",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20) },
      { at: 22, one: runs("r2", 22) },
      { at: 40, one: ends("r2", 40) },
    ],
  },
  {
    name: "it fails",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20, "failed") },
    ],
  },
  {
    name: "it fails twice",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20, "failed") },
      { at: 30, one: runs("r2", 30) },
      { at: 50, one: ends("r2", 50, "failed") },
    ],
  },
  {
    name: "somebody stops it",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20, "interrupted") },
    ],
  },
  {
    name: "somebody stops it and it says that it is complete",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20, "completed", { latestRunStopRequested: true }) },
    ],
  },
  {
    name: "two approvals one after the other, without a moment between them",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 10, one: asks("r1", 10, "a1") },
      { at: 20, one: asks("r1", 20, "a2") },
      { at: 30, one: runs("r1", 30) },
      { at: 40, one: ends("r1", 40) },
    ],
  },
  {
    name: "an approval and then a question",
    steps: [
      { at: 10, one: asks("r1", 10, "a1") },
      { at: 20, one: asks("r1", 20, "q1", "user_input") },
      { at: 30, one: runs("r1", 30) },
    ],
  },
  {
    name: "the same wait, while something else of the thread changes",
    steps: [
      { at: 10, one: asks("r1", 10, "a1") },
      { at: 20, one: { ...asks("r1", 10, "a1"), hasActionableProposedPlan: true } },
      { at: 30, one: { ...asks("r1", 10, "a1"), itemCount: 3 } },
    ],
  },
  {
    name: "it finishes and is put away in the same moment",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20) },
      { at: 22, one: ends("r1", 20, "completed", { settledOverride: "settled", updatedAt: at(22) }) },
    ],
  },
  {
    name: "it was put away before it finished",
    steps: [
      { at: 1, one: { ...runs("r1", 1), settledOverride: "settled" } },
      { at: 20, one: ends("r1", 20, "completed", { settledOverride: "settled" }) },
    ],
  },
  {
    name: "it is put in the archive in the moment it finishes",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20) },
      { at: 22, one: ends("r1", 20, "completed", { archivedAt: at(22), updatedAt: at(22) }) },
    ],
  },
  {
    name: "it is deleted in the moment it finishes",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20) },
      { at: 22, one: null },
    ],
  },
  {
    name: "it finishes while the person does not want to hear of it",
    steps: [
      { at: 1, one: { ...runs("r1", 1), snoozedAt: at(1), snoozedUntil: at(3600) } },
      { at: 20, one: ends("r1", 20, "completed", { snoozedAt: at(1), snoozedUntil: at(3600) }) },
    ],
  },
  {
    name: "it finishes after the person wanted to hear of it again",
    steps: [
      { at: 1, one: { ...runs("r1", 1), snoozedAt: at(1), snoozedUntil: at(10) } },
      { at: 20, one: ends("r1", 20, "completed", { snoozedAt: at(1), snoozedUntil: at(10) }) },
    ],
  },
  {
    name: "it fails while the person does not want to hear of it",
    steps: [
      { at: 1, one: { ...runs("r1", 1), snoozedAt: at(1), snoozedUntil: at(3600) } },
      { at: 20, one: ends("r1", 20, "failed", { snoozedAt: at(1), snoozedUntil: at(3600) }) },
    ],
  },
  {
    name: "it asks while the person does not want to hear of it",
    steps: [{ at: 10, one: { ...asks("r1", 10, "a1"), snoozedAt: at(1), snoozedUntil: at(3600) } }],
  },
  {
    name: "it ended before the start",
    steps: [{ at: 1, one: ends("r1", -60) }],
  },
  {
    name: "nobody saw it run, but it ended since",
    steps: [{ at: 10, one: ends("r1", 9) }],
  },
  {
    name: "it ended a while ago when that is seen",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 300, one: ends("r1", 20) },
    ],
  },
  {
    name: "work in the background goes on after the run",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20, "completed", { pendingBackgroundTasks: [task("command")] }) },
      { at: 60, one: ends("r1", 20, "completed", { updatedAt: at(60) }) },
    ],
  },
  {
    name: "a task in the background needs the person",
    steps: [
      {
        at: 10,
        one: ends("r1", 10, "completed", {
          pendingBackgroundTasks: [task("command", { needsUserAction: true })],
        }),
      },
    ],
  },
  {
    name: "a task in the background needs the person twice",
    steps: [
      { at: 1, one: runs("r1", 1) },
      {
        at: 10,
        one: { ...runs("r1", 10), pendingBackgroundTasks: [task("command", { needsUserAction: true })] },
      },
      { at: 20, one: runs("r1", 20) },
      {
        at: 30,
        one: { ...runs("r1", 30), pendingBackgroundTasks: [task("command", { needsUserAction: true })] },
      },
    ],
  },
  {
    name: "one below it waits",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 10, two: child("two", 10, "a1") },
      { at: 20, two: child("two", 20, null) },
    ],
  },
  {
    name: "one below it waits when it is done itself",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20) },
      { at: 40, two: child("two", 40, "a1") },
      { at: 50, two: child("two", 50, null) },
    ],
  },
  {
    name: "two below it wait",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 10, two: child("two", 10, "a1") },
      { at: 20, three: child("three", 20, "a2") },
      { at: 30, three: child("three", 30, null) },
      { at: 40, two: child("two", 40, null) },
    ],
  },
  {
    name: "one below one below it waits",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 2, two: child("two", 2, null) },
      { at: 10, three: child("three", 10, "a1", { lineage: below("two") }) },
    ],
  },
  {
    name: "one below it asks what the agent answers",
    steps: [
      { at: 1, one: runs("r1", 1) },
      {
        at: 10,
        two: child("two", 10, "q1", {
          pendingRuntimeRequest: request("user_input", { id: "q1", createdAt: at(10) }),
        }),
      },
      {
        at: 20,
        two: child("two", 20, "q2", {
          pendingRuntimeRequest: request("user_input", { id: "q2", createdAt: at(20), userOnly: true }),
        }),
      },
    ],
  },
  {
    name: "a run that says nothing",
    steps: [
      { at: 1, one: runs("r1", 1) },
      { at: 20, one: ends("r1", 20, "completed", { latestRunQuiet: true }) },
    ],
  },
];

const environmentId = "7a11a000-0000-4000-8000-000000000001";
const preferences = {
  liveActivitiesEnabled: false,
  notificationsEnabled: true,
  notifyOnApproval: true,
  notifyOnInput: true,
  notifyOnCompletion: true,
  notifyOnFailure: true,
};
const text = (words) => new TextEncoder().encode(words);

// The time after the last step in which something may still come.
const REST = 20;

const course = ({ name, steps }) =>
  Effect.gen(function* () {
    const platform = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
    const config = Layer.succeedContext(
      yield* Layer.build(
        ServerConfig.layerTest(process.cwd(), { prefix: "notices-" }).pipe(
          Layer.provide(NodeServices.layer),
        ),
      ),
    );
    const secrets = yield* Secrets.ServerSecretStore.pipe(
      Effect.provide(Secrets.layer.pipe(Layer.provide(config), Layer.provide(platform))),
    );
    yield* secrets.set(Config.PUBLISH_AGENT_ACTIVITY_SECRET, text("true"));
    yield* secrets.set(Config.RELAY_URL_SECRET, text("https://connect.example"));
    yield* secrets.set(Config.RELAY_ISSUER_SECRET, text("https://connect.example"));
    yield* secrets.set(Config.RELAY_ENVIRONMENT_CREDENTIAL_SECRET, text("the-credential"));

    yield* TestClock.setTime(START);
    let now = 0;
    const known = new Map();
    const threads = {
      getAgentAwarenessSnapshot: (id) =>
        Effect.sync(() => ({ threads: known.has(id) ? [known.get(id)] : [] })),
      streamReactorEvents: () => Stream.empty,
    };
    const project = {
      id: "the-project",
      title: "A project",
      workspaceRoot: "/workspace",
      defaultModelSelection: null,
      scripts: [],
      createdAt: NOW,
      updatedAt: NOW,
      deletedAt: null,
    };
    const projects = {
      snapshot: Effect.succeed({ projects: [project], updatedAt: NOW }),
      getById: () => Effect.succeedSome(project),
    };
    const alerts = new Map();
    const fetch = async (_input, init) => {
      const body = typeof init.body === "string" ? init.body : new TextDecoder().decode(init.body);
      const { state } = JSON.parse(body);
      const alert = state && androidAlertForState(state, preferences, START + now * 1000);
      // The phone shows one of the same id once.
      if (alert && !alerts.has(alert.alert_id)) {
        alerts.set(alert.alert_id, {
          at: now,
          thread: state.threadId,
          phase: state.phase,
          title: alert.alert_title,
          line: alert.alert_body,
        });
      }
      return Response.json({ ok: true, deliveries: [] });
    };
    const relay = yield* Relay.makeWithSource({ threads, projects }).pipe(
      Effect.provide(
        Layer.mergeAll(
          EnvironmentKeys.layer,
          ServerEnvironment.layerIdentity,
          FetchHttpClient.layer,
        ).pipe(
          Layer.provideMerge(Layer.succeed(Secrets.ServerSecretStore, secrets)),
          Layer.provide(config),
          Layer.provide(platform),
        ),
      ),
      Effect.provideService(FetchHttpClient.Fetch, fetch),
      Effect.provide(platform),
    );
    const settle = Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 3)));
    const last = steps.at(-1).at + REST;
    for (; now <= last; now += 1) {
      if (now > 0) yield* TestClock.adjust(1000);
      yield* settle;
      yield* relay.drain;
      for (const { at: _at, ...changes } of steps.filter((step) => step.at === now)) {
        for (const [id, said] of Object.entries(changes)) {
          if (said === null) known.delete(id);
          else known.set(id, shell(said));
          yield* relay.publishThread(id);
        }
      }
      yield* settle;
    }
    return { name, steps, alerts: [...alerts.values()] };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer()), Effect.provide(Logger.layer([])));

const write = (name, value) =>
  NodeFS.writeFileSync(NodePath.join(here, "expected", name), value);
const lines = (list) => `[\n${list.map((one) => JSON.stringify(one)).join(",\n")}\n]`;

write("phases.json", `{"base":${JSON.stringify(base)},\n"cases":${lines(phases())}}\n`);
const recorded = [];
for (const one of courses) recorded.push(await Effect.runPromise(course(one)));
const said = `{"environmentId":${JSON.stringify(environmentId)},"start":${START},"rest":${REST},`;
write("courses.json", `${said}\n"base":${JSON.stringify(base)},\n"courses":${lines(recorded)}}\n`);
