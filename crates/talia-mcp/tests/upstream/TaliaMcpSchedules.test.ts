// talia: records what upstream answers for the scheduled task tools. Not upstream code.
// See record.sh.
//
// The orchestrator, the projections, git and the MCP server are upstream's. The scheduled
// task service is a stand-in that records what the tools ask of it, so that the comparison
// is of the tools: who may do what, what they ask and what they answer. Projects are made-up
// rows whose folders are small git repositories.
//
// Writes wire/schedule-tools.json.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { NodeHttpServer, NodeServices } from "@effect/platform-node";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { it } from "@effect/vitest";
import {
  EventId,
  MessageId,
  NodeId,
  OrchestrationV2DomainEvent,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  RunAttemptId,
  RunId,
  ScheduledTaskError,
  ThreadId,
} from "@t3tools/contracts";
import type * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";

import { ServerConfig } from "../config.ts";
import { HistoryReads } from "../diagnostics/HistoryReads.ts";
import { PeerLinks } from "../peer/PeerLinks.ts";
import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import { ProjectService } from "../project/ProjectService.ts";
import { ScheduledTaskService } from "../scheduledTasks/ScheduledTaskService.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as VcsProcess from "../vcs/VcsProcess.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import type * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import { header, parseBody, writeJson } from "./TaliaMcpDump.ts";
import { environmentId, layerOutsideClients, toolHandlerServices } from "./TaliaMcpServices.ts";

const instanceId = ProviderInstanceId.make("codex");
const driver = ProviderDriverKind.make("codex");
const modelSelection = { instanceId, model: "gpt-5.4" };
const at = (minutes: number) =>
  DateTime.makeUnsafe(`2026-01-01T00:${String(minutes).padStart(2, "0")}:00.000Z`);

// Each repository is made by these commands, run in an empty folder of its own. The test in
// talia runs the same ones.
const commit = [
  "-c",
  "user.name=t",
  "-c",
  "user.email=t@t",
  "commit",
  "-q",
  "--allow-empty",
  "-m",
  "one",
];
const repositories: Record<string, ReadonlyArray<ReadonlyArray<string>>> = {
  // `origin` with a default branch of its own.
  "project:one": [
    ["init", "-q", "-b", "trunk"],
    commit,
    ["remote", "add", "origin", "."],
    ["update-ref", "refs/remotes/origin/trunk", "HEAD"],
    ["update-ref", "refs/remotes/origin/main", "HEAD"],
    ["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"],
  ],
  // No remote.
  "project:two": [["init", "-q", "-b", "master"], commit],
  // Not a repository.
  "project:three": [],
  // A remote by another name, whose recorded HEAD is gone.
  "project:four": [
    ["init", "-q", "-b", "work"],
    commit,
    ["remote", "add", "fork", "."],
    ["update-ref", "refs/remotes/fork/master", "HEAD"],
    ["symbolic-ref", "refs/remotes/fork/HEAD", "refs/remotes/fork/gone"],
  ],
  // A remote without either usual branch: the local one.
  "project:five": [
    ["init", "-q", "-b", "main"],
    commit,
    ["remote", "add", "origin", "."],
  ],
};

const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-schedules-"));
const folders = new Map(
  Object.entries(repositories).map(([project, commands]) => {
    const folder = NodePath.join(root, project.replace(":", "-"));
    NodeFS.mkdirSync(folder);
    for (const args of commands) NodeChildProcess.execFileSync("git", args, { cwd: folder });
    return [project, folder] as const;
  }),
);

// Who calls: the thread its token stands for.
const callers: Record<string, { thread: string; capabilities: ReadonlyArray<"orchestration"> }> = {
  full: { thread: "t-full", capabilities: ["orchestration"] },
  limited: { thread: "t-limited", capabilities: ["orchestration"] },
  plan: { thread: "t-plan", capabilities: ["orchestration"] },
  idle: { thread: "t-idle", capabilities: ["orchestration"] },
  bare: { thread: "t-full", capabilities: [] },
  gone: { thread: "t-none", capabilities: ["orchestration"] },
};
const scopeOf = (name: string): McpInvocationContext.McpThreadInvocationScope | undefined => {
  const caller = callers[name];
  return caller === undefined
    ? undefined
    : {
        environmentId,
        requestNamespace: "namespace-talia",
        thread: {
          threadId: ThreadId.make(caller.thread),
          providerSessionId: "namespace-talia",
          providerInstanceId: instanceId,
        },
        client: undefined,
        capabilities: new Set(caller.capabilities),
        issuedAt: 1,
      };
};

const stubAdapter: ProviderAdapter.ProviderAdapter["Service"] = {
  instanceId,
  driver,
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: () => Effect.die("the recorder opens no provider session"),
};

const seed: Array<OrchestrationV2DomainEvent> = [];
let events = 0;
const event = (type: string, threadId: string, payload: unknown, minutes = 0) => {
  seed.push({
    id: EventId.make(`seed:${++events}`),
    type,
    threadId: ThreadId.make(threadId),
    occurredAt: at(minutes),
    payload,
  } as OrchestrationV2DomainEvent);
};
const thread = (id: string, over: Record<string, unknown> = {}) =>
  event("thread.created", id, {
    id: ThreadId.make(id),
    projectId: ProjectId.make("project:one"),
    title: `Thread ${id}`,
    providerInstanceId: instanceId,
    modelSelection,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
    activeProviderThreadId: null,
    lineage: { rootThreadId: ThreadId.make(id), parentThreadId: null, relationshipToParent: null },
    forkedFrom: null,
    createdAt: at(0),
    updatedAt: at(0),
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
    ...over,
  });
const run = (threadId: string) =>
  event("run.created", threadId, {
    id: RunId.make(`run:${threadId}:1`),
    threadId: ThreadId.make(threadId),
    ordinal: 1,
    providerInstanceId: instanceId,
    modelSelection,
    providerThreadId: null,
    userMessageId: MessageId.make(`message:${threadId}:1`),
    rootNodeId: NodeId.make(`node:${threadId}:1`),
    activeAttemptId: RunAttemptId.make(`attempt:${threadId}:1`),
    status: "running",
    requestedAt: at(1),
    startedAt: at(1),
    completedAt: null,
    checkpointId: null,
    contextHandoffId: null,
  });

thread("t-full");
run("t-full");
thread("t-limited", { runtimeMode: "approval-required" });
run("t-limited");
thread("t-plan", { interactionMode: "plan" });
run("t-plan");
thread("t-idle");

const task = (id: string, over: Record<string, unknown> = {}) => ({
  id,
  title: `Task ${id}`,
  prompt: `Do ${id}.`,
  enabled: true,
  schedule: { type: "interval", everyMs: 3_600_000 },
  projectId: "project:one",
  threadId: null,
  threadMode: "new_thread",
  sendMode: "queue",
  workspaceStrategy: { type: "worktree", baseRef: "kept", startFromOrigin: true },
  modelSelection,
  runtimeMode: "full-access",
  interactionMode: "default",
  createdBy: "user",
  creationSource: "web",
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
  nextRunAt: "2026-01-02T00:00:00.000Z",
  lastRunAt: null,
  lastRunStatus: "never",
  lastRunError: null,
  runCount: 0,
  ...over,
});
const stored = [
  task("task:new-thread"),
  task("task:bound", {
    threadId: "t-full",
    threadMode: "continue",
    sendMode: "auto",
    workspaceStrategy: { type: "root" },
  }),
  task("task:fresh", {
    threadId: "t-full",
    threadMode: "fresh_session",
    sendMode: "auto",
    workspaceStrategy: { type: "root" },
  }),
  // Before thread modes, and waiting behind a turn.
  task("task:old", {
    threadId: "t-full",
    threadMode: undefined,
    lastRunStatus: "succeeded",
    lastRunQueued: true,
    runCount: 3,
  }),
  task("task:elsewhere", { projectId: "project:two" }),
  task("task:low", { runtimeMode: "approval-required" }),
  // Bound to a thread that may do more than the limited caller.
  task("task:low-bound", {
    runtimeMode: "approval-required",
    threadId: "t-full",
    threadMode: "continue",
  }),
  // What a repeated `schedule_task` with the key "raised" writes over.
  task("scheduled-task:command:mcp:namespace-talia:schedule-task:raised"),
];

type Failing = "list" | "upsert" | "delete" | "runNow";
let failing: Failing | undefined;
let asked: Array<Record<string, unknown>> = [];
let ran: { threadId: string | null; over: Record<string, unknown> } = { threadId: null, over: {} };

const port = <A>(method: Failing, input: unknown, answer: () => A) =>
  Effect.suspend(() => {
    if (failing === method) {
      asked.push({ method, input, error: "the service said no" });
      return Effect.fail(new ScheduledTaskError({ message: "the service said no" }));
    }
    const value = answer();
    // What is listed is always `stored`, which is written once.
    const told = method === "list" ? {} : { answer: JSON.parse(JSON.stringify(value ?? null)) };
    asked.push({ method, input, ...told });
    return Effect.succeed(value);
  });

const scheduledTasks = Layer.mock(ScheduledTaskService)({
  list: () =>
    port("list", null, () => stored).pipe(Effect.map((tasks) => ({ tasks }) as never)),
  upsert: (input) =>
    port("upsert", JSON.parse(JSON.stringify(input)), () => {
      const { id, commandId, requireExisting, ...rest } = input as Record<string, unknown>;
      return task((id as string) ?? `scheduled-task:${(commandId as string) ?? "made"}`, {
        sendMode: "queue",
        ...rest,
      });
    }).pipe(Effect.map((made) => ({ task: made }) as never)),
  delete: (input) =>
    port("delete", input.id, () => null).pipe(Effect.map(() => ({ id: input.id }))),
  runNow: (input) =>
    port("runNow", input.id, () => ({
      task: task(input.id, ran.over),
      threadId: ran.threadId,
    })).pipe(Effect.map((result) => result as never)),
});

interface Call {
  readonly label: string;
  readonly caller: string;
  readonly tool: string;
  readonly arguments: Record<string, unknown>;
  readonly failing?: Failing;
  readonly ran?: typeof ran;
}
type Extra = Pick<Call, "failing" | "ran">;
const make =
  (tool: string) =>
  (label: string, args: Record<string, unknown>, caller = "full", extra: Extra = {}): Call => ({
    label,
    caller,
    tool,
    arguments: args,
    ...extra,
  });
const save = make("schedule_task");
const list = make("list_scheduled_tasks");
const remove = make("delete_scheduled_task");
const runNow = make("run_scheduled_task_now");

const hourly = { type: "interval", everyMs: 3_600_000 };
const morning = { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] };
const fresh = { prompt: "Check the build.", schedule: hourly };

const calls: ReadonlyArray<Call> = [
  save("a new task", { prompt: "  Check the build\nand report  ", schedule: hourly }),
  save("a new thread per run", {
    prompt: "Check.",
    schedule: morning,
    bindToCurrentThread: false,
    title: "  Nightly  ",
    enabled: false,
    sendMode: "auto",
  }),
  save("fresh sessions", { ...fresh, freshSession: true }),
  save("once", { prompt: "Check.", schedule: { type: "once", runAt: "2027-01-01T00:00:00.000Z" } }),
  save("a long first line", {
    prompt: `${"word ".repeat(15)}🇩🇪👨‍👩‍👧 and much more besides\nsecond line`,
    schedule: hourly,
  }),
  save("a project without a remote", { ...fresh, projectId: "project:two" }),
  save("a project that is no repository", { ...fresh, projectId: "project:three" }),
  save("a remote by another name", { ...fresh, projectId: "project:four" }),
  save("a remote without a usual branch", { ...fresh, projectId: "project:five" }),
  save("a new thread in its own project", { ...fresh, bindToCurrentThread: false }),
  save("bind to another project", {
    ...fresh,
    projectId: "project:two",
    bindToCurrentThread: true,
  }),
  save("no such project", { ...fresh, projectId: "project:none" }),
  save("no schedule", { prompt: "Check." }),
  save("nothing at all", {}),
  save("with a key", { ...fresh, clientRequestId: " key/1 é " }),
  save("a key of a task since raised", { ...fresh, clientRequestId: "raised" }, "limited"),
  save("a limited caller", fresh, "limited"),
  save("a planning caller", fresh, "plan"),
  save("a caller whose run is over", fresh, "idle"),
  save("a caller that is gone", fresh, "gone"),
  save("without the capability", fresh, "bare"),
  save("without it and without a schedule", { prompt: "Check." }, "bare"),
  save("the save fails", fresh, "full", { failing: "upsert" }),
  save("the list fails for a key", { ...fresh, clientRequestId: "k" }, "full", {
    failing: "list",
  }),

  save("interval without a time", { prompt: "c", schedule: { type: "interval" } }),
  save("interval too short", { prompt: "c", schedule: { type: "interval", everyMs: 1000 } }),
  save("fixed time without a time", { prompt: "c", schedule: { type: "fixed_time" } }),
  save("fixed time badly written", {
    prompt: "c",
    schedule: { type: "fixed_time", timeOfDay: "25:00" },
  }),
  save("no weekdays", {
    prompt: "c",
    schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [] },
  }),
  save("once without a time", { prompt: "c", schedule: { type: "once" } }),
  save("once at no time", { prompt: "c", schedule: { type: "once", runAt: "tomorrow" } }),
  save("a schedule with more", {
    prompt: "c",
    schedule: { type: "interval", everyMs: 60_000, timeOfDay: "09:00" },
  }),
  save("a schedule as text", { prompt: "c", schedule: JSON.stringify(hourly) }),

  save("rename", { scheduledTaskId: "task:new-thread", title: "  Renamed  " }),
  save("pause", { scheduledTaskId: "task:bound", enabled: false }),
  save("another prompt and schedule", {
    scheduledTaskId: "task:fresh",
    prompt: "Other.",
    schedule: morning,
    sendMode: "queue",
  }),
  save("unbind", { scheduledTaskId: "task:bound", bindToCurrentThread: false }),
  save("unbind a fresh one", { scheduledTaskId: "task:fresh", bindToCurrentThread: false }),
  save("bind", { scheduledTaskId: "task:new-thread", bindToCurrentThread: true }),
  save("fresh on", { scheduledTaskId: "task:bound", freshSession: true }),
  save("fresh off", { scheduledTaskId: "task:fresh", freshSession: false }),
  save("fresh on a new-thread task", { scheduledTaskId: "task:new-thread", freshSession: true }),
  save("an old task bound again", { scheduledTaskId: "task:old", bindToCurrentThread: true }),
  save("unbind and fresh at once", {
    scheduledTaskId: "task:bound",
    bindToCurrentThread: false,
    freshSession: true,
  }),
  save("bind another project's task", {
    scheduledTaskId: "task:elsewhere",
    bindToCurrentThread: true,
  }),
  save("change another project's task", { scheduledTaskId: "task:elsewhere", enabled: false }),
  save("no such task", { scheduledTaskId: "task:none", enabled: false }),
  save("a task above the caller", { scheduledTaskId: "task:new-thread" }, "limited"),
  save("a bound thread above the caller", { scheduledTaskId: "task:low-bound" }, "limited"),
  save("a task within its limits", { scheduledTaskId: "task:low", enabled: false }, "limited"),
  save("update without the capability", { scheduledTaskId: "task:low" }, "bare"),
  save("update after the run", { scheduledTaskId: "task:low" }, "idle"),
  save("the update fails", { scheduledTaskId: "task:low" }, "full", { failing: "upsert" }),
  save("the update cannot read", { scheduledTaskId: "task:low" }, "full", { failing: "list" }),

  list("this project", {}),
  list("another project", { projectId: "project:two" }),
  list("one task", { scheduledTaskId: "task:old" }),
  list("one of another project", { scheduledTaskId: "task:elsewhere" }),
  list("by a limited caller", {}, "limited"),
  list("after the run", { scheduledTaskId: "task:low" }, "idle"),
  list("without the capability", {}, "bare"),
  list("the list fails", {}, "full", { failing: "list" }),

  remove("a task", { scheduledTaskId: "task:new-thread" }),
  remove("no such task", { scheduledTaskId: "task:none" }),
  remove("above the caller", { scheduledTaskId: "task:new-thread" }, "limited"),
  remove("within its limits", { scheduledTaskId: "task:low" }, "limited"),
  remove("without the capability", { scheduledTaskId: "task:low" }, "bare"),
  remove("after the run", { scheduledTaskId: "task:low" }, "idle"),
  remove("the delete fails", { scheduledTaskId: "task:low" }, "full", { failing: "delete" }),

  runNow("a run", { taskId: "task:new-thread" }, "full", {
    ran: {
      threadId: "thread:made",
      over: { lastRunStatus: "succeeded", lastRunInProgress: true, runCount: 1 },
    },
  }),
  runNow("queued", { taskId: "task:bound" }, "full", {
    ran: {
      threadId: "t-full",
      over: { lastRunStatus: "succeeded", lastRunQueued: true, runCount: 2 },
    },
  }),
  runNow("not started", { taskId: "task:low" }, "full", {
    ran: { threadId: null, over: { lastRunStatus: "failed", lastRunError: "no" } },
  }),
  runNow("no such task", { taskId: "task:none" }),
  runNow("a limited caller", { taskId: "task:low" }, "limited"),
  runNow("a planning caller", { taskId: "task:low" }, "plan"),
  runNow("after the run", { taskId: "task:low" }, "idle"),
  runNow("without the capability", { taskId: "task:low" }, "bare"),
  runNow("the list fails", { taskId: "task:low" }, "full", { failing: "list" }),
  runNow("the run fails", { taskId: "task:low" }, "full", { failing: "runNow" }),
];

const projects = Layer.mock(ProjectService)({
  getById: (id) => {
    const workspaceRoot = folders.get(id);
    return Effect.succeed(
      workspaceRoot === undefined
        ? Option.none()
        : Option.some({ id, title: String(id), workspaceRoot } as never),
    );
  },
});

const services = () => {
  const layerDb = SqlitePersistence.layerMemory;
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-schedules" },
    ProviderAdapterRegistry.layerFromAdapters([stubAdapter]),
    { databaseLayer: layerDb, runEffectWorker: false },
  );
  const layerThreads = ThreadManagementService.layer.pipe(
    Layer.provideMerge(layerCore),
    Layer.provide(
      LegacyV1ThreadImporter.layer.pipe(Layer.provide(layerCore), Layer.provide(layerDb)),
    ),
    Layer.provide(CommandReceiptStore.layer.pipe(Layer.provide(layerDb))),
    Layer.provideMerge(ServerSettings.layerTest()),
  );
  const layerGit = GitVcsDriver.layer.pipe(
    Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "t3-talia-schedules-" })),
    Layer.provideMerge(VcsProcess.layer),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
  );
  return Layer.mergeAll(
    layerGit,
    layerDb,
    layerCore,
    layerProjection,
    layerThreads,
    projects,
    scheduledTasks,
    Layer.succeed(HistoryReads, null),
    // No environment is linked.
    Layer.mock(PeerLinks)({ get: () => Effect.succeed(Option.none()) }),
  );
};

it.live(
  "talia: scheduled tasks",
  () =>
    Effect.gen(function* () {
      const real = yield* Layer.build(services());
      const mocked = yield* Layer.build(toolHandlerServices);
      // The real services win over the mocks of the same kind.
      const context = Context.merge(mocked, real);
      const projections = Context.get(context, ProjectionStore.ProjectionStoreV2);
      for (const one of seed) yield* projections.apply(one);

      const registry = Layer.mock(McpSessionRegistry.McpSessionRegistry)({
        resolve: (presented) => Effect.succeed(scopeOf(presented)),
      });
      const server = McpHttpServer.layer.pipe(
        Layer.provide(registry),
        Layer.provide(layerOutsideClients),
        Layer.provide(Layer.succeedContext(context)),
      );
      yield* HttpRouter.serve(server, {
        disableListenLog: true,
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);

      const http = yield* HttpClient.HttpClient;
      let nextId = 1;
      const post = (token: string, body: unknown, session?: string) =>
        http.post("/mcp", {
          headers: {
            accept: "application/json, text/event-stream",
            authorization: `Bearer ${token}`,
            ...(session === undefined ? {} : { "mcp-session-id": session }),
          },
          body: HttpBody.text(JSON.stringify(body), "application/json"),
        });
      const recorded: Array<unknown> = [];
      for (const given of calls) {
        const opened = yield* post(given.caller, {
          jsonrpc: "2.0",
          id: nextId++,
          method: "initialize",
          params: {
            protocolVersion: "2025-06-18",
            capabilities: {},
            clientInfo: { name: "talia-recorder", version: "1.0.0" },
          },
        });
        const session = opened.headers["mcp-session-id"];
        asked = [];
        failing = given.failing;
        ran = given.ran ?? { threadId: null, over: {} };
        const answer = yield* post(
          given.caller,
          {
            jsonrpc: "2.0",
            id: nextId++,
            method: "tools/call",
            params: { name: given.tool, arguments: given.arguments },
          },
          session,
        );
        const parsed = parseBody(answer.headers["content-type"], yield* answer.text);
        const body = parsed.value as { readonly result?: unknown; readonly error?: unknown };
        const { ran: _, ...call } = given;
        recorded.push({
          ...call,
          port: asked,
          ...(body.error === undefined ? { result: body.result } : { error: body.error }),
        });
      }
      const encode = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2DomainEvent));
      writeJson("wire/schedule-tools.json", {
        ...header(),
        environmentId,
        callers,
        repositories,
        stored,
        seed: seed.map((one) => encode(one)),
        calls: recorded,
      });
      NodeFS.rmSync(root, { recursive: true, force: true });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
