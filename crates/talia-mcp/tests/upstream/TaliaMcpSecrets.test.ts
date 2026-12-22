// talia: records what upstream does for request_secret: the tool's answers, the answers to its
// card and the events the card leaves. Not upstream code. See record.sh.
//
// Everything that matters is upstream's real code over an in-memory database: the orchestrator,
// the projections, the secret store (with a fixed salt, so that refs and file names are the same
// on both sides), SecretRequests and the MCP server.
//
// Writes, under TALIA_DUMP_DIR:
//   wire/secret-tools.json  the thread it started from, and per call: the arguments, what was
//                           done while it waited, its result and the events stored meanwhile
import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import { NodeHttpServer } from "@effect/platform-node";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import {
  CommandId,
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
  SecretProviderId,
  SecretRequestError,
  ThreadId,
  TurnItemId,
  type SecretRequestAnswerInput,
} from "@t3tools/contracts";
import type * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as SecretResolver from "@t3tools/secret-provider-core/server/SecretResolver";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";
import * as SqlClient from "effect/sql/SqlClient";

import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerConfig from "../config.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as SecretRequests from "../secrets/SecretRequests.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import type * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import { header, parseBody, writeJson } from "./TaliaMcpDump.ts";
import { environmentId, layerOutsideClients, toolHandlerServices } from "./TaliaMcpServices.ts";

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
const NAMESPACE = "namespace-talia";

const scope: McpInvocationContext.McpThreadInvocationScope = {
  environmentId,
  requestNamespace: NAMESPACE,
  thread: { threadId, providerSessionId: NAMESPACE, providerInstanceId: instanceId },
  client: undefined,
  capabilities: new Set(["orchestration"] as const),
  issuedAt: 1,
};

const stubAdapter: ProviderAdapter.ProviderAdapter["Service"] = {
  instanceId,
  driver,
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: () => Effect.die("the secrets recorder opens no provider session"),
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

/** The thread put aside until tomorrow while its card is open. */
const snoozed = (): OrchestrationV2DomainEvent => {
  const created = seed[0] as Extract<OrchestrationV2DomainEvent, { type: "thread.created" }>;
  return {
    id: EventId.make("seed:snoozed"),
    type: "thread.snoozed",
    threadId,
    occurredAt: start,
    payload: {
      ...created.payload,
      snoozedUntil: DateTime.makeUnsafe("2030-01-01T00:00:00.000Z"),
      snoozedAt: start,
    },
  };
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
      title: "Secret request thread",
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

type Answer = SecretRequestAnswerInput["answer"];
type Meanwhile =
  /** The user answers the card, once per entry; a failed answer leaves it open. */
  | { readonly answers: ReadonlyArray<Answer>; readonly snoozed?: true }
  /** Somebody else closes the card while the run goes on. */
  | { readonly closeCard: true }
  /** The run changes under the call. */
  | { readonly run: Record<string, unknown> }
  | { readonly nothing: true };

interface Scenario {
  readonly label: string;
  readonly arguments: Record<string, unknown>;
  readonly meanwhile?: Meanwhile;
  /** Answers given once the call is over. */
  readonly after?: ReadonlyArray<Answer>;
}

const ask = (id: string, more: Record<string, unknown> = {}) => ({
  label: "GitHub token",
  reason: "Used as GH_TOKEN.",
  clientRequestId: id,
  ...more,
});
const save = (secret: string): Answer => ({ type: "save", secret });
const values = (given: Record<string, string>): Answer => ({ type: "save", values: given });
const decline: Answer = { type: "decline" };
const fields = [
  { name: "email", label: "Email", secret: false },
  { name: "password", label: "Password", placeholder: "At least 8" },
  { name: "code", label: "Code", optional: true },
];
const reference: Answer = {
  type: "reference",
  reference: { provider: SecretProviderId.make("vault"), reference: "op://a/b" },
};

const scenarios: ReadonlyArray<Scenario> = [
  {
    label: "a ref",
    arguments: ask("ref", {
      url: "https://github.com/settings/tokens",
      placeholder: "ghp_",
    }),
    meanwhile: { answers: [save("  secret-ref-value  ")] },
    after: [save("another"), decline],
  },
  { label: "the same request again", arguments: ask("ref") },
  {
    label: "an answer wakes a snoozed thread",
    arguments: ask("snoozed"),
    meanwhile: { answers: [save("secret-snoozed-value")], snoozed: true },
  },
  {
    label: "a file",
    arguments: ask("file", { delivery: "file" }),
    meanwhile: { answers: [values({ a: "b" }), save("secret-file-value")] },
  },
  { label: "the same file request again", arguments: ask("file", { delivery: "file" }) },
  {
    label: "fields",
    arguments: ask("fields", { fields }),
    meanwhile: {
      answers: [
        save("one"),
        values({ email: "a@b.c" }),
        values({ email: "a@b.c", password: "secret-password", other: "x" }),
        reference,
        values({ password: "secret-password", email: "a@b.c" }),
      ],
    },
  },
  {
    label: "declined",
    arguments: ask("declined", { delivery: "secretRef" }),
    meanwhile: { answers: [decline] },
    after: [save("late")],
  },
  {
    label: "a reference nothing can read",
    arguments: ask("reference"),
    meanwhile: { answers: [reference, decline] },
  },
  { label: "timed out", arguments: ask("late", { timeoutMs: 1000 }), after: [save("late")] },
  {
    label: "closed while the run goes on",
    arguments: ask("closed"),
    meanwhile: { closeCard: true },
    after: [save("late")],
  },
  {
    label: "the run ends",
    arguments: ask("ended"),
    meanwhile: { run: { status: "completed", completedAt: start } },
  },
  {
    label: "the run restarts",
    arguments: ask("restarted"),
    meanwhile: { run: { rootNodeId: NodeId.make("node:t-running:next") } },
  },
  {
    label: "pasted",
    arguments: ask("pasted", { value: "  secret pasted\n" }),
  },
  {
    label: "pasted again with another value",
    arguments: ask("pasted", { value: "another value", delivery: "file" }),
  },
  { label: "fields and a value", arguments: ask("no-1", { fields, value: "v" }) },
  { label: "fields and a ref", arguments: ask("no-2", { fields, delivery: "secretRef" }) },
  { label: "a value and a ref", arguments: ask("no-3", { value: "v", delivery: "secretRef" }) },
  { label: "a page that is no page", arguments: ask("no-4", { url: "ftp://example.com/x" }) },
  { label: "an address that is no address", arguments: ask("no-5", { url: "example dot com" }) },
  {
    label: "a field name with a dash",
    arguments: ask("no-6", { fields: [{ name: "a-b", label: "A" }] }),
  },
  {
    label: "a field name that starts with a digit",
    arguments: ask("no-7", {
      fields: [
        { name: "1a", label: "A" },
        { name: " ok ", label: "B" },
        { name: "x".repeat(33), label: "C" },
      ],
    }),
  },
  {
    label: "a field name twice",
    arguments: ask("no-8", {
      fields: [
        { name: "a", label: "A" },
        { name: " a ", label: "B" },
      ],
    }),
  },
  { label: "no fields", arguments: ask("no-9", { fields: [] }) },
  {
    label: "nine fields",
    arguments: ask("no-10", {
      fields: Array.from({ length: 9 }, (_, i) => ({ name: `f${i}`, label: "F" })),
    }),
  },
  { label: "an empty value", arguments: ask("no-11", { value: "" }) },
  { label: "a request id too long", arguments: ask("x".repeat(257)) },
  { label: "a wait too short", arguments: ask("no-12", { timeoutMs: 999 }) },
  {
    label: "several things wrong",
    arguments: {
      label: " ",
      reason: "r",
      url: "nope",
      value: "",
      clientRequestId: "x".repeat(257),
    },
  },
];

const services = (secretsDir: string) => {
  const layerServerConfig = Layer.effect(
    ServerConfig.ServerConfig,
    Effect.map(ServerConfig.ServerConfig, (config) => ({ ...config, secretsDir })),
  ).pipe(Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "talia-secrets-" })));
  const layerDb = SqlitePersistence.layerMemory;
  const layerSettings = ServerSettings.layerTest();
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-secrets" },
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
  const layerSecretStore = ServerSecretStore.layer.pipe(
    Layer.provide(layerServerConfig),
    Layer.provide(Layer.merge(NodeServices.layer, NodeCrypto.layer)),
  );
  // No secret provider is set up, so no reference can be read.
  const layerResolver = SecretResolver.layer({
    drivers: [],
    secretProviders: Effect.succeed({}),
  }).pipe(Layer.provide(Layer.merge(NodeServices.layer, NodeCrypto.layer)));
  return SecretRequests.layer.pipe(
    Layer.provideMerge(
      Layer.mergeAll(
        NodeCrypto.layer,
        NodeServices.layer,
        layerDb,
        layerResolver,
        layerSecretStore,
        layerCore,
        layerProjection,
        layerThreads,
      ),
    ),
  );
};

it.live(
  "talia: secrets",
  () =>
    Effect.gen(function* () {
      const secretsDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "talia-secrets-"));
      NodeFs.writeFileSync(
        NodePath.join(secretsDir, "secret-request-salt.bin"),
        Uint8Array.from({ length: 32 }, (_, index) => index),
        { mode: 0o600 },
      );
      const real = yield* Layer.build(services(secretsDir));
      const mocked = yield* Layer.build(toolHandlerServices);
      // The real services win over the mocks of the same kind.
      const context = Context.merge(mocked, real);
      const projections = Context.get(context, ProjectionStore.ProjectionStoreV2);
      const threads = Context.get(context, ThreadManagementService.ThreadManagementService);
      const secretRequests = Context.get(context, SecretRequests.SecretRequests);
      const sql = Context.get(context, SqlClient.SqlClient);
      for (const event of seed) yield* projections.apply(event);

      const registry = Layer.mock(McpSessionRegistry.McpSessionRegistry)({
        resolve: (presented) => Effect.succeed(presented === "tokentalia" ? scope : undefined),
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
      const post = (body: unknown, session?: string) =>
        http.post("/mcp", {
          headers: {
            accept: "application/json, text/event-stream",
            authorization: "Bearer tokentalia",
            ...(session === undefined ? {} : { "mcp-session-id": session }),
          },
          body: HttpBody.text(JSON.stringify(body), "application/json"),
        });
      const call = (argumentsGiven: Record<string, unknown>) =>
        Effect.gen(function* () {
          const opened = yield* post({
            jsonrpc: "2.0",
            id: nextId++,
            method: "initialize",
            params: {
              protocolVersion: "2025-06-18",
              capabilities: {},
              clientInfo: { name: "talia-recorder", version: "1.0.0" },
            },
          });
          yield* opened.text;
          const response = yield* post(
            {
              jsonrpc: "2.0",
              id: nextId++,
              method: "tools/call",
              params: { name: "request_secret", arguments: argumentsGiven },
            },
            opened.headers["mcp-session-id"],
          );
          const parsed = parseBody(response.headers["content-type"], yield* response.text);
          return parsed.value as { readonly result?: unknown; readonly error?: unknown };
        });

      const cards = threads.getThreadRecords(threadId, ["turnItems"], {
        turnItemTypes: ["secret_request"],
        messageRoles: [],
      });
      const openCard = (turnItemId: TurnItemId) =>
        Effect.gen(function* () {
          for (let attempt = 0; attempt < 500; attempt++) {
            const item = (yield* cards).turnItems.find((candidate) => candidate.id === turnItemId);
            if (item?.type === "secret_request" && item.secretStatus === "pending") return item;
            yield* Effect.sleep("10 millis");
          }
          return yield* Effect.die(new Error(`no open card ${turnItemId}`));
        });
      const answer = (turnItemId: TurnItemId, given: Answer) =>
        secretRequests.answer({ threadId, turnItemId, answer: given }).pipe(
          Effect.match({
            onSuccess: () => ({ answer: given }),
            onFailure: (error) => {
              const { cause: _cause, ...encoded } = Schema.encodeSync(SecretRequestError)(error);
              return { answer: given, error: encoded, message: error.message };
            },
          }),
        );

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

      /** Without the folder and the times of this run, so that a new recording is the same. */
      const scrub = (value: unknown): unknown =>
        JSON.parse(
          JSON.stringify(value)
            .replaceAll(secretsDir, "<secrets>")
            .replace(/"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z"/g, '"<at>"'),
        );
      /** The files a result names, with what they hold and who may read them. */
      const files = (response: { readonly result?: unknown }) => {
        const result = response.result as
          | { readonly structuredContent?: { file?: string; files?: Record<string, string> } }
          | undefined;
        const content = result?.structuredContent;
        const paths = [
          ...(content?.file === undefined ? [] : [content.file]),
          ...Object.values(content?.files ?? {}),
        ];
        return paths.map((path) => ({
          path: path.replace(secretsDir, "<secrets>"),
          content: NodeFs.readFileSync(path, "utf8"),
          mode: NodeFs.statSync(path).mode & 0o777,
          folderMode: NodeFs.statSync(NodePath.dirname(path)).mode & 0o777,
        }));
      };

      const recorded = [];
      let patches = 0;
      for (const scenario of scenarios) {
        const meanwhile = scenario.meanwhile ?? { nothing: true };
        const turnItemId = TurnItemId.make(
          `turn-item:secret-request:${encodeURIComponent(threadId)}:${encodeURIComponent(
            `${runId}:${String(scenario.arguments.clientRequestId)}`,
          )}`,
        );
        const fiber = yield* Effect.forkChild(call(scenario.arguments));
        const during: Array<unknown> = [];
        const patch = (changes: Record<string, unknown>) =>
          Effect.gen(function* () {
            const event = runEvent(`patch-${patches++}`, changes);
            yield* projections.apply(event);
            return encodeEvent(event);
          });
        let snooze: unknown;
        if ("answers" in meanwhile) {
          yield* openCard(turnItemId);
          if (meanwhile.snoozed) {
            const event = snoozed();
            yield* projections.apply(event);
            snooze = encodeEvent(event);
          }
          for (const given of meanwhile.answers) during.push(yield* answer(turnItemId, given));
        } else if ("closeCard" in meanwhile) {
          const card = yield* openCard(turnItemId);
          yield* threads.dispatch({
            type: "secret_request.record",
            commandId: CommandId.make(`close:${turnItemId}`),
            threadId,
            runId,
            nodeId: rootNodeId,
            turnItemId,
            label: card.label,
            reason: card.reason,
            secretStatus: "cancelled",
          });
        } else if ("run" in meanwhile) {
          yield* openCard(turnItemId);
          during.push({ seed: yield* patch(meanwhile.run) });
        }
        const response = yield* Fiber.join(fiber);
        const later = [];
        for (const given of scenario.after ?? []) later.push(yield* answer(turnItemId, given));
        const events = yield* stored;
        const restore = "run" in meanwhile ? yield* patch({}) : undefined;
        recorded.push({
          label: scenario.label,
          arguments: scenario.arguments,
          ...(snooze === undefined ? {} : { snooze }),
          ...("answers" in meanwhile ? { answers: scrub(during) } : {}),
          ...("closeCard" in meanwhile ? { closeCard: true } : {}),
          ...("run" in meanwhile ? { run: (during[0] as { seed: unknown }).seed, restore } : {}),
          ...(later.length === 0 ? {} : { after: scrub(later) }),
          ...(response.error === undefined
            ? { result: scrub(response.result) }
            : { error: response.error }),
          files: files(response),
          events: scrub(events),
        });
      }

      // A card nobody waits for, whose run then ends.
      const orphan = TurnItemId.make("turn-item:secret-request:t-running:orphan");
      yield* threads.dispatch({
        type: "secret_request.record",
        commandId: CommandId.make(`open:${orphan}`),
        threadId,
        runId,
        nodeId: rootNodeId,
        turnItemId: orphan,
        label: "Orphan",
        reason: "Nobody waits.",
        secretStatus: "pending",
      });
      const opened = yield* stored;
      const ended = runEvent("ended", { status: "completed", completedAt: start });
      yield* projections.apply(ended);
      const orphaned = {
        opened: scrub(opened),
        ended: encodeEvent(ended),
        answers: [
          yield* answer(orphan, save("x")),
          yield* answer(TurnItemId.make("turn-item:secret-request:nothing"), save("x")),
        ],
      };
      const afterwards = scrub(yield* call(ask("afterwards")));

      writeJson("wire/secret-tools.json", {
        ...header(),
        seed: seed.map((event) => encodeEvent(event)),
        calls: recorded,
        orphan: orphaned,
        afterTheRun: afterwards,
      });
      NodeFs.rmSync(secretsDir, { recursive: true, force: true });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
