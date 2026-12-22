// talia: records what upstream does with the cards of feedback reports: the command that shows
// and closes them, and the user's answer (`agentFeedback.answerRequest`). Not upstream code. See
// record.sh.
//
// Upstream's real FeedbackStore, orchestrator, projections and settings over an in-memory
// database. Only telemetry is replaced, by one that refuses everything, as with telemetry off:
// talia sends none.
//
// Writes TALIA_OUT: the thread it starts from, and per step what was done, the error, the events
// stored meanwhile and the reports in the database afterwards.
import * as NodeFs from "node:fs";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import {
  AgentFeedbackRequestError,
  EventId,
  MessageId,
  NodeId,
  OrchestrationV2DomainEvent,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderSessionId,
  ProviderThreadId,
  ProviderTurnId,
  RunAttemptId,
  RunId,
  ThreadId,
  type AgentFeedbackAnswerInput,
  type AgentFeedbackMode,
} from "@t3tools/contracts";
import type * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";

import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as Providers from "../provider/ProviderRegistry.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as Analytics from "../telemetry/AnalyticsService.ts";
import * as FeedbackStore from "./FeedbackStore.ts";

const start = DateTime.makeUnsafe("2026-01-01T00:00:00.000Z");
const threadId = ThreadId.make("t-running");
const projectId = ProjectId.make("project:one");
const instanceId = ProviderInstanceId.make("codex");
const driver = ProviderDriverKind.make("codex");
const modelSelection = { instanceId, model: "gpt-5.4" };
const providerSessionId = ProviderSessionId.make("session:t-running");
const providerThreadId = ProviderThreadId.make("provider-thread:t-running:1");
const runId = RunId.make("run:t-running:1");
const rootNodeId = NodeId.make("node:t-running:root");
const attemptId = RunAttemptId.make("attempt:t-running:1");
const providerTurnId = ProviderTurnId.make("provider-turn:t-running:1");

const stubAdapter: ProviderAdapter.ProviderAdapter["Service"] = {
  instanceId,
  driver,
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: () => Effect.die("the feedback recorder opens no provider session"),
};

const run = {
  id: runId,
  threadId,
  ordinal: 1,
  providerInstanceId: instanceId,
  modelSelection,
  providerThreadId,
  userMessageId: MessageId.make("message:t-running:1"),
  rootNodeId,
  activeAttemptId: attemptId,
  status: "running" as const,
  requestedAt: start,
  startedAt: start,
  completedAt: null,
  checkpointId: null,
  contextHandoffId: null,
};

const seed: ReadonlyArray<OrchestrationV2DomainEvent> = [
  {
    id: EventId.make("seed:thread"),
    type: "thread.created",
    threadId,
    occurredAt: start,
    payload: {
      id: threadId,
      projectId,
      title: "Feedback thread",
      providerInstanceId: instanceId,
      modelSelection,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      createdBy: "user",
      creationSource: "web",
      activeProviderThreadId: providerThreadId,
      lineage: { rootThreadId: threadId, parentThreadId: null, relationshipToParent: null },
      forkedFrom: null,
      createdAt: start,
      updatedAt: start,
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
    },
  },
  {
    id: EventId.make("seed:provider-thread"),
    type: "provider-thread.updated",
    threadId,
    occurredAt: start,
    payload: {
      id: providerThreadId,
      driver,
      providerInstanceId: instanceId,
      providerSessionId,
      appThreadId: threadId,
      ownerNodeId: null,
      nativeThreadRef: { driver, nativeId: "native-1", strength: "strong" },
      nativeConversationHeadRef: null,
      status: "idle",
      firstRunOrdinal: 1,
      lastRunOrdinal: 1,
      handoffIds: [],
      forkedFrom: null,
      createdAt: start,
      updatedAt: start,
    },
  },
  { id: EventId.make("seed:run"), type: "run.created", threadId, occurredAt: start, payload: run },
  {
    id: EventId.make("seed:node"),
    type: "node.updated",
    threadId,
    occurredAt: start,
    payload: {
      id: rootNodeId,
      threadId,
      runId,
      parentNodeId: null,
      rootNodeId,
      kind: "root_turn",
      status: "running",
      countsForRun: true,
      providerThreadId,
      providerTurnId,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: start,
      completedAt: null,
    },
  },
  {
    id: EventId.make("seed:attempt"),
    type: "run-attempt.created",
    threadId,
    occurredAt: start,
    payload: {
      id: attemptId,
      runId,
      attemptOrdinal: 1,
      rootNodeId,
      providerInstanceId: instanceId,
      providerThreadId,
      providerTurnId,
      reason: "initial",
      status: "running",
      startedAt: start,
      completedAt: null,
    },
  },
  {
    id: EventId.make("seed:turn"),
    type: "provider-turn.updated",
    threadId,
    occurredAt: start,
    payload: {
      id: providerTurnId,
      providerThreadId,
      nodeId: rootNodeId,
      runAttemptId: attemptId,
      nativeTurnRef: { driver, nativeId: "turn-1", strength: "strong" },
      ordinal: 1,
      status: "running",
      startedAt: start,
      completedAt: null,
    },
  },
];

const encodeEvent = Schema.encodeSync(OrchestrationV2DomainEvent);

/** The run as another part of the server leaves it. */
const runEvent = (name: string, patch: Record<string, unknown>): OrchestrationV2DomainEvent => ({
  id: EventId.make(`seed:${name}`),
  type: "run.updated",
  threadId,
  runId,
  occurredAt: start,
  payload: { ...run, ...patch },
});


type RecordCommand = Extract<
  Parameters<ThreadManagementService.ThreadManagementService["Service"]["dispatch"]>[0],
  { readonly type: "feedback_request.record" }
>;

type Step = { readonly label: string } & (
  | { readonly record: Record<string, unknown> }
  | { readonly answer: Record<string, unknown> }
  | { readonly mode: AgentFeedbackMode }
  | { readonly report: { readonly id: string; readonly sent: number; readonly trace: unknown } }
  | { readonly event: OrchestrationV2DomainEvent }
);

const outline = {
  turns: 2,
  textTurns: 0,
  truncated: false,
  entries: [
    { turn: 1, type: "user", length: 12 },
    { turn: 1, type: "tool", tool: "t3_thread_read", outcome: "error", durationMs: 1500 },
  ],
};
const conversation = {
  ...outline,
  textTurns: 1,
  entries: [{ turn: 1, type: "user", length: 12, text: "Look at this" }, ...outline.entries.slice(1)],
};
const preview = {
  kind: "bug",
  subject: "t3_thread_read",
  expected: "The thread.",
  actual: "Nothing — an “empty” page.",
  workaround: "",
  trace: outline,
};

const item = (name: string) => `turn-item:feedback-request:${name}`;
const card = (name: string, more: Record<string, unknown> = {}): Step => ({
  label: `${name}: the card`,
  record: {
    type: "feedback_request.record",
    commandId: `feedback-request:${name}:pending`,
    threadId,
    runId,
    nodeId: rootNodeId,
    turnItemId: item(name),
    preview,
    conversationTrace: conversation,
    feedbackStatus: "pending",
    ...more,
  },
});
const answer = (
  name: string,
  given: "send" | "decline",
  more: Record<string, unknown> = {},
): Step => ({
  label: `${name}: ${given}`,
  answer: { threadId, turnItemId: item(name), answer: given, ...more },
});

const steps: ReadonlyArray<Step> = [
  { label: "auto", mode: "auto" },
  card("declined"),
  answer("declined", "decline"),
  answer("declined", "send"),
  card("declined", { commandId: "again:declined" }),
  card("declined", { commandId: "late:declined", feedbackStatus: "sent" }),
  card("outline"),
  card("outline", { commandId: "again:outline", preview: { ...preview, subject: "other" } }),
  answer("outline", "send"),
  answer("outline", "decline"),
  card("conversation"),
  answer("conversation", "send", { includeConversation: true }),
  card("without-conversation", { conversationTrace: undefined }),
  answer("without-conversation", "send", { includeConversation: true }),
  card("no-trace", { conversationTrace: undefined, preview: { ...preview, trace: null } }),
  answer("no-trace", "send", { includeConversation: false }),
  { label: "on request", mode: "on-request" },
  card("on-request"),
  answer("on-request", "send"),
  { label: "off", mode: "off" },
  card("off"),
  answer("off", "send"),
  answer("off", "send"),
  card("off-declined"),
  answer("off-declined", "decline"),
  { label: "auto again", mode: "auto" },
  card("was-sent"),
  { label: "was-sent: stored", report: { id: "was-sent", sent: 1, trace: conversation } },
  answer("was-sent", "decline"),
  card("was-sent-bare"),
  { label: "was-sent-bare: stored", report: { id: "was-sent-bare", sent: 1, trace: null } },
  answer("was-sent-bare", "send"),
  card("was-refused"),
  { label: "was-refused: stored", report: { id: "was-refused", sent: 0, trace: conversation } },
  answer("was-refused", "send"),
  answer("nothing", "send"),
  { label: "another thread", answer: { threadId: "t-none", turnItemId: item("off"), answer: "send" } },
  card("wrong-node", { nodeId: "node:t-running:other" }),
  card("wrong-run", { runId: "run:t-running:none" }),
  card("two-runs"),
  card("two-runs", { commandId: "other:two-runs", runId: "run:t-running:none" }),
  card("restarted"),
  { label: "a new root", event: runEvent("restart", { rootNodeId: NodeId.make("node:t-running:next") }) },
  answer("restarted", "decline"),
  {
    label: "the run ends",
    event: runEvent("end", { status: "completed", completedAt: start }),
  },
  answer("two-runs", "send"),
  card("after", { nodeId: "node:t-running:next" }),
  { label: "not a report's id", ...{ record: { ...(card("x") as { record: object }).record, nodeId: "node:t-running:next", commandId: "odd", turnItemId: "turn-item:odd" } } },
  { label: "an answer to it", answer: { threadId, turnItemId: "turn-item:odd", answer: "decline" } },
];

const layerDb = SqlitePersistence.layerMemory;
const layerSettings = ServerSettings.layerTest();
const layerCore = ProviderReplayHarness.layerWithRegistry(
  { name: "talia-feedback" },
  ProviderAdapterRegistry.layerFromAdapters([stubAdapter]),
  { databaseLayer: layerDb, runEffectWorker: false },
);
const layerThreads = ThreadManagementService.layer.pipe(
  Layer.provideMerge(layerCore),
  Layer.provide(
    LegacyV1ThreadImporter.layer.pipe(Layer.provide(layerCore), Layer.provide(layerDb)),
  ),
  Layer.provide(CommandReceiptStore.layer.pipe(Layer.provide(layerDb))),
  Layer.provideMerge(layerSettings),
);
const layerProjection = ProjectionStore.layer.pipe(
  Layer.provide(NodeCrypto.layerDigest),
  Layer.provide(layerDb),
);
const layerNoTelemetry = Layer.succeed(
  Analytics.AnalyticsService,
  Analytics.AnalyticsService.of({
    record: () => Effect.succeed(false),
    flush: Effect.void,
    recordOwners: () => Effect.void,
  }),
);
const layerWorld = FeedbackStore.layer.pipe(
  Layer.provideMerge(
    Layer.mergeAll(
      NodeCrypto.layer,
      NodeServices.layer,
      layerDb,
      layerSettings,
      layerCore,
      layerProjection,
      layerThreads,
      layerNoTelemetry,
      Providers.layerEmpty,
    ),
  ),
);

/** Without the times of this run, so that a new recording is the same. */
const scrub = (value: unknown): unknown =>
  JSON.parse(
    JSON.stringify(value).replace(/"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z"/g, '"<at>"'),
  );

it.live(
  "talia: feedback",
  () =>
    Effect.gen(function* () {
      const projections = yield* ProjectionStore.ProjectionStoreV2;
      const threads = yield* ThreadManagementService.ThreadManagementService;
      const settings = yield* ServerSettings.ServerSettingsService;
      const store = yield* FeedbackStore.FeedbackStore;
      const sql = yield* SqlClient.SqlClient;
      for (const event of seed) yield* projections.apply(event);

      let lastSequence = 0;
      const stored = Effect.gen(function* () {
        const rows = yield* sql<{
          readonly sequence: number;
          readonly command_id: string | null;
          readonly event_type: string;
          readonly payload_json: string;
        }>`
          SELECT sequence, command_id, event_type, payload_json FROM orchestration_events
          WHERE stream_id = ${threadId} AND sequence > ${lastSequence} ORDER BY sequence`;
        lastSequence = rows.at(-1)?.sequence ?? lastSequence;
        return rows.map((row) => ({
          type: row.event_type,
          commandId: row.command_id,
          payload: JSON.parse(row.payload_json) as unknown,
        }));
      });
      yield* stored;

      const run = (step: Step): Effect.Effect<unknown, unknown> => {
        if ("mode" in step) {
          return settings
            .updateSettings({ agentFeedback: { mode: step.mode } })
            .pipe(Effect.as(undefined));
        }
        if ("event" in step) return projections.apply(step.event).pipe(Effect.as(undefined));
        if ("report" in step) {
          const { id, sent, trace } = step.report;
          return sql`INSERT INTO agent_feedback ${sql.insert({
            id,
            thread_id: threadId,
            run_id: runId,
            created_at: "2026-01-01T00:00:00.000Z",
            kind: "bug",
            subject: "s",
            expected: "e",
            actual: "a",
            workaround: "",
            user_requested: 1,
            trace: trace === null ? null : JSON.stringify(trace),
            source: "mcp",
            error_code: null,
            sent,
          })}`.pipe(Effect.as(undefined));
        }
        if ("record" in step) {
          return threads.dispatch(step.record as unknown as RecordCommand).pipe(
            Effect.match({
              onSuccess: () => undefined,
              onFailure: (error) => String((error as { readonly cause?: unknown }).cause),
            }),
          );
        }
        return store.answer(step.answer as unknown as AgentFeedbackAnswerInput).pipe(
          Effect.match({
            onSuccess: () => undefined,
            onFailure: (error) => {
              const { cause: _cause, ...encoded } = Schema.encodeSync(AgentFeedbackRequestError)(
                error,
              );
              return encoded;
            },
          }),
        );
      };

      const recorded = [];
      for (const step of steps) {
        const error = yield* run(step);
        const reports = yield* sql`SELECT * FROM agent_feedback ORDER BY rowid DESC LIMIT 1`;
        recorded.push({
          ...step,
          ...("event" in step ? { event: encodeEvent(step.event) } : {}),
          ...(error === undefined ? {} : { error }),
          events: scrub(yield* stored),
          report: "report" in step ? step.report : undefined,
          lastReport: scrub(reports[0] ?? null),
        });
      }
      NodeFs.writeFileSync(
        process.env.TALIA_OUT!,
        `${JSON.stringify({ seed: seed.map((event) => encodeEvent(event)), steps: recorded }, null, 1)}\n`,
      );
    }).pipe(Effect.scoped, Effect.provide(layerWorld)),
  120_000,
);
