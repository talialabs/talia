// Runs upstream's own ThreadTitleRegenerationService on real stores with a
// scripted text generation, and writes down per case the records it could read,
// the settings, what it asked the model and the command it ended with. Run by
// regenerate.sh, on stdin, in upstream's apps/server.
//
//   node --input-type=module - <out.json> < title-service.mjs
import * as NodeFS from "node:fs";

import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  CommandId,
  EventId,
  MessageId,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderThreadId,
  RunId,
  ServerSettings as ServerSettingsSchema,
  TextGenerationError,
  ThreadId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";

import { CodexProviderCapabilities } from "./src/orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import * as ProjectStore from "./src/orchestration-v2/ProjectStore.ts";
import * as ProviderAdapterRegistry from "./src/orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagement from "./src/orchestration-v2/ThreadManagementService.ts";
import * as TitleRegeneration from "./src/orchestration-v2/ThreadTitleRegenerationService.ts";
import * as SqlitePersistence from "./src/persistence/Sqlite.ts";
import * as ServerSettings from "./src/serverSettings.ts";
import * as TextGeneration from "./src/textGeneration/TextGeneration.ts";
import * as ProviderReplayHarness from "./testkit/ProviderReplayHarness.ts";

const [out] = process.argv.slice(2);

const projectId = ProjectId.make("project:titles");
const instanceId = ProviderInstanceId.make("claudeAgent");
const modelSelection = { instanceId, model: "claude-haiku-5-5" };
const adapter = {
  instanceId,
  driver: ProviderDriverKind.make("claudeAgent"),
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: () => Effect.die("no provider runs here"),
};

const createThread = (threadId, more = {}) =>
  Effect.gen(function* () {
    const threads = yield* ThreadManagement.ThreadManagementService;
    yield* threads.dispatch({
      type: "thread.create",
      commandId: CommandId.make(`${threadId}:create`),
      threadId: ThreadId.make(threadId),
      projectId,
      title: "Seed title",
      modelSelection,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      createdBy: "user",
      creationSource: "web",
      ...more,
    });
  });

const send = (threadId, name, text, attachments = []) =>
  Effect.gen(function* () {
    const threads = yield* ThreadManagement.ThreadManagementService;
    yield* threads.dispatch({
      type: "message.dispatch",
      commandId: CommandId.make(`${threadId}:${name}`),
      threadId: ThreadId.make(threadId),
      messageId: MessageId.make(`${threadId}:${name}:message`),
      text,
      attachments,
      modelSelection,
      dispatchMode: { type: "defer_start" },
      createdBy: "user",
      creationSource: "web",
    });
  });

// A settled run with one exchange, as a provider turn would leave it.
const recordRun = (threadId, ordinal, user, assistant, status = "completed") =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const now = yield* DateTime.now;
    const runId = RunId.make(`${threadId}:run:${ordinal}`);
    const providerThreadId = ProviderThreadId.make(`${threadId}:provider`);
    const base = { threadId: ThreadId.make(threadId), runId, occurredAt: now };
    const message = (role, text) => ({
      ...base,
      id: EventId.make(`${runId}:${role}`),
      type: "message.updated",
      payload: {
        id: MessageId.make(`${runId}:${role}`),
        threadId: base.threadId,
        runId,
        nodeId: null,
        role,
        text,
        attachments: [],
        streaming: false,
        createdBy: "user",
        creationSource: "web",
        createdAt: now,
        updatedAt: now,
      },
    });
    yield* sink.write({
      events: [
        {
          ...base,
          id: EventId.make(`${runId}:created`),
          type: "run.created",
          payload: {
            id: runId,
            threadId: base.threadId,
            ordinal,
            providerInstanceId: instanceId,
            modelSelection,
            providerThreadId,
            userMessageId: MessageId.make(`${runId}:user`),
            rootNodeId: null,
            activeAttemptId: null,
            status,
            requestedAt: now,
            startedAt: now,
            completedAt: now,
            checkpointId: null,
            contextHandoffId: null,
          },
        },
        {
          ...base,
          id: EventId.make(`${runId}:provider-thread`),
          type: "provider-thread.updated",
          payload: {
            id: providerThreadId,
            driver: adapter.driver,
            providerInstanceId: instanceId,
            providerSessionId: null,
            appThreadId: base.threadId,
            ownerNodeId: null,
            nativeThreadRef: { driver: adapter.driver, nativeId: "native", strength: "strong" },
            nativeConversationHeadRef: null,
            status: "idle",
            firstRunOrdinal: 1,
            lastRunOrdinal: ordinal,
            handoffIds: [],
            forkedFrom: null,
            createdAt: now,
            updatedAt: now,
          },
        },
        message("user", user),
        message("assistant", assistant),
      ],
    });
  });

const forkOf = (source, target, sideChat) =>
  Effect.gen(function* () {
    const threads = yield* ThreadManagement.ThreadManagementService;
    yield* createThread(source);
    yield* recordRun(source, 1, "Rolled back attempt", "Discarded.", "rolled_back");
    yield* TestClock.adjust(1);
    yield* recordRun(source, 2, "Move sessions from Redis to Postgres", "They persist now.");
    yield* recordRun(source, 3, "Later work the fork never saw", "Done.");
    yield* threads.dispatch({
      type: "thread.fork",
      commandId: CommandId.make(`${target}:fork`),
      sourceThreadId: ThreadId.make(source),
      targetThreadId: ThreadId.make(target),
      sourcePoint: { type: "run", runId: RunId.make(`${source}:run:2`) },
      sideChat,
      createdBy: "user",
      creationSource: "web",
    });
  });

const refusal = (detail) =>
  Effect.fail(new TextGenerationError({ operation: "generateThreadTitle", detail }));
const titled = (title) => () => Effect.succeed({ title });
const image = {
  type: "image",
  id: "thread-a-00000000-0000-4000-8000-000000000001",
  name: "shot.png",
  mimeType: "image/png",
  sizeBytes: 12,
};

const bootstrap =
  "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

// `setup` leaves the thread `id` behind; `kind` is what the effect carries.
const one = (text, attachments) => (id) =>
  Effect.andThen(createThread(id), send(id, "first", text, attachments));
const initial = (id) => ({ type: "initial", messageId: MessageId.make(`${id}:first:message`) });
const regenerate = () => ({ type: "regenerate" });
const cases = [
  { name: "initial", setup: one("Fix the flaky login test"), kind: initial, generate: titled("Login test") },
  { name: "initial-placeholder", setup: one("hm"), kind: initial, generate: titled("New thread") },
  { name: "initial-same-as-seed", setup: one("hm"), kind: initial, generate: titled("Seed title") },
  { name: "initial-attachment-only", setup: one(bootstrap, [image]), kind: initial, generate: titled("A screenshot") },
  { name: "initial-fails", setup: one("Fix it"), kind: initial, generate: () => refusal("Claude CLI request timed out.") },
  { name: "initial-refused", setup: one("Fix it"), kind: initial, generate: () => refusal("Claude CLI command failed: API Error: 401 nope") },
  { name: "initial-quota", setup: one("Fix it"), kind: initial, generate: () => refusal("usage limit reached") },
  { name: "initial-hangs", setup: one("Fix it"), kind: initial, generate: () => Effect.never },
  { name: "regenerate", setup: one("Investigate the flaky login test"), kind: regenerate, generate: titled("Fresh title") },
  { name: "regenerate-unchanged", setup: one("Seed"), kind: regenerate, generate: titled("  Seed title ") },
  { name: "regenerate-fails", setup: one("Some conversation"), kind: regenerate, generate: () => refusal("Claude CLI command failed: header\nConversation text\nmodel unavailable\n") },
  { name: "regenerate-long-failure", setup: one("Some conversation"), kind: regenerate, generate: () => refusal(`x\n${"y".repeat(298)}😀z`) },
  { name: "regenerate-silent-failure", setup: one("Some conversation"), kind: regenerate, generate: () => refusal("  \n") },
  { name: "regenerate-empty", setup: (id) => createThread(id), kind: regenerate, generate: titled("x") },
  { name: "stale", setup: one("Fix it"), kind: initial, stale: true, generate: titled("x") },
  {
    name: "fork-first-message",
    setup: (id) => Effect.andThen(forkOf(`${id}:source`, id, false), send(id, "first", "Try SQLite instead")),
    sources: (id) => [`${id}:source`],
    kind: initial,
    generate: titled("SQLite sessions"),
  },
  {
    name: "fork-regenerate",
    setup: (id) => forkOf(`${id}:source`, id, false),
    sources: (id) => [`${id}:source`],
    kind: regenerate,
    generate: titled("Sessions"),
  },
  {
    name: "side-chat",
    setup: (id) => forkOf(`${id}:source`, id, true),
    sources: (id) => [`${id}:source`],
    kind: regenerate,
    generate: titled("x"),
  },
  {
    name: "project-settings",
    setup: one("Fix it"),
    kind: initial,
    generate: titled("Settled"),
    settings: {
      threadTitleInstructions: "In German.",
      projectSettingsOverrides: {
        [projectId]: {
          threadTitleInstructions: "In French.",
          textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-5-5" },
        },
      },
    },
  },
];

const runCase = (test) => {
  const id = `thread:${test.name}`;
  const calls = [];
  const database = SqlitePersistence.layerMemory;
  const settings = {
    textGenerationModelSelection: modelSelection,
    ...test.settings,
  };
  const generateThreadTitle = (input) => {
    calls.push({
      cwd: input.cwd,
      message: input.message,
      projectTitle: input.projectTitle,
      attachments: input.attachments,
      previousTitle: input.previousTitle,
      forkSource: input.forkSource,
      instructions: input.instructions,
      modelSelection: input.modelSelection,
    });
    return test.generate();
  };
  const orchestrator = ProviderReplayHarness.layerWithRegistry(
    { name: "titles" },
    ProviderAdapterRegistry.layerFromAdapters([adapter]),
    { databaseLayer: database, runEffectWorker: false, textGeneration: { generateThreadTitle } },
  );
  const projects = ProjectStore.layer.pipe(Layer.provide(database));

  const program = Effect.gen(function* () {
    const store = yield* ProjectStore.ProjectStoreV2;
    const createdAt = "2026-06-20T00:00:00.000Z";
    yield* store.apply({
      sequence: 0,
      eventId: EventId.make(`created:${projectId}`),
      aggregateKind: "project",
      aggregateId: projectId,
      occurredAt: createdAt,
      commandId: null,
      causationEventId: null,
      correlationId: null,
      metadata: {},
      type: "project.created",
      payload: {
        projectId,
        title: "Project",
        workspaceRoot: "/repo",
        defaultModelSelection: modelSelection,
        scripts: [],
        createdAt,
        updatedAt: createdAt,
      },
    });
    yield* test.setup(id);
    const threads = yield* ThreadManagement.ThreadManagementService;
    const requestId = CommandId.make(`${id}:request`);
    yield* threads.dispatch({
      type: "thread.metadata.update",
      commandId: requestId,
      threadId: ThreadId.make(id),
      regenerateTitle: true,
    });
    const records = {};
    for (const threadId of [id, ...(test.sources?.(id) ?? [])]) {
      const { thread, messages, runs } = yield* threads.getThreadRecords(ThreadId.make(threadId), [
        "messages",
        "runs",
      ]);
      records[threadId] = { thread, messages, runs };
    }

    const commands = [];
    const watched = {
      ...threads,
      dispatch: (command) => {
        commands.push(command);
        return threads.dispatch(command);
      },
    };
    const service = Layer.fresh(TitleRegeneration.layer).pipe(
      Layer.provide(Layer.succeed(ThreadManagement.ThreadManagementService, watched)),
      Layer.provide(ServerSettings.layerTest(settings)),
    );
    const request = test.stale ? CommandId.make(`${id}:other`) : requestId;
    const kind = test.kind(id);
    yield* Effect.gen(function* () {
      const titles = yield* TitleRegeneration.ThreadTitleRegenerationService;
      const fiber = yield* Effect.forkChild(
        titles.execute({ threadId: ThreadId.make(id), requestId: request, kind }),
      );
      yield* TestClock.adjust("10 minutes");
      yield* Fiber.join(fiber);
    }).pipe(Effect.provide(service));
    const stored = yield* ServerSettings.ServerSettingsService.pipe(
      Effect.flatMap((service) => service.getSettings),
      Effect.provide(ServerSettings.layerTest(settings)),
    );
    return {
      name: test.name,
      threadId: id,
      requestId: request,
      kind,
      records,
      settings: Schema.encodeSync(ServerSettingsSchema)(stored),
      calls,
      command: commands[0] ?? null,
    };
  });

  return program.pipe(
    Effect.provide(Layer.mergeAll(orchestrator, projects, database)),
    Effect.provide(TestClock.layer()),
    Effect.provide(NodeServices.layer),
    Effect.provide(Logger.layer([])),
    Effect.scoped,
  );
};

const recorded = [];
for (const test of cases) {
  recorded.push(await Effect.runPromise(runCase(test)));
}
NodeFS.writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);
