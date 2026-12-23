// talia: records what upstream answers for the thread tools over a small set of
// stored threads. Not upstream code. See record.sh.
//
// The orchestrator, the projections and the MCP server are upstream's, over an in-memory
// database. Projects are two made-up rows.
//
// Writes wire/thread-tools.json: the events it started from and each call with its result.
import { NodeHttpServer } from "@effect/platform-node";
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
  ThreadId,
  TurnItemId,
} from "@t3tools/contracts";
import type * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";

import { HistoryReads } from "../diagnostics/HistoryReads.ts";
import * as ThreadLaunch from "../orchestration-v2/ThreadLaunchService.ts";
import { ProviderRegistry } from "../provider/ProviderRegistry.ts";
import { GitVcsDriver } from "../vcs/GitVcsDriver.ts";
import { PeerLinks } from "../peer/PeerLinks.ts";
import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as FeedbackStore from "../feedback/FeedbackStore.ts";
import * as Providers from "../provider/ProviderRegistry.ts";
import * as Analytics from "../telemetry/AnalyticsService.ts";
import * as ToolFailures from "./ToolFailures.ts";
import * as ThreadSearch from "../orchestration-v2/ThreadSearch.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import { ProjectService } from "../project/ProjectService.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import type * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import * as ThreadMetadataMcpService from "./ThreadMetadataMcpService.ts";
import { header, parseBody, writeJson } from "./TaliaMcpDump.ts";
import {
  clientScope,
  labelOf,
  levels,
  linkedCalls,
  outsideTokenOf,
  tokenOf as linkTokenOf,
} from "./TaliaMcpLinkedCalls.ts";
import { environmentId, toolHandlerServices } from "./TaliaMcpServices.ts";
import * as Workflows from "../workflows/Workflows.ts";
import * as ManagedProjectFolders from "../project/ManagedProjectFolders.ts";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as DocumentText from "../provider/DocumentText.ts";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as ServerConfig from "../config.ts";
import * as EnvironmentTheme from "../environmentTheme.ts";

const instanceId = ProviderInstanceId.make("codex");
const driver = ProviderDriverKind.make("codex");
const modelSelection = { instanceId, model: "gpt-5.4" };
const at = (minutes: number) =>
  DateTime.makeUnsafe(`2026-01-01T00:${String(minutes).padStart(2, "0")}:00.000Z`);

const scope: McpInvocationContext.McpThreadInvocationScope = {
  environmentId,
  requestNamespace: "namespace-talia",
  thread: {
    threadId: ThreadId.make("t-running"),
    providerSessionId: "namespace-talia",
    providerInstanceId: instanceId,
  },
  client: undefined,
  capabilities: new Set(["orchestration"] as const),
  issuedAt: 1,
};

const stubAdapter: ProviderAdapter.ProviderAdapter["Service"] = {
  instanceId,
  driver,
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: () => Effect.die("the thread recorder opens no provider session"),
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

const thread = (id: string, minutes: number, over: Record<string, unknown> = {}) =>
  event(
    "thread.created",
    id,
    {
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
      updatedAt: at(minutes),
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
      ...over,
    },
    minutes,
  );

const run = (
  threadId: string,
  ordinal: number,
  status: string,
  minutes: number,
  over: Record<string, unknown> = {},
) =>
  event(
    status === "running" ? "run.created" : "run.updated",
    threadId,
    {
      id: RunId.make(`run:${threadId}:${ordinal}`),
      threadId: ThreadId.make(threadId),
      ordinal,
      providerInstanceId: instanceId,
      modelSelection,
      providerThreadId: null,
      userMessageId: MessageId.make(`message:${threadId}:${ordinal}`),
      rootNodeId: NodeId.make(`node:${threadId}:${ordinal}`),
      activeAttemptId: RunAttemptId.make(`attempt:${threadId}:${ordinal}`),
      status,
      requestedAt: at(minutes),
      startedAt: at(minutes),
      completedAt: status === "running" ? null : at(minutes + 1),
      checkpointId: null,
      contextHandoffId: null,
      ...over,
    },
    minutes,
  );

const item = (
  threadId: string,
  runOrdinal: number,
  ordinal: number,
  body: Record<string, unknown>,
) => {
  const id = TurnItemId.make(`item:${threadId}:${ordinal}`);
  event("turn-item.updated", threadId, {
    id,
    threadId: ThreadId.make(threadId),
    runId: RunId.make(`run:${threadId}:${runOrdinal}`),
    nodeId: NodeId.make(`node:${threadId}:${runOrdinal}`),
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: "completed",
    title: null,
    startedAt: at(ordinal),
    completedAt: at(ordinal),
    updatedAt: at(ordinal),
    ...body,
  });
};
const said = (threadId: string, runOrdinal: number, ordinal: number, text: string) =>
  item(threadId, runOrdinal, ordinal, {
    type: "user_message",
    messageId: MessageId.make(`message:${threadId}:${ordinal}`),
    text,
    attachments: [],
    createdBy: "user",
    creationSource: "web",
    inputIntent: "turn_start",
  });
const answered = (threadId: string, runOrdinal: number, ordinal: number, text: string) =>
  item(threadId, runOrdinal, ordinal, {
    type: "assistant_message",
    messageId: MessageId.make(`message:${threadId}:${ordinal}`),
    text,
    streaming: false,
  });
const ran = (threadId: string, runOrdinal: number, ordinal: number, input: string, output: string) =>
  item(threadId, runOrdinal, ordinal, {
    type: "command_execution",
    input,
    output,
    exitCode: 0,
  });

const child = (parent: string, relationshipToParent: string) => ({
  rootThreadId: ThreadId.make(parent),
  parentThreadId: ThreadId.make(parent),
  relationshipToParent,
});

thread("t-running", 50);
run("t-running", 1, "running", 50);
said("t-running", 1, 1, "List the threads.");

thread("t-done", 40, { title: "Ärger with the flaky test" });
run("t-done", 1, "completed", 10);
said("t-done", 1, 1, "Fix the flaky test.");
ran("t-done", 1, 2, "npm test", "1 failed");
answered("t-done", 1, 3, "The test waited on a timer.");
run("t-done", 2, "completed", 20);
said("t-done", 2, 4, "Now push it. " + "y".repeat(900));
answered("t-done", 2, 5, "Pushed. " + "é".repeat(700));

thread("t-failed", 30, { runtimeMode: "approval-required" });
run("t-failed", 1, "failed", 30);
thread("t-idle", 20);
thread("t-settled", 19, { settledOverride: "settled", settledAt: at(19) });
thread("t-snoozed", 18, {
  snoozedUntil: DateTime.makeUnsafe("2030-01-01T00:00:00.000Z"),
  snoozedAt: at(18),
});
thread("t-archived", 17, { archivedAt: at(17) });
thread("t-sub", 16, { lineage: child("t-running", "subagent"), createdBy: "agent" });
thread("t-side", 15, {
  lineage: { ...child("t-running", "fork"), sideChat: true },
});
thread("t-elsewhere", 14, { projectId: ProjectId.make("project:two") });
thread("t-deleted", 13, { deletedAt: at(13) });
thread("t-worktree", 12, { branch: "fix/one", worktreePath: "/work/one" });
thread("t-native", 11, {
  lineage: child("t-running", "subagent"),
  createdBy: "agent",
  creationSource: "provider",
});
// A finished run whose delegated task is still at work.
thread("t-delegating", 9);
run("t-delegating", 1, "completed", 8);
event(
  "subagent.updated",
  "t-delegating",
  {
    id: NodeId.make("node:t-delegating:task"),
    threadId: ThreadId.make("t-delegating"),
    runId: RunId.make("run:t-delegating:1"),
    parentNodeId: NodeId.make("node:t-delegating:1"),
    origin: "app_owned",
    createdBy: "agent",
    driver,
    providerInstanceId: instanceId,
    providerThreadId: null,
    childThreadId: ThreadId.make("t-elsewhere"),
    nativeTaskRef: null,
    prompt: "Look into it.",
    title: null,
    model: null,
    status: "running",
    result: null,
    startedAt: at(8),
    completedAt: null,
    updatedAt: at(8),
  },
  8,
);

// Threads the caller delegated to, for what a wait that gives up says of them.
const childrenFrom = seed.length;
const taskRun = (name: string, status: string, ordinal = 1, own = true) =>
  run(`t-${name}`, ordinal, status, 8 + ordinal, {
    ...(own ? { delegatedTaskId: NodeId.make(`node:t-running:${name}`) } : {}),
  });
const delegated = (name: string, task: Record<string, unknown> = {}) => {
  const nodeId = NodeId.make(`node:t-running:${name}`);
  thread(`t-${name}`, 9, {
    lineage: child("t-running", "subagent"),
    forkedFrom: { type: "node", nodeId },
    createdBy: "agent",
  });
  event(
    "subagent.updated",
    "t-running",
    {
      id: nodeId,
      threadId: ThreadId.make("t-running"),
      runId: RunId.make("run:t-running:1"),
      parentNodeId: NodeId.make("node:t-running:1"),
      origin: "app_owned",
      createdBy: "agent",
      driver,
      providerInstanceId: instanceId,
      providerThreadId: null,
      childThreadId: ThreadId.make(`t-${name}`),
      nativeTaskRef: null,
      prompt: "Look into it.",
      title: null,
      model: null,
      status: "running",
      result: null,
      startedAt: at(8),
      completedAt: null,
      updatedAt: at(8),
      ...task,
    },
    8,
  );
};
const answeredTask = { status: "completed", result: "Done.", completedAt: at(9) };
delegated("working");
taskRun("working", "running");
delegated("asking");
taskRun("asking", "running");
event("runtime-request.updated", "t-asking", {
  id: "request:asking",
  nodeId: NodeId.make("node:t-asking:1"),
  providerTurnId: null,
  nativeRequestRef: null,
  kind: "user_input",
  status: "pending",
  responseCapability: { type: "live", providerSessionId: "session:t-asking" },
  createdAt: at(9),
  resolvedAt: null,
});
delegated("disposed", { completionDelivery: { state: "disposed", observedByRunId: null } });
taskRun("disposed", "running");
delegated("answered", answeredTask);
taskRun("answered", "running");
delegated("after-answer", answeredTask);
taskRun("after-answer", "completed");
taskRun("after-answer", "running", 2, false);
delegated("follow-up");
taskRun("follow-up", "completed");
taskRun("follow-up", "running", 2, false);
delegated("finished", answeredTask);
taskRun("finished", "completed");
// A restart cut a run twice, and the last of the runs that went on with it answers.
const cut = (threadId: string, ordinal: number, status: string, of: number | null) =>
  run(threadId, ordinal, status, 8 + ordinal, {
    ...(of === null ? {} : { restartContinuationOfRunId: RunId.make(`run:${threadId}:${of}`) }),
  });
thread("t-restarted", 8);
cut("t-restarted", 1, "cancelled", null);
cut("t-restarted", 2, "interrupted", 1);
cut("t-restarted", 3, "completed", 2);
cut("t-restarted", 4, "failed", null);
thread("t-restarting", 8);
cut("t-restarting", 1, "cancelled", null);
cut("t-restarting", 2, "running", 1);
// "Send now" moved the message of a queued run into the running turn.
thread("t-sent-now", 8);
run("t-sent-now", 1, "completed", 9);
run("t-sent-now", 2, "cancelled", 10, { startedAt: null });
event("message.updated", "t-sent-now", {
  id: MessageId.make("message:t-sent-now:2"),
  threadId: ThreadId.make("t-sent-now"),
  runId: RunId.make("run:t-sent-now:1"),
  nodeId: NodeId.make("node:t-sent-now:1"),
  role: "user",
  text: "Then run the tests.",
  attachments: [],
  streaming: false,
  createdAt: at(10),
  updatedAt: at(11),
  createdBy: "agent",
  creationSource: "mcp",
});
const waitSeed = seed.splice(childrenFrom);
const ofRun = (label: string, name: string, ordinal: number, args: Record<string, unknown> = {}) =>
  wait(label, { threadId: `t-${name}`, runId: `run:t-${name}:${ordinal}`, timeoutMs: 1, ...args });
const work = { untilDelegatedWorkSettled: true };
const given = (label: string, name: string) =>
  wait(label, { threadId: `t-${name}`, timeoutMs: 1 });

// A thread with messages that wait behind its run, for `t3_queue`.
const queueFrom = seed.length;
thread("t-busy", 8);
run("t-busy", 1, "running", 3);
const queuedText = [
  "Then run the tests.",
  "a".repeat(998) + "\u{1f1eb}\u{1f1f7}\u{1f1eb}\u{1f1f7} " + "e\u0301".repeat(8000),
  "And say what changed.",
];
queuedText.forEach((text, index) => {
  const ordinal = index + 2;
  const messageId = MessageId.make(`message:t-busy:${ordinal}`);
  run("t-busy", ordinal, "queued", 3 + ordinal, {
    queuePosition: index + 1,
    startedAt: null,
    completedAt: null,
  });
  event("message.updated", "t-busy", {
    id: messageId,
    threadId: ThreadId.make("t-busy"),
    runId: RunId.make(`run:t-busy:${ordinal}`),
    nodeId: NodeId.make(`node:t-busy:${ordinal}`),
    role: "user",
    text,
    // With a file, a message that reads as a sign-out is an ordinary prompt.
    attachments:
      ordinal === 4
        ? [{ type: "image", id: "attachment-1", name: "a.png", mimeType: "image/png", sizeBytes: 4 }]
        : [],
    streaming: false,
    createdAt: at(3 + ordinal),
    updatedAt: at(3 + ordinal),
    createdBy: "agent",
    creationSource: "mcp",
  });
});
const queueSeed = seed.splice(queueFrom);
const queue = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_queue", label, arguments: { threadId: "t-busy", ...args } }) as const;
const queued = (ordinal: number) => `run:t-busy:${ordinal}`;
const queueCalls = [
  queue("the queue", { action: "list" }),
  queue("two of them", { action: "list", limit: 2 }),
  queue("the rest", { action: "list", cursor: 2, limit: 2 }),
  queue("past the end", { action: "list", cursor: 9 }),
  queue("nothing waits", { action: "list", threadId: "t-done" }),
  { tool: "t3_queue", label: "the calling thread", arguments: { action: "list" } } as const,
  queue("one in full", { action: "read", queuedRunId: queued(3) }),
  queue("one that runs", { action: "read", queuedRunId: queued(1) }),
  queue("read without an id", { action: "read" }),
  queue("a thread that is not there", { action: "list", threadId: "t-none" }),
  queue("a deleted thread", { action: "list", threadId: "t-deleted" }),
  queue("edit without an id", { action: "edit", text: "x" }),
  queue("edit without text", { action: "edit", queuedRunId: queued(2) }),
  queue("cancel without an id", { action: "cancel" }),
  queue("reorder without a place", { action: "reorder", queuedRunId: queued(2) }),
  queue("promote without a target", { action: "promote_to_steer", queuedRunId: queued(2) }),
  queue("edit into a sign-out", { action: "edit", queuedRunId: queued(2), text: " /Logout " }),
  queue("edit", { action: "edit", queuedRunId: queued(2), text: "Then run all the tests." }),
  queue("the last goes first", { action: "reorder", queuedRunId: queued(4), beforeRunId: queued(2) }),
  queue("the queue as reordered", { action: "list" }),
  queue("back to the end", { action: "reorder", queuedRunId: queued(4), beforeRunId: null }),
  queue("cancel", { action: "cancel", queuedRunId: queued(3) }),
  queue("cancel it again", { action: "cancel", queuedRunId: queued(3) }),
  queue("edit what left", { action: "edit", queuedRunId: queued(3), text: "Late." }),
  queue("the queue at the end", { action: "list" }),
  queue("a sign-out text beside a file", { action: "edit", queuedRunId: queued(4), text: "/logout" }),
  queue("kept as a prompt", { action: "read", queuedRunId: queued(4) }),
  queue("steer what left", {
    action: "promote_to_steer",
    queuedRunId: queued(3),
    targetRunId: queued(1),
  }),
  queue("steer a turn that is not there", {
    action: "promote_to_steer",
    queuedRunId: queued(2),
    targetRunId: queued(1),
  }),
  queue("reorder before a run that runs", {
    action: "reorder",
    queuedRunId: queued(2),
    beforeRunId: queued(1),
  }),
];

// The node of the caller's run, which a thread it creates is recorded under.
const rootNode = {
  id: EventId.make("seed:root-node"),
  type: "node.updated",
  threadId: ThreadId.make("t-running"),
  occurredAt: at(50),
  payload: {
    id: NodeId.make("node:t-running:1"),
    threadId: ThreadId.make("t-running"),
    runId: RunId.make("run:t-running:1"),
    parentNodeId: null,
    rootNodeId: NodeId.make("node:t-running:1"),
    kind: "root_turn",
    status: "running",
    countsForRun: true,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    runtimeRequestId: null,
    checkpointScopeId: null,
    startedAt: at(50),
    completedAt: null,
  },
} as OrchestrationV2DomainEvent;

const read = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_read", label, arguments: args }) as const;
const send = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_send", label, arguments: args }) as const;
const wait = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_wait", label, arguments: args }) as const;
const list = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_list", label, arguments: args }) as const;

const configure = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_configure", label, arguments: args }) as const;
const capabilities = (label: string, args: Record<string, unknown>) =>
  ({ tool: "orchestrator_capabilities", label, arguments: args }) as const;
const organize = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_organize", label, arguments: args }) as const;
const launch = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_launch", label, arguments: { title: "Fix it", ...args } }) as const;
const pick = (model: string, options?: Record<string, unknown>) => ({
  modelSelection: { instanceId: "codex", model, ...(options === undefined ? {} : { options }) },
});
const inWorktree = { type: "worktree" };
const search = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_search", label, arguments: args }) as const;
const update = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_update", label, arguments: args }) as const;
const interrupt = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_interrupt", label, arguments: args }) as const;

const force = (label: string, threadId: string, runId: string) =>
  ({ tool: "t3_thread_force_stop", label, arguments: { threadId, runId } }) as const;
const forceCalls = [
  force("a thread that is not there", "t-none", "run:none"),
  force("a thread without a run", "t-idle", "run:t-idle:1"),
  force("a run that is not the newest", "t-done", "run:t-done:1"),
  force("a finished run", "t-done", "run:t-done:2"),
  force("a running run", "t-running", "run:t-running:1"),
];

const report = (label: string, args: Record<string, unknown>) =>
  ({
    tool: "t3_feedback",
    label,
    arguments: {
      kind: "bug",
      subject: "t3_thread_read",
      expected: "The thread.",
      actual: "Nothing came back.",
      workaround: "",
      ...args,
    },
  }) as const;
const reportCalls = [
  report("with what no report may hold", {
    expected: "project:one, Project one and t-running stay here",
    actual: "mail a.person@example.com, key ghp_abcdefgh12345678 and /srv/deep/er/file.ts broke",
    workaround: 'read "/srv/a b/c.txt" by\nhand with 0123456789abcdef0123456789abcdef',
  }),
  report("a harness's name for a tool", { subject: "mcp__t3-code__t3_thread_list" }),
  report("a command", { subject: " t3 thread list " }),
  report("a fourth in one turn", { subject: "something else" }),
  report("one the user asked for", { userRequested: true, turns: 2 }),
];

const PROJECTS = ["one", "two"].map(
  (name) => `INSERT INTO projection_projects
      (project_id, title, workspace_root, scripts_json, created_at, updated_at)
    VALUES ('project:${name}', 'Project ${name}', '/work', '[]',
      '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')`,
);

const calls = [
  list("the caller's project", {}),
  list("everywhere", { allProjects: true, limit: 50 }),
  list("another project", { projectId: "project:two" }),
  list("a project that is not there", { projectId: "project:none" }),
  list("a page", { limit: 3 }),
  list("the next page", { limit: 3, cursor: 3 }),
  list("by title", { titleContains: "ärger" }),
  list("by status", { statuses: ["failed", "idle"] }),
  list("settled", { settled: true }),
  list("not snoozed", { snoozed: false, limit: 50 }),
  list("snoozed", { snoozed: true }),
  list("with subagents", { includeSubagents: true, limit: 50 }),
  list("archived", { archived: true }),
  read("the calling thread", {}),
  read("a finished thread", { threadId: "t-done" }),
  read("both runs", { threadId: "t-done", runLimit: 2 }),
  read("with activity", { threadId: "t-done", view: "activity", runLimit: 2 }),
  read("the newest item", { threadId: "t-done", limit: 1 }),
  read("before it", { threadId: "t-done", limit: 2, beforePosition: 4 }),
  read("after the first", { threadId: "t-done", limit: 2, afterPosition: 0 }),
  read("cut short", { threadId: "t-done", maxCharsPerItem: 100 }),
  read("one item from within", { threadId: "t-done", itemId: "item:t-done:5", textOffset: 6 }),
  read("an item that is not there", { threadId: "t-done", itemId: "item:none" }),
  read("a thread without a run", { threadId: "t-idle" }),
  read("a deleted thread", { threadId: "t-deleted" }),
  read("a thread that is not there", { threadId: "t-none" }),
  read("a link for an id", { threadId: `t3-thread://v2/${environmentId}/t-done` }),
  wait("a finished thread", { threadId: "t-done" }),
  wait("delegated work of a finished thread", {
    threadId: "t-done",
    untilDelegatedWorkSettled: true,
  }),
  wait("delegated work of its first run", {
    threadId: "t-done",
    runId: "run:t-done:1",
    untilDelegatedWorkSettled: true,
  }),
  wait("delegated work of a thread without a run", {
    threadId: "t-settled",
    untilDelegatedWorkSettled: true,
  }),
  wait("delegated work of a failed run", {
    threadId: "t-failed",
    untilDelegatedWorkSettled: true,
  }),
  wait("a run whose task is still at work", { threadId: "t-delegating" }),
  wait("work a task holds open", {
    threadId: "t-delegating",
    untilDelegatedWorkSettled: true,
    timeoutMs: 1,
  }),
  wait("delegated work of a run that goes on", {
    threadId: "t-running",
    untilDelegatedWorkSettled: true,
    timeoutMs: 1,
  }),
  wait("its first run", { threadId: "t-done", runId: "run:t-done:1" }),
  wait("a run of another thread", { threadId: "t-done", runId: "run:t-running:1" }),
  wait("a thread without a run", { threadId: "t-idle" }),
  wait("a failed run", { threadId: "t-failed" }),
  wait("a run that goes on", { threadId: "t-running", timeoutMs: 1 }),
  wait("too long", { threadId: "t-done", timeoutMs: 46000 }),
  wait("too short", { threadId: "t-done", timeoutMs: 0 }),
  wait("a thread that is not there", { threadId: "t-none" }),
  send("to an idle thread", { threadId: "t-idle", message: "Go.", clientRequestId: "one" }),
  send("the same again", { threadId: "t-idle", message: "Go.", clientRequestId: "one" }),
  send("its key for other words", { threadId: "t-idle", message: "Stop.", clientRequestId: "one" }),
  send("queued behind it", {
    threadId: "t-idle",
    message: "Then this.",
    mode: "queue",
    clientRequestId: "two",
  }),
  send("to a thread that runs", { threadId: "t-running", message: "Me.", clientRequestId: "own" }),
  send("steer with nothing to steer", {
    threadId: "t-done",
    message: "Left.",
    mode: "steer",
    clientRequestId: "three",
  }),
  send("restart with nothing to restart", {
    threadId: "t-done",
    message: "Again.",
    mode: "restart",
    clientRequestId: "four",
  }),
  send("to an archived thread", { threadId: "t-archived", message: "Hi.", clientRequestId: "five" }),
  send("to a provider's subagent", { threadId: "t-native", message: "Hi.", clientRequestId: "six" }),
  send("to a thread that is not there", { threadId: "t-none", message: "Hi." }),
  launch("plain", { message: "Look.", clientRequestId: "plain" }),
  launch("idle, with a title over two lines", {
    title: " \n  Two words  \nand more",
    projectId: "project:two",
    interactionMode: "plan",
    runtimeMode: "approval-required",
    clientRequestId: "idle",
  }),
  launch("a generated title", { message: "Look.", generateTitle: true, clientRequestId: "gen" }),
  launch("a title to generate from nothing", { message: "  ", generateTitle: true }),
  launch("a new worktree without a base", {
    message: "Go.",
    workspaceStrategy: inWorktree,
    clientRequestId: "wt",
  }),
  launch("a new worktree from a base", {
    message: "Go.",
    workspaceStrategy: { type: "worktree", baseRef: "release", startFromOrigin: false },
    clientRequestId: "wt-base",
  }),
  launch("a worktree that is not the project's", {
    message: "Go.",
    workspaceStrategy: { type: "existing_worktree", worktreePath: "/elsewhere" },
  }),
  launch("a picked model and effort", {
    message: "Go.",
    ...pick("gpt-5.4", { reasoningEffort: "high" }),
    clientRequestId: "model",
  }),
  launch("a model the provider lacks", { message: "Go.", ...pick("gpt-9") }),
  launch("an option the model lacks", { message: "Go.", ...pick("gpt-5.4", { speed: "fast" }) }),
  launch("an attachment already stored", {
    message: "Go.",
    attachments: [
      {
        type: "file",
        id: "t-done-0f8fad5b-d9cb-469f-a165-70867728950e",
        name: "a.txt",
        mimeType: "text/plain",
        sizeBytes: 1,
      },
    ],
  }),
  launch("scratch in a project", { message: "Go.", scratch: true, projectId: "project:two" }),
  launch("a project that is not there", { message: "Go.", projectId: "project:none" }),
  organize("settle another thread", { action: "settle", threadId: "t-done" }),
  organize("unsettle it", { action: "unsettle", threadId: "t-done" }),
  organize("snooze", { action: "snooze", threadId: "t-done" }),
  organize("snooze until a day", {
    action: "snooze",
    threadId: "t-failed",
    snoozedUntil: "2030-01-01T00:00:00.000Z",
  }),
  organize("wake", { action: "unsnooze", threadId: "t-done" }),
  organize("pin", { action: "pin", threadId: "t-done" }),
  organize("pin above it", { action: "pin", threadId: "t-failed" }),
  organize("unpin", { action: "unpin", threadId: "t-done" }),
  organize("mark unread", { action: "mark_unread", threadId: "t-done" }),
  organize("archive", { action: "archive", threadId: "t-done" }),
  organize("unarchive", { action: "unarchive", threadId: "t-done" }),
  organize("a thread that is not there", { action: "pin", threadId: "t-none" }),
  organize("a provider's subagent", { action: "archive", threadId: "t-native" }),
  configure("what the calling thread runs with", {}),
  configure("another thread's", { threadId: "t-failed" }),
  configure("a new model and effort", {
    threadId: "t-failed",
    modelSelection: { instanceId: "codex", model: "gpt-5.5", options: { reasoningEffort: "low" } },
  }),
  configure("what it runs with now", { threadId: "t-failed" }),
  configure("a thread that is not there", { threadId: "t-none" }),
  search("by title", { query: "flaky" }),
  search("by text", { query: "waited on a timer" }),
  search("nothing", { query: "zzzz" }),
  search("in another project", { query: "elsewhere", projectId: "project:two", limit: 5 }),
  search("by the project's name", { query: "project two", projectId: "project:two" }),
  update("a new title", {
    threadId: "t-idle",
    action: "rename",
    title: "A better name\nand more",
    clientRequestId: "up-one",
  }),
  update("a title to be made", {
    threadId: "t-done",
    action: "regenerate_title",
    clientRequestId: "up-two",
  }),
  update("a thread that is not there", { threadId: "t-none", action: "rename", title: "x" }),
  interrupt("a thread that does not run", { threadId: "t-done", clientRequestId: "int-one" }),
  interrupt("a finished run", { threadId: "t-done", runId: "run:t-done:1" }),
  interrupt("a run of another thread", { threadId: "t-done", runId: "run:t-failed:1" }),
  interrupt("a stop of a thread that does not run", {
    threadId: "t-done",
    stop: true,
    clientRequestId: "int-two",
  }),
  interrupt("a turn that starts", {
    threadId: "t-idle",
    reason: "enough",
    clientRequestId: "int-three",
  }),
  interrupt("a thread that is not there", { threadId: "t-none" }),
  organize("settle the calling thread", { action: "settle" }),
  capabilities("what may be delegated to", {}),
  capabilities("a search for models", { search: "BIG 1" }),
  capabilities("a search that names a provider", { search: "opencode" }),
  capabilities("a search that finds nothing", { search: "codex zzz" }),
];

// With Thread groups on: a thread is grouped, renamed and taken out, and new
// threads join the caller's group.
const group = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_group", label, arguments: args }) as const;
const create = (label: string, args: Record<string, unknown>) =>
  ({ tool: "create_threads", label, arguments: args }) as const;
const flask = { kind: "lucide", name: "flask-conical", color: "blue" };
const tests = { id: "tests", name: "Tests" };
const into = (threadId: string, group: unknown) => ({ threadId, action: "group", group });

const groupCalls = [
  group("an ungrouped thread", into("t-done", { ...tests, icon: flask })),
  group("the same again", into("t-done", { ...tests, icon: flask })),
  group("a new name keeps the icon", into("t-done", { id: "tests", name: " Flaky tests " })),
  group("a second member", into("t-failed", { id: "tests", name: "Flaky tests", icon: flask })),
  list("the group in a list", { titleContains: "r" }),
  read("the group of a thread", { threadId: "t-done" }),
  group("a thread of another group", into("t-done", { id: "other", name: "Other" })),
  group("no group to join", { threadId: "t-idle", action: "group" }),
  group("a monogram of two", into("t-idle", { ...tests, icon: { kind: "monogram", text: "ab", color: "red" } })),
  group("an emoji", into("t-idle", { ...tests, icon: { kind: "emoji", emoji: "🧪" } })),
  group("a monogram of three", into("t-settled", { ...tests, icon: { kind: "monogram", text: "abc", color: "red" } })),
  group("an id with a space", into("t-idle", { id: "a b", name: "Tests" })),
  group("an id too long", into("t-idle", { id: "i".repeat(65), name: "Tests" })),
  group("a name too long", into("t-idle", { id: "tests", name: "n".repeat(81) })),
  group("a name over two lines", into("t-idle", { id: "tests", name: "a\nb" })),
  group("a blank emoji", into("t-idle", { ...tests, icon: { kind: "emoji", emoji: " " } })),
  group("a blank monogram", into("t-idle", { ...tests, icon: { kind: "monogram", text: "", color: "red" } })),
  group("a monogram of punctuation", into("t-idle", { ...tests, icon: { kind: "monogram", text: "!", color: "red" } })),
  group("an icon name in capitals", into("t-idle", { ...tests, icon: { kind: "lucide", name: "Flask", color: "red" } })),
  group("an emoji with a colour", into("t-idle", { ...tests, icon: { kind: "emoji", emoji: "🧪", color: "red" } })),
  group("a side chat", into("t-side", tests)),
  group("a provider's subagent", into("t-native", tests)),
  group("an archived thread", into("t-archived", tests)),
  group("a deleted thread", into("t-deleted", tests)),
  group("a thread that is not there", into("t-none", tests)),
  group("out of the group", { threadId: "t-done", action: "ungroup" }),
  group("out of it again", { threadId: "t-done", action: "ungroup" }),
  read("a thread without a group", { threadId: "t-done" }),
  group("a group for a snoozed thread", into("t-snoozed", { id: "later", name: "Later" })),
  group("a thread that joins a sleeping group", into("t-idle", { id: "later", name: "Later" })),
  group("its old group first", { threadId: "t-idle", action: "ungroup" }),
  group("then the sleeping group", into("t-idle", { id: "later", name: "Later" })),
  list("asleep with its group", { snoozed: true }),
  // The launch service here makes no thread, so nothing joins and the caller leaves.
  launch("a launch that nothing joins", { message: "Look.", clientRequestId: "grouped" }),
  list("the caller has no group", { titleContains: "Thread t-running" }),
  // These settings give the project its own start for new worktrees.
  launch("a new worktree under the project's setting", {
    message: "Go.",
    workspaceStrategy: { type: "worktree" },
    clientRequestId: "own",
  }),
  create("two threads", {
    threads: [
      { prompt: "  Fix the build.\nThen say so. ", title: " \n Build \nmore" },
      { prompt: "Read the notes and say what is missing from them, one point after another, shortly." },
    ],
    clientRequestId: "two",
  }),
  create("the same two again", {
    threads: [
      { prompt: "Fix the build.\nThen say so.", title: "Build" },
      { prompt: "Read the notes and say what is missing from them, one point after another, shortly." },
    ],
    clientRequestId: "two",
  }),
  create("without a prompt or a title", { threads: [{}], clientRequestId: "bare" }),
  create("another model, and a narrower mode", {
    threads: [
      {
        prompt: "Plan it.",
        target: { model: "gpt-5.4", options: { reasoningEffort: "low" } },
        runtimeMode: "approval-required",
        interactionMode: "plan",
      },
      { prompt: "Do it.", runtimeMode: "inherit", interactionMode: "inherit" },
    ],
    clientRequestId: "modes",
  }),
  create("a model the provider lacks", {
    threads: [{ prompt: "Do it.", target: { model: "gpt-9" } }],
    clientRequestId: "lacks",
  }),
  create("a provider that is not there", {
    threads: [{ prompt: "Do it.", target: { providerInstanceId: "nobody" } }],
    clientRequestId: "nobody",
  }),
  create("the second of two cannot be", {
    threads: [{ prompt: "Do it." }, { prompt: "Do it.", target: { model: "gpt-9" } }],
    clientRequestId: "half",
  }),
  create("a prompt that is too long", { threads: [{ prompt: "p".repeat(120_001) }] }),
  create("a title that is too long", { threads: [{ title: "t".repeat(513) }] }),
  list("what was made", { limit: 50 }),
];

it.live(
  "talia: a wait on the caller's own task",
  () =>
    record(
      "wire/thread-waits.json",
      {},
      scope,
      [
        given("a task at work", "working"),
        given("a task that asks", "asking"),
        given("a task whose result nobody wants", "disposed"),
        given("a run of an answered task", "answered"),
        given("a later run of an answered task", "after-answer"),
        given("a later run of an open task", "follow-up"),
        given("a task that ended", "finished"),
        wait("another thread's task", { threadId: "t-elsewhere", timeoutMs: 1 }),
        ofRun("a run that restarts cut twice", "restarted", 1),
        ofRun("the second of them", "restarted", 2),
        ofRun("the last run", "restarted", 4),
        ofRun("the work of a run that restarts cut", "restarted", 1, work),
        given("the thread of a run that goes on", "restarting"),
        ofRun("a run that goes on", "restarting", 1),
        ofRun("the work of a run that goes on", "restarting", 1, work),
        ofRun("a run whose message was sent now", "sent-now", 2),
        ofRun("the work of a run whose message was sent now", "sent-now", 2, work),
      ],
      [...seed, ...waitSeed],
    ),
  120_000,
);

it.live(
  "talia: the queue",
  () => record("wire/thread-queue.json", {}, scope, queueCalls, [...seed, ...queueSeed]),
  120_000,
);

// The launches upstream's handler asked its service for.
const launches: Array<unknown> = [];
const launchService = Layer.mock(ThreadLaunch.ThreadLaunchService)({
  checkWorktreeBase: () => Effect.void,
  launch: (input) => {
    launches.push(input);
    return Effect.succeed({
      threadId: input.threadId,
      projection: {
        thread: {
          id: input.threadId,
          title: input.title,
          projectId: input.projectId,
          modelSelection: input.modelSelection,
        },
        runs:
          input.initialMessage === undefined
            ? []
            : [{ id: "run:launched", userMessageId: input.initialMessage.messageId, status: "preparing" }],
        messages: [],
      },
      resumed: false,
    } as never);
  },
});
const effort = {
  type: "select",
  id: "reasoningEffort",
  label: "Reasoning",
  options: [
    { id: "low", label: "Low" },
    { id: "high", label: "High" },
  ],
};
const providers = [
  {
    instanceId: "codex",
    driver: "codex",
    enabled: true,
    installed: true,
    version: null,
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt: "2026-01-01T00:00:00.000Z",
    models: [
      {
        slug: "gpt-5.4",
        name: "GPT-5.4",
        isCustom: false,
        capabilities: { optionDescriptors: [effort] },
      },
    ],
    slashCommands: [],
    skills: [],
  },
  {
    // A large catalog of a driver nothing here can run a child on.
    instanceId: "opencode",
    driver: "opencode",
    displayName: "Open Code",
    enabled: true,
    installed: true,
    version: null,
    status: "error",
    message: "It did not answer.",
    auth: { status: "unauthenticated" },
    checkedAt: "2026-01-01T00:00:00.000Z",
    supportedRuntimeModes: ["approval-required", "full-access"],
    models: [
      { slug: "big-old", name: "Big Old", isCustom: false, isLegacy: true, capabilities: null },
      ...Array.from({ length: 11 }, (_, index) => ({
        slug: `big-${index}`,
        name: `big-${index}`,
        isCustom: false,
        capabilities: null,
      })),
      {
        slug: "mine",
        name: "My Model",
        isCustom: true,
        capabilities: {
          optionDescriptors: [
            { type: "boolean", id: "fast", label: "Fast", currentValue: true },
            {
              type: "select",
              id: "effort",
              label: "Effort",
              options: [
                { id: "low", label: "Low" },
                { id: "high", label: "High", isDefault: true },
              ],
            },
          ],
        },
      },
    ],
    slashCommands: [],
    skills: [],
  },
];
/** What the provider list says. A recording with accounts of its own sets it. */
let accounts: ReadonlyArray<unknown> = providers;
const launchLayers = Layer.mergeAll(
  launchService,
  Layer.mock(ProviderRegistry)({
    getProviders: Effect.suspend(() => Effect.succeed(accounts as never)),
    refreshWorkspaceSnapshot: () => Effect.succeed(providers as never),
    refreshInstance: () => Effect.succeed(providers as never),
  }),
  Layer.mock(GitVcsDriver)({
    resolvePrimaryRemoteName: () => Effect.succeed("origin"),
    resolveDefaultBranchName: () => Effect.succeed("main"),
    listWorktreePaths: () => Effect.succeed(["/work"]),
  }),
);

const projects = Layer.mock(ProjectService)({
  workspaceScanDirectory: (cwd) => Effect.succeed(cwd),
  getById: (id) =>
    Effect.succeed(
      id === "project:one" || id === "project:two" || id === "project:scratch"
        ? Option.some({ id, title: String(id), workspaceRoot: "/work" } as never)
        : Option.none(),
    ),
});

const workflowAt = "2026-01-01T00:00:00.000Z";
const workflowRun = (runId: string) => ({
  runId,
  workflow: "nightly",
  version: 1,
  title: `Nightly ${runId}`,
  status: "completed" as const,
  detail: null,
  result: { ok: true },
  pauses: 0,
  retired: false,
  resumesAt: null,
  parentRunId: null,
  parentStep: null,
  startedAt: workflowAt,
  updatedAt: workflowAt,
  endedAt: workflowAt,
});
const workflowRuns = ["wf:3", "wf:2", "wf:1"].map(workflowRun);
const workflowDetail = (runId: string) => ({
  run: workflowRun(runId),
  references: [],
  questions: [],
  steps: [
    {
      name: "fetch",
      kind: "step" as const,
      status: "completed" as const,
      attempts: 1,
      detail: null,
      threadId: null,
      environmentId: null,
      result: 3,
      said: null,
      startedAt: workflowAt,
      endedAt: workflowAt,
    },
  ],
});
const workflowQuestions = [
  {
    runId: "wf:1",
    name: "go",
    request: { title: "Go?", choices: ["yes"] },
    kind: "release",
    askedAt: workflowAt,
    thread: null,
  },
  { runId: "wf:2", name: "why", request: "Why?", askedAt: workflowAt, thread: null },
];
const workflowHooks = [{ workflow: "nightly", name: "push", path: "/api/hooks/wf-nightly.push/x" }];
/** Kept beside the launches, as what a call asked of a service. */
const ask = <A>(what: ReadonlyArray<unknown>, answer: Effect.Effect<A, any>) => {
  launches.push(what);
  return answer;
};
const workflowService = Layer.mock(Workflows.Workflows)({
  list: (filter) => ask(["list", filter ?? {}], Effect.succeed(workflowRuns.slice(0, filter?.limit))),
  get: (runId) =>
    ask(
      ["get", runId],
      runId === "wf:none"
        ? Effect.fail(new Workflows.WorkflowRunNotFoundError({ runId }))
        : Effect.succeed(workflowDetail(runId)),
    ),
  questions: Effect.suspend(() => ask(["questions"], Effect.succeed(workflowQuestions))),
  hooks: Effect.suspend(() => ask(["hooks"], Effect.succeed(workflowHooks))),
  start: (name, input, options) =>
    ask(
      ["start", name, input, options?.idempotencyKey],
      name === "nobody"
        ? Effect.fail(new Workflows.WorkflowInputError({ problem: "Nothing is called nobody." }))
        : Effect.succeed({ runId: "wf:started" }),
    ),
  resume: (runId) => ask(["resume", runId], Effect.void),
  cancel: (runId, reason) => ask(["cancel", runId, reason ?? null], Effect.void),
  stored: (prefix) => ask(["stored", prefix], Effect.succeed([{ key: `${prefix}a`, value: 1 }])),
  storeSet: (key, value) => ask(["store", key, value], Effect.void),
  storeDelete: (key) => ask(["store", key, null], Effect.void),
  signal: (address, value, options) =>
    ask(
      [
        "signal",
        address,
        value,
        /^[0-9a-f-]{36}$/.test(options.id) ? "<new>" : options.id,
        options.answeredBy ?? null,
      ],
      Effect.succeed(
        "channel" in address
          ? ("buffered" as const)
          : address.wait === "again"
            ? ("already_delivered" as const)
            : ("delivered" as const),
      ),
    ),
  withdraw: (runId, wait, options) =>
    ask(
      ["withdraw", runId, wait, options.by, options.reason ?? null],
      runId === "wf:none"
        ? Effect.fail(new Workflows.WorkflowRunNotFoundError({ runId }))
        : Effect.succeed(wait === "shut" ? ("not_open" as const) : ("withdrawn" as const)),
    ),
});

const scratchFolders = Layer.mock(ManagedProjectFolders.ManagedProjectFolders)({
  ensureScratchProject: Effect.suspend(() =>
    ask(["scratch"], Effect.succeed({ projectId: ProjectId.make("project:scratch") })),
  ),
});

// Upstream's test registry has no instance settings, so none of its instances is ever off.
const registryWithOff = (
  adapters: ReadonlyArray<ProviderAdapter.ProviderAdapter["Service"]>,
  off: ReadonlyArray<string>,
) => {
  const get = (id: string) => {
    const adapter = adapters.find((one) => one.instanceId === id);
    return adapter === undefined
      ? Effect.die(`no adapter ${id}`)
      : Effect.succeed(adapter);
  };
  return Layer.succeed(
    ProviderAdapterRegistry.ProviderAdapterRegistryV2,
    ProviderAdapterRegistry.ProviderAdapterRegistryV2.of({
      get,
      list: () => Effect.succeed(adapters.map((one) => one.instanceId)),
      getMetadata: (id) =>
        Effect.gen(function* () {
          const adapter = yield* get(id);
          return {
            driver: adapter.driver,
            continuationKey: `${adapter.driver}:instance:${id}`,
            enabled: !off.includes(id),
            capabilities: CodexProviderCapabilities,
          };
        }),
    }),
  );
};

const services = (
  settings: Parameters<typeof ServerSettings.layerTest>[0] = {},
  adapters: ReadonlyArray<ProviderAdapter.ProviderAdapter["Service"]> = [stubAdapter],
  /** Instances that are switched off. */
  off: ReadonlyArray<string> = [],
) => {
  const layerDb = SqlitePersistence.layerMemory;
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-threads" },
    off.length === 0
      ? ProviderAdapterRegistry.layerFromAdapters(adapters)
      : registryWithOff(adapters, off),
    // The engine reads these settings; the layer below is for everything above it.
    { databaseLayer: layerDb, runEffectWorker: false, settings },
  );
  const layerThreads = ThreadManagementService.layer.pipe(
    Layer.provideMerge(layerCore),
    Layer.provide(
      LegacyV1ThreadImporter.layer.pipe(Layer.provide(layerCore), Layer.provide(layerDb)),
    ),
    Layer.provide(CommandReceiptStore.layer.pipe(Layer.provide(layerDb))),
    Layer.provideMerge(ServerSettings.layerTest(settings)),
  );
  return Layer.mergeAll(
    NodeCrypto.layer,
    ThreadSearch.layer.pipe(Layer.provide(layerDb)),
    ThreadMetadataMcpService.layer.pipe(
      Layer.provide(layerThreads),
      Layer.provide(NodeCrypto.layer),
    ),
    layerDb,
    layerCore,
    layerProjection,
    layerThreads,
    projects,
    launchLayers,
    workflowService,
    scratchFolders,
    Layer.succeed(HistoryReads, null),
    // No environment is linked.
    Layer.mock(PeerLinks)({ get: () => Effect.succeed(Option.none()) }),
  );
};

const record = (
  file: string,
  settings: Parameters<typeof ServerSettings.layerTest>[0],
  caller: McpInvocationContext.McpInvocationScope,
  calls: ReadonlyArray<{
    readonly tool: string;
    readonly label: string;
    readonly arguments: Record<string, unknown>;
    /** The access of the link that calls; the thread's agent without it. */
    readonly as?: (typeof levels)[number];
    /** How long the call may wait before it is recorded as one that waits. */
    readonly limitMs?: number;
  }>,
  seeded: ReadonlyArray<OrchestrationV2DomainEvent> = seed,
  adapters?: ReadonlyArray<ProviderAdapter.ProviderAdapter["Service"]>,
  /** Instances that are switched off, and rows the store holds beside the threads. */
  extra: {
    readonly off?: ReadonlyArray<string>;
    readonly rows?: ReadonlyArray<string>;
    /** What the provider list says, when it is not the usual one. */
    readonly providers?: typeof providers;
  } = {},
) =>
    Effect.gen(function* () {
      const base = services(settings, adapters, extra.off);
      // The theme tools get upstream's own service, over a folder of its own.
      const config = ServerConfig.layerTest(process.cwd(), { prefix: "talia-themes-" }).pipe(
        Layer.provide(NodeServices.layer),
      );
      const themes = EnvironmentTheme.layer.pipe(
        Layer.provideMerge(config),
        Layer.provide(base),
        Layer.provide(NodeServices.layer),
      );
      // Upstream's own store of reports, with telemetry off.
      const feedback = FeedbackStore.layer.pipe(
        Layer.provide(base),
        Layer.provide(
          Layer.succeed(
            Analytics.AnalyticsService,
            Analytics.AnalyticsService.of({
              record: () => Effect.succeed(false),
              flush: Effect.void,
              recordOwners: () => Effect.void,
            }),
          ),
        ),
        Layer.provide(Providers.layerEmpty),
        Layer.provide(NodeServices.layer),
      );
      const real = yield* Layer.build(
        file.startsWith("wire/feedback-")
          ? Layer.mergeAll(
              base,
              feedback,
              Providers.layerEmpty,
              ToolFailures.layer,
              NodeCrypto.layerSecureRandom,
            )
          : file.startsWith("wire/theme-")
          ? Layer.mergeAll(base, themes)
          : file.startsWith("wire/attachment-")
            ? Layer.mergeAll(
                base,
                config,
                NodeCrypto.layerDigest,
                NodeCrypto.layerSecureRandom,
                DocumentText.layer.pipe(Layer.provide(config), Layer.provide(NodeServices.layer)),
              )
            : base,
      );
      const mocked = yield* Layer.build(toolHandlerServices);
      // The real services win over the mocks of the same kind.
      const merged = Context.merge(mocked, real);
      const listed = extra.providers;
      const context =
        listed === undefined
          ? merged
          : Context.merge(
              merged,
              yield* Layer.build(
                Layer.mock(ProviderRegistry)({
                  getProviders: Effect.succeed(listed as never),
                }),
              ),
            );
      if (file.startsWith("wire/attachment-")) {
        const folder = Context.get(context, ServerConfig.ServerConfig).attachmentsDir;
        NodeFS.mkdirSync(folder, { recursive: true });
        for (const one of uploads) NodeFS.writeFileSync(NodePath.join(folder, one.file), one.text);
      }
      const projections = Context.get(context, ProjectionStore.ProjectionStoreV2);
      for (const one of seeded) yield* projections.apply(one);
      // Search reads the project's name beside each thread's.
      const sql = Context.get(context, SqlClient.SqlClient);
      const rows = [...PROJECTS, ...(extra.rows ?? [])];
      for (const statement of rows) yield* sql.unsafe(statement);

      const registry = Layer.mock(McpSessionRegistry.McpSessionRegistry)({
        resolve: (presented) => Effect.succeed(presented === "tokentalia" ? caller : undefined),
      });
      const server = McpHttpServer.layer.pipe(
        Layer.provide(registry),
        Layer.provide(
          Layer.succeed(McpHttpServer.McpClientAuthenticator, {
            authenticate: (request) => {
              const bearerOf = (token: string) =>
                request.headers.authorization === `Bearer ${token}`;
              const link = levels.find((one) => bearerOf(linkTokenOf(one)));
              const outside = levels.find((one) => bearerOf(outsideTokenOf(one)));
              return Effect.succeed(
                link !== undefined
                  ? clientScope(environmentId, link)
                  : outside === undefined
                    ? undefined
                    : clientScope(environmentId, outside, false),
              );
            },
          }),
        ),
        Layer.provide(Layer.succeedContext(context)),
      );
      yield* HttpRouter.serve(server, {
        disableListenLog: true,
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);

      const http = yield* HttpClient.HttpClient;
      let nextId = 1;
      const post = (body: unknown, session?: string, token = "tokentalia") =>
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
        const tokenFor = "outside" in given ? outsideTokenOf : linkTokenOf;
        const token = given.as === undefined ? undefined : tokenFor(given.as);
        const opened = yield* post(
          {
          jsonrpc: "2.0",
          id: nextId++,
          method: "initialize",
          params: {
            protocolVersion: "2025-06-18",
            capabilities: {},
            clientInfo: { name: "talia-recorder", version: "1.0.0" },
          },
          },
          undefined,
          token,
        );
        const session = opened.headers["mcp-session-id"];
        const answered = yield* post(
          {
            jsonrpc: "2.0",
            id: nextId++,
            method: "tools/call",
            params: { name: given.tool, arguments: given.arguments },
          },
          session,
          token,
        ).pipe(Effect.timeoutOption(given.limitMs ?? 100_000));
        if (Option.isNone(answered)) {
          recorded.push({ ...given, waited: true });
          continue;
        }
        const answer = answered.value;
        const parsed = parseBody(answer.headers["content-type"], yield* answer.text);
        const body = parsed.value as { readonly result?: unknown; readonly error?: unknown };
        if (given.as !== undefined) {
          // Only whether the link may is of interest, and how it is refused.
          launches.splice(0);
          const result = body.result as {
            readonly isError?: boolean;
            readonly content: ReadonlyArray<{ readonly text?: string }>;
          };
          const failed = result?.isError === true ? (result.content[0]?.text ?? "") : undefined;
          recorded.push({
            ...given,
            answer:
              body.error !== undefined
                ? { notRun: (body.error as { readonly message: string }).message }
                : failed === undefined
                  ? "ok"
                  : failed.endsWith("internal server error.")
                    ? "reached a service that is only a mock"
                    : { failed },
          });
          continue;
        }
        const asked = launches.splice(0).map((one) => JSON.parse(JSON.stringify(one)));
        recorded.push({
          ...given,
          ...(asked.length === 0 ? {} : { launched: asked }),
          ...(body.error === undefined ? { result: body.result } : { error: body.error }),
        });
      }
      const encode = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2DomainEvent));
      writeJson(file, {
        ...header(),
        environmentId,
        ...(file.startsWith("wire/attachment-") ? { uploads } : {}),
        ...(adapters === undefined
          ? {}
          : { adapters: adapters.map((one) => one.instanceId).filter((one) => one !== instanceId) }),
        ...(file.startsWith("wire/theme-")
          ? { themesDir: Context.get(context, ServerConfig.ServerConfig).environmentThemesDir }
          : {}),
        ...(caller.thread === undefined || caller.thread.threadId === "t-running"
          ? {}
          : { caller: caller.thread.threadId }),
        ...(caller.client === undefined
          ? {}
          : { client: `${caller.client.linked ? "link" : "client"}-${caller.client.access}` }),
        // These replay with the settings they were recorded with.
        ...(file.startsWith("wire/thread-starts") ? { settings } : {}),
        ...(file.startsWith("wire/workflow-")
          ? {
              workflows: {
                runs: workflowRuns,
                detail: workflowDetail("wf"),
                questions: workflowQuestions,
                hooks: workflowHooks,
              },
            }
          : {}),
        providers: extra.providers ?? accounts,
        seed: seeded.map((one) => encode(one)),
        ...(extra.off === undefined ? {} : { off: extra.off }),
        projects: rows,
        calls: recorded,
      });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest));

it.live("talia: threads", () => record("wire/thread-tools.json", {}, scope, calls), 120_000);

it.live(
  "talia: thread groups",
  () =>
    record(
      "wire/thread-groups.json",
      {
        threadGroupsEnabled: true,
        projectSettingsOverrides: { "project:one": { newWorktreesStartFromOrigin: false } },
      },
      { ...scope, threadGroups: true },
      groupCalls,
      [...seed, rootNode],
    ),
  120_000,
);

// Every tool, for links of every access.
const linkedFrom = seed.length;
for (const level of levels) {
  thread(`t-of-${level}`, 10, {
    runtimeMode: level === "read-only" ? "approval-required" : level,
    linkOrigin: { sessionId: `session-${level}`, label: labelOf(level), access: level },
  });
}
thread("t-users-narrow", 9, { runtimeMode: "approval-required" });
thread("t-users-broad", 8);
const linkedSeed = seed.splice(linkedFrom);

it.live(
  "talia: linked environments",
  () =>
    record(
      "wire/linked-callers.json",
      { threadGroupsEnabled: true, agentFeedback: { mode: "auto" } } as never,
      scope,
      linkedCalls,
      linkedSeed,
    ),
  300_000,
);

// The tools that act beside a thread's own messages. Their seed is apart, so
// that the other recordings stay as they are.
const toolsFrom = seed.length;
const claudeWorkflow = (name: string, over: Record<string, unknown> = {}) =>
  event(
    "subagent.updated",
    "t-running",
    {
      id: NodeId.make(`node:t-running:${name}`),
      threadId: ThreadId.make("t-running"),
      runId: RunId.make("run:t-running:1"),
      parentNodeId: NodeId.make("node:t-running:1"),
      origin: "provider_native",
      createdBy: "agent",
      driver,
      providerInstanceId: instanceId,
      providerThreadId: null,
      childThreadId: null,
      nativeTaskRef: { driver, nativeId: "task-1", strength: "strong" },
      prompt: "Fan out.",
      title: null,
      model: null,
      status: "running",
      result: null,
      workflow: { phases: [], agents: [] },
      startedAt: at(8),
      completedAt: null,
      updatedAt: at(8),
      ...over,
    },
    8,
  );
claudeWorkflow("orphan");
claudeWorkflow("ours", { origin: "app_owned" });
claudeWorkflow("claude", { driver: ProviderDriverKind.make("claudeAgent") });
claudeWorkflow("ended", { status: "completed", completedAt: at(9) });
const toolSeed = seed.splice(toolsFrom);

const stopWorkflow = (label: string, threadId: string, subagentId: string) => ({
  tool: "t3_workflow_stop",
  label,
  arguments: { threadId, subagentId },
});
const toolCalls = [
  stopWorkflow("a task that is no workflow", "t-delegating", "node:t-delegating:task"),
  stopWorkflow("another provider's workflow", "t-running", "node:t-running:orphan"),
  stopWorkflow("a workflow with no session", "t-running", "node:t-running:claude"),
  stopWorkflow("a workflow the server runs", "t-running", "node:t-running:ours"),
  stopWorkflow("a workflow that ended", "t-running", "node:t-running:ended"),
  stopWorkflow("a thread that is not there", "t-none", "node:t-running:orphan"),
];

it.live(
  "talia: the agents' other tools",
  () => record("wire/agent-tools.json", {}, scope, toolCalls, [...seed, ...toolSeed]),
  120_000,
);

// Results asked for under a schema. The seed is apart, so that the other
// recordings stay as they are.
const answerSchema = {
  type: "object",
  properties: { answer: { type: "integer" }, note: { type: "string" } },
  required: ["answer"],
  additionalProperties: false,
};
const outputFrom = seed.length;
thread("t-owing", 8);
run("t-owing", 1, "completed", 5, { outputSchema: answerSchema });
run("t-owing", 2, "running", 7);
thread("t-forgot", 8);
run("t-forgot", 1, "completed", 4, { outputSchema: answerSchema });
run("t-forgot", 2, "completed", 5, { freshContext: true });
run("t-forgot", 3, "running", 7);
thread("t-owed", 8);
run("t-owed", 1, "completed", 5, { outputSchema: answerSchema });
const owedSeed = seed.splice(outputFrom);
// The caller's run, asked for a result.
run("t-running", 1, "running", 50, { outputSchema: answerSchema });
const askedSeed = seed.splice(outputFrom);

const submit = (label: string, json: string) =>
  ({ tool: "t3_submit_output", label, arguments: { json } }) as const;
const forOutput = (threadId: string, over: Record<string, unknown> = {}) =>
  wait(`the result of ${threadId}`, { threadId, timeoutMs: 1, untilOutput: true, ...over });
const asks = (label: string, args: Record<string, unknown>) =>
  send(label, { message: "Count the files.", outputSchema: answerSchema, ...args });
const askedCalls = [
  submit("not JSON", "{nope"),
  submit("nothing of it", "{}"),
  submit("of another shape", '{"answer":"1","extra":true}'),
  submit("a result", '{"note":"two","answer":1}'),
  forOutput("t-running"),
  submit("another instead", '{"answer":2}'),
  forOutput("t-running"),
  asks("asked of an idle thread", { threadId: "t-idle", clientRequestId: "ask-one" }),
  forOutput("t-idle"),
  asks("a steer that asks", { threadId: "t-owing", mode: "steer", clientRequestId: "ask-two" }),
  asks("under no usable schema", { threadId: "t-idle", outputSchema: { $ref: "#/$defs/Missing" } }),
  asks("asked of a command", { threadId: "t-idle", message: "/compact" }),
  asks("asked of an archived thread", {
    threadId: "t-archived",
    outputSchema: { $ref: "#/$defs/Missing" },
  }),
  launch("a result without a message", { outputSchema: answerSchema }),
  launch("a result of a blank message", { message: "  ", outputSchema: answerSchema }),
  launch("a result under no usable schema", {
    message: "Go.",
    outputSchema: { $ref: "#/$defs/Missing" },
  }),
  launch("a launch that asks", {
    message: "Count.",
    outputSchema: answerSchema,
    clientRequestId: "asks",
  }),
  wait("an owed result, not waited for", { threadId: "t-owed", timeoutMs: 1 }),
  forOutput("t-owed"),
];

it.live(
  "talia: a result under a schema",
  () =>
    record("wire/output-tools.json", {}, scope, askedCalls, [...seed, ...owedSeed, ...askedSeed]),
  120_000,
);

const calling = (threadId: string) => ({
  ...scope,
  thread: { ...scope.thread!, threadId: ThreadId.make(threadId) },
});

it.live(
  "talia: a result a later turn hands in",
  () =>
    record(
      "wire/output-owed.json",
      {},
      calling("t-owing"),
      [submit("what was owed", '{"answer":3}'), forOutput("t-owing", { runId: "run:t-owing:1" })],
      [...seed, ...owedSeed],
    ),
  120_000,
);

it.live(
  "talia: a result the conversation no longer reaches",
  () =>
    record(
      "wire/output-forgotten.json",
      {},
      calling("t-forgot"),
      [submit("after a fresh start", '{"answer":3}')],
      [...seed, ...owedSeed],
    ),
  120_000,
);

it.live(
  "talia: a result nobody asked for",
  () => record("wire/output-not-asked.json", {}, scope, [submit("unasked", "1")], seed),
  120_000,
);

// The workflow tool, which only clients from outside a thread are listed.
const workflow = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_workflow", label, arguments: args }) as const;
const changes = [
  workflow("start", { action: "start", workflow: "nightly", idempotencyKey: "one" }),
  workflow("hooks", { action: "hooks" }),
  workflow("keep a value", { action: "store_set", key: "flags/on", value: true }),
  workflow("cancel", { action: "cancel", runId: "wf:1" }),
  workflow("signal", { action: "signal", runId: "wf:1", wait: "go", value: { choice: "yes" } }),
  workflow("withdraw", { action: "withdraw", runId: "wf:1", wait: "go" }),
];
const workflowCalls = [
  workflow("every run", { action: "list" }),
  workflow("some runs", { action: "list", status: "paused", tag: "a tag ", subject: "t-running" }),
  workflow("a page", { action: "list", limit: 2 }),
  workflow("the last page", { action: "list", limit: 5 }),
  workflow("after a run", { action: "list", before: "wf:2" }),
  workflow("one run", { action: "read", runId: "wf:1" }),
  workflow("one run with spaces around its id", { action: "read", runId: " wf:1 " }),
  workflow("a run that is not there", { action: "read", runId: "wf:none" }),
  workflow("which run", { action: "read" }),
  workflow("a blank run", { action: "read", runId: "  " }),
  workflow("a blank tag", { action: "list", tag: "  " }),
  workflow("too many", { action: "list", limit: 501 }),
  workflow("questions", { action: "questions" }),
  workflow("questions of a kind", { action: "questions", kind: "release" }),
  workflow("what is kept", { action: "store" }),
  workflow("what is kept under a prefix", { action: "store", key: "flags/" }),
  ...changes,
  workflow("start with an input", {
    action: "start",
    workflow: " nightly ",
    idempotencyKey: "two",
    input: { at: [1, "two"] },
  }),
  workflow("start nothing", { action: "start", idempotencyKey: "one" }),
  workflow("start without a key", { action: "start", workflow: "nightly" }),
  workflow("start what is not there", {
    action: "start",
    workflow: "nobody",
    idempotencyKey: "one",
  }),
  workflow("a signal without a value", { action: "signal", runId: "wf:1", wait: "go" }),
  workflow("a signal to both", {
    action: "signal",
    value: 1,
    runId: "wf:1",
    workflow: "nightly",
  }),
  workflow("a signal to half of one", { action: "signal", value: 1, runId: "wf:1" }),
  workflow("a signal to nobody", { action: "signal", value: 1 }),
  workflow("a signal to a channel", {
    action: "signal",
    workflow: " nightly ",
    channel: " push ",
    value: null,
    signalId: " one ",
  }),
  workflow("a signal sent again", {
    action: "signal",
    runId: " wf:1 ",
    wait: "again",
    value: true,
    signalId: "one",
  }),
  workflow("a blank signal id", { action: "signal", runId: "wf:1", wait: "go", value: 1, signalId: " " }),
  workflow("withdraw with a reason", {
    action: "withdraw",
    runId: "wf:1",
    wait: " go ",
    reason: "not needed",
  }),
  workflow("withdraw what is closed", { action: "withdraw", runId: "wf:1", wait: "shut" }),
  workflow("withdraw from a run that is not there", {
    action: "withdraw",
    runId: "wf:none",
    wait: "go",
  }),
  workflow("withdraw from which run", { action: "withdraw", wait: "go" }),
  workflow("withdraw which question", { action: "withdraw", runId: "wf:1" }),
  workflow("keep a value without a key", { action: "store_set", value: 1 }),
  workflow("keep no value", { action: "store_set", key: "flags/on" }),
  workflow("remove a value", { action: "store_delete", key: "flags/on" }),
  workflow("remove which value", { action: "store_delete" }),
  workflow("resume", { action: "resume", runId: "wf:1" }),
  workflow("resume which run", { action: "resume" }),
  workflow("cancel with a reason", { action: "cancel", runId: "wf:1", reason: "enough" }),
  workflow("cancel which run", { action: "cancel" }),
];
const client = (level: (typeof levels)[number], linked: boolean) =>
  clientScope(environmentId, level, linked) as McpInvocationContext.McpThreadInvocationScope;
const workflowCallers: ReadonlyArray<
  readonly [string, (typeof levels)[number], boolean, ReadonlyArray<(typeof changes)[number]>]
> = [
  ["tools", "full-access", false, workflowCalls],
  ["auto", "auto", false, [workflow("every run", { action: "list" }), ...changes]],
  ["read-only", "read-only", false, [workflow("every run", { action: "list" }), ...changes]],
  ["linked", "full-access", true, changes],
  ["linked-narrow", "auto", true, [workflow("every run", { action: "list" }), ...changes]],
];
for (const [name, level, linked, asked] of workflowCallers) {
  it.live(
    `talia: workflow runs, ${name}`,
    () => record(`wire/workflow-${name}.json`, {}, client(level, linked), asked, []),
    120_000,
  );
}

const themeSet = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_theme_set", label, arguments: args }) as const;
const themeRead = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_theme_read", label, arguments: args }) as const;
const deep = {
  name: " Deep sea ",
  appearance: "dark",
  canvas: "#001122",
  accent: "#36f",
  css: ".x{color:red}",
};
const rows = {
  top: ["title:wrap", "spacer", "time"],
  middle: [],
  bottom: ["projectIcon", "projectName", "environment:compact", "branch", "terminals"],
  hidden: ["pullRequest", "issues", "agents", "subagents"],
  keep: ["middle", "bottom"],
};
const themeCalls = [
  themeRead("nothing published", {}),
  themeSet("nothing to do", {}),
  themeSet("a theme without an id", { theme: deep, appearance: "dark" }),
  themeSet("a layout that lacks items", { sidebarRowLayout: { top: ["title"] } }),
  themeSet("publish", { themeId: "deep-sea", theme: deep }),
  themeRead("with its file", { themeId: "deep-sea" }),
  themeSet("css that loads files", {
    themeId: "deep-sea",
    theme: { ...deep, css: "@import 'a.css';" },
  }),
  themeSet("no colors", { themeId: "bare", theme: { name: "Bare", appearance: "light" } }),
  themeSet("a built-in name", { themeId: "ocean", theme: deep }),
  themeSet("an unknown theme", { themeId: "nope" }),
  themeSet("a built-in and a mode", { themeId: "ocean", appearance: "light" }),
  themeRead("on the built-in", {}),
  themeSet("the stock theme", { themeId: "t3-code" }),
  themeSet("a mode", { appearance: "system" }),
  themeSet("rows", { sidebarRowLayout: rows }),
  themeRead("after them", {}),
  themeSet("the stock rows", { sidebarRowLayout: {} }),
  themeRead("the rows written out", {}),
  themeRead("a theme that is not published", { themeId: "nope" }),
];

it.live(
  "talia: feedback",
  () => record("wire/feedback-tools.json", { agentFeedback: { mode: "auto" } }, scope, reportCalls),
  120_000,
);
it.live(
  "talia: feedback when asked only",
  () =>
    record("wire/feedback-on-request.json", { agentFeedback: { mode: "on-request" } }, scope, [
      report("nobody asked", {}),
    ]),
  120_000,
);
it.live(
  "talia: force stop",
  () => record("wire/force-stop.json", {}, clientScope(environmentId, "full-access", false), forceCalls),
  120_000,
);
it.live(
  "talia: force stop by an agent",
  () => record("wire/force-stop-agent.json", {}, scope, [force("an agent", "t-done", "run:t-done:2")]),
  120_000,
);
it.live("talia: themes", () => record("wire/theme-tools.json", {}, scope, themeCalls), 120_000);

// Files that were uploaded and wait for a send.
const upload = (end: string) => `pending-00000000-0000-4000-8000-00000000000${end}-txt`;
const uploads = ["1", "2", "3"].map((end) => ({ file: `${upload(end)}.txt`, text: "hello" }));
const attached = (id: string, sizeBytes = 5) => ({
  type: "file",
  id,
  name: "a.txt",
  mimeType: "text/plain",
  sizeBytes,
});
const attach = (label: string, args: Record<string, unknown>) =>
  ({ tool: "t3_thread_send_attachments", label, arguments: args }) as const;
const first = { threadId: "t-done", message: "Look.", clientRequestId: "files-1" };
const attachCalls = [
  attach("to a finished thread", { ...first, attachments: [attached(upload("1"))] }),
  attach("the same call again", { ...first, attachments: [attached(upload("1"))] }),
  attach("another message under its key", {
    ...first,
    message: "Look again.",
    attachments: [attached(upload("1"))],
  }),
  attach("a file of another thread", {
    threadId: "t-done",
    attachments: [attached("t-failed-00000000-0000-4000-8000-000000000009-txt")],
  }),
  attach("a size that does not match", {
    threadId: "t-done",
    attachments: [attached(upload("2"), 99)],
  }),
  attach("a thread that is not there", {
    threadId: "t-none",
    attachments: [attached(upload("2"))],
  }),
  attach("to its own thread", { attachments: [attached(upload("3"))] }),
];

it.live(
  "talia: attachments",
  () => record("wire/attachment-tools.json", {}, scope, attachCalls),
  120_000,
);

// Another provider instance, which `t3_thread_configure` can switch a thread to.
const other = ProviderInstanceId.make("opencode");
const switching = [
  configure("another provider", {
    threadId: "t-failed",
    modelSelection: { instanceId: "opencode", model: "mine" },
  }),
  configure("what it runs with after the switch", { threadId: "t-failed" }),
  configure("an option of the new provider", {
    threadId: "t-done",
    modelSelection: { instanceId: "opencode", model: "mine", options: { effort: "low" } },
  }),
  configure("another provider while a turn runs", {
    modelSelection: { instanceId: "opencode", model: "mine" },
  }),
  configure("a provider that is not there", {
    threadId: "t-done",
    modelSelection: { instanceId: "nobody", model: "x" },
  }),
  launch("in a scratch folder", { message: "Go.", scratch: true, clientRequestId: "scratch-1" }),
  launch("scratch with a workspace", {
    message: "Go.",
    scratch: true,
    workspaceStrategy: { type: "root" },
  }),
];

it.live(
  "talia: a switched provider and a scratch folder",
  () =>
    record("wire/configure-tools.json", {}, scope, switching, seed, [
      stubAdapter,
      { ...stubAdapter, instanceId: other },
    ]),
  120_000,
);

// A client outside a thread names no model, so a new thread starts on the project's
// default, or on the fallback while the default's account is used up.
const account = (instanceId: string, driver: string, model: string, usedPercent: number) => ({
  instanceId,
  driver,
  enabled: true,
  installed: true,
  version: null,
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "2026-01-01T00:00:00.000Z",
  models: [{ slug: model, name: model, isCustom: false, capabilities: null }],
  slashCommands: [],
  skills: [],
  usageLimits: {
    checkedAt: "2026-01-01T00:00:00.000Z",
    windows: [
      {
        id: "five_hour",
        kind: "session",
        label: "5h",
        usedPercent,
        resetsAt: "2099-01-01T00:00:00.000Z",
      },
    ],
  },
});
const own = (instanceId: string) => ({ defaultModelSelection: { instanceId, model: "claude-x" } });
const startingSettings = {
  defaultModelSelection: { instanceId: "claudeAgent", model: "claude-x" },
  fallbackModelSelection: { instanceId: "codex", model: "gpt-5.4" },
  providerInstances: { claude_work: { driver: "claudeAgent" } },
};
const recordStarts = (
  file: string,
  codexUsed: number,
  settings: Parameters<typeof ServerSettings.layerTest>[0],
) =>
  Effect.suspend(() => {
    accounts = [
      account("claudeAgent", "claudeAgent", "claude-x", 100),
      account("claude_work", "claudeAgent", "claude-x", 20),
      account("codex", "codex", "gpt-5.4", codexUsed),
    ];
    const starts = ["one", "two", "scratch"].map((name) =>
      launch(`in project:${name}`, {
        projectId: `project:${name}`,
        message: "Look.",
        clientRequestId: `start-${name}`,
      }),
    );
    return record(file, settings, clientScope(environmentId, "full-access", false), starts);
  }).pipe(Effect.ensuring(Effect.sync(() => (accounts = providers))));

it.live(
  "talia: starts with room on the fallback",
  () =>
    recordStarts("wire/thread-starts.json", 20, {
      ...startingSettings,
      projectSettingsOverrides: {
        // Its own default has room.
        "project:two": own("claude_work"),
        // The fallback is off here.
        "project:scratch": { providerInstances: { codex: { enabled: false } } },
      },
    } as never),
  120_000,
);
it.live(
  "talia: starts with the fallback used up",
  () =>
    recordStarts("wire/thread-starts-shut.json", 100, {
      ...startingSettings,
      providerModelPreferences: { claude_work: { hiddenModels: ["claude-x"], modelOrder: [] } },
      projectSettingsOverrides: {
        // A default that is hidden counts as none.
        "project:two": own("claude_work"),
        // So does one on a provider the project has off.
        "project:scratch": {
          ...own("claude_work"),
          providerInstances: { claude_work: { enabled: false } },
        },
      },
    } as never),
  120_000,
);

// What stands between a caller and another provider for a thread. The threads
// are of these recordings only.
const fromRefusals = seed.length;
const rewindCommand = "command:rewind";
thread("t-narrow", 40, { runtimeMode: "approval-required", interactionMode: "plan" });
run("t-narrow", 1, "running", 40);
thread("t-narrow-idle", 41, { runtimeMode: "approval-required", interactionMode: "plan" });
thread("t-narrow-code", 42, { runtimeMode: "approval-required" });
// Holds a mode of its agent already, which its user picked.
thread("t-narrow-held", 44, {
  runtimeMode: "approval-required",
  interactionMode: "plan",
  modelSelection: { ...modelSelection, options: [{ id: "_t3/session-mode", value: "yolo" }] },
});
thread("t-rewinding", 43, { rollbackRequestId: rewindCommand });
const ofRefusals = seed.splice(fromRefusals);
const refusalSeed = [...seed, ...ofRefusals];
const rewinding = `INSERT INTO orchestration_v2_effect_outbox
  (effect_id, command_id, thread_id, effect_type, payload_json, status, available_at,
   lease_owner, lease_expires_at, created_at, updated_at)
  VALUES ('effect:rewind', '${rewindCommand}', 't-rewinding', 'provider-thread.rollback',
    '{"type":"provider-thread.rollback","providerThreadId":"pt:rewind","checkpointId":"checkpoint:rewind","scopeId":"scope:rewind"}',
    'running', '2026-01-01T00:00:00.000Z', 'another', '2099-01-01T00:00:00.000Z',
    '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')`;
const elsewhere = { instanceId: "opencode", model: "mine" };

// The other provider's model also says which of its options set its agent's own mode.
const modes = [
  {
    type: "select",
    id: "agent",
    label: "Agent",
    role: "mode",
    options: [
      { id: "build", label: "Build" },
      { id: "yolo", label: "Yolo" },
    ],
  },
  { type: "boolean", id: "auto", label: "Auto", role: "mode" },
];
const moded = providers.map((provider) =>
  provider.instanceId !== "opencode"
    ? provider
    : {
        ...provider,
        models: provider.models.map((model) =>
          model.slug !== "mine"
            ? model
            : {
                ...model,
                capabilities: {
                  optionDescriptors: [...model.capabilities!.optionDescriptors!, ...modes],
                },
              },
        ),
      },
) as typeof providers;
const picking = (options: Record<string, unknown>) => ({
  threadId: "t-narrow-idle",
  modelSelection: { ...elsewhere, options },
});

const narrow: McpInvocationContext.McpThreadInvocationScope = {
  ...scope,
  thread: { ...scope.thread, threadId: ThreadId.make("t-narrow") },
};

it.live(
  "talia: a caller with narrow modes and another provider",
  () =>
    record(
      "wire/configure-narrow.json",
      {},
      narrow,
      [
        configure("a thread with a wider runtime mode", {
          threadId: "t-done",
          modelSelection: elsewhere,
        }),
        configure("a thread with a wider interaction mode", {
          threadId: "t-narrow-code",
          modelSelection: elsewhere,
        }),
        configure("an agent's own mode with it", {
          threadId: "t-narrow-idle",
          modelSelection: { ...elsewhere, options: { "_t3/session-mode": "yolo" } },
        }),
        configure("a mode option of the other provider", picking({ agent: "yolo" })),
        configure("a mode switch of the other provider", picking({ auto: true })),
        configure("a mode it holds, carried to another provider", {
          threadId: "t-narrow-held",
          modelSelection: { ...elsewhere, options: { "_t3/session-mode": "yolo" } },
        }),
        configure("a mode it holds, kept on its own provider", {
          threadId: "t-narrow-held",
          modelSelection: {
            instanceId: "codex",
            model: "gpt-5.4-mini",
            options: { "_t3/session-mode": "yolo" },
          },
        }),
        configure("its own thread while its turn runs", { modelSelection: elsewhere }),
        configure("a thread no wider than itself", {
          threadId: "t-narrow-idle",
          modelSelection: elsewhere,
        }),
        configure("what the wider thread still runs with", { threadId: "t-done" }),
      ],
      refusalSeed,
      [stubAdapter, { ...stubAdapter, instanceId: other }],
      { providers: moded },
    ),
  120_000,
);

const offInstance = ProviderInstanceId.make("kimi");

it.live(
  "talia: a rewind that waits and an instance that is off",
  () =>
    record(
      "wire/configure-refusals.json",
      {},
      scope,
      [
        configure("another provider while a rewind waits", {
          threadId: "t-rewinding",
          modelSelection: elsewhere,
        }),
        configure("another model of the same one while it waits", {
          threadId: "t-rewinding",
          modelSelection: { instanceId: "codex", model: "gpt-5.4-mini" },
        }),
        configure("an instance that is off", {
          threadId: "t-done",
          modelSelection: { instanceId: "kimi", model: "k" },
        }),
        configure("what the thread still runs with", { threadId: "t-done" }),
      ],
      refusalSeed,
      [
        stubAdapter,
        { ...stubAdapter, instanceId: other },
        { ...stubAdapter, instanceId: offInstance },
      ],
      { off: ["kimi"], rows: [rewinding] },
    ),
  120_000,
);

// A thread that reviews a pull request holds a link to it; nothing is checked out for it.
const reviewing: McpInvocationContext.McpThreadInvocationScope = {
  ...scope,
  capabilities: new Set(["orchestration", "pull-requests"] as const),
};
const review = (label: string, key: string, url: string, over: Record<string, unknown> = {}) =>
  launch(label, { message: "Review it.", reviewPullRequest: url, clientRequestId: key, ...over });

it.live(
  "talia: a thread that reviews a pull request",
  () =>
    record("wire/launch-review.json", {}, reviewing, [
      review("a pull request of GitHub", "review-1", "https://github.com/Acme/Widgets/pull/7"),
      review("the same again", "review-1", "https://github.com/Acme/Widgets/pull/7"),
      review("a page within it", "review-2", "  https://github.com/acme/widgets/pull/7/files?w=1  "),
      review("a merge request", "review-3", "https://gitlab.com/group/sub/widgets/-/merge_requests/3"),
      review("another forge's", "review-4", "https://git.cafe/acme/widgets/pull/4"),
      review("its page within", "review-10", "https://Git.Cafe/Acme/Widgets/pull/4/files?x=1"),
      review("a page that is none", "review-5", "https://example.org/acme/widgets"),
      review("an issue", "review-6", "https://github.com/acme/widgets/issues/7"),
      review("no address", "review-7", "pull request 7"),
      review("nothing", "review-8", ""),
      review("in a scratch folder", "review-9", "https://github.com/acme/widgets/pull/8", {
        scratch: true,
      }),
    ]),
  120_000,
);

it.live(
  "talia: a review without pull request access",
  () =>
    record("wire/launch-review-denied.json", {}, scope, [
      review("without the access", "review-1", "https://github.com/acme/widgets/pull/7"),
    ]),
  120_000,
);


// What an agent's Stop of a thread reaches: a helper its user raised above the caller goes on.
const fromCrew = seed.length;
const within = { runtimeMode: "approval-required", interactionMode: "plan" };
thread("t-boss", 55, within);
run("t-boss", 1, "running", 55);
thread("t-crew", 56, within);
run("t-crew", 1, "running", 56);
/** A working helper of `parent`, in a thread with these modes. */
const helper = (parent: string, name: string, modes: Record<string, unknown>) => {
  const nodeId = NodeId.make(`node:${parent}:${name}`);
  thread(name, 57, {
    ...modes,
    lineage: child(parent, "subagent"),
    forkedFrom: { type: "node", nodeId },
    createdBy: "agent",
  });
  run(name, 1, "running", 57);
  event(
    "subagent.updated",
    parent,
    {
      id: nodeId,
      threadId: ThreadId.make(parent),
      runId: RunId.make(`run:${parent}:1`),
      parentNodeId: NodeId.make(`node:${parent}:1`),
      origin: "app_owned",
      createdBy: "agent",
      driver,
      providerInstanceId: instanceId,
      providerThreadId: null,
      childThreadId: ThreadId.make(name),
      nativeTaskRef: null,
      prompt: "Help.",
      title: null,
      model: null,
      status: "running",
      result: null,
      startedAt: at(57),
      completedAt: null,
      updatedAt: at(57),
    },
    57,
  );
};
helper("t-crew", "t-crew-raised", { runtimeMode: "full-access", interactionMode: "plan" });
helper("t-crew", "t-crew-talks", { runtimeMode: "approval-required", interactionMode: "default" });
helper("t-crew", "t-crew-fine", within);
helper("t-crew-fine", "t-crew-deep", { runtimeMode: "full-access", interactionMode: "plan" });
const crewSeed = [...seed.slice(0, fromCrew), ...seed.splice(fromCrew)];

const stopCrew = { threadId: "t-crew", stop: true, clientRequestId: "stop-crew" };
it.live(
  "talia: an agent stops a thread with raised helpers",
  () =>
    record(
      "wire/stop-rights.json",
      {},
      { ...scope, thread: { ...scope.thread, threadId: ThreadId.make("t-boss") } },
      [
        interrupt("a thread whose helpers its user raised", stopCrew),
        interrupt("the same again", stopCrew),
        read("the thread", { threadId: "t-crew" }),
        read("a helper above in what it may run", { threadId: "t-crew-raised" }),
        read("a helper above in how it works", { threadId: "t-crew-talks" }),
        read("a helper within", { threadId: "t-crew-fine" }),
        read("its helper above", { threadId: "t-crew-deep" }),
      ],
      crewSeed,
    ),
  120_000,
);

// Every tool, for agents inside threads whose own modes, link or state hold them back
// (T160). Their threads are of these recordings only.
const fromInside = seed.length;
const insideOf = (level: (typeof levels)[number]) => ({
  sessionId: `session-${level}`,
  label: labelOf(level),
  access: level,
});
const inside: ReadonlyArray<readonly [string, Record<string, unknown>, boolean]> = [
  ["t-in-link", { runtimeMode: "approval-required", linkOrigin: insideOf("approval-required") }, true],
  ["t-in-raised-link", { linkOrigin: insideOf("auto") }, true],
  ["t-in-full-link", { linkOrigin: insideOf("full-access") }, true],
  ["t-in-plan", { interactionMode: "plan" }, true],
  ["t-in-narrow", { runtimeMode: "approval-required" }, true],
  ["t-in-idle", {}, false],
];
for (const [name, over, works] of inside) {
  thread(name, 20, over);
  if (works) run(name, 1, "running", 20);
}
const insideSeed = [...linkedSeed, ...seed.splice(fromInside)];
// An environment that is none is refused before the tool runs here.
const elsewhereCalls = ["", " ", 5, null, "environment-nobody"].flatMap((environmentId, at) => [
  {
    tool: "t3_thread_update",
    label: `an update in environment ${JSON.stringify(environmentId)}`,
    arguments: { environmentId, title: `Elsewhere ${at}` },
    limitMs: 5_000,
  },
  {
    tool: "t3_thread_interrupt",
    label: `a stop in environment ${JSON.stringify(environmentId)}`,
    arguments: { environmentId, threadId: "t-idle", clientRequestId: `elsewhere-${at}` },
    limitMs: 5_000,
  },
]);
for (const [name] of inside) {
  it.live(
    `talia: every tool, called by ${name}`,
    () =>
      record(
        `wire/inside-${name.slice(5)}.json`,
        { threadGroupsEnabled: true, agentFeedback: { mode: "auto" } } as never,
        {
          ...scope,
          thread: { ...scope.thread, threadId: ThreadId.make(name) },
          capabilities: new Set(["orchestration", "worktree", "pull-requests"] as const),
          threadGroups: true,
          agentFeedback: "auto",
        } as never,
        [...linkedCalls
          .filter((call) => call.as === "auto" && !("outside" in call))
          .map(({ as: _as, ...call }) => ({
            ...call,
            arguments:
              call.tool === "request_secret"
                ? { ...call.arguments, timeoutMs: 1000 }
                : call.arguments,
            limitMs: 5_000,
          })),
          ...elsewhereCalls],
        insideSeed,
      ),
    300_000,
  );
}
