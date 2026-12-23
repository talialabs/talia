// Runs upstream's Claude adapter on scripted SDK messages and writes down what
// it emits. Copied into an upstream checkout and run there by
// scripts/regenerate-claude-events.sh; not part of `cargo test`.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { getSubagentMessages } from "@anthropic-ai/claude-agent-sdk";
import { describe, it } from "@effect/vitest";
import {
  ClaudeSettings,
  MessageId,
  NodeId,
  OrchestrationV2AppThread,
  OrchestrationV2Notification,
  OrchestrationV2ProviderSession,
  OrchestrationV2ProviderThread,
  ProviderSessionId,
  RunAttemptId,
  RunId,
  ThreadId,
} from "@t3tools/contracts";
import * as IdAllocator from "@t3tools/provider-core/server/IdAllocator";
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as AdapterHarness from "@t3tools/provider-testing/adapterHarness";
import * as TestProviderHost from "@t3tools/provider-testing/TestProviderHost";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as TestClock from "effect/testing/TestClock";

import {
  BUNDLED_CLAUDE_MODEL_CATALOG,
  getClaudeCatalogModelCapabilities,
  resolveClaudeCatalogContextWindowTokens,
  resolveClaudeModelSlug,
  resolveClaudeReportedModelSlug,
} from "../../provider/ClaudeModelCatalog.ts";
import { claudeSignedOutMessage } from "../../provider/Drivers/ClaudeHome.ts";
import * as ClaudeAdapter from "./ClaudeAdapter.ts";
import { claudeRunnerError, makeFakeClaudeQueryRunner } from "./ClaudeQueryFake.ts";
import { scenarios, type Scenario } from "./claudeEventsScenarios.ts";

// The script puts the path of the fixtures here: the test runner clears the environment.
const OUT = "@OUT@";
const TAPES = NodePath.join(import.meta.dirname, "../../../testkit/fixtures");
// Does not exist, and shows in the text about signing in.
const CONFIG_DIR = "/nonexistent/claude";
const START = Date.UTC(2026, 0, 2, 3, 4, 5);

const sync = <A, I>(schema: Schema.Codec<A, I>) => Schema.encodeUnknownSync(Schema.toCodecJson(schema));
const encodeEvent = sync(ProviderAdapter.ProviderAdapterEvent as never);
const encodeAppThread = sync(OrchestrationV2AppThread as never);
const encodeNotification = sync(OrchestrationV2Notification as never);
const encodeProviderThread = sync(OrchestrationV2ProviderThread as never);
const encodeSession = sync(OrchestrationV2ProviderSession as never);

// Counts instead of drawing, so that a second recording is the same.
const makeRandom = () => {
  let count = 0;
  return SecureRandom.make((size) => {
    count += 1;
    const bytes = new Uint8Array(size);
    for (let index = 0; index < size; index++) bytes[index] = (count >> (8 * (index % 4))) & 0xff;
    return bytes;
  });
};

const testLayer = (random: SecureRandom.SecureRandom["Service"]) =>
  Layer.mergeAll(IdAllocator.layer, McpProviderSessions.layer, TestProviderHost.layer()).pipe(
    Layer.provideMerge(Layer.succeed(SecureRandom.SecureRandom, random)),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
  );

// Lets every fiber and promise come to rest.
const settle = Effect.gen(function* () {
  for (let round = 0; round < 6; round++) {
    for (let tick = 0; tick < 60; tick++) yield* Effect.yieldNow;
    yield* Effect.promise(() => new Promise<void>((resolve) => setImmediate(resolve)));
  }
});

// The same after a line that makes the adapter look at files.
const settleFiles = Effect.gen(function* () {
  for (let round = 0; round < 20; round++) {
    yield* Effect.promise(() => new Promise<void>((resolve) => setTimeout(resolve, 1)));
    yield* settle;
  }
});

// A recording of upstream's replay tests as a scenario.
function fromTape(name: string): Scenario {
  const lines = NodeFS.readFileSync(NodePath.join(TAPES, name, "claude_transcript.ndjson"), "utf8")
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => JSON.parse(line));
  const steps: Array<any> = [];
  const uuids = new Map<string, string>();
  let session: string | undefined;
  let running = false;
  let prompts = 0;
  for (const line of lines) {
    const frame = line.frame;
    if (line.type === "expect_outbound" && frame.type === "query.open") {
      session ??= frame.options.sessionId;
    } else if (line.type === "expect_outbound" && frame.type === "prompt.offer") {
      const content = frame.message.message.content;
      const text = typeof content === "string" ? content : content.map((part: any) => part.text ?? "").join("");
      if (frame.message.uuid !== undefined) uuids.set(frame.message.uuid, `$prompt:${prompts}`);
      prompts += 1;
      steps.push(running ? { steer: text } : { turn: text });
      running = true;
    } else if (line.type === "expect_outbound" && frame.type === "query.interrupt") {
      steps.push({ interrupt: true });
    } else if (line.type === "emit_inbound" && frame.type !== "permission.request") {
      let text = JSON.stringify(frame).replace(/\bjulius\b/g, "user");
      for (const [uuid, name] of uuids) text = text.replaceAll(uuid, name);
      steps.push({ advance: 7 }, { message: JSON.parse(text) });
      if (frame.type === "result") running = false;
    } else if (line.type === "runtime_exit") {
      steps.push({ exit: null });
      running = false;
    }
  }
  return { name: `tape_${name}`, session, steps };
}

const resolvePrompts = (value: unknown, offers: ReadonlyArray<{ readonly uuid?: string }>) =>
  JSON.parse(
    JSON.stringify(value).replace(/\$prompt:(\d+)/g, (_, index) => {
      const uuid = offers[Number(index)]?.uuid;
      if (uuid === undefined) throw new Error(`No prompt ${index} was offered.`);
      return uuid;
    }),
  );

const record = Effect.fn("record")(function* (
  scenario: Scenario,
  random: SecureRandom.SecureRandom["Service"],
) {
  yield* TestClock.setTime(START);
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const idAllocator = yield* IdAllocator.IdAllocatorV2;
  const attachmentsDir = yield* fileSystem.makeTempDirectoryScoped();
  const session = scenario.session ?? "11111111-1111-4111-8111-111111111111";
  const configDir = scenario.files
    ? yield* fileSystem.realPath(yield* fileSystem.makeTempDirectoryScoped())
    : CONFIG_DIR;
  const placed = (value: unknown) => JSON.parse(JSON.stringify(value).replaceAll("<config>", configDir));
  let opened: Array<unknown> = [];
  let closed: Array<number> = [];
  const offers: Array<any> = [];
  let stopHook: any;
  // The SDK looks for a subagent's files where this process says.
  if (scenario.files) {
    const before = process.env.CLAUDE_CONFIG_DIR;
    process.env.CLAUDE_CONFIG_DIR = configDir;
    yield* Effect.addFinalizer(() =>
      Effect.sync(() => {
        if (before === undefined) delete process.env.CLAUDE_CONFIG_DIR;
        else process.env.CLAUDE_CONFIG_DIR = before;
      }),
    );
  }
  // As `ClaudeAgentSdkQueryRunner` reads them.
  const subagentMessages = (input: { sessionId: string; agentId: string; dir: string | null }, limit?: number) =>
    Effect.promise(() =>
      getSubagentMessages(input.sessionId, input.agentId, {
        ...(input.dir === null ? {} : { dir: input.dir }),
        ...(limit === undefined ? {} : { limit }),
      }),
    );
  const fake = yield* makeFakeClaudeQueryRunner({
    sessionId: session,
    manual: true,
    ...(scenario.files
      ? {
          subagentLaunchToolUseId: (input) =>
            Effect.map(subagentMessages(input, 1), (messages) => messages[0]?.parent_tool_use_id ?? null),
          subagentModel: (input) =>
            Effect.map(
              subagentMessages(input),
              (messages) =>
                messages
                  .toReversed()
                  .flatMap((message) => {
                    const model = (message.message as { model?: unknown } | undefined)?.model;
                    return message.type === "assistant" && typeof model === "string" && model !== "" ? [model] : [];
                  })[0] ?? null,
            ),
        }
      : {}),
    onOpen: (input) =>
      Effect.sync(() => {
        const options = input.options;
        stopHook = options.hooks?.Stop?.[0]?.hooks?.[0];
        opened.push({
          nativeThreadId: options.resume ?? options.sessionId,
          resumed: options.resume !== undefined,
          permissionMode: options.permissionMode,
        });
      }),
    onClose: (_, index) => Effect.sync(() => void closed.push(index)),
  });
  const adapter = yield* ClaudeAdapter.makeClaudeAdapter({
    instanceId: ClaudeAdapter.CLAUDE_DEFAULT_INSTANCE_ID,
    settings: Schema.decodeSync(ClaudeSettings)({}),
    // Without a folder of its own the adapter looks for output in the machine's.
    environment: { CLAUDE_CONFIG_DIR: configDir, CLAUDE_CODE_TMPDIR: "/nonexistent/tmp" },
    attachmentsDir,
    fileSystem,
    path,
    random,
    idAllocator,
    queryRunner: fake.runner,
    resolveSettings: async () => ({ effective: {}, provenance: {}, sources: [] }),
    continuationRequests: { offer: (request) => Effect.sync(() => void offers.push(request)) },
  });
  const threadId = ThreadId.make("thread-claude-events");
  const modelSelection = {
    instanceId: ClaudeAdapter.CLAUDE_DEFAULT_INSTANCE_ID,
    model: "claude-sonnet-4-6",
    options: [{ id: "effort", value: "high" }],
    ...scenario.modelSelection,
  };
  const runtimePolicy = ProviderAdapter.ProviderAdapterRuntimePolicy.make({
    runtimeMode: "full-access",
    interactionMode: "default",
    cwd: "/workspace",
    ...scenario.runtimePolicy,
  } as never);
  const harness = yield* AdapterHarness.open(adapter, {
    threadId,
    providerSessionId: ProviderSessionId.make("provider-session-claude-events"),
    modelSelection,
    runtimePolicy,
    promptSuggestions: Effect.succeed(false),
    backgroundCompaction: Effect.succeed(false),
  });
  const thread = yield* harness.ensureThread({
    threadId,
    title: "Events",
    modelSelection,
    runtimePolicy,
  });
  yield* settle;
  const providerSession = encodeSession(harness.session.providerSession);

  let turns = 0;
  let current: ProviderAdapter.ProviderAdapterTurnInput | undefined;
  let seen = harness.events().length;
  let now = START;
  const steps: Array<unknown> = [];
  for (const step of scenario.steps as ReadonlyArray<any>) {
    opened = [];
    closed = [];
    const offered = fake.controller.offers().length;
    const wakes = offers.length;
    const stopped = fake.controller.stoppedTaskIds().length;
    let done: Record<string, unknown> = step;
    if ("turn" in step || "wake" in step) {
      const text = "turn" in step ? step.turn : (offers.at(-1)?.detail ?? "Background task completed.");
      turns += 1;
      const attemptId = RunAttemptId.make(`attempt-${turns}`);
      const providerThread =
        harness.eventsOf("provider_thread.updated").at(-1)?.providerThread ??
        thread.currentProviderThread();
      const appThread = {
        ...thread.appThread,
        runtimeMode: runtimePolicy.runtimeMode,
        interactionMode: runtimePolicy.interactionMode,
        modelSelection,
        activeProviderThreadId: providerThread.id,
        updatedAt: yield* DateTime.now,
      };
      current = {
        appThread,
        threadId,
        runId: RunId.make(`run-${turns}`),
        runOrdinal: turns,
        providerTurnOrdinal: turns,
        attemptId,
        rootNodeId: NodeId.make(`node-${turns}`),
        providerThread,
        message: {
          createdBy: "wake" in step ? "agent" : "user",
          creationSource: "wake" in step ? "provider" : "web",
          messageId: MessageId.make(`message-${turns}`),
          text,
          attachments: [],
        },
        modelSelection,
        runtimePolicy,
      } as ProviderAdapter.ProviderAdapterTurnInput;
      yield* harness.session.startTurn(current);
      yield* settle;
      done = {
        turn: {
          appThread: encodeAppThread(appThread),
          providerThread: encodeProviderThread(providerThread),
          runtimeMode: runtimePolicy.runtimeMode,
          interactionMode: runtimePolicy.interactionMode,
          cwd: runtimePolicy.cwd,
          ordinal: turns,
          text,
          ...("wake" in step ? { wake: true } : {}),
          promptUuid: fake.controller.offers()[offered]?.uuid ?? null,
        },
      };
    } else if ("message" in step) {
      const message = resolvePrompts(placed(step.message), fake.controller.offers());
      if (step.process === undefined) yield* fake.controller.emit(message);
      else yield* fake.controller.emitTo(step.process, message);
      done = { ...step, message };
    } else if ("file" in step) {
      const file = path.join(configDir, step.file);
      yield* fileSystem.makeDirectory(path.dirname(file), { recursive: true });
      // Replaced by another file, as a new inode, not written over.
      if (step.replace) yield* fileSystem.writeFileString(`${file}.new`, step.text);
      if (step.replace) yield* fileSystem.rename(`${file}.new`, file);
      else yield* fileSystem.writeFileString(file, step.text, { flag: "a" });
    } else if ("advance" in step) {
      now += step.advance;
      yield* TestClock.adjust(step.advance);
    } else if ("retire" in step) {
      yield* offers[step.retire].clearIfCurrent();
    } else if ("await" in step) {
      const matched = yield* harness.session.awaitBackgroundTasks!({
        providerThread: current!.providerThread,
        taskIds: step.await,
        awaited: step.awaited ?? true,
        ...(step.needsUserAction === undefined ? {} : { needsUserAction: step.needsUserAction }),
      } as never);
      done = { ...step, matched };
    } else if ("interrupt" in step) {
      const providerTurnId = idAllocator.derive.providerTurn({
        driver: ClaudeAdapter.CLAUDE_PROVIDER,
        nativeTurnId: `turn:${current!.attemptId}`,
      });
      yield* harness.session
        .interruptTurn({ providerThread: current!.providerThread, providerTurnId })
        .pipe(Effect.forkScoped);
    } else if ("steer" in step) {
      const messageId = MessageId.make(`steer-${offered}`);
      const requeuedIfUnread = step.requeuedIfUnread === true;
      yield* harness.session.steerTurn({
        threadId,
        runId: current!.runId,
        providerThread: current!.providerThread,
        providerTurnId: idAllocator.derive.providerTurn({
          driver: ClaudeAdapter.CLAUDE_PROVIDER,
          nativeTurnId: `turn:${current!.attemptId}`,
        }),
        requeuedIfUnread,
        message: {
          createdBy: "user",
          creationSource: "web",
          messageId,
          text: step.steer,
          attachments: [],
        },
      });
      yield* settle;
      done = {
        steer: {
          text: step.steer,
          messageId,
          requeuedIfUnread,
          promptUuid: fake.controller.offers()[offered]!.uuid,
        },
      };
    } else if ("stop" in step) {
      const input = { hook_event_name: "Stop", session_id: session, stop_hook_active: false, session_crons: step.stop };
      yield* Effect.promise(() => stopHook(input, undefined, { signal: new AbortController().signal }));
    } else if ("permission" in step) {
      yield* fake.controller.requestToolPermission(step.permission).pipe(Effect.forkScoped);
    } else if ("exit" in step) {
      if (step.exit === null) yield* fake.controller.endStream;
      else yield* fake.controller.failStream(claudeRunnerError("messages", step.exit));
    }
    const message = (step as any).message;
    const files =
      message?.type === "user" ||
      message?.subtype?.startsWith("task_") ||
      "exit" in step ||
      scenario.files === true;
    yield* files ? settleFiles : settle;
    const events = harness.events();
    steps.push({
      now: DateTime.formatIso(DateTime.makeUnsafe(now)),
      ...done,
      ...(opened.length === 0 ? {} : { opened }),
      ...(closed.length === 0 ? {} : { closed }),
      ...(offers.length === wakes
        ? {}
        : {
            offers: offers.slice(wakes).map(({ threadId, providerThreadId, detail, notification }) => ({
              threadId,
              providerThreadId,
              detail,
              notification: notification === undefined ? null : encodeNotification(notification),
            })),
          }),
      ...(fake.controller.stoppedTaskIds().length === stopped
        ? {}
        : { stops: fake.controller.stoppedTaskIds().slice(stopped) }),
      events: events.slice(seen).map((event) => encodeEvent(event)),
    });
    seen = events.length;
    // The lines as written, so that a replay puts its own folder there.
    if (scenario.files && "message" in step) {
      const last = steps.at(-1) as { message: unknown };
      last.message = JSON.parse(JSON.stringify(last.message).replaceAll(configDir, "<config>"));
    }
  }

  const catalog = BUNDLED_CLAUDE_MODEL_CATALOG;
  const names = new Set<string>([modelSelection.model]);
  JSON.stringify(steps, (key, value) => {
    if ((key === "model" || key === "original_model" || key === "fallback_model" || key === "resolvedModel") && typeof value === "string") names.add(value);
    if (key === "modelUsage" && value !== null) for (const name of Object.keys(value)) names.add(name);
    return value;
  });
  // A transcript's lines are text in the steps.
  for (const step of scenario.steps) {
    if ("file" in step) for (const found of step.text.matchAll(/"model":"([^"]+)"/g)) names.add(found[1]!);
  }
  const out = {
    scenario: scenario.name,
    ...(scenario.files ? { files: true } : {}),
    session: providerSession,
    signedOutMessage: claudeSignedOutMessage({ configDir: CONFIG_DIR, cwd: "/workspace" }),
    modelSelection,
    models: Object.fromEntries(
      [...names].sort().map((name) => [
        name,
        {
          slug: resolveClaudeModelSlug(catalog, name),
          reported: resolveClaudeReportedModelSlug(catalog, name),
          contextWindow:
            resolveClaudeCatalogContextWindowTokens(catalog, { ...modelSelection, model: name }) ?? null,
          ...(scenario.files
            ? {
                efforts: (
                  getClaudeCatalogModelCapabilities(catalog, name).optionDescriptors?.find(
                    (candidate) => candidate.id === "effort" && candidate.type === "select",
                  ) as { options: ReadonlyArray<{ id: string }> } | undefined
                )?.options.map((option) => option.id) ?? [],
              }
            : {}),
        },
      ]),
    ),
    steps,
  };
  NodeFS.mkdirSync(OUT, { recursive: true });
  // One step a line: small enough to commit, and a change shows where it is.
  const { steps: all, ...head } = out;
  // Ids of plans are drawn elsewhere: number them, so that a second recording is the same.
  const plans: Array<string> = [];
  const text = [head, ...all]
    .map((line) => JSON.stringify(line))
    .join("\n")
    .replaceAll(scenario.files ? configDir : "<config>", "<config>")
    .replace(/"(plan:[^"]*:)([0-9a-f-]{36})"/g, (_, scope, id) => {
      if (!plans.includes(id)) plans.push(id);
      return `"${scope}${plans.indexOf(id)}"`;
    });
  NodeFS.writeFileSync(NodePath.join(OUT, `${scenario.name}.ndjson`), `${text}\n`);
});

describe("talia claude events", () => {
  for (const scenario of scenarios(fromTape)) {
    const random = makeRandom();
    it.effect(scenario.name, () =>
      record(scenario, random).pipe(Effect.scoped, Effect.provide(testLayer(random))),
    );
  }
});
