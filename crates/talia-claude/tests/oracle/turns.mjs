// Runs upstream's adapter, with its real query runner and the real SDK, against
// fake-claude.mjs, and records into tests/fixtures/turns.json how it starts the
// CLI, every line it writes to it, and the order of the events it emits.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { adapters, bare, crate, load } from "./upstream.mjs";
import { scenarios } from "./scenarios.mjs";

const Effect = await bare("effect/Effect");
const Exit = await bare("effect/Exit");
const FileSystem = await bare("effect/FileSystem");
const Layer = await bare("effect/Layer");
const Path = await bare("effect/Path");
const Result = await bare("effect/Result");
const Queue = await bare("effect/Queue");
const Schema = await bare("effect/Schema");
const Stream = await bare("effect/Stream");
const SecureRandom = await bare("effect/crypto/SecureRandom");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const HostProcess = await bare("@t3tools/shared/HostProcess");
const IdAllocator = await bare("@t3tools/provider-core/server/IdAllocator");
const McpSessions = await bare("@t3tools/provider-core/server/McpProviderSessions");
const Loggers = await bare("@t3tools/provider-core/server/ProviderEventLoggers");
const Harness = await load("packages/provider-testing/src/adapterHarness.ts");
const { ClaudeSettings, OrchestrationV2Notification } = await bare("@t3tools/contracts");
const PortScanner = await load("apps/server/src/preview/PortScanner.ts");
const Home = await load("apps/server/src/provider/Drivers/ClaudeHome.ts");
const Adapter = await load(`${adapters}/ClaudeAdapter.ts`);

const encodeNotification = Schema.encodeSync(OrchestrationV2Notification);
const fake = fileURLToPath(new URL("./fake-claude.mjs", import.meta.url));
const runner = Adapter.makeLayerQueryRunner().pipe(
  Layer.provide(PortScanner.layerTest),
  Layer.provide(
    Layer.succeed(Loggers.ProviderEventLoggers, { native: undefined, canonical: undefined }),
  ),
  Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);

/** Replaces the case's directory, and each random id by its number. */
const stable = (dir) => {
  const ids = [];
  const uuid = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;
  const text = (value) =>
    value.replaceAll(dir, "<dir>").replace(uuid, (id) => {
      if (!ids.includes(id)) ids.push(id);
      return `<id ${ids.indexOf(id)}>`;
    });
  const walk = (value) => {
    if (typeof value === "string") return text(value);
    if (Array.isArray(value)) return value.map(walk);
    if (value === null || typeof value !== "object") return value;
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, walk(item)]));
  };
  return walk;
};

const summary = (event) => {
  const part = Object.values(event).find((value) => typeof value?.status === "string");
  const own = event.type === "turn.terminal" || event.type === "steer.updated";
  const status = own ? event.status : part?.status;
  const phase = event.providerSession?.startupPhase;
  const failure = event.failure && `(${event.failure.class}) ${event.failure.message}`;
  const start = event.atPromptStart && "at the start of an answer";
  const suggested = event.type === "prompt_suggestion.updated" && event.text;
  const dropped = own && event.promptDropped && "prompt dropped";
  return [event.type, part?.type, event.type === "steer.updated" && event.messageId, status, phase, failure, start, event.chunk, suggested, dropped].filter(Boolean).join(" ");
};
/**
 * While a CLI is replaced, `launch` shows until `resume` does, but only if the
 * old one is gone by then. That is a race, so it is left out.
 */
const settled = (events) =>
  events.filter((event, at) => !(event.endsWith(" launch") && events[at + 1]?.endsWith(" resume")));

/** What a person is asked and what became of it, and how a compaction went. */
const isCard = (event) =>
  event.turnItem?.type === "compaction" ||
  event.type === "runtime_request.updated" ||
  /^(approval|user_input)_request$/.test(event.turnItem?.type ?? event.node?.kind);
const timeless = (value) =>
  JSON.parse(JSON.stringify(value), (_, item) =>
    typeof item === "string" && /^\d{4}-\d\d-\d\dT[\d:.]+Z$/.test(item) ? "<time>" : item,
  );

/** The innermost reason: what upstream wraps differs from case to case. */
const reason = (error) => {
  let at = error;
  while (at.cause instanceof Error) at = at.cause;
  const text = typeof at.cause === "string" ? at.cause : at.message;
  // The history worker dies of the SDK's error, and of its output only the
  // SDK's own code is kept.
  return text.startsWith("file:///") ? "the SDK failed" : text;
};

const transcript = (dir, session, entries) => {
  const project = path.join(dir, "work").replace(/[^a-zA-Z0-9]/g, "-");
  const folder = path.join(dir, "home/.claude/projects", project);
  fs.mkdirSync(folder, { recursive: true });
  const lines = entries.map((entry) =>
    `${JSON.stringify({ ...entry, sessionId: session })}\n`.replaceAll("<dir>", dir),
  );
  fs.writeFileSync(path.join(folder, `${session}.jsonl`), lines.join(""));
};

/** Points `<dir>/claude` at a copy of the fake that stands for one version. */
const install = (dir, version) => {
  const program = path.join(dir, "versions", `${version}.mjs`);
  fs.mkdirSync(path.dirname(program), { recursive: true });
  fs.copyFileSync(fake, program);
  fs.chmodSync(program, 0o755);
  fs.rmSync(path.join(dir, "claude"), { force: true });
  fs.symlinkSync(program, path.join(dir, "claude"));
};

/**
 * Plays the steps up to the next restart in one session. `outcome` collects,
 * for each step, the events and the error of the call if it failed.
 */
const play = (scenario, dir, steps, outcome, state) =>
  Effect.gen(function* () {
    // One that can be updated is behind a link, as installers leave it.
    const binaryPath = scenario.installed ? path.join(dir, "claude") : fake;
    const settings = Schema.decodeSync(ClaudeSettings)({ binaryPath, ...scenario.settings });
    const environment = yield* Home.mergeClaudeProcessEnvironment(settings, undefined, {
      PATH: process.env.PATH,
      HOME: path.join(dir, "home"),
      TALIA_FAKE_DIR: dir,
      ...scenario.environment,
    }).pipe(Effect.flatMap((merged) => Home.makeClaudeEnvironment(settings, merged)));
    const adapter = yield* Adapter.makeClaudeAdapter({
      instanceId: Adapter.CLAUDE_DEFAULT_INSTANCE_ID,
      settings,
      environment,
      attachmentsDir: path.join(dir, "attachments"),
      fileSystem: yield* FileSystem.FileSystem,
      path: yield* Path.Path,
      random: yield* SecureRandom.SecureRandom,
      idAllocator: yield* IdAllocator.IdAllocatorV2,
      queryRunner: yield* Adapter.ClaudeAgentSdkQueryRunner,
      continuationRequests: {
        offer: (request) => Queue.offer(state.offers, request).pipe(Effect.asVoid),
      },
    });
    const mcpSessions = yield* McpSessions.McpProviderSessions;
    const setMcp = ({ capabilities, ...config }) =>
      mcpSessions.set({
        ...config,
        environmentId: "environment-1",
        threadId: "thread-1",
        providerInstanceId: Adapter.CLAUDE_DEFAULT_INSTANCE_ID,
        browserToolsAvailable: capabilities.includes("preview"),
        capabilities: new Set(capabilities),
      });
    if (scenario.mcp) yield* setMcp(scenario.mcp);
    // The harness cannot start a resume turn, steer with attachments, nor open a
    // thread by resuming it.
    let resumesTurn = false;
    let compacts = false;
    let history;
    let steered;
    // The harness builds the turn itself and knows no setting for feedback.
    let feedback;
    let forked;
    // Only a rollback makes the harness go on with another provider thread.
    let copying;
    let live;
    const patched = {
      ...adapter,
      openSession: (input) =>
        adapter.openSession(input).pipe(
          Effect.tap((session) =>
            // What is said after the harness stopped listening counts too.
            Effect.gen(function* () {
              live = session;
              state.heard = [];
              state.relay = yield* Queue.unbounded();
              yield* Stream.runForEach(session.events, (event) => {
                state.heard.push(event);
                return Queue.offer(state.relay, event);
              }).pipe(Effect.ignore, Effect.forkDetach({ startImmediately: true }));
            }),
          ),
          Effect.map((session) => ({
            ...session,
            events: Stream.fromQueue(state.relay),
            startTurn: (turn) =>
              (compacts ? session.compactThread : session.startTurn)({
                ...turn,
                ...(resumesTurn && { resume: true }),
                ...(history !== undefined && { inlineContextLength: history }),
                ...(feedback !== undefined && { agentFeedback: feedback }),
              }),
            steerTurn: (steer) =>
              session.steerTurn(
                steered === undefined
                  ? steer
                  : { ...steer, message: { ...steer.message, attachments: steered } },
              ),
            rollbackThread: ({ providerThread, ...input }) =>
              copying !== undefined
                ? Effect.map(session.forkThread(copying(providerThread)), (copy) => ({
                    providerThread: copy,
                    copy,
                    messages: [],
                    runtimeRequests: [],
                  }))
                : session.rollbackThread({
                    ...input,
                    providerThread:
                      forked === undefined
                        ? providerThread
                        : {
                            ...providerThread,
                            nativeMetadata: {
                              ...providerThread.nativeMetadata,
                              forkHeadMessageId: forked,
                            },
                          },
                  }),
            ensureThread: (thread) =>
              state.thread === undefined
                ? session.ensureThread(thread)
                : session.resumeThread({ ...thread, providerThread: state.thread }),
          })),
        ),
    };
    const policy = (part) => ({ cwd: path.join(dir, "work"), ...part });
    const selection = (part) => ({ instanceId: Adapter.CLAUDE_DEFAULT_INSTANCE_ID, ...part });
    const harness = yield* Harness.open(patched, {
      threadId: "thread-1",
      providerSessionId: "session-1",
      modelSelection: selection(scenario.selection),
      runtimePolicy: policy(scenario.policy),
      promptSuggestions: Effect.succeed(scenario.suggestions === true),
      backgroundCompaction: Effect.succeed(scenario.backgroundCompaction === true),
    });
    const opened = yield* Effect.result(harness.ensureThread({ title: scenario.title }));
    if (Result.isFailure(opened)) {
      outcome.push({ events: [], error: reason(opened.failure) });
      return false;
    }
    const thread = opened.success;
    let seen = 0;
    let turn;
    const report = (result, offer) =>
      Effect.gen(function* () {
        // What follows the end of a turn, such as the end of the CLI.
        yield* Effect.sleep("300 millis");
        const events = harness.events().slice(seen);
        seen += events.length;
        const error = result && Result.isFailure(result) ? { error: reason(result.failure) } : {};
        const cards = timeless(events.filter(isCard));
        const budgets = events.flatMap((event) => {
          const used = event.providerThread?.nativeMetadata?.claudeAttachmentBudget;
          const notes = event.providerThread?.nativeMetadata?.claudeDeliveredAppContext;
          if (!scenario.budgets || !used) return [];
          const counted = [scenario.pathsInBudget ?? 0].flat();
          const paths = (counted[outcome.length] ?? counted[0]) * dir.length;
          return [{ ...used, bytesUsed: Math.max(0, used.bytesUsed - paths), notes }];
        });
        const usage = events.flatMap((event) => event.providerTurn?.turnTokenUsage ?? []);
        const commands = events.flatMap(({ turnItem: item }) =>
          scenario.commands && item?.type === "command_execution"
            ? [{ status: item.status, input: item.input, output: item.output, exitCode: item.exitCode }]
            : [],
        );
        outcome.push({
          events: settled(events.map(summary)),
          ...error,
          ...(cards.length > 0 && { cards }),
          ...(usage.length > 0 && { usage }),
          ...(budgets.length > 0 && { budgets }),
          ...(commands.length > 0 && { commands }),
          ...(offer && { offer }),
          ...(result?.success?.providerThread && rolledBack(result.success.providerThread)),
          ...(result?.success?.copy && { copied: messagesOf(result.success.copy) }),
          ...(result?.success && "prepared" in result.success && { prepared: result.success.prepared }),
          ...(result?.success && "applied" in result.success && taken(result.success.applied)),
          ...(scenario.backgroundCompaction && { copies: copies() }),
        });
        state.seen = seen;
        // A session that opens later resumes what a copy was applied to.
        state.thread = result?.success?.applied ?? thread.currentProviderThread();
        state.before.push(...events);
      });
    const projectFolder = () =>
      path.join(dir, "home/.claude/projects", path.join(dir, "work").replace(/[^a-zA-Z0-9]/g, "-"));
    /** How many transcripts there are. */
    const copies = () =>
      fs.existsSync(projectFolder())
        ? fs.readdirSync(projectFolder()).filter((name) => name.endsWith(".jsonl")).length
        : 0;
    /** What an apply answered, and what the copy holds then. */
    const taken = (applied) => ({
      applied: timeless(applied),
      rows: timeless(
        fs
          .readFileSync(path.join(projectFolder(), `${state.prepared.nativeThreadId}.jsonl`), "utf8")
          .trim()
          .split("\n")
          .map((row) => JSON.parse(row)),
      ),
    });
    /** How many messages the transcript of a copy has. */
    const messagesOf = ({ nativeThreadRef }) => {
      const project = path.join(dir, "work").replace(/[^a-zA-Z0-9]/g, "-");
      const file = path.join(dir, "home/.claude/projects", project, `${nativeThreadRef.nativeId}.jsonl`);
      const rows = fs.readFileSync(file, "utf8").trim().split("\n").map((row) => JSON.parse(row));
      return rows.filter(({ type }) => type === "user" || type === "assistant").length;
    };
    /** The thread as it is now, and the files that the case brought. */
    const rolledBack = (providerThread) => ({
      thread: timeless(providerThread),
      files: Object.keys(scenario.files ?? {}).flatMap((name) => {
        const file = path.join(dir, name);
        return fs.existsSync(file) ? [[name, fs.readFileSync(file, "utf8")]] : [];
      }),
    });
    const rollback = ({ to, transcript: entries, message, ofThread, forkHead }) => {
      const providerThread = thread.currentProviderThread();
      if (entries) transcript(dir, providerThread.nativeThreadRef.nativeId, entries);
      forked = forkHead;
      const checkpointId = `checkpoint-${to}`;
      if (to === 0) return thread.rollback({ type: "thread_start", checkpointId, appRunOrdinal: 0 });
      const latest = new Map();
      for (const { providerTurn } of [...state.before, ...harness.events()])
        if (providerTurn) latest.set(providerTurn.id, providerTurn);
      const turns = [...latest.values()];
      const target = turns.find((turn) => turn.ordinal === to);
      return thread.rollback(
        {
          type: "provider_turn",
          checkpointId,
          appRunOrdinal: to,
          providerTurn: ofThread ? { ...target, providerThreadId: ofThread } : target,
          ...(message && { message }),
        },
        turns,
      );
    };
    // The steps after it go on with the copy.
    const fork = ({ of, transcript: entries, message, head, unnamed, budget }) => {
      const current = thread.currentProviderThread();
      if (entries) transcript(dir, current.nativeThreadRef.nativeId, entries);
      const latest = new Map();
      for (const { providerTurn } of [...state.before, ...harness.events()])
        if (providerTurn) latest.set(providerTurn.id, providerTurn);
      const turns = [...latest.values()].map((turn) =>
        unnamed?.includes(turn.ordinal) ? { ...turn, nativeTurnRef: null } : turn,
      );
      copying = (source) => ({
        sourceProviderThread: {
          ...source,
          ...(head && {
            nativeConversationHeadRef: { driver: "claudeAgent", nativeId: head, strength: "weak" },
          }),
          ...(budget && {
            nativeMetadata: { ...source.nativeMetadata, claudeAttachmentBudget: budget },
          }),
        },
        targetThreadId: "thread-2",
        ...(of !== undefined && {
          sourceProviderTurns: turns,
          providerTurnId: turns.find((turn) => turn.ordinal === of)?.id ?? "provider-turn:none",
        }),
        ...(message && { message }),
      });
      const copied = thread.rollback({
        type: "thread_start",
        checkpointId: "checkpoint-0",
        appRunOrdinal: 0,
      });
      return Effect.ensuring(copied, Effect.sync(() => void (copying = undefined)));
    };
    const act = (step) => {
      // What a terminal's `claude --resume` left in the session meanwhile.
      if (step.transcript) {
        const { nativeId } = thread.currentProviderThread().nativeThreadRef;
        return Effect.sync(() => transcript(dir, nativeId, step.transcript));
      }
      if (step.fork) return fork(step.fork);
      if (step.rollback) return rollback(step.rollback);
      if (step.interrupt) {
        return turn.interrupt(step.interrupt.restart ? { requestRuntimeRestart: true } : {});
      }
      if (step.respond) {
        return turn.respond({
          requestId: harness.eventsOf("runtime_request.updated").at(-1).runtimeRequest.id,
          ...step.respond,
        });
      }
      const providerThread = thread.currentProviderThread();
      if (step.prepare) {
        const { transcript: entries, select } = step.prepare;
        if (entries) transcript(dir, providerThread.nativeThreadRef.nativeId, entries);
        const modelSelection = selection(select ?? scenario.selection);
        return live.prepareCompaction({ providerThread, modelSelection }).pipe(
          Effect.scoped,
          Effect.map((prepared) => {
            state.prepared = prepared;
            return { prepared };
          }),
        );
      }
      // A scenario that expects a copy and got none would show nothing below.
      if ((step.apply || step.discard) && !state.prepared) throw new Error("nothing was prepared");
      if (step.apply) {
        const { transcript: entries } = step.apply;
        if (entries) transcript(dir, providerThread.nativeThreadRef.nativeId, entries);
        return Effect.map(
          live.applyPreparedCompaction({ providerThread, prepared: state.prepared }),
          (applied) => ({ applied }),
        );
      }
      if (step.discard) {
        return Effect.as(live.discardPreparedCompaction(state.prepared), {});
      }
      if (step.select) {
        const modelSelection = selection(step.select);
        return live.applyModelSelection({ providerThread, modelSelection });
      }
      if (step.title) return live.applyThreadTitle({ providerThread, title: step.title });
      if (step.steer) {
        const { text, ...options } = step.steer;
        steered = options.attachments;
        return turn.steer(text, {
          ...options,
          messageId: `steer-${(state.steers += 1)}`,
          ...(options.selection && { modelSelection: selection(options.selection) }),
        });
      }
      throw new Error(`unknown step ${JSON.stringify(step)}`);
    };
    for (const step of steps) {
      if (step.update) {
        install(dir, "2");
        continue;
      }
      if (step.mcp) {
        yield* setMcp(step.mcp);
        continue;
      }
      if (!step.turn) {
        yield* report(yield* Effect.result(act(step)));
        continue;
      }
      const { text, during, leave, wakes, compact, ...options } = step.turn;
      let offer;
      if (wakes) {
        const { detail, notification } = yield* Queue.take(state.offers).pipe(Effect.timeout("20 seconds"));
        offer = { detail, notification: encodeNotification(notification) };
        // All that Claude says waits by then.
        yield* Effect.sleep("300 millis");
        Object.assign(options, { createdBy: "agent", creationSource: "provider" });
      }
      let from = harness.events().length;
      resumesTurn = options.resume === true;
      compacts = compact === true;
      history = options.inlineContextLength;
      feedback = options.agentFeedback;
      const started = yield* Effect.result(
        thread.startTurn(text, {
          ...options,
          runOrdinal: (state.turns += 1),
          attemptId: `attempt-${state.turns}`,
          runId: `run-${state.turns}`,
          rootNodeId: `node-${state.turns}`,
          messageId: `message-${state.turns}`,
          ...(options.selection && { modelSelection: selection(options.selection) }),
          ...(options.policy && { runtimePolicy: options.policy }),
        }),
      );
      if (Result.isFailure(started)) {
        yield* report(started, offer);
        continue;
      }
      turn = started.success;
      let failed;
      for (const { after, ...action } of during ?? []) {
        if (after !== undefined) yield* harness
          .awaitMatchingEvent(
            (event) => summary(event) === after && harness.events().indexOf(event) >= from,
            after,
          )
          .pipe(Effect.timeout("20 seconds"));
        from = harness.events().length;
        const done = yield* Effect.result(act(action));
        if (Result.isFailure(done)) failed = done;
      }
      if (leave) {
        yield* harness
          .awaitMatchingEvent((event) => summary(event) === leave, leave)
          .pipe(Effect.timeout("20 seconds"));
        yield* report();
        return true;
      }
      yield* turn.awaitTerminal().pipe(Effect.timeout("20 seconds"));
      yield* report(failed, offer);
    }
    return true;
  }).pipe(
    Effect.scoped,
    Effect.provideService(HostProcess.HomeDirectory, path.join(dir, "home")),
    Effect.provide(runner),
    Effect.provide(Harness.testLayer({ cwd: dir })),
    Effect.runPromiseExit,
  );

const run = async (scenario, dir) => {
  const outcome = [];
  const offers = await Effect.runPromise(Queue.unbounded());
  const state = { offers, turns: 0, steers: 0, thread: undefined, before: [] };
  let steps = [];
  for (const step of [...scenario.steps, undefined]) {
    if (step !== undefined && !step.restart) {
      steps.push(step);
      continue;
    }
    const exit = await play(scenario, dir, steps, outcome, state);
    if (Exit.isFailure(exit)) throw new Error(`${scenario.name}: ${exit.cause}`);
    await new Promise((resolve) => setTimeout(resolve, 300));
    const late = (state.heard ?? []).slice(state.seen);
    if (late.length > 0) outcome.at(-1).late = settled(late.map(summary));
    if (!exit.value) break;
    steps = [];
    if (step?.restart.transcript) {
      transcript(dir, state.thread.nativeThreadRef.nativeId, step.restart.transcript);
    }
  }
  return outcome;
};

const only = process.argv.slice(2);
const recorded = [];
for (const scenario of scenarios) {
  if (only.length > 0 && !only.includes(scenario.name)) continue;
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "talia-turns-")));
  try {
    for (const name of ["home", "work", "attachments"]) fs.mkdirSync(path.join(dir, name));
    for (const [name, content] of Object.entries(scenario.files ?? {})) {
      fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
      fs.writeFileSync(path.join(dir, name), content);
    }
    fs.writeFileSync(path.join(dir, "play.json"), JSON.stringify(scenario.play));
    if (scenario.installed) install(dir, "1");
    const outcome = await run(scenario, dir);
    const runs = [];
    for (let at = 0; fs.existsSync(path.join(dir, `run-${at}.json`)); at += 1) {
      const { env, ...rest } = JSON.parse(fs.readFileSync(path.join(dir, `run-${at}.json`)));
      // PWD and OLDPWD come from the shell between the SDK and the CLI.
      // The marker is the spawner's own and not part of what the adapter asks for.
      for (const name of ["PATH", "PWD", "OLDPWD", "TALIA_FAKE_DIR", "T3CODE_CLAUDE_CLI"])
        delete env[name];
      for (const line of rest.lines) if ("request_id" in line) line.request_id = "";
      const sorted = Object.fromEntries(Object.entries(env).toSorted());
      runs.push({ ...rest, env: sorted });
    }
    // The ids are numbered across the whole case.
    const walk = stable(dir);
    recorded.push({ ...scenario, runs: walk(runs), outcome: walk(outcome) });
  } finally {
    fs.rmSync(dir, { recursive: true });
  }
}
const text = `${JSON.stringify(recorded, null, 1)}\n`;
if (only.length > 0) console.log(text);
else fs.writeFileSync(`${crate}tests/fixtures/turns.json`, text);
process.exit(0);
