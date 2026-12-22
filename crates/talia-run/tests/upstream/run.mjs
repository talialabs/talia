// Plays an agent to upstream's `RunExecutionServiceV2` and `ProviderEventIngestorV2`
// and records every write the two ask the event sink for. The sink, the event
// store and the projections beneath are upstream's own, over SQLite in memory;
// time is Effect's TestClock. See record.sh.
//
// Written to $TALIA_OUT: { seed, scenarios: [{ name, mode?, session?, start?,
// steps, log }] }.
//
//   seed   the domain events stored before a run starts, and what the run is
//          started with.
//   steps  in order: `{ emit }` an adapter event, `{ advance }` milliseconds,
//          `{ store }` domain events another part of the server writes,
//          `{ die }` the stream fails (`raisedByT3`, `detachedThreadId`),
//          `{ close }` it just ends, `{ background }` what the session answers
//          when asked for background work, `{ failWrites }` how many of the
//          next writes fail, `{ accept }` the held start of the turn returns.
//   log    in order: `{ write, guard?, effects?, cancel?, refused?, failed? }` the
//          events of one write, `{ reserve }` the place of an item,
//          `{ prompt }`, `{ interrupt, restart }` calls to the session,
//          `{ step }` before each step, `{ started }` when `startRootRun`
//          returned.
//
// Left out on purpose, because talia does not have them yet: the usage
// checkpoints (every thread counts as looked at), analytics.
import * as NodeFS from "node:fs";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { OrchestrationV2DomainEventJson } from "@t3tools/contracts";
import * as IdAllocator from "@t3tools/provider-core/server/IdAllocator";
import * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as Cause from "effect/Cause";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as SqlError from "effect/sql/SqlError";
import { TestClock } from "effect/testing";

import * as McpAppModelContext from "./src/mcpApps/McpAppModelContext.ts";
import * as CheckpointService from "./src/orchestration-v2/CheckpointService.ts";
import * as DelegateLaunches from "./src/orchestration-v2/DelegateLaunches.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import * as EventStore from "./src/orchestration-v2/EventStore.ts";
import * as ProjectionStore from "./src/orchestration-v2/ProjectionStore.ts";
import * as ProviderEventIngestor from "./src/orchestration-v2/ProviderEventIngestor.ts";
import * as RunExecutionService from "./src/orchestration-v2/RunExecutionService.ts";
import * as ThreadCommandExecutor from "./src/orchestration-v2/ThreadCommandExecutor.ts";
import { ThreadViewers } from "./src/orchestration-v2/ThreadViewers.ts";
import * as TurnItemPositionStore from "./src/orchestration-v2/TurnItemPositionStore.ts";
import * as SqlitePersistence from "./src/persistence/Sqlite.ts";
import * as PreviewAgentActivity from "./src/preview/PreviewAgentActivity.ts";
import * as ProviderInstanceRegistry from "./src/provider/ProviderInstanceRegistry.ts";
import * as ServerSettings from "./src/serverSettings.ts";
import { UsageLimitResetFallback } from "./src/usage/UsageLimitSources.ts";
import * as GitVcsDriver from "./src/vcs/GitVcsDriver.ts";

const domainEvent = Schema.toCodecJson(OrchestrationV2DomainEventJson);
const decodeDomainEvent = Schema.decodeUnknownSync(domainEvent);
const encodeDomainEvent = Schema.encodeSync(domainEvent);
const adapterEvent = Schema.toCodecJson(ProviderAdapter.ProviderAdapterEvent);
const decodeAdapterEvent = Schema.decodeUnknownSync(adapterEvent);
const encodeAdapterEvent = Schema.encodeSync(adapterEvent);

const HUB = "https://hub.example";
// A picture of 640 x 480, for as long as this script runs.
await import("@t3tools/shared/markdownPipeline");
const PICTURES = "/tmp/talia-run-picture";
const PICTURE = `${PICTURES}/one.png`;
NodeFS.mkdirSync(PICTURES);
process.on("exit", () => NodeFS.rmSync(PICTURES, { recursive: true }));
const header = Buffer.alloc(33);
header.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13]);
header.write("IHDR", 12);
header.writeUInt32BE(640, 16);
header.writeUInt32BE(480, 20);
NodeFS.writeFileSync(PICTURE, header);

const at = (millis) => new Date(millis).toISOString();
const driver = "claudeAgent";
const providerInstanceId = "claudeAgent";
const thread = "thread:talia";
const run = "run:talia:1";
const attempt = "run-attempt:talia:1";
const root = "node:talia:root";
const scope = "checkpoint-scope:talia";
const session = "provider-session:talia";
const providerThread = "provider-thread:talia";
const turn = "provider-turn:talia:1";
const modelSelection = { instanceId: providerInstanceId, model: "claude-test" };
const START = 1000;

const threadRecord = {
  createdBy: "user",
  creationSource: "web",
  id: thread,
  projectId: "project:talia",
  title: "Scripted",
  providerInstanceId,
  modelSelection,
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  pullRequests: [],
  branchPullRequest: null,
  activeOrderKey: null,
  activeProviderThreadId: providerThread,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: thread },
  forkedFrom: null,
  createdAt: at(0),
  updatedAt: at(0),
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  snoozedUntil: null,
  snoozedAt: null,
  lastVisitedAt: null,
  deletedAt: null,
};
const providerThreadRecord = {
  id: providerThread,
  driver,
  providerInstanceId,
  providerSessionId: session,
  appThreadId: thread,
  ownerNodeId: null,
  nativeThreadRef: { driver, nativeId: "native-1", strength: "strong" },
  nativeConversationHeadRef: null,
  status: "active",
  firstRunOrdinal: 1,
  lastRunOrdinal: 1,
  handoffIds: [],
  forkedFrom: null,
  createdAt: at(1),
  updatedAt: at(1),
};
const runRecord = {
  id: run,
  threadId: thread,
  ordinal: 1,
  providerInstanceId,
  modelSelection,
  providerThreadId: providerThread,
  userMessageId: "message:talia:prompt",
  rootNodeId: root,
  activeAttemptId: attempt,
  status: "running",
  queuePosition: null,
  requestedAt: at(1),
  startedAt: at(2),
  completedAt: null,
  checkpointId: null,
  contextHandoffId: null,
};
const attemptRecord = {
  id: attempt,
  runId: run,
  attemptOrdinal: 1,
  rootNodeId: root,
  providerInstanceId,
  providerThreadId: providerThread,
  providerTurnId: null,
  reason: "initial",
  status: "running",
  startedAt: at(2),
  completedAt: null,
};
const rootNode = {
  id: root,
  threadId: thread,
  runId: run,
  parentNodeId: null,
  rootNodeId: root,
  kind: "root_turn",
  status: "running",
  countsForRun: true,
  providerThreadId: providerThread,
  providerTurnId: null,
  nativeItemRef: null,
  runtimeRequestId: null,
  checkpointScopeId: null,
  startedAt: at(2),
  completedAt: null,
};
const scopeRecord = {
  id: scope,
  threadId: thread,
  runId: run,
  nodeId: root,
  parentScopeId: null,
  providerThreadId: providerThread,
  kind: "root_run",
  ordinalWithinParent: 0,
  advancesAppRunCount: true,
  cwd: "/nowhere",
  createdAt: at(1),
};
let stored = 0;
const domain = (type, payload, extra = {}) => ({
  id: `event:talia:${++stored}`,
  type,
  threadId: thread,
  providerInstanceId,
  occurredAt: at(2),
  payload,
  ...extra,
});
const ofRun = { runId: run, nodeId: root };
const seed = {
  events: [
    domain("thread.created", threadRecord),
    domain("provider-thread.updated", providerThreadRecord),
    domain("run.created", runRecord, ofRun),
    domain("run-attempt.created", attemptRecord, ofRun),
    domain("node.updated", rootNode, ofRun),
    domain("checkpoint-scope.created", scopeRecord, ofRun),
  ],
  providerSessionId: session,
  message: {
    messageId: "message:talia:prompt",
    text: "Say something.",
    attachments: [],
    createdBy: "user",
    creationSource: "web",
  },
};

// --- What an agent sends -----------------------------------------------------

const turnUpdated = (millis, status, extra = {}) => ({
  type: "provider_turn.updated",
  driver,
  providerTurn: {
    id: turn,
    providerThreadId: providerThread,
    nodeId: root,
    runAttemptId: attempt,
    nativeTurnRef: { driver, nativeId: "native-turn-1", strength: "weak" },
    ordinal: 1,
    status,
    startedAt: at(START),
    completedAt: status === "running" ? null : at(millis),
    ...extra,
  },
});
const threadUpdated = (millis, status, extra = {}, event = {}) => ({
  type: "provider_thread.updated",
  driver,
  providerThread: { ...providerThreadRecord, status, updatedAt: at(millis), ...extra },
  ...event,
});
const node = (name, kind, millis, status, extra = {}) => ({
  type: "node.updated",
  driver,
  node: {
    ...rootNode,
    id: `node:talia:${name}`,
    parentNodeId: root,
    kind,
    status,
    countsForRun: false,
    providerTurnId: turn,
    nativeItemRef: { driver, nativeId: name, strength: "strong" },
    startedAt: at(START),
    completedAt: ["running", "waiting"].includes(status) ? null : at(millis),
    ...extra,
  },
});
const item = (name, ordinal, type, millis, status, fields) => ({
  type: "turn_item.updated",
  driver,
  turnItem: {
    id: `turn-item:talia:${name}`,
    threadId: thread,
    runId: run,
    nodeId: `node:talia:${name}`,
    providerThreadId: providerThread,
    providerTurnId: turn,
    nativeItemRef: { driver, nativeId: name, strength: "strong" },
    parentItemId: null,
    ordinal,
    status,
    title: null,
    startedAt: at(START),
    completedAt: ["running", "waiting"].includes(status) ? null : at(millis),
    updatedAt: at(millis),
    type,
    ...fields,
  },
});
const terminal = (status, extra = {}) => ({
  type: "turn.terminal",
  driver,
  providerThreadId: providerThread,
  providerTurnId: turn,
  runOrdinal: 1,
  status,
  failure: null,
  threadDisposition: "reusable",
  ...extra,
});
const says = (name, ordinal, text, millis, streaming) => {
  const messageId = `message:talia:${name}`;
  const status = streaming ? "running" : "completed";
  return [
    { emit: node(name, "assistant_message", millis, status) },
    {
      emit: {
        type: "message.updated",
        driver,
        message: {
          createdBy: "agent",
          creationSource: "provider",
          id: messageId,
          threadId: thread,
          runId: run,
          nodeId: `node:talia:${name}`,
          role: "assistant",
          text,
          attachments: [],
          streaming,
          createdAt: at(START),
          updatedAt: at(millis),
        },
      },
    },
    { emit: item(name, ordinal, "assistant_message", millis, status, { messageId, text, streaming }) },
  ];
};
const command = (name, ordinal, millis, status, output) => [
  { emit: node(name, "tool_call", millis, status) },
  {
    emit: item(name, ordinal, "command_execution", millis, status, {
      input: "ls",
      ...(output === undefined ? {} : { output }),
    }),
  },
];
const begins = [
  { advance: START },
  { emit: turnUpdated(START, "running") },
  { emit: threadUpdated(START, "active") },
];
const ends = (millis) => [
  { emit: turnUpdated(millis, "completed", { model: "claude-test" }) },
  { emit: terminal("completed") },
];
const request = (millis, status, kind, extra = {}) => ({
  type: "runtime_request.updated",
  driver,
  runtimeRequest: {
    id: "runtime-request:talia:1",
    nodeId: "node:talia:approval",
    providerTurnId: turn,
    nativeRequestRef: { driver, nativeId: "tool-1", strength: "strong" },
    kind,
    status,
    responseCapability: { type: "live", providerSessionId: session },
    createdAt: at(START),
    resolvedAt: status === "pending" ? null : at(millis),
    ...extra,
  },
});
const asks = (millis, status, decision) => [
  {
    emit: node("approval", "approval_request", millis, status === "pending" ? "waiting" : "completed", {
      runtimeRequestId: "runtime-request:talia:1",
    }),
  },
  { emit: request(millis, status, "command", decision === undefined ? {} : { decision }) },
  {
    emit: item("approval", 103, "approval_request", millis, status === "pending" ? "waiting" : "completed", {
      requestId: "runtime-request:talia:1",
      requestKind: "command",
      prompt: "ls",
    }),
  },
];
const stopAsked = domain(
  "turn-item.updated",
  {
    id: `turn-item:run:${encodeURIComponent(run)}:signal:interrupt-request`,
    threadId: thread,
    runId: run,
    nodeId: root,
    providerThreadId: providerThread,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 197,
    status: "completed",
    title: null,
    startedAt: at(START),
    completedAt: at(START),
    updatedAt: at(START),
    type: "run_interrupt_request",
    message: "Stopped by the user",
  },
  ofRun,
);
const runEnded = domain(
  "run.updated",
  { ...runRecord, status: "interrupted", completedAt: at(START) },
  ofRun,
);
const childThread = "thread:talia:child";
const subagent = (millis, status) => ({
  type: "subagent.updated",
  driver,
  subagent: {
    id: "node:talia:subagent",
    threadId: thread,
    runId: run,
    parentNodeId: root,
    origin: "provider_native",
    createdBy: "agent",
    driver,
    providerInstanceId,
    providerThreadId: null,
    childThreadId: childThread,
    nativeTaskRef: { driver, nativeId: "task-1", strength: "strong" },
    prompt: "Look around",
    title: "Look around",
    model: null,
    status,
    result: null,
    startedAt: at(START),
    completedAt: status === "running" ? null : at(millis),
    updatedAt: at(millis),
  },
});
const childCreated = {
  type: "app_thread.created",
  driver,
  appThread: {
    ...threadRecord,
    id: childThread,
    title: "Look around",
    activeProviderThreadId: null,
    lineage: {
      parentThreadId: thread,
      relationshipToParent: "subagent",
      rootThreadId: thread,
    },
    createdAt: at(START),
    updatedAt: at(START),
  },
};
const childSettled = (millis) =>
  domain(
    "thread.settled",
    { ...childCreated.appThread, settledOverride: "settled", settledAt: at(millis), updatedAt: at(millis) },
    { threadId: childThread },
  );
const childBesideRename = {
  ...childCreated,
  appThread: { ...childCreated.appThread, worktreePath: "/nowhere", branch: "talia/temporary" },
};
const childCommand = (millis, status) => {
  const { emit } = command("child-tool", 101, millis, status)[1];
  return {
    ...emit,
    turnItem: { ...emit.turnItem, threadId: childThread, runId: null, providerTurnId: null },
  };
};
const subagentItem = (millis, status) =>
  item("subagent", 102, "subagent", millis, status, {
    subagentId: "node:talia:subagent",
    origin: "provider_native",
    driver,
    providerInstanceId,
    childThreadId: childThread,
    prompt: "Look around",
    result: null,
  });
const delegates = [
  { emit: node("subagent", "subagent", START, "running") },
  { emit: childCreated },
  { emit: subagent(START, "running") },
  { emit: subagentItem(START, "running") },
  { emit: childCommand(START, "running") },
];
// What a session reports between turns belongs to no run.
const withoutRun = (event) => {
  const field = { "node.updated": "node", "turn_item.updated": "turnItem" }[event.type];
  if (field === undefined) return event;
  return { ...event, [field]: { ...event[field], runId: null } };
};
const failure = {
  class: "provider_error",
  message: "The model is overloaded.",
  code: "overloaded",
  retryable: true,
};
const failed = (extra = {}) =>
  terminal("failed", { failure, failureItemOrdinal: 109, ...extra });
const spent = { class: "usage_limit", message: "Out of usage.", code: null, retryable: false };
const errorItem = (millis, status, retry, extra) => ({
  ...item("retry", 105, "error", millis, status, {
    nodeId: root,
    failure,
    retry: { attempt: 1, maxAttempts: 3, retryDelayMs: null, ...retry },
  }),
  ...extra,
});
const ranOut = { ...failure, class: "usage_limit", code: "usage_limit_exceeded", retryable: false };
const limitItem = item("child-limit", 103, "error", START, "failed", { title: null, failure: ranOut });
const childRanOut = {
  ...limitItem,
  retryModel: "claude-test",
  turnItem: { ...limitItem.turnItem, threadId: childThread, runId: null, providerTurnId: null },
};
const paragraph = "First paragraph.\n\nSecond ";

const scenarios = [
  // --- a plain answer
  { name: "text", steps: [...begins, ...says("answer", 101, "Hello.", START, false), ...ends(START)] },
  {
    name: "text-with-a-picture",
    reads: true,
    steps: [
      ...begins,
      ...says("answer", 101, `Here:\n\n![A shot](${PICTURE})`, START, true),
      ...says("answer", 101, `Here:\n\n![A shot](${PICTURE})`, START, false),
      ...says("other", 102, "And ![a file that is gone](/tmp/talia-run-picture/two.png)", START, false),
      ...ends(START),
    ],
  },
  {
    name: "text-streamed",
    steps: [
      ...begins,
      ...says("answer", 101, "First", START, true),
      { advance: 100 },
      ...says("answer", 101, paragraph, START + 100, true),
      { advance: 100 },
      ...says("answer", 101, `${paragraph}half`, START + 200, true),
      { advance: 1000 },
      ...says("answer", 101, `${paragraph}half.`, START + 1200, false),
      ...ends(START + 1200),
    ],
  },
  {
    name: "text-whole-turns",
    mode: "turn",
    steps: [
      ...begins,
      ...says("answer", 101, paragraph, START, true),
      { advance: 5000 },
      ...says("answer", 101, `${paragraph}half.`, START + 5000, false),
      ...ends(START + 5000),
    ],
  },
  {
    name: "stopped-by-a-hook",
    steps: [
      ...begins,
      { emit: terminal("completed", { reason: "A hook stopped this turn." }) },
    ],
  },
  {
    name: "terminal-only",
    steps: [{ advance: START }, { emit: terminal("completed") }],
  },
  // The native thread reports again after the end, and then belongs to a later run.
  {
    name: "after-the-end",
    background: true,
    steps: [
      ...begins,
      ...ends(START),
      { advance: 10 },
      { emit: threadUpdated(START + 10, "idle") },
      {
        store: [
          domain("provider-thread.updated", {
            ...providerThreadRecord,
            lastRunOrdinal: 2,
            updatedAt: at(START + 20),
          }),
        ],
      },
      { emit: threadUpdated(START + 30, "active") },
      { emit: threadUpdated(START + 40, "idle") },
    ],
  },
  // --- tool calls
  {
    name: "tool",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      { advance: 50 },
      ...command("tool-1", 101, START + 50, "running", "a"),
      ...command("tool-1", 101, START + 50, "completed", "a\nb"),
      ...says("answer", 102, "Two files.", START + 50, false),
      ...ends(START + 50),
    ],
  },
  // A command that goes on after the turn keeps the run's events flowing.
  {
    name: "tool-in-background",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      ...ends(START),
      { advance: 500 },
      ...command("tool-1", 101, START + 500, "completed", "done"),
      // Nobody listens any more.
      ...command("tool-1", 101, START + 500, "completed", "again"),
    ],
  },
  {
    name: "subagent",
    steps: [
      ...begins,
      ...delegates,
      { emit: childCommand(START, "completed") },
      { emit: subagent(START, "completed") },
      { emit: subagentItem(START, "completed") },
      ...ends(START),
    ],
  },
  // --- permission requests
  {
    name: "approval",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      ...asks(START, "pending"),
      { advance: 2000 },
      ...asks(START + 2000, "resolved", "accept"),
      ...command("tool-1", 101, START + 2000, "completed", "a"),
      ...ends(START + 2000),
    ],
  },
  // The turn ends with the question open: it is dismissed.
  {
    name: "approval-never-answered",
    steps: [...begins, ...asks(START, "pending"), { advance: 10 }, ...ends(START + 10)],
  },
  // --- interrupt
  {
    name: "interrupt",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      { store: [stopAsked] },
      ...command("tool-1", 101, START, "interrupted"),
      { emit: turnUpdated(START, "interrupted") },
      { emit: terminal("interrupted") },
    ],
  },
  {
    name: "interrupted-by-the-agent",
    steps: [...begins, { emit: terminal("interrupted", { reason: "Out of patience." }) }],
  },
  {
    name: "interrupt-with-children",
    steps: [...begins, ...delegates, { emit: terminal("interrupted") }],
  },
  // Another part of the server settled the run before the agent reported.
  {
    name: "interrupt-settled-elsewhere",
    steps: [...begins, { store: [stopAsked, runEnded] }, { emit: terminal("interrupted") }],
  },
  // The Stop came while the prompt was on its way.
  {
    name: "stopped-before-the-turn",
    steps: [
      { advance: START },
      { store: [runEnded] },
      { emit: turnUpdated(START, "running") },
      { emit: terminal("interrupted") },
    ],
  },
  { name: "stopped-before-the-prompt", before: [runEnded], steps: [] },
  // --- failure
  { name: "failure", steps: [...begins, { emit: failed() }] },
  {
    name: "failure-broken-thread",
    steps: [...begins, ...delegates, { emit: failed({ threadDisposition: "broken" }) }],
  },
  {
    name: "failure-children-continue",
    steps: [
      ...begins,
      ...delegates,
      { emit: failed({ childTurnsContinue: true }) },
      { emit: childCommand(START, "completed") },
      { emit: subagent(START, "completed") },
      { emit: subagentItem(START, "completed") },
    ],
  },
  // --- limits, which the starts of delegated tasks wait for
  {
    name: "limit-retried",
    steps: [
      ...begins,
      { emit: errorItem(START, "running", { retryDelayMs: 1000 }, { rateLimited: true }) },
      { advance: 1000 },
      { emit: errorItem(START + 1000, "completed", {}, { retryModel: "claude-other" }) },
      ...ends(START + 1000),
    ],
  },
  {
    name: "limit-without-a-time",
    steps: [
      ...begins,
      { emit: failed({ rateLimited: true, modelCooldown: { resetAt: null, accountResetAt: null } }) },
    ],
  },
  {
    name: "limit-behind-a-hub",
    hub: at(90_000),
    steps: [...begins, { emit: failed({ failure: { ...spent, resetAt: null } }) }],
  },
  {
    name: "limit-a-hub-does-not-know",
    hub: null,
    steps: [...begins, { emit: failed({ failure: spent }) }],
  },
  {
    name: "limit-behind-a-hub-with-a-time",
    hub: at(90_000),
    steps: [...begins, { emit: failed({ failure: { ...spent, resetAt: at(60_000) } }) }],
  },
  {
    name: "limit-behind-a-hub-outside-a-turn",
    hub: at(90_000),
    steps: [...begins, ...ends(START), { outside: failed({ failure: spent }) }],
  },
  {
    name: "limit-of-the-account",
    steps: [...begins, { emit: failed({ failure: { ...spent, resetAt: at(60_000) } }) }],
  },
  {
    name: "limit-of-a-model",
    steps: [
      ...begins,
      {
        emit: failed({
          failure: spent,
          modelCooldown: { resetAt: at(60_000), windowId: "seven_day_opus" },
        }),
      },
    ],
  },
  {
    name: "limit-of-both",
    steps: [
      ...begins,
      {
        emit: failed({
          failure: { ...spent, resetAt: at(60_000) },
          modelCooldown: { resetAt: at(90_000), accountResetAt: at(60_000) },
        }),
      },
    ],
  },
  // An account that ran out has its limits read again, after a turn's end and
  // after a native subagent's last failure, which ends no turn of its own.
  { name: "failure-usage-limit", steps: [...begins, { emit: failed({ failure: ranOut }) }] },
  {
    name: "subagent-usage-limit",
    steps: [...begins, ...delegates, { emit: childRanOut }, ...ends(START)],
  },
  { name: "refused-prompt", start: "fails", steps: [] },
  { name: "refused-resume", resume: true, steps: [] },
  { name: "refused-compact", text: " /Compact ", steps: [] },
  // An adapter builds its records without the keys that have a decoding default,
  // during a turn and outside one.
  {
    name: "records-as-built",
    steps: [
      { advance: START },
      { emit: turnUpdated(START, "running") },
      { emit: threadUpdated(START, "active"), asBuilt: true },
      { outside: threadUpdated(START + 1, "active"), asBuilt: true },
      ...ends(START),
    ],
  },
  // The agent reports a turn and then refuses it.
  {
    name: "refused-late",
    start: "held",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      { refuse: true },
    ],
  },
  // --- the end of the process
  {
    name: "died",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      ...delegates,
      { advance: 5 },
      { die: { cause: "exit 1" } },
    ],
  },
  { name: "died-before-the-turn", steps: [{ advance: START }, { die: { cause: "exit 1" } }] },
  {
    name: "died-after-the-end",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      ...delegates,
      ...ends(START),
      { advance: 5 },
      { die: { cause: "exit 1" } },
    ],
  },
  {
    name: "session-closed",
    steps: [
      ...begins,
      ...command("tool-1", 101, START, "running"),
      { die: { raisedByT3: true, cause: "released" } },
    ],
  },
  { name: "stream-ended", steps: [...begins, { close: true }] },
  // --- outside of any turn, as the session manager stores what no run listens to
  {
    name: "outside-a-turn",
    steps: [
      ...begins,
      ...ends(START),
      { advance: 100 },
      { outside: threadUpdated(START + 100, "active") },
      ...asks(START + 100, "pending").map(({ emit }) => ({ outside: withoutRun(emit) })),
      ...asks(START + 200, "resolved", "accept").map(({ emit }) => ({ outside: withoutRun(emit) })),
      ...command("tool-1", 104, START + 200, "completed", "a").map(({ emit }) => ({
        outside: withoutRun(emit),
      })),
      ...delegates.map(({ emit }) => ({ outside: emit })),
      { outside: subagent(START + 300, "completed") },
      { outside: threadUpdated(START + 300, "idle") },
      { failWrites: 1 },
      { outside: threadUpdated(START + 400, "active") },
    ],
  },
  // --- the store
  {
    name: "write-fails",
    steps: [
      ...begins,
      { failWrites: 1 },
      { emit: node("answer", "reasoning", START, "running") },
      { advance: 1000 },
    ],
  },
  // The end cannot be stored three times.
  {
    name: "last-write-fails",
    steps: [
      ...begins,
      { failWrites: 4 },
      { emit: terminal("completed") },
      { advance: 1000 },
      { advance: 2000 },
      { advance: 4000 },
    ],
  },
  // --- a native subagent's thread (added last: the ids of events count up)
  // Resumed by its parent, a settled thread is back in work, unless it was
  // settled after the work started.
  ...[
    ["resumed-subagent", START],
    ["resumed-subagent-settled-since", START + 1],
  ].map(([name, settledAt]) => ({
    name,
    steps: [
      ...begins,
      ...delegates,
      { emit: subagent(START, "completed") },
      { store: [childSettled(settledAt)] },
      { emit: subagent(START, "running") },
      ...ends(START),
    ],
  })),
  // The branch was renamed while the thread for it was made.
  { name: "subagent-branch-renamed", steps: [...begins, { emit: childBesideRename }, ...ends(START)] },
];

// --- Playing them ------------------------------------------------------------

/** A thread of an `asBuilt` step, without the keys its decoder would fill in. */
const built = (step, event) => {
  if (!step.asBuilt) return event;
  const { pendingBackgroundTasks, contextUsage, nativeMetadata, goal, ...providerThread } =
    event.providerThread;
  return { ...event, providerThread };
};

const encodeEvents = (events) =>
  events.map((event) => {
    const { id: _id, ...rest } = encodeDomainEvent(event);
    return rest;
  });
const failedWrite = (count) =>
  new EventSink.EventSinkWriteError({
    eventCount: count,
    cause: new SqlError.SqlError({
      reason: new SqlError.UnknownError({ cause: new Error("disk I/O error"), message: "failed" }),
    }),
  });

const recordingSink = (sink, state) => {
  const recorded = (method, guard) => (input) =>
    Effect.suspend(() => {
      const entry = {
        write: encodeEvents(input.events),
        ...(guard === undefined ? {} : { guard: guard(input) }),
        ...(input.effects?.length ? { effects: input.effects } : {}),
        ...(input.cancelUnsettledEffects ? { cancel: input.cancelUnsettledEffects } : {}),
        ...(input.guardPendingRequestCancellations ? { dismisses: true } : {}),
      };
      state.log.push(entry);
      if (state.failWrites > 0) {
        state.failWrites -= 1;
        entry.failed = true;
        return Effect.fail(failedWrite(input.events.length));
      }
      return sink[method](input).pipe(
        Effect.tap((result) =>
          Effect.sync(() => {
            if ((result.committed ?? result.length > 0) === false) entry.refused = true;
          }),
        ),
      );
    });
  return {
    ...sink,
    write: recorded("write"),
    writeWithEffects: recorded("writeWithEffects"),
    writeIfRunCurrent: recorded("writeIfRunCurrent", (input) =>
      input.unlessInterruptRequested ? "runUnlessInterrupted" : "run",
    ),
    writeIfProviderThreadOwner: recorded("writeIfProviderThreadOwner", () => "owner"),
    writeIfTurnItemUnchanged: recorded("writeIfTurnItemUnchanged", () => "item"),
    writeIfSubagentUnchanged: recorded("writeIfSubagentUnchanged", () => "subagent"),
  };
};

const play = (scenario, state) =>
  Effect.gen(function* () {
    const service = yield* RunExecutionService.RunExecutionServiceV2;
    const ingestor = yield* ProviderEventIngestor.ProviderEventIngestorV2;
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    const ids = yield* IdAllocator.IdAllocatorV2;
    const events = yield* Queue.unbounded();
    const { log } = state;
    const store = (list) => state.sink.write({ events: list.map((event) => decodeDomainEvent(event)) });
    yield* store([...seed.events, ...(scenario.before ?? [])]);
    const record = (kind) =>
      decodeDomainEvent(seed.events.find((event) => event.type === kind)).payload;

    const refused = new ProviderAdapter.ProviderAdapterTurnStartError({
      driver,
      threadId: thread,
      providerThreadId: providerThread,
      runId: run,
      cause: "refused",
    });
    let release;
    const held = new Promise((resolve) => (release = resolve));
    const runtime = {
      instanceId: providerInstanceId,
      driver,
      providerSessionId: session,
      providerSession: { capabilities: { sessions: {} } },
      events: Stream.fromQueue(events),
      hasPendingBackgroundWorkForThread: () => Effect.sync(() => scenario.background === true),
      startTurn: () =>
        Effect.suspend(() => {
          log.push({ prompt: true });
          if (scenario.start === "fails") return Effect.fail(refused);
          if (scenario.start === "held") {
            return Effect.promise(() => held).pipe(Effect.andThen(Effect.fail(refused)));
          }
          return Effect.void;
        }),
      interruptTurn: (input) =>
        Effect.sync(() => {
          log.push({
            interrupt: input.providerTurnId,
            ...(input.requestRuntimeRestart ? { restart: true } : {}),
          });
        }),
    };
    const current = (statuses) =>
      projections
        .getRun(thread, run)
        .pipe(
          Effect.map(
            (stored) => stored?.activeAttemptId === attempt && statuses.includes(stored.status),
          ),
        );
    const signal = (name) => ids.derive.runSignalTurnItem({ runId: run, signal: name });
    // As `ProviderTurnStartService.makeRunControls`.
    const input = {
      commandId: "command:talia",
      appThread: record("thread.created"),
      providerSessionId: session,
      session: runtime,
      run: record("run.created"),
      rootNode: record("node.updated"),
      checkpointScope: record("checkpoint-scope.created"),
      providerThread: record("provider-thread.updated"),
      attempt: record("run-attempt.created"),
      attemptId: attempt,
      providerTurnOrdinal: 1,
      ...(scenario.resume ? { resume: true } : {}),
      message: { ...seed.message, ...(scenario.text ? { text: scenario.text } : {}) },
      modelSelection,
      runtimePolicy: { runtimeMode: "full-access", interactionMode: "default", cwd: "/nowhere" },
      shouldStartProviderTurn: () => current(["running"]),
      shouldFinalizeRun: () => current(["starting", "running"]),
      hasUnpairedRunInterruptRequest: () =>
        projections
          .hasUnpairedRunInterruptRequest(
            thread,
            signal("interrupt-request"),
            signal("interrupt-result"),
          )
          .pipe(Effect.catchCause(() => Effect.succeed(false))),
      hasWorkspaceMoved: () => Effect.succeed(false),
      loadUnsettledWork: (threadId, nodeIds) =>
        projections
          .getThreadRecords(threadId, ["subagents", "nodes", "turnItems"], {
            nodeIds,
            subagentIds: nodeIds,
            turnItemStatuses: ["pending", "running", "waiting"],
          })
          .pipe(
            Effect.catchTags({
              ProjectionStoreThreadNotFoundError: () =>
                Effect.succeed({ subagents: [], nodes: [], turnItems: [] }),
            }),
          ),
      loadRunInterruptReason: () =>
        projections
          .getThreadRecords(thread, ["turnItems"], {
            turnItemTypes: ["run_interrupt_request"],
            turnItemStatuses: ["completed"],
            turnItemRunIds: [run],
          })
          .pipe(
            Effect.map(({ turnItems }) => turnItems[0]?.message),
            Effect.catchCause(() => Effect.undefined),
          ),
    };
    // Promises (the database, a held start) and fibers both need their turn.
    const settle = Effect.gen(function* () {
      // Pictures are read from the disk, in real time.
      if (scenario.reads) {
        yield* Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 300)));
      }
      for (let round = 0; round < 5; round += 1) {
        yield* TestClock.adjust(Duration.zero);
        yield* Effect.promise(() => new Promise((resolve) => setImmediate(resolve)));
      }
    });
    yield* service.startRootRun(input).pipe(
      Effect.exit,
      Effect.tap((exit) =>
        Effect.sync(() => {
          log.push({ started: Exit.isSuccess(exit) });
          if (Exit.isFailure(exit)) console.error(scenario.name, Cause.pretty(exit.cause));
        }),
      ),
      Effect.forkScoped,
    );
    yield* settle;
    for (const [index, step] of scenario.steps.entries()) {
      log.push({ step: index });
      if (step.emit) yield* Queue.offer(events, built(step, decodeAdapterEvent(step.emit)));
      else if (step.outside) {
        const exit = yield* Effect.exit(
          ingestor.ingestNormalized({
            providerSessionId: session,
            providerInstanceId,
            threadId: thread,
            event: built(step, decodeAdapterEvent(step.outside)),
          }),
        );
        log.push({ outside: Exit.isSuccess(exit) });
      } else if (step.advance) yield* TestClock.adjust(Duration.millis(step.advance));
      else if (step.store) yield* store(step.store);
      else if (step.failWrites) state.failWrites = step.failWrites;
      else if (step.refuse) release();
      else if (step.close) yield* Queue.end(events);
      else if (step.die) {
        yield* Queue.fail(
          events,
          new ProviderAdapter.ProviderAdapterEventStreamError({
            driver,
            providerSessionId: session,
            ...step.die,
          }),
        );
      } else throw new Error(`unknown step ${JSON.stringify(step)}`);
      yield* settle;
    }
    const last = yield* projections.getRun(thread, run);
    const reads = state.usageReads.length === 0 ? {} : { usageReads: state.usageReads };
    return { ...scenario, log, status: last?.status ?? null, ...reads };
  });

const layerOf = (scenario, state) => {
  const database = SqlitePersistence.layerMemory;
  const stores = Layer.mergeAll(EventStore.layer, ProjectionStore.layer).pipe(
    Layer.provide(Layer.merge(database, NodeCrypto.layer)),
  );
  const sink = Layer.effect(
    EventSink.EventSinkV2,
    Effect.gen(function* () {
      state.sink = yield* EventSink.EventSinkV2;
      return EventSink.EventSinkV2.of(recordingSink(state.sink, state));
    }),
  ).pipe(Layer.provide(EventSink.layer.pipe(Layer.provide(Layer.mergeAll(stores, database)))));
  const positions = Layer.effect(
    TurnItemPositionStore.TurnItemPositionStoreV2,
    Effect.gen(function* () {
      const inner = yield* TurnItemPositionStore.TurnItemPositionStoreV2;
      return TurnItemPositionStore.TurnItemPositionStoreV2.of({
        ...inner,
        allocate: (input) => {
          state.log.push({ reserve: input.turnItemId });
          return inner.allocate(input);
        },
      });
    }),
  ).pipe(Layer.provide(TurnItemPositionStore.layer.pipe(Layer.provide(database))));
  const shared = Layer.mergeAll(
    database,
    stores,
    sink,
    IdAllocator.layer,
    ThreadCommandExecutor.layer,
    NodeServices.layer,
    NodeCrypto.layer,
  );
  const ingestor = ProviderEventIngestor.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        shared,
        Layer.succeed(UsageLimitResetFallback, {
          resetAt: (...asked) =>
            Effect.sync(() => {
              state.log.push({ hub: asked });
              return scenario.hub ?? null;
            }),
        }),
        Layer.mock(ProviderInstanceRegistry.ProviderInstanceRegistry)({
          getInstance: (instanceId) =>
            Effect.succeed({
              snapshot: {
                refreshUsage: () => Effect.sync(() => void state.usageReads.push(instanceId)),
                getSnapshot: Effect.succeed({
                  auth: scenario.hub === undefined ? {} : { endpoint: HUB },
                }),
              },
            }),
        }),
        Layer.mock(GitVcsDriver.GitVcsDriver)({
          resolveBranchName: () => Effect.succeed("talia/renamed"),
        }),
      ),
    ),
  );
  return RunExecutionService.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        shared,
        ingestor,
        positions,
        Layer.mock(DelegateLaunches.DelegateLaunches)({
          observe: (instance, item, context) =>
            Effect.sync(() => {
              state.log.push({
                launch: "observe",
                instance,
                item: item.id,
                resetAt: item.failure.resetAt ?? null,
                model: context.model,
                rateLimited: context.rateLimited,
                cooldown: context.modelCooldown ?? null,
              });
            }),
          accepted: (attempt) =>
            Effect.sync(() => void state.log.push({ launch: "accepted", attempt })),
          finish: (attempt, succeeded) =>
            Effect.sync(() => void state.log.push({ launch: "finish", attempt, succeeded })),
        }),
        Layer.mock(CheckpointService.CheckpointServiceV2)({ captureBaseline: () => Effect.void }),
        Layer.succeed(ThreadViewers, {
          isViewed: () => true,
          whenViewed: () => Effect.void,
        }),
        ServerSettings.layerTest(
          scenario.mode === undefined ? {} : { responseStreamingMode: scenario.mode },
        ),
        McpAppModelContext.layer,
        Layer.mock(PreviewAgentActivity.PreviewAgentActivity)({
          begin: () => Effect.succeed(Effect.void),
        }),
      ),
    ),
    Layer.provideMerge(ingestor),
    Layer.provideMerge(shared),
  );
};

const done = [];
for (const scenario of scenarios) {
  const state = { log: [], failWrites: 0, sink: undefined, usageReads: [] };
  const layer = layerOf(scenario, state).pipe(
    Layer.provideMerge(Layer.merge(NodeCrypto.layer, Layer.succeed(Logger.CurrentLoggers, new Set()))),
  );
  done.push(
    await Effect.runPromise(
      play(scenario, state).pipe(
        Effect.provide(layer),
        Effect.provide(TestClock.layer()),
        Effect.scoped,
      ),
    ),
  );
}
// Decoding fills in fields that these scripts leave out. talia reads them filled in.
const filled = (list) => list?.map((event) => encodeDomainEvent(decodeDomainEvent(event)));
seed.events = filled(seed.events);
for (const scenario of done) {
  if (scenario.before) scenario.before = filled(scenario.before);
  scenario.steps = scenario.steps.map((step) => ({
    ...step,
    ...(step.store ? { store: filled(step.store) } : {}),
    ...(step.outside
      ? { outside: built(step, encodeAdapterEvent(decodeAdapterEvent(step.outside))) }
      : {}),
    ...(step.emit ? { emit: built(step, encodeAdapterEvent(decodeAdapterEvent(step.emit))) } : {}),
  }));
}
const lines = done.map((scenario) => JSON.stringify(scenario)).join(",\n");
NodeFS.writeFileSync(
  process.env.TALIA_OUT,
  `{"seed":${JSON.stringify(seed)},\n"scenarios":[\n${lines}\n]}\n`,
);
for (const { name, status, log } of done) {
  console.log(name, status, log.filter((entry) => entry.write).length);
}
process.exit(0);
