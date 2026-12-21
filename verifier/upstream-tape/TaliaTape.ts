// talia: records and plays back everything that crosses the boundary between the
// orchestration core and the provider side during one replay fixture run, and the
// order in which everything that can race happened (TaliaSched.ts).
// Not upstream code. See talia/verifier/README.md.
//
//   TALIA_TAPE_MODE=record  run the real adapter and write a tape per run to TALIA_TAPE_DIR
//   TALIA_TAPE_MODE=play    put a tape-playing adapter in place of the real one and follow the
//                           order on the tapes in TALIA_TAPE_DIR
//   (unset)                 do nothing
import * as NodeFs from "node:fs";
import * as NodePath from "node:path";

import { expect } from "@effect/vitest";
import {
  OrchestrationV2ProviderCapabilities,
  OrchestrationV2ConversationMessage,
  OrchestrationV2ProviderSession,
  OrchestrationV2ProviderThread,
  OrchestrationV2RuntimeRequest,
  OrchestrationV2Subagent,
  ProviderInstanceId,
} from "@t3tools/contracts";
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as ProviderContinuationRequests from "@t3tools/provider-core/server/ProviderContinuationRequests";
import type { ProviderReplayGate } from "@t3tools/provider-testing/replayGate";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import { TestClock } from "effect/testing";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Random from "effect/Random";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as Supervisor from "effect/Supervisor";

import * as TaliaSched from "./TaliaSched.ts";
import * as ProviderAdapterRegistry from "../src/orchestration-v2/ProviderAdapterRegistry.ts";

export const TAPE_FORMAT = 2;

// ---------------------------------------------------------------------------
// The tape
// ---------------------------------------------------------------------------

/** One line of the log; the kinds and their fields are described in the README. */
export type TapeEntry = { readonly k: string; readonly t: number } & Record<string, any>;

export interface TapeAdapterInfo {
  readonly instanceId: string;
  readonly driver: string;
  readonly checksVersionAtHandshake: boolean | null;
  readonly requiresInstallationWhileRunning: boolean | null;
  /** How long a session somebody looks at is kept, when the adapter has a say in it. */
  readonly viewedIdleTimeoutMs: number | null;
  /** Optional members the adapter has. */
  readonly members: ReadonlyArray<string>;
}

export interface Tape {
  readonly format: number;
  readonly upstreamCommit: string | null;
  readonly testName: string;
  readonly fixture: string;
  readonly driver: string;
  readonly workspace: string;
  /** How the recorder chose among the things that could happen next. */
  readonly policy: string;
  readonly registry: {
    readonly instances: ReadonlyArray<string>;
    readonly hasGetMetadata: boolean;
  };
  readonly adapters: ReadonlyArray<TapeAdapterInfo>;
  readonly entries: ReadonlyArray<TapeEntry>;
  /** Things the recorder saw that the format has no place for. Empty in a good tape. */
  readonly anomalies: ReadonlyArray<string>;
  /** How often the plain encoder and the contract encoder agreed, per kind of value. */
  readonly encodingChecks: Record<string, { same: number; differ: number; sample?: unknown }>;
}

/** What makes the core move. Everything else on the tape is a consequence or a note. */
const DECISIONS = new Set(["look", "commit", "commit.batch", "command.begin", "clock", "gate.release", "end"]);
/** Done by the provider side: playback does it. */
const OUTPUTS = new Set([
  "event",
  "continuation.offer",
  "gate.reached",
  "gate.finish_armed",
  "scope.closed",
]);
const NOTES = new Set(["query", "read", "mcp"]);

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

const EFFECT_PLACEHOLDER = "<effect>";
const FUNCTION_PLACEHOLDER = "<function>";

/**
 * Plain JSON form of a value that crossed the boundary: object keys as they are, dates as ISO
 * strings, absent keys left out. For the contract record types this is their wire form (the
 * recorder checks that against the contract encoder on every event and result it writes).
 */
export function encodePlain(value: unknown, seen: Set<object> = new Set()): unknown {
  if (value === undefined) return null;
  if (value === null) return null;
  switch (typeof value) {
    case "string":
    case "boolean":
      return value;
    case "number":
      return Number.isFinite(value) ? value : { $number: String(value) };
    case "bigint":
      return { $bigint: value.toString() };
    case "function":
      return FUNCTION_PLACEHOLDER;
    case "symbol":
      return { $symbol: String(value) };
    default:
      break;
  }
  const object = value as object;
  if (DateTime.isDateTime(object)) return DateTime.formatIso(object);
  if (object instanceof Date) return object.toISOString();
  if (Option.isOption(object)) {
    return Option.isSome(object) ? { $some: encodePlain(object.value, seen) } : { $none: true };
  }
  if (Effect.isEffect(object) && !(object instanceof Error)) return EFFECT_PLACEHOLDER;
  if (Stream.isStream(object)) return "<stream>";
  if (object instanceof URL) return object.href;
  if (object instanceof Uint8Array) return { $bytes: Buffer.from(object).toString("base64") };
  if (seen.has(object)) return "<circular>";
  seen.add(object);
  try {
    if (Array.isArray(object)) return object.map((item) => encodePlain(item, seen));
    if (object instanceof Map) {
      return { $map: [...object.entries()].map(([k, v]) => [encodePlain(k, seen), encodePlain(v, seen)]) };
    }
    if (object instanceof Set) return { $set: [...object.values()].map((v) => encodePlain(v, seen)) };
    if (object instanceof Error) {
      const out: Record<string, unknown> = {};
      const tag = (object as { _tag?: unknown })._tag;
      if (typeof tag === "string") out._tag = tag;
      else out.name = object.name;
      out.message = object.message;
      for (const key of Object.keys(object)) {
        if (key === "_tag" || key === "message" || key === "name" || key === "stack") continue;
        const item = (object as unknown as Record<string, unknown>)[key];
        if (item === undefined) continue;
        out[key] = encodePlain(item, seen);
      }
      // `new Error(message, { cause })` keeps its cause where Object.keys does not see it.
      const cause = (object as { cause?: unknown }).cause;
      if (cause !== undefined && !("cause" in out)) out.cause = encodePlain(cause, seen);
      return out;
    }
    // A key that is present and holds undefined is written as null: the contract encoder does
    // the same, and the core tells such a key from an absent one.
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(object)) {
      out[key] = encodePlain((object as Record<string, unknown>)[key], seen);
    }
    return out;
  } finally {
    seen.delete(object);
  }
}

function stable(value: unknown): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? "null";
  if (Array.isArray(value)) return `[${value.map(stable).join(",")}]`;
  const record = value as Record<string, unknown>;
  return `{${Object.keys(record)
    .toSorted()
    .map((key) => `${JSON.stringify(key)}:${stable(record[key])}`)
    .join(",")}}`;
}

interface Codec {
  readonly encode: (value: unknown) => unknown;
  readonly decode: (json: unknown) => unknown;
}

/**
 * Removes from a decoded value the keys its JSON form did not have. The contract decoders fill
 * in defaults (`pendingBackgroundTasks: []`), and the value the real adapter handed over had no
 * such key: what playback hands over must be what the adapter handed over.
 */
function pruneToJson(decoded: unknown, json: unknown): unknown {
  if (decoded === null || typeof decoded !== "object" || json === null || typeof json !== "object") {
    return decoded;
  }
  if (DateTime.isDateTime(decoded) || Option.isOption(decoded)) return decoded;
  if (Array.isArray(decoded)) {
    if (!Array.isArray(json)) return decoded;
    decoded.forEach((item, index) => pruneToJson(item, json[index]));
    return decoded;
  }
  if (Array.isArray(json)) return decoded;
  const record = decoded as Record<string, unknown>;
  const source = json as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    if (!(key in source)) {
      try {
        delete record[key];
      } catch {
        // frozen: left as it is
      }
    } else pruneToJson(record[key], source[key]);
  }
  return decoded;
}

function codecOf(schema: Schema.Top): Codec {
  const json = Schema.toCodecJson(schema as never);
  const decode = Schema.decodeUnknownSync(json as never) as (value: unknown) => unknown;
  return {
    encode: Schema.encodeUnknownSync(json as never) as (value: unknown) => unknown,
    decode: (value) => pruneToJson(decode(value), value),
  };
}

const ThreadSnapshot = Schema.Struct({
  providerThread: OrchestrationV2ProviderThread,
  messages: Schema.Array(OrchestrationV2ConversationMessage),
  reasoningMessageIds: Schema.optional(Schema.Array(Schema.String)),
  runtimeRequests: Schema.Array(OrchestrationV2RuntimeRequest),
  providerPayload: Schema.optional(Schema.Unknown),
});

const SubagentOutcome = Schema.Struct({
  status: Schema.Literals(["completed", "failed", "cancelled"]),
  completedAt: Schema.DateTimeUtc,
  result: OrchestrationV2Subagent.fields.result,
});

const lazy = <A>(make: () => A): (() => A) => {
  let value: A | undefined;
  return () => (value ??= make());
};

const eventCodec = lazy(() => codecOf(ProviderAdapter.ProviderAdapterEvent));

const providerSessionCodec = lazy(() => codecOf(OrchestrationV2ProviderSession));

/** Results that hold contract records. Every other member's result is plain data. */
const resultCodecs: Record<string, () => Codec> = {
  ensureThread: lazy(() => codecOf(OrchestrationV2ProviderThread)),
  resumeThread: lazy(() => codecOf(OrchestrationV2ProviderThread)),
  forkThread: lazy(() => codecOf(OrchestrationV2ProviderThread)),
  readThreadSnapshot: lazy(() => codecOf(ThreadSnapshot)),
  rollbackThread: lazy(() => codecOf(ThreadSnapshot)),
  getCapabilities: lazy(() => codecOf(OrchestrationV2ProviderCapabilities)),
  stopSubagent: lazy(() => codecOf(Schema.UndefinedOr(SubagentOutcome))),
};

/** Members answered from a table instead of taking part in the order of the log. */
const QUERY_MEMBERS = new Set([
  "getCapabilities",
  "planSelectionTransition",
  "needsOwnTurn",
  "getModelContextWindow",
  "canReuseContextUsage",
  "normalizeThreadLoadModelSelection",
  "nativeTurnKept",
  "isUsageLoginCurrent",
  "supportsRestartSteerReceipts",
  "isThreadArchived",
]);

const RUNTIME_PLAIN_MEMBERS = [
  "instanceId",
  "driver",
  "providerSessionId",
  "canResumeAfterRestart",
  "backgroundTasksEndWithProcess",
  "idleTimeoutMs",
  "compactionRequiresUnpinnedHead",
  "prefersMessageReferences",
  "reportsSteerAcceptance",
  "holdsTurnForBackgroundWait",
] as const;

/** Effects of an adapter that end when something about the provider's installation changes. */
const ADAPTER_SIGNALS = ["retired", "superseded", "preload"] as const;
/** Flags the core hands to `openSession` as effects the provider side may read at any time. */
const OPEN_FLAGS = ["promptSuggestions", "backgroundCompaction"] as const;

// ---------------------------------------------------------------------------
// Which tape is current
// ---------------------------------------------------------------------------

export type TapeMode = "record" | "play";

export function tapeMode(): TapeMode | undefined {
  const mode = process.env.TALIA_TAPE_MODE;
  return mode === "record" || mode === "play" ? mode : undefined;
}

function slug(text: string): string {
  return text
    .replace(/[^A-Za-z0-9._-]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .slice(0, 150);
}

export function tapeRelativePath(fixtureName: string, driver: string, testName: string): string {
  const registryRun = testName.includes(
    `runs ${fixtureName}/${driver} through OrchestratorV2 using deterministic replay`,
  );
  return registryRun
    ? NodePath.join(driver, `${slug(fixtureName)}.json`)
    : NodePath.join(driver, "extra", `${slug(testName)}.json`);
}

interface Session {
  readonly file: string;
  readonly relative: string;
  readonly sched: TaliaSched.Sched;
  readonly recorder?: Recorder;
  readonly player?: Player;
  readonly header: Pick<Tape, "testName" | "fixture" | "driver" | "workspace">;
}

let current: Session | undefined;

/** Called by the fixture runner before a run. */
export function beginTape(input: {
  readonly fixtureName: string;
  readonly driver: string;
  readonly workspace: string;
}): void {
  const mode = tapeMode();
  current = undefined;
  if (mode === undefined) return;
  const dir = process.env.TALIA_TAPE_DIR;
  if (dir === undefined || dir === "") throw new Error("TALIA_TAPE_MODE needs TALIA_TAPE_DIR.");
  const testName = expect.getState().currentTestName ?? "";
  const relative = tapeRelativePath(input.fixtureName, input.driver, testName);
  const file = NodePath.join(dir, relative);
  const sched = new TaliaSched.Sched();
  const base = {
    file,
    relative,
    sched,
    header: {
      testName,
      fixture: input.fixtureName,
      driver: input.driver,
      workspace: input.workspace,
    },
  };
  if (mode === "record") {
    const policy = process.env.TALIA_TAPE_POLICY ?? "core-first";
    current = { ...base, recorder: new Recorder(sched, policy, relative) };
  } else {
    const tape = JSON.parse(NodeFs.readFileSync(file, "utf8")) as Tape;
    current = { ...base, player: new Player(sched, tape, input.workspace) };
  }
}

/** One entry per line, so that a changed tape shows what changed. */
export function stringifyTape(tape: Tape): string {
  const { entries, ...head } = tape;
  const lines = entries.map((entry) => ` ${JSON.stringify(entry)}`).join(",\n");
  return `${JSON.stringify(head, null, 1).slice(0, -2)},\n "entries": [\n${lines}\n]}\n`;
}

/** Called by the fixture runner after a run, whether it passed or not. */
export function endTape(outcome: { readonly failed: boolean }): void {
  const session = current;
  current = undefined;
  if (session === undefined) return;
  session.sched.stop();
  const { recorder, player } = session;
  if (recorder !== undefined && !outcome.failed) {
    NodeFs.mkdirSync(NodePath.dirname(session.file), { recursive: true });
    NodeFs.writeFileSync(
      session.file,
      stringifyTape({
        format: TAPE_FORMAT,
        upstreamCommit: process.env.TALIA_UPSTREAM_COMMIT ?? null,
        ...session.header,
        policy: recorder.policy,
        registry: recorder.registryInfo,
        adapters: [...recorder.adapters.values()],
        anomalies: recorder.anomalies,
        encodingChecks: recorder.encodingChecks,
        entries: recorder.entries,
      }),
    );
  }
  const out = process.env.TALIA_TAPE_REPORT_DIR;
  if (out !== undefined && out !== "") {
    const file = NodePath.join(out, session.relative);
    NodeFs.mkdirSync(NodePath.dirname(file), { recursive: true });
    const report = (player ?? recorder)!.report(outcome.failed);
    NodeFs.writeFileSync(file, `${JSON.stringify(report, null, 1)}\n`);
  }
}

// ---------------------------------------------------------------------------
// Hooks the harness calls
// ---------------------------------------------------------------------------

/**
 * What the core draws its ids from. Upstream's runner gives it the generator that made the ids of
 * the fixture, so that some ids of the two are equal by accident; here they are all different.
 */
export const CORE_SEED = 0x7a11_a001;
const PROVIDER_SEED = 0x7a11_a002;

const STALL_MILLIS = Number(process.env.TALIA_TAPE_STALL_MS ?? "20000");

/** Runs the scenario one step at a time, and fails it when nothing more happens. */
export function guardRun<A, E, R>(run: Effect.Effect<A, E, R>): Effect.Effect<A, E | Error, R> {
  const session = current;
  if (session === undefined) return run;
  const { sched } = session;
  let timer: ReturnType<typeof setInterval> | undefined;
  const stall = Effect.callback<never, Error>((resume) => {
    // Counted in ticks, not read from a clock: scripts/heavy may freeze the process for a while.
    let last = -1;
    let ticks = 0;
    const fail = (why: string) => {
      const state = { why, busy: sched.whatIsBusy(), gates: sched.gates.map((gate) => gate.what) };
      sched.stop();
      session.player?.stop();
      resume(Effect.fail(new Error(`tape: ${JSON.stringify(state).slice(0, 4000)}`)));
    };
    timer = setInterval(() => {
      if (sched.off) return;
      const why = session.player?.divergence;
      if (why !== undefined) return fail(why);
      if (sched.steps !== last) {
        last = sched.steps;
        ticks = 0;
      } else if (++ticks * 100 > STALL_MILLIS) fail("stalled");
    }, 100);
  });
  return Effect.raceFirst(Effect.withSupervisor(run, sched.supervisor), stall).pipe(
    Effect.ensuring(
      Effect.sync(() => {
        clearInterval(timer);
        sched.stop();
        session.player?.stop();
      }),
    ),
  );
}

/** The scenario runner itself: it waits for things outside the core. */
export const asHarness = TaliaSched.onSide("harness");

/** In place of the scenario runner's pause between two looks at the core's state. */
export const pollPause = (otherwise: Effect.Effect<void>): Effect.Effect<void> =>
  Effect.suspend(() => TaliaSched.active()?.nextRest ?? otherwise);

/** Waits for the turn of something the harness does. */
export function harnessStep(entry: { readonly k: string } & Record<string, unknown>): Effect.Effect<void> {
  return Effect.suspend(() => {
    const session = current;
    if (session === undefined || session.sched.off) return Effect.void;
    return session.sched.gate(entry.k === "end" ? "end" : "harness", entry, () =>
      session.recorder?.log(entry),
    );
  });
}

/** The scenario's steps are done; what follows only reads. */
export const harnessEnd = Effect.suspend(() => harnessStep({ k: "end" }));
/** The scenario has read the final state. */
export const harnessDone = (): void => {
  current?.sched.stop();
  current?.player?.stop();
};

type Registry = ProviderAdapterRegistry.ProviderAdapterRegistryV2Shape;
type Adapter = ProviderAdapter.ProviderAdapter["Service"];
type Runtime = ProviderAdapter.ProviderAdapterSessionRuntime;

/** Wraps the orchestrator the scenario runner drives, so that its dispatches wait for their turn. */
export function wrapOrchestrator<T extends object>(orchestrator: T): T {
  const session = current;
  if (session === undefined) return orchestrator;
  const counts = new Map<string, number>();
  const dispatch = (command: { readonly type: string }) =>
    Effect.suspend(() => {
      const type = command.type;
      const n = counts.get(type) ?? 0;
      counts.set(type, n + 1);
      const inner = (
        orchestrator as unknown as { dispatch: (command: unknown) => Effect.Effect<unknown, unknown, unknown> }
      ).dispatch(command);
      return harnessStep({ k: "command.begin", type, n }).pipe(
        Effect.andThen(TaliaSched.onSide("core")(inner)),
        Effect.onExit((exit) =>
          Effect.sync(() => {
            const entry = { k: "command.end", type, n, ok: Exit.isSuccess(exit) };
            session.recorder?.log(entry);
            session.player?.happened(entry);
          }),
        ),
      );
    });
  return new Proxy(orchestrator, {
    get: (target, property, receiver) =>
      property === "dispatch" ? dispatch : Reflect.get(target, property, receiver),
  });
}

/**
 * `TestClock.adjust` for the scenario runner. The clock stops at every time something sleeps
 * until, and each move waits for its turn, so what a timer sets off is not overtaken by the
 * next move unless the tape says so.
 */
export function adjustClock(duration: Duration.Input): Effect.Effect<void> {
  return Effect.suspend(() => {
    const session = current;
    if (session === undefined || session.sched.off) return TestClock.adjust(duration);
    return TestClock.testClockWith((clock) =>
      Effect.gen(function* () {
        const target = clock.currentTimeMillisUnsafe() + Duration.toMillis(Duration.fromInputUnsafe(duration));
        while (clock.currentTimeMillisUnsafe() < target) {
          const what = { k: "clock", to: target };
          yield* session.sched.gate("clock", what, () => {
            const due = clock.stateUnsafe().sleeps.map(([at]) => at);
            // Playback stops where the tape does.
            if (session.player === undefined) {
              what.to = Math.min(target, ...due.filter((at) => at > clock.currentTimeMillisUnsafe()));
            }
            session.recorder?.log({ ...what });
          });
          if (session.sched.off) return yield* clock.setTime(target);
          yield* clock.setTime(what.to);
        }
      }),
    );
  });
}

/** Wraps the gate the harness shares with the scripted provider. */
export function wrapGate(gate: ProviderReplayGate, labels: ReadonlyArray<string>): ProviderReplayGate {
  const session = current;
  if (session?.recorder !== undefined) return session.recorder.wrapGate(gate, labels);
  if (session?.player !== undefined) session.player.gate = gate;
  return gate;
}

/**
 * Wraps the harness's registry layer (record), or replaces it (play). `services` is what the
 * harness provides to the provider side: the continuation queue and the MCP session service.
 */
export function wrapRegistryLayer<E>(
  makeRegistryLayer: () => Layer.Layer<
    ProviderAdapterRegistry.ProviderAdapterRegistryV2,
    E,
    McpProviderSessions.McpProviderSessions
  >,
): Layer.Layer<
  ProviderAdapterRegistry.ProviderAdapterRegistryV2,
  E,
  McpProviderSessions.McpProviderSessions
> {
  const session = current;
  if (session?.recorder !== undefined) {
    const recorder = session.recorder;
    const inner = makeRegistryLayer().pipe(
      Layer.provide(
        Layer.merge(
          Layer.succeed(Supervisor.Supervisor, undefined),
          Layer.merge(
            Layer.succeed(TaliaSched.CurrentSide, "provider"),
            Layer.succeed(Random.Random, recorder.random),
          ),
        ),
      ),
    );
    // The provider side sees wrapped services; the core keeps the real ones.
    const wrappedRequests = Layer.effect(
      ProviderContinuationRequests.ProviderContinuationRequests,
      Effect.gen(function* () {
        yield* recorder.captureClock;
        const requests = yield* ProviderContinuationRequests.ProviderContinuationRequests;
        return recorder.wrapContinuationRequests(requests);
      }),
    );
    const wrappedMcp = Layer.effect(
      McpProviderSessions.McpProviderSessions,
      Effect.gen(function* () {
        yield* recorder.captureClock;
        const mcp = yield* McpProviderSessions.McpProviderSessions;
        return recorder.wrapMcp(mcp);
      }),
    );
    return Layer.effect(
      ProviderAdapterRegistry.ProviderAdapterRegistryV2,
      Effect.gen(function* () {
        yield* recorder.captureClock;
        yield* recorder.captureRandom;
        const registry = yield* ProviderAdapterRegistry.ProviderAdapterRegistryV2;
        return yield* recorder.wrapRegistry(registry);
      }),
    ).pipe(
      Layer.provide(inner.pipe(Layer.provide(Layer.merge(wrappedRequests, wrappedMcp)))),
    ) as never;
  }
  if (session?.player !== undefined) {
    const player = session.player;
    return Layer.effect(
      ProviderAdapterRegistry.ProviderAdapterRegistryV2,
      Effect.gen(function* () {
        const requests = yield* ProviderContinuationRequests.ProviderContinuationRequests;
        yield* player.start(requests);
        return player.registry();
      }),
    ) as never;
  }
  return makeRegistryLayer();
}

// ---------------------------------------------------------------------------
// Recorder
// ---------------------------------------------------------------------------

interface ClockLike {
  currentTimeMillisUnsafe(): number;
}

/** A small seeded generator (mulberry32) for the recorder's choices. */
function seeded(text: string): () => number {
  let state = 2166136261;
  for (const char of text) state = Math.imul(state ^ char.charCodeAt(0), 16777619);
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let value = Math.imul(state ^ (state >>> 15), 1 | state);
    value = (value + Math.imul(value ^ (value >>> 7), 61 | value)) ^ value;
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
}

export class Recorder {
  /**
   * Which of the things that wait goes first:
   *   core-first      the core's own commits before anything new reaches it, then the one that
   *                   has waited longest, then a commit that had to wait for git, then the
   *                   harness's look at the state. A core that is faster than its providers, and
   *                   git and people that are slower than both.
   *   arrival         the one that has waited longest
   *   random:<seed>   any of them, drawn from a seeded generator
   * What the provider side hands over keeps its own order. The end of the scenario waits until
   * nothing else is left and the provider side has been quiet for a while.
   */
  private readonly draw: (() => number) | undefined;
  private quietAt: number | undefined;
  private quietTicks = 0;
  private quietTimer: ReturnType<typeof setTimeout> | undefined;
  /** How many entries the tape had when the harness last looked and found nothing. */
  private lookedAt = -1;

  constructor(
    readonly sched: TaliaSched.Sched,
    readonly policy: string,
    name: string,
  ) {
    this.draw = policy.startsWith("random:") ? seeded(`${policy}/${name}`) : undefined;
    sched.driver = { step: (gates, lookers) => this.step(gates, lookers) };
    let commit: Record<string, any> | undefined;
    this.openCommit = (entry) => {
      commit = entry;
    };
    TaliaSched.observer.stored = (events) => {
      if (commit === undefined) return;
      commit.stored = [
        ...(commit.stored ?? []),
        ...events.map((stored) => [stored.sequence, ...TaliaSched.describeEvent(stored.event)]),
      ];
    };
    TaliaSched.observer.batch = (taken) => {
      if (commit === undefined) return;
      commit.take = taken.map(([event, key, dropped]) => ({
        event: this.eventIndex.get(event as object) ?? null,
        key,
        ...(dropped ? { dropped } : {}),
      }));
    };
  }

  private readonly openCommit: (entry: Record<string, any> | undefined) => void;
  /** Where on the tape each event object the core was handed is. */
  private readonly eventIndex = new WeakMap<object, number>();

  /** Whether nothing has come from the provider side for a while. Looks again later if not. */
  private quiet(ticks: number): boolean {
    if (this.quietAt !== this.entries.length) {
      this.quietAt = this.entries.length;
      this.quietTicks = 0;
    }
    if (this.quietTicks >= ticks) return true;
    this.quietTimer ??= setTimeout(() => {
      this.quietTimer = undefined;
      this.quietTicks++;
      this.sched.touch();
    }, 5);
    return false;
  }

  private step(gates: ReadonlyArray<TaliaSched.Gate>, lookers: number): boolean {
    // A look that changed nothing is not worth a line.
    if (this.entries.at(-1)?.k === "look") {
      if (gates.every((gate) => this.lookGates.has(gate)) && lookers > 0) this.entries.pop();
      this.lookedAt = this.entries.length;
    }
    const output = gates.find((gate) => gate.kind === "output");
    const ready = gates.filter((gate) => (gate.kind === "output" ? gate === output : gate.kind !== "end"));
    if (lookers > 0 && this.lookedAt !== this.entries.length) {
      ready.push({ kind: "look", what: { k: "look" }, order: Infinity, slow: true, open: () => this.look(gates) });
    }
    if (ready.length === 0) {
      const end = gates.find((gate) => gate.kind === "end");
      if (end === undefined || !this.quiet(30)) return false;
      end.open();
      return true;
    }
    let gate: TaliaSched.Gate | undefined;
    if (this.draw !== undefined) gate = ready[Math.floor(this.draw() * ready.length)]!;
    else if (this.policy === "arrival") gate = ready[0]!;
    else {
      gate =
        ready.find((one) => !one.slow && (one.kind === "commit" || one.kind === "commit.batch")) ??
        ready.find((one) => !one.slow);
      if (gate === undefined) {
        // Only what takes a while is left: the provider side gets time to overtake it.
        if (!this.quiet(2)) return false;
        gate = ready[0]!;
      }
    }
    const others = ready.filter((other) => other !== gate).map((other) => other.what.k ?? other.kind);
    this.openCommit(undefined);
    if (gate.kind === "commit") {
      const what = stable(encodePlain(describeWrite(gate.what)));
      if (ready.some((one) => one !== gate && one.kind === "commit" && stable(encodePlain(describeWrite(one.what))) === what)) {
        this.anomaly(`two waiting commits look the same: ${what.slice(0, 300)}`);
      }
    }
    if (gate.kind === "commit" || gate.kind === "commit.batch") {
      const entry: Record<string, any> = {
        k: gate.kind,
        ...(gate.kind === "commit" ? { write: describeWrite(gate.what) } : {}),
        ...(others.length === 0 ? {} : { ready: others }),
      };
      this.log(entry);
      this.openCommit(this.entries.at(-1));
      gate.open();
      return true;
    }
    const at = this.entries.length;
    gate.open();
    const entry = this.entries[at];
    if (others.length > 0 && entry !== undefined) (entry as any).ready = others;
    return true;
  }

  private lookGates: ReadonlySet<TaliaSched.Gate> = new Set();
  private look(gates: ReadonlyArray<TaliaSched.Gate>) {
    this.lookGates = new Set(gates);
    this.log({ k: "look" });
    this.sched.look();
  }

  log(entry: Record<string, unknown>): void {
    if (this.sched.off) return;
    this.entries.push({ ...entry, t: this.now() } as TapeEntry);
  }

  /** What the provider side does waits for its turn, then is written down. */
  private output(entry: () => Record<string, unknown>, k: string): Effect.Effect<void> {
    return Effect.suspend(() => this.sched.gate("output", { k }, () => this.log(entry())));
  }

  /** Runs an effect of the provider side: its fibers are not the core's. */
  private provider<A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> {
    return effect.pipe(
      Effect.provideService(Random.Random, this.random),
      Effect.provideService(Supervisor.Supervisor, undefined),
      TaliaSched.onSide("provider"),
    );
  }

  /** The other way round: an effect of the core that the provider side runs. */
  private core<A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> {
    return Effect.withSupervisor(TaliaSched.onSide("core")(effect), this.sched.supervisor).pipe(
      Effect.provideService(Random.Random, this.coreRandom ?? this.random),
    );
  }

  report(failed: boolean) {
    return { failed, entries: this.entries.length, anomalies: this.anomalies };
  }

  readonly entries: Array<TapeEntry> = [];
  readonly anomalies: Array<string> = [];
  readonly adapters = new Map<string, TapeAdapterInfo>();
  readonly encodingChecks: Record<string, { same: number; differ: number; sample?: unknown }> = {};
  registryInfo: { instances: ReadonlyArray<string>; hasGetMetadata: boolean } = {
    instances: [],
    hasGetMetadata: false,
  };
  private clock: ClockLike | undefined;
  private nextCallId = 0;
  private nextSession = 0;
  private nextContinuation = 0;
  private nextBatch = 0;
  private readonly wrappedAdapters = new WeakMap<object, Adapter>();
  private readonly lastQuery = new Map<string, string>();

  readonly captureClock = Effect.clockWith((clock) =>
    Effect.sync(() => {
      this.clock = clock as unknown as ClockLike;
    }),
  );
  /** The provider side draws from its own generator: the core's ids do not depend on it. */
  readonly random = Effect.runSync(Effect.service(Random.Random).pipe(Random.withSeed(PROVIDER_SEED)));
  coreRandom: typeof this.random | undefined;
  readonly captureRandom = Effect.map(Effect.service(Random.Random), (random) => {
    this.coreRandom = random;
  });

  private now(): number {
    return this.clock === undefined ? -1 : this.clock.currentTimeMillisUnsafe();
  }

  private anomaly(text: string) {
    if (!this.anomalies.includes(text)) this.anomalies.push(text);
  }

  private check(kind: string, plain: unknown, viaSchema: unknown) {
    const entry = (this.encodingChecks[kind] ??= { same: 0, differ: 0 });
    if (stable(plain) === stable(viaSchema)) entry.same += 1;
    else {
      entry.differ += 1;
      entry.sample ??= { plain, viaSchema };
    }
  }

  private encodeEvent(event: unknown): unknown {
    const plain = encodePlain(event);
    try {
      const encoded = eventCodec().encode(event);
      this.check("event", plain, encoded);
      return encoded;
    } catch (cause) {
      this.anomaly(`event did not encode with the contract schema: ${String(cause).slice(0, 300)}`);
      return plain;
    }
  }

  private encodeError(error: unknown): unknown {
    const plain = encodePlain(error);
    const tag = (plain as { _tag?: unknown } | null)?._tag;
    if (typeof tag !== "string" || !errorClasses().has(tag)) {
      this.anomaly(
        `an error outside the adapter error union crossed the boundary: ${stable(plain).slice(0, 300)}`,
      );
      return plain;
    }
    try {
      this.check("error", plain, encodePlain(rebuildError(plain)));
    } catch (cause) {
      this.anomaly(`an error could not be rebuilt from its plain form: ${String(cause).slice(0, 300)}`);
    }
    return plain;
  }

  private encodeResult(member: string, value: unknown): unknown {
    const plain = encodePlain(value);
    const codec = resultCodecs[member];
    if (codec === undefined) return plain;
    try {
      const encoded = codec().encode(value);
      this.check(`result:${member}`, plain, encoded ?? null);
      return encoded ?? null;
    } catch (cause) {
      this.anomaly(`${member} result did not encode with its schema: ${String(cause).slice(0, 300)}`);
      return plain;
    }
  }

  private exitFields(member: string, exit: Exit.Exit<unknown, unknown>, mapOk?: (value: unknown) => unknown) {
    if (Exit.isSuccess(exit)) {
      return { ok: mapOk === undefined ? this.encodeResult(member, exit.value) : mapOk(exit.value) };
    }
    const failure = Cause.findErrorOption(exit.cause);
    if (Option.isSome(failure)) return { error: this.encodeError(failure.value) };
    if (Cause.hasInterruptsOnly(exit.cause)) return { interrupted: true as const };
    return { defect: Cause.pretty(exit.cause).slice(0, 2000) };
  }

  /** Wraps an Effect so that its start and its exit are written to the log. */
  private call<A, E, R>(
    scope: string,
    member: string,
    args: ReadonlyArray<unknown>,
    effect: Effect.Effect<A, E, R>,
    options: { readonly session?: number; readonly mapOk?: (value: unknown) => unknown } = {},
  ): Effect.Effect<A, E, R> {
    return Effect.suspend(() => {
      const id = this.nextCallId++;
      this.log({
        k: "call.begin",
        id,
        scope,
        member,
        args: args.map((arg) => encodePlain(arg)),
        ...(options.session === undefined ? {} : { session: options.session }),
      });
      return this.provider(effect).pipe(
        Effect.onExit((exit) => {
          const entry = { k: "call.end", id, ...this.exitFields(member, exit, options.mapOk) };
          return "interrupted" in entry
            ? Effect.sync(() => this.log(entry))
            : this.output(() => entry, "call.end");
        }),
      );
    });
  }

  private query(scope: string, member: string, args: ReadonlyArray<unknown>, outcome: object) {
    const encodedArgs = args.map((arg) => encodePlain(arg));
    const key = `${scope}\u0000${member}\u0000${stable(encodedArgs)}`;
    const value = stable(outcome);
    // Only the first answer and each change of answer is written.
    if (this.lastQuery.get(key) === value) return;
    this.lastQuery.set(key, value);
    this.log({ k: "query", scope, member, args: encodedArgs, ...outcome });
  }

  private queryEffect<A, E, R>(
    scope: string,
    member: string,
    args: ReadonlyArray<unknown>,
    effect: Effect.Effect<A, E, R>,
  ): Effect.Effect<A, E, R> {
    return effect.pipe(
      Effect.onExit((exit) =>
        Effect.sync(() => {
          const fields = this.exitFields(member, exit);
          if ("interrupted" in fields) return;
          this.query(scope, member, args, fields);
        }),
      ),
    );
  }

  // -- registry and adapter ------------------------------------------------

  wrapRegistry(registry: Registry): Effect.Effect<Registry> {
    const self = this;
    return Effect.gen(function* () {
      const instances = yield* registry.list();
      self.registryInfo = {
        instances: [...instances],
        hasGetMetadata: registry.getMetadata !== undefined,
      };
      for (const instanceId of instances) {
        const adapter = yield* registry.get(instanceId).pipe(Effect.orDie);
        self.wrapAdapter(adapter);
      }
      const wrapped: Registry = {
        get: (instanceId) =>
          registry.get(instanceId).pipe(
            Effect.map((adapter) => self.wrapAdapter(adapter)),
            Effect.tapError((error) =>
              Effect.sync(() => {
                if (
                  (error as { _tag?: string })._tag !== "ProviderAdapterRegistryLookupError" ||
                  instances.includes(instanceId)
                ) {
                  self.anomaly(`registry.get(${instanceId}) failed: ${stable(encodePlain(error))}`);
                }
              }),
            ),
          ),
        list: () =>
          registry.list().pipe(
            Effect.tap((listed) =>
              Effect.sync(() => {
                if (stable(listed) !== stable(instances)) {
                  self.anomaly(`registry.list changed to ${stable(listed)}`);
                }
              }),
            ),
          ),
        ...(registry.getMetadata === undefined
          ? {}
          : {
              getMetadata: (instanceId: ProviderInstanceId) =>
                self.queryEffect(
                  "registry",
                  "getMetadata",
                  [instanceId],
                  registry.getMetadata!(instanceId),
                ),
            }),
      };
      return wrapped;
    });
  }

  wrapAdapter(adapter: Adapter): Adapter {
    const known = this.wrappedAdapters.get(adapter);
    if (known !== undefined) return known;
    const scope = `adapter:${adapter.instanceId}`;
    const info: TapeAdapterInfo = {
      instanceId: adapter.instanceId,
      driver: adapter.driver,
      checksVersionAtHandshake: adapter.checksVersionAtHandshake ?? null,
      requiresInstallationWhileRunning: adapter.requiresInstallationWhileRunning ?? null,
      viewedIdleTimeoutMs: adapter.viewedIdlePolicy?.().timeoutMs ?? null,
      members: [...ADAPTER_SIGNALS, "needsOwnTurn"].filter(
        (member) => (adapter as Record<string, unknown>)[member] !== undefined,
      ),
    };
    const before = this.adapters.get(adapter.instanceId);
    if (before !== undefined && stable(before) !== stable(info)) {
      this.anomaly(`two adapters for ${adapter.instanceId} differ`);
    }
    this.adapters.set(adapter.instanceId, info);
    const known_keys = new Set([
      "instanceId",
      "driver",
      "checksVersionAtHandshake",
      "requiresInstallationWhileRunning",
      "viewedIdlePolicy",
      ...ADAPTER_SIGNALS,
      "getCapabilities",
      "planSelectionTransition",
      "needsOwnTurn",
      "openSession",
    ]);
    const self = this;
    const cache = new Map<PropertyKey, unknown>();
    const wrapped = new Proxy(adapter, {
      get(target, key) {
        const value = Reflect.get(target, key, target);
        if (typeof key !== "string") return value;
        if (cache.has(key)) return cache.get(key);
        if (!known_keys.has(key) && value !== undefined) {
          self.anomaly(`the core read adapter member ${key}, which the format does not know`);
        }
        let out: unknown = value;
        if (key === "openSession") {
          out = (input: ProviderAdapter.ProviderAdapterOpenSessionInput) =>
            self.openSession(target, scope, input);
        } else if ((ADAPTER_SIGNALS as ReadonlyArray<string>).includes(key) && Effect.isEffect(value)) {
          out = self.call(scope, key, [], value as Effect.Effect<void>);
        } else if (key === "viewedIdlePolicy" && typeof value === "function") {
          out = () => {
            const policy: ProviderAdapter.ViewedIdlePolicy = Reflect.apply(value, target, []);
            if (policy.timeoutMs !== info.viewedIdleTimeoutMs) {
              self.anomaly(`viewedIdlePolicy changed to ${policy.timeoutMs}`);
            }
            return {
              timeoutMs: policy.timeoutMs,
              invalidated: self.call(scope, "viewedIdlePolicy/invalidated", [], policy.invalidated),
            };
          };
        } else if (typeof value === "function") {
          out = (...args: Array<unknown>) => {
            const result = Reflect.apply(value, target, args);
            return Effect.isEffect(result)
              ? self.queryEffect(scope, key, args, result as Effect.Effect<unknown, unknown>)
              : (self.query(scope, key, args, { ok: encodePlain(result) }), result);
          };
        }
        cache.set(key, out);
        return out;
      },
    });
    this.wrappedAdapters.set(adapter, wrapped);
    return wrapped;
  }

  private openSession(
    adapter: Adapter,
    scope: string,
    input: ProviderAdapter.ProviderAdapterOpenSessionInput,
  ) {
    const self = this;
    return Effect.suspend(() => {
      const session = self.nextSession++;
      const state = { opened: false };
      const wrappedInput: ProviderAdapter.ProviderAdapterOpenSessionInput = { ...input };
      for (const flag of OPEN_FLAGS) {
        const effect = input[flag];
        if (effect === undefined) continue;
        (wrappedInput as Record<string, unknown>)[flag] = self.callback(
          `session:${session}`,
          flag,
          effect,
          (value) => value,
        );
      }
      const open = Effect.gen(function* () {
        const inner = yield* Scope.make();
        // The core closes the session: the adapter's own finalizers are the provider side's work.
        yield* Effect.addFinalizer((exit) =>
          Effect.sync(() => {
            if (state.opened) self.log({ k: "scope.closing", session });
          }).pipe(
            Effect.andThen(self.provider(Scope.close(inner, exit))),
            Effect.andThen(
              Effect.suspend(() =>
                state.opened ? self.output(() => ({ k: "scope.closed", session }), "scope.closed") : Effect.void,
              ),
            ),
          ),
        );
        const runtime = yield* adapter.openSession(wrappedInput).pipe(Scope.provide(inner));
        state.opened = true;
        return self.wrapRuntime(runtime, session);
      });
      return self.call(scope, "openSession", [input], open, {
        session,
        mapOk: (runtime) => self.runtimeShape(runtime as Runtime),
      });
    });
  }

  private readonly shapes = new WeakMap<object, Record<string, unknown>>();

  private runtimeShape(wrapped: Runtime): Record<string, unknown> {
    return this.shapes.get(wrapped) ?? {};
  }

  /** A provider-side call back into something the core handed over that only reads a flag. */
  private callback<A, E, R>(
    scope: string,
    member: string,
    effect: Effect.Effect<A, E, R>,
    mapOk: (value: A) => unknown,
  ): Effect.Effect<A, E, R> {
    return Effect.tap(effect, (value) =>
      Effect.sync(() => this.log({ k: "read", scope, member, value: encodePlain(mapOk(value)) })),
    );
  }

  /** The provider side runs an effect the core passed to `dispatchIfCurrent`. */
  private coreEffect<A, E, R>(scope: string, effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> {
    return Effect.suspend(() => {
      const id = this.nextCallId++;
      return this.output(() => ({ k: "callback.begin", id, scope }), "callback.begin").pipe(
        Effect.andThen(
          this.core(
            effect.pipe(
              Effect.onExit((exit) =>
                Effect.sync(() => this.log({ k: "callback.end", id, ok: Exit.isSuccess(exit) })),
              ),
            ),
          ),
        ),
      );
    });
  }

  // -- runtime -------------------------------------------------------------

  private wrapRuntime(runtime: Runtime, session: number): Runtime {
    const self = this;
    const scope = `session:${session}`;
    const record = runtime as unknown as Record<string, unknown>;
    const members: Array<string> = [];
    const nested: Record<string, Array<string>> = {};
    for (const key of Object.keys(record)) {
      const value = record[key];
      if (value === undefined) continue;
      if ((RUNTIME_PLAIN_MEMBERS as ReadonlyArray<string>).includes(key) || key === "providerSession") {
        continue;
      }
      members.push(key);
      if (
        typeof value === "object" &&
        value !== null &&
        !Effect.isEffect(value) &&
        !Stream.isStream(value)
      ) {
        nested[key] = Object.keys(value).filter(
          (inner) => (value as Record<string, unknown>)[inner] !== undefined,
        );
      }
    }
    const shape: Record<string, unknown> = { members: members.toSorted() };
    if (Object.keys(nested).length > 0) shape.nested = nested;
    for (const key of RUNTIME_PLAIN_MEMBERS) {
      if (record[key] !== undefined) shape[key] = encodePlain(record[key]);
    }
    const plainSession = encodePlain(runtime.providerSession);
    try {
      const encoded = providerSessionCodec().encode(runtime.providerSession);
      this.check("providerSession", plainSession, encoded);
      shape.providerSession = encoded;
    } catch (cause) {
      this.anomaly(`providerSession did not encode: ${String(cause).slice(0, 300)}`);
      shape.providerSession = plainSession;
    }
    const lastRead = new Map<string, string>();
    lastRead.set("providerSession", stable(shape.providerSession));
    for (const key of RUNTIME_PLAIN_MEMBERS) lastRead.set(key, stable(shape[key] ?? null));

    let streams = 0;
    const wrapEvents = (events: Stream.Stream<ProviderAdapter.ProviderAdapterEvent, unknown>) =>
      Stream.suspend(() => {
        streams += 1;
        if (streams > 1) self.anomaly(`the event stream of session ${session} was read ${streams} times`);
        self.log({ k: "stream.start", session });
        // The adapter's stream is read on the provider side; what it yields waits for its turn.
        return Stream.unwrap(
          Effect.gen(function* () {
            const handed = yield* Queue.unbounded<any, unknown>();
            let ended = false;
            yield* events.pipe(
              Stream.chunks,
              Stream.runForEach((batch) =>
                self.sched
                  .gate("output", { k: "event" }, () => {
                    const number = self.nextBatch++;
                    for (const event of batch) {
                      self.eventIndex.set(event as object, self.entries.length);
                      if (event.type === "turn_item.updated") {
                        self.eventIndex.set(event.turnItem, self.entries.length);
                      }
                      self.log({ k: "event", session, batch: number, event: self.encodeEvent(event) });
                    }
                  })
                  .pipe(Effect.andThen(Queue.offer(handed, batch))),
              ),
              Effect.onExit((exit) => {
                const fields = Exit.isSuccess(exit) ? {} : self.exitFields("events", exit);
                if ("interrupted" in fields) return Effect.void;
                return self
                  .output(() => ({ k: "stream.end", session, ...fields }), "stream.end")
                  .pipe(
                    Effect.andThen(
                      Effect.sync(() => {
                        ended = true;
                        if (Exit.isSuccess(exit)) Queue.endUnsafe(handed as never);
                        else Queue.failCauseUnsafe(handed, exit.cause as never);
                      }),
                    ),
                  );
              }),
              Effect.exit,
              (effect) => self.provider(Effect.forkScoped(effect)),
            );
            return Stream.fromQueue(handed).pipe(
              Stream.flattenArray,
              Stream.onExit((exit) =>
                Effect.sync(() => {
                  if (ended || Exit.isSuccess(exit) || !Cause.hasInterruptsOnly(exit.cause)) return;
                  ended = true;
                  self.log({ k: "stream.end", session, interrupted: true });
                }),
              ),
            );
          }),
        ) as Stream.Stream<ProviderAdapter.ProviderAdapterEvent, unknown>;
      });

    const cache = new Map<string, unknown>();
    const wrapMember = (memberScope: string, key: string, value: unknown, target: object): unknown => {
      if (Stream.isStream(value)) {
        if (key !== "events") self.anomaly(`${memberScope}.${key} is a stream the format does not know`);
        return wrapEvents(value as Stream.Stream<ProviderAdapter.ProviderAdapterEvent, unknown>);
      }
      if (Effect.isEffect(value)) {
        if (key === "subscribeEvents") {
          self.anomaly("an adapter runtime has subscribeEvents");
        }
        return self.call(memberScope, key, [], value as Effect.Effect<unknown, unknown>);
      }
      if (typeof value === "function" && key === "onTurnItemDelivered") {
        return (item: object) => {
          self.log({ k: "delivered", session, event: self.eventIndex.get(item) ?? null });
          Reflect.apply(value, target, [item]);
        };
      }
      if (typeof value === "function") {
        return (...args: Array<unknown>) => {
          const result = Reflect.apply(value, target, args);
          if (Effect.isEffect(result)) {
            return QUERY_MEMBERS.has(key)
              ? self.queryEffect(memberScope, key, args, result as Effect.Effect<unknown, unknown>)
              : self.call(memberScope, key, args, result as Effect.Effect<unknown, unknown>);
          }
          if (!QUERY_MEMBERS.has(key)) {
            self.anomaly(`${memberScope}.${key} answered without an Effect and is not a known query`);
          }
          self.query(memberScope, key, args, { ok: encodePlain(result) });
          return result;
        };
      }
      if (typeof value === "object" && value !== null) {
        const inner = value as Record<string, unknown>;
        const innerCache = new Map<string, unknown>();
        return new Proxy(inner, {
          get(innerTarget, innerKey) {
            const innerValue = Reflect.get(innerTarget, innerKey, innerTarget);
            if (typeof innerKey !== "string" || innerValue === undefined) return innerValue;
            if (!innerCache.has(innerKey)) {
              innerCache.set(
                innerKey,
                wrapMember(`${memberScope}/${key}`, innerKey, innerValue, innerTarget),
              );
            }
            return innerCache.get(innerKey);
          },
        });
      }
      return value;
    };

    const wrapped = new Proxy(runtime, {
      get(target, key) {
        const value = Reflect.get(target, key, target);
        if (typeof key !== "string") return value;
        if (key === "providerSession" || (RUNTIME_PLAIN_MEMBERS as ReadonlyArray<string>).includes(key)) {
          let encoded: unknown;
          try {
            encoded =
              key === "providerSession" ? providerSessionCodec().encode(value) : encodePlain(value);
          } catch {
            encoded = encodePlain(value);
          }
          const text = stable(encoded ?? null);
          if (lastRead.get(key) !== text) {
            lastRead.set(key, text);
            self.log({ k: "read", scope, member: key, value: encoded });
          }
          return value;
        }
        if (value === undefined) return value;
        if (!cache.has(key)) cache.set(key, wrapMember(scope, key, value, target));
        return cache.get(key);
      },
    });
    this.shapes.set(wrapped, shape);
    return wrapped;
  }

  // -- the other channels --------------------------------------------------

  wrapContinuationRequests(
    requests: ProviderContinuationRequests.ProviderContinuationRequests["Service"],
  ): ProviderContinuationRequests.ProviderContinuationRequests["Service"] {
    const self = this;
    return {
      take: Effect.suspend(() => {
        self.anomaly("the provider side took from the continuation queue");
        return requests.take;
      }),
      offer: (request) =>
        Effect.suspend(() => {
          const continuation = self.nextContinuation++;
          const scope = `continuation:${continuation}`;
          const { dispatchIfCurrent, clearIfCurrent, onRunEndedWithoutStarting, ...data } = request;
          const callbacks = [
            ...(dispatchIfCurrent === undefined ? [] : ["dispatchIfCurrent"]),
            ...(clearIfCurrent === undefined ? [] : ["clearIfCurrent"]),
            ...(onRunEndedWithoutStarting === undefined ? [] : ["onRunEndedWithoutStarting"]),
          ];
          return self
            .output(
              () => ({
                k: "continuation.offer",
                continuation,
                request: encodePlain(data),
                callbacks,
              }),
              "continuation.offer",
            )
            .pipe(
              Effect.andThen(
                requests.offer({
                  ...data,
                  ...(dispatchIfCurrent === undefined
                    ? {}
                    : {
                        dispatchIfCurrent: <A, E, R>(effect: Effect.Effect<A, E, R>) =>
                          self.call(
                            scope,
                            "dispatchIfCurrent",
                            [],
                            dispatchIfCurrent(self.coreEffect(scope, effect)),
                            { mapOk: (option) => ({ ran: Option.isSome(option as Option.Option<A>) }) },
                          ),
                      }),
                  ...(clearIfCurrent === undefined
                    ? {}
                    : { clearIfCurrent: () => self.call(scope, "clearIfCurrent", [], clearIfCurrent()) }),
                  ...(onRunEndedWithoutStarting === undefined
                    ? {}
                    : {
                        onRunEndedWithoutStarting: () =>
                          self.call(scope, "onRunEndedWithoutStarting", [], onRunEndedWithoutStarting()),
                      }),
                }),
              ),
            );
        }),
    };
  }

  wrapMcp(
    mcp: McpProviderSessions.McpProviderSessions["Service"],
  ): McpProviderSessions.McpProviderSessions["Service"] {
    const self = this;
    return new Proxy(mcp, {
      get(target, key) {
        const value = Reflect.get(target, key, target);
        if (typeof key !== "string" || typeof value !== "function") return value;
        return (...args: Array<unknown>) => {
          const result = Reflect.apply(value, target, args);
          if (!Effect.isEffect(result)) return result;
          return (result as Effect.Effect<unknown>).pipe(
            Effect.tap((ok) =>
              Effect.sync(() => {
                self.log({
                  k: "mcp",
                  member: key,
                  args: args.map((arg) => encodePlain(arg)),
                  ok: encodePlain(ok),
                });
              }),
            ),
          );
        };
      },
    });
  }

  wrapGate(gate: ProviderReplayGate, labels: ReadonlyArray<string>): ProviderReplayGate {
    const configured = new Set(labels);
    return {
      ...gate,
      beforeEmit: (label, signal) =>
        label === undefined || !configured.has(label)
          ? gate.beforeEmit(label, signal)
          : new Promise<void>((resolve) => {
              this.sched.enter("output", { k: "gate.reached" }, () => {
                this.log({ k: "gate.reached", label });
                resolve(gate.beforeEmit(label, signal));
              });
            }),
      recordFinishArmed: (debounce) => {
        this.sched.enter("output", { k: "gate.finish_armed" }, () => {
          this.log({
            k: "gate.finish_armed",
            debounceMillis: Duration.toMillis(Duration.fromInputUnsafe(debounce)),
          });
          gate.recordFinishArmed(debounce);
        });
      },
    };
  }
}

/** Which write of the event sink waits, by what it was asked to write. */
function describeWrite(what: { readonly method: string; readonly input?: any }): Record<string, unknown> {
  const { method, input } = what;
  if (input === undefined) return { method };
  return {
    method,
    ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
    ...(input.commandType === undefined ? {} : { commandType: input.commandType }),
    ...(input.activeAttemptId === undefined
      ? {}
      : { onlyIf: [input.activeAttemptId, input.expectedStatus ?? input.expectedLastRunOrdinal ?? null] }),
    events: (input.events ?? [input.event]).map(TaliaSched.describeEvent),
    ...(input.effects === undefined || input.effects.length === 0
      ? {}
      : { effects: input.effects.map((effect: any) => effect.request?.type ?? null) }),
  };
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

const errorClasses = lazy(() => {
  const classes = new Map<string, new (fields: Record<string, unknown>) => unknown>();
  const union = ProviderAdapter.ProviderAdapterError as unknown as {
    members: ReadonlyArray<new (fields: Record<string, unknown>) => unknown>;
  };
  for (const member of union.members) {
    const tag = (member as unknown as { name: string }).name;
    classes.set(tag, member);
  }
  return classes;
});

/** A cause below the first error: only what upstream reads from one (`_tag`, `message`, fields, `cause`). */
function rebuildCause(plain: unknown): unknown {
  if (plain === null || typeof plain !== "object" || Array.isArray(plain)) return plain;
  const record = plain as Record<string, unknown>;
  if (typeof record.message !== "string") return plain;
  const error = new Error(record.message);
  for (const [key, value] of Object.entries(record)) {
    if (key === "message") continue;
    Object.defineProperty(error, key, {
      value: key === "cause" ? rebuildCause(value) : value,
      enumerable: key !== "name",
      writable: true,
      configurable: true,
    });
  }
  if (typeof record._tag === "string" && record.name === undefined) {
    Object.defineProperty(error, "name", { value: record._tag, writable: true, configurable: true });
  }
  return error;
}

/** The error an adapter raised, from its plain form. */
export function rebuildError(plain: unknown): unknown {
  if (plain === null || typeof plain !== "object") return plain;
  const record = plain as Record<string, unknown>;
  const cls = typeof record._tag === "string" ? errorClasses().get(record._tag) : undefined;
  if (cls === undefined) return rebuildCause(plain);
  const fields: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(record)) {
    if (key === "_tag" || key === "message") continue;
    fields[key] = key === "cause" ? rebuildCause(value) : value;
  }
  return new cls(fields);
}

// ---------------------------------------------------------------------------
// Player
// ---------------------------------------------------------------------------

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;

/** The first place two JSON values differ, as a path, or undefined. Binds ids as it goes. */
class IdMap {
  /** Whether two values are the same up to the names of ids; binds the ids only if they are. */
  matches(taped: unknown, live: unknown): boolean {
    const [toLive, toTape] = [new Map(this.toLive), new Map(this.toTape)];
    if (this.diff(taped, live, "", () => false) === undefined) return true;
    this.toLive.clear();
    this.toTape.clear();
    for (const [key, value] of toLive) this.toLive.set(key, value);
    for (const [key, value] of toTape) this.toTape.set(key, value);
    return false;
  }

  readonly toLive = new Map<string, string>();
  readonly toTape = new Map<string, string>();

  /** Compares a taped value with a live one. Returns the path of the first difference. */
  diff(taped: unknown, live: unknown, path: string, ignore: (path: string) => boolean): string | undefined {
    if (ignore(path)) return undefined;
    if (typeof taped === "string" && typeof live === "string") {
      return this.sameText(taped, live) ? undefined : path;
    }
    if (taped === null || live === null || typeof taped !== "object" || typeof live !== "object") {
      return Object.is(taped, live) ? undefined : path;
    }
    if (Array.isArray(taped) !== Array.isArray(live)) return path;
    if (Array.isArray(taped) && Array.isArray(live)) {
      for (let index = 0; index < Math.max(taped.length, live.length); index++) {
        if (index >= taped.length || index >= live.length) return `${path}/#len`;
        const found = this.diff(taped[index], live[index], `${path}/[${index}]`, ignore);
        if (found !== undefined) return found;
      }
      return undefined;
    }
    const tapedRecord = taped as Record<string, unknown>;
    const liveRecord = live as Record<string, unknown>;
    const liveKeys = new Map<string, string>();
    for (const key of Object.keys(liveRecord)) liveKeys.set(this.liveToTape(key), key);
    for (const key of Object.keys(tapedRecord)) {
      const liveKey = liveKeys.get(key);
      if (liveKey === undefined) {
        // A key that is absent and a key that holds null are the same argument: the recorder
        // writes a present `undefined` as null, and a value that went through the tape and
        // back has lost which of the two it was.
        if (tapedRecord[key] === null || ignore(`${path}/${key}`)) continue;
        return `${path}/${key}`;
      }
      liveKeys.delete(key);
      const found = this.diff(tapedRecord[key], liveRecord[liveKey], `${path}/${key}`, ignore);
      if (found !== undefined) return found;
    }
    for (const [key, liveKey] of liveKeys) {
      if (liveRecord[liveKey] !== null && !ignore(`${path}/${key}`)) return `${path}/${key}`;
    }
    return undefined;
  }

  private sameText(taped: string, live: string): boolean {
    if (taped === live) {
      for (const id of taped.match(UUID) ?? []) this.bind(id, id);
      return true;
    }
    const tapedIds = taped.match(UUID) ?? [];
    const liveIds = live.match(UUID) ?? [];
    if (tapedIds.length !== liveIds.length) return false;
    if (taped.replace(UUID, "<uuid>") !== live.replace(UUID, "<uuid>")) return false;
    for (let index = 0; index < tapedIds.length; index++) {
      const known = this.toLive.get(tapedIds[index]!);
      if (known !== undefined ? known !== liveIds[index] : this.toTape.has(liveIds[index]!)) {
        return false;
      }
    }
    for (let index = 0; index < tapedIds.length; index++) this.bind(tapedIds[index]!, liveIds[index]!);
    return true;
  }

  private bind(taped: string, live: string) {
    if (!this.toLive.has(taped) && !this.toTape.has(live)) {
      this.toLive.set(taped, live);
      this.toTape.set(live, taped);
    }
  }

  liveToTape(text: string): string {
    return text.replace(UUID, (id) => this.toTape.get(id) ?? id);
  }

  /** A taped value with every id the core knows under another name renamed to that name. */
  toLiveValue(value: unknown): unknown {
    if (typeof value === "string") return value.replace(UUID, (id) => this.toLive.get(id) ?? id);
    if (Array.isArray(value)) return value.map((item) => this.toLiveValue(item));
    if (value !== null && typeof value === "object") {
      const out: Record<string, unknown> = {};
      for (const [key, item] of Object.entries(value)) {
        out[key.replace(UUID, (id) => this.toLive.get(id) ?? id)] = this.toLiveValue(item);
      }
      return out;
    }
    return value;
  }

  toTapeValue(value: unknown): unknown {
    if (typeof value === "string") return this.liveToTape(value);
    if (Array.isArray(value)) return value.map((item) => this.toTapeValue(item));
    if (value !== null && typeof value === "object") {
      const out: Record<string, unknown> = {};
      for (const [key, item] of Object.entries(value)) out[this.liveToTape(key)] = this.toTapeValue(item);
      return out;
    }
    return value;
  }
}

/** Arguments that are not compared: a live flag on one side is a placeholder on the other. */
function ignoredArgument(member: string, path: string): boolean {
  return member === "openSession" && OPEN_FLAGS.some((flag) => path === `/[0]/${flag}`);
}

type Instruction =
  | { readonly type: "end"; readonly entry: TapeEntry }
  | { readonly type: "run"; readonly callbackId: number };

interface OpenCall {
  readonly id: number;
  readonly begin: TapeEntry;
  readonly mailbox: Array<Instruction>;
  wake: (() => void) | undefined;
  abandoned: boolean;
}

/**
 * Follows a tape: each time the core is at rest, everything the tape shows up to its next
 * decision or output has to have happened, and then that one thing is done.
 */
class Player {
  gate: ProviderReplayGate | undefined;
  /** Why playback cannot go on: the core did something the tape does not have. */
  divergence: string | undefined;
  readonly entries: ReadonlyArray<TapeEntry>;
  private readonly done: Array<boolean>;
  private cursor = 0;
  private readonly ids = new IdMap();
  private readonly notes: Array<string> = [];
  private readonly openCalls = new Map<number, OpenCall>();
  private readonly queues = new Map<number, Queue.Queue<any, unknown>>();
  private readonly scopeClosed = new Map<number, () => void>();
  private runFork: ((effect: Effect.Effect<void>) => void) | undefined;
  private requests: ProviderContinuationRequests.ProviderContinuationRequests["Service"] | undefined;
  /** The commit that was let go last, with what it stored so far. */
  private commit: { readonly index: number; stored: Array<unknown>; take: unknown } | undefined;

  constructor(
    readonly sched: TaliaSched.Sched,
    readonly tape: Tape,
    readonly workspace: string,
  ) {
    if (tape.format !== TAPE_FORMAT) throw new Error(`tape: format ${tape.format}, not ${TAPE_FORMAT}`);
    // The tape names the workspace of the run that made it.
    const text = JSON.stringify(tape.entries);
    const from = JSON.stringify(tape.workspace).slice(1, -1);
    const to = JSON.stringify(workspace).slice(1, -1);
    this.entries = JSON.parse(from.length === 0 ? text : text.split(from).join(to)) as ReadonlyArray<TapeEntry>;
    this.done = this.entries.map(() => false);
    sched.driver = { step: (gates) => this.step(gates) };
    TaliaSched.observer.stored = (events) => {
      this.commit?.stored.push(
        ...events.map((stored) => [stored.sequence, ...TaliaSched.describeEvent(stored.event)]),
      );
    };
    TaliaSched.observer.batch = (taken) => {
      if (this.commit === undefined) return;
      this.commit.take = taken.map(([, key, dropped]) => ({ key, ...(dropped ? { dropped } : {}) }));
    };
  }

  private diverge(text: string): never {
    const at = this.entries[this.cursor];
    this.divergence ??= `entry ${this.cursor} (${at?.k}): ${text}`;
    throw new Error(`tape: ${this.divergence}`);
  }

  start(
    requests: ProviderContinuationRequests.ProviderContinuationRequests["Service"],
  ): Effect.Effect<void> {
    return Effect.context<never>().pipe(
      Effect.map((context) => {
        this.requests = requests;
        const fork = Effect.runForkWith(context);
        this.runFork = (effect) => void fork(effect);
      }),
    );
  }

  // -- the log ---------------------------------------------------------------

  /** Done by playback, or let go by it; the rest of the tape is what the core does by itself. */
  private isStep(entry: TapeEntry): boolean {
    if (DECISIONS.has(entry.k) || OUTPUTS.has(entry.k)) return true;
    if (entry.k === "call.end" || entry.k === "stream.end") return entry.interrupted !== true;
    return entry.k === "callback.begin";
  }

  /** Where the tape's next step is: what the core reads now was written down before it. */
  private horizon(): number {
    let at = this.cursor;
    while (at < this.entries.length && (this.done[at] || !this.isStep(this.entries[at]!))) at++;
    return at;
  }

  private step(gates: ReadonlyArray<TaliaSched.Gate>): boolean {
    if (this.divergence !== undefined) return false;
    try {
      this.checkCommit();
      for (; this.cursor < this.entries.length; this.cursor++) {
        const entry = this.entries[this.cursor]!;
        if (this.done[this.cursor] || NOTES.has(entry.k)) continue;
        if (!this.isStep(entry)) this.diverge(`the core did not do it: ${brief(entry)}`);
        this.take(this.cursor, entry, gates);
        return true;
      }
    } catch (cause) {
      this.divergence ??= `entry ${this.cursor}: ${String(cause)}`;
    }
    return false;
  }

  private take(index: number, entry: TapeEntry, gates: ReadonlyArray<TaliaSched.Gate>): void {
    if (entry.k === "look") {
      this.done[index] = true;
      return this.sched.look();
    }
    if (!DECISIONS.has(entry.k)) return this.perform(index, entry);
    const waiting = gates.filter((gate) =>
      entry.k === "commit" || entry.k === "commit.batch"
        ? gate.kind === entry.k
        : gate.what.k === entry.k && gate.what.type === entry.type && gate.what.n === entry.n && gate.what.label === entry.label,
    );
    const gate =
      entry.k === "commit"
        ? waiting.find((one) => this.ids.matches(entry.write, encodePlain(describeWrite(one.what))))
        : waiting[0];
    if (gate === undefined) {
      const others = gates.map((one) =>
        one.kind === "commit" ? describeWrite(one.what) : { k: one.kind, ...one.what },
      );
      this.diverge(`${brief(entry)} does not wait; waiting: ${JSON.stringify(others).slice(0, 1500)}`);
    }
    this.done[index] = true;
    if (entry.k === "commit" || entry.k === "commit.batch") {
      this.commit = { index, stored: [], take: undefined };
    }
    if (entry.k === "clock") gate.what.to = entry.to;
    gate.open();
  }

  /** The last commit has to have stored what it stored on the tape. */
  private checkCommit() {
    const commit = this.commit;
    this.commit = undefined;
    if (commit === undefined) return;
    const entry = this.entries[commit.index]!;
    if (!this.ids.matches(entry.stored ?? [], encodePlain(commit.stored))) {
      this.diverge(
        `commit ${commit.index} stored ${JSON.stringify(commit.stored)}, on the tape ${JSON.stringify(entry.stored)}`,
      );
    }
    const take = entry.take?.map(({ event: _, ...rest }: any) => rest);
    if (take !== undefined && !this.ids.matches(take, commit.take)) {
      this.diverge(`batch ${commit.index} took ${JSON.stringify(commit.take)}, on the tape ${JSON.stringify(take)}`);
    }
  }

  /** The core did something by itself: marks it on the tape. */
  happened(entry: { readonly k: string } & Record<string, unknown>): void {
    if (this.sched.off || this.divergence !== undefined) return;
    const index = this.entries.findIndex(
      (taped, at) =>
        !this.done[at] &&
        Object.entries(entry).every(([key, value]) => stable(taped[key] ?? null) === stable(value ?? null)),
    );
    if (index < 0) {
      this.divergence = `the core did ${JSON.stringify(entry)}, which the tape does not have (at entry ${this.cursor})`;
      return;
    }
    this.mark(index);
  }

  private mark(index: number) {
    this.done[index] = true;
    // At rest everything before the next step is done, so nothing after it can be.
    if (index > this.horizon()) this.notes.push(`early: entry ${index} ${brief(this.entries[index]!)}`);
  }

  private perform(index: number, entry: TapeEntry): void {
    this.done[index] = true;
    switch (entry.k) {
      case "call.end": {
        const call = this.openCalls.get(entry.id);
        if (call === undefined || call.abandoned) return;
        call.mailbox.push({ type: "end", entry });
        call.wake?.();
        return;
      }
      case "callback.begin": {
        // The provider side runs the Effect the core passed to dispatchIfCurrent.
        const owner = [...this.openCalls.values()].findLast(
          (call) => call.begin.scope === entry.scope && call.begin.member === "dispatchIfCurrent",
        );
        if (owner === undefined) return this.diverge(`no open dispatchIfCurrent call on ${entry.scope}`);
        owner.mailbox.push({ type: "run", callbackId: entry.id });
        owner.wake?.();
        return;
      }
      case "event": {
        const queue = this.queues.get(entry.session);
        if (queue === undefined) return this.diverge(`session ${entry.session} has no stream`);
        // The whole batch goes over as one array, as it did when it was recorded.
        const batch: Array<unknown> = [];
        for (let at = index; at < this.entries.length; at++) {
          const next = this.entries[at]!;
          if (next.k !== "event" || next.session !== entry.session || next.batch !== entry.batch) break;
          const event = eventCodec().decode(this.ids.toLiveValue(next.event)) as any;
          if (event.type === "turn_item.updated") this.items.set(event.turnItem, at);
          batch.push(event);
          this.done[at] = true;
        }
        Queue.offerUnsafe(queue, batch);
        return;
      }
      case "stream.end": {
        const queue = this.queues.get(entry.session);
        if (queue === undefined) return;
        if (entry.error !== undefined) {
          Queue.failCauseUnsafe(queue, Cause.fail(rebuildError(this.ids.toLiveValue(entry.error))));
        } else if (entry.defect !== undefined) {
          Queue.failCauseUnsafe(queue, Cause.die(new Error(entry.defect)));
        } else {
          Queue.endUnsafe(queue as never);
        }
        return;
      }
      case "continuation.offer":
        return this.offerContinuation(entry);
      case "gate.reached":
        void this.gate?.beforeEmit(entry.label);
        return;
      case "gate.finish_armed":
        this.gate?.recordFinishArmed(Duration.millis(entry.debounceMillis));
        return;
      case "scope.closed":
        this.scopeClosed.get(entry.session)?.();
        return;
    }
  }

  // -- calls -----------------------------------------------------------------

  private next(match: (entry: TapeEntry) => boolean): number {
    return this.entries.findIndex((entry, at) => !this.done[at] && match(entry));
  }

  /** A call the core makes: finds its place in the log, then waits for the log to answer it. */
  private call(
    scope: string,
    member: string,
    args: ReadonlyArray<unknown>,
    coreEffect?: Effect.Effect<unknown, unknown>,
  ): Effect.Effect<unknown, unknown> {
    const self = this;
    return Effect.suspend(() => {
      if (self.sched.off) return Effect.interrupt;
      const liveArgs = args.map((arg) => encodePlain(arg));
      const index = self.next(
        (entry) => entry.k === "call.begin" && entry.scope === scope && entry.member === member,
      );
      const begin = self.entries[index];
      if (begin === undefined) {
        self.divergence ??= `the core called ${scope}.${member} and the tape has no such call left (at entry ${self.cursor})`;
        return Effect.never;
      }
      const differs = self.ids.diff(begin.args, liveArgs, "", (path) => ignoredArgument(member, path));
      if (differs !== undefined) {
        const at = (value: unknown) =>
          differs
            .split("/")
            .slice(1)
            .reduce<unknown>((node, key) => {
              if (node === null || typeof node !== "object") return undefined;
              const name = key.startsWith("[") ? key.slice(1, -1) : key;
              return (node as Record<string, unknown>)[name];
            }, value);
        self.divergence ??= `the core called ${scope}.${member} with arguments that differ from the tape's (entry ${index}) at ${differs}: tape ${JSON.stringify(at(begin.args))?.slice(0, 300)}, core ${JSON.stringify(at(self.ids.toTapeValue(liveArgs)))?.slice(0, 300)}`;
        return Effect.never;
      }
      self.mark(index);
      const call: OpenCall = { id: begin.id, begin, mailbox: [], wake: undefined, abandoned: false };
      self.openCalls.set(begin.id, call);
      return self.await(call, coreEffect).pipe(
        Effect.onInterrupt(() =>
          Effect.sync(() => {
            call.abandoned = true;
            self.openCalls.delete(begin.id);
            self.happened({ k: "call.end", id: begin.id, interrupted: true });
          }),
        ),
      );
    });
  }

  private await(
    call: OpenCall,
    coreEffect: Effect.Effect<unknown, unknown> | undefined,
    ran?: Option.Option<unknown>,
  ): Effect.Effect<unknown, unknown> {
    const self = this;
    const next = Effect.callback<Instruction>(
      (resume) => {
        const take = () => {
          const instruction = call.mailbox.shift();
          if (instruction === undefined) return false;
          call.wake = undefined;
          resume(Effect.succeed(instruction));
          return true;
        };
        if (!take()) call.wake = () => void take();
        return Effect.sync(() => {
          call.wake = undefined;
        });
      },
      { blockedOn: call },
    );
    return Effect.flatMap(next, (instruction): Effect.Effect<unknown, unknown> => {
      if (instruction.type === "run") {
        if (coreEffect === undefined) return Effect.die(new Error("tape: the core passed no effect"));
        return coreEffect.pipe(
          Effect.onExit((exit) =>
            Effect.sync(() =>
              self.happened({ k: "callback.end", id: instruction.callbackId, ok: Exit.isSuccess(exit) }),
            ),
          ),
          Effect.flatMap((value) => self.await(call, undefined, Option.some(value))),
        );
      }
      self.openCalls.delete(call.id);
      const entry = instruction.entry;
      if (entry.error !== undefined) return Effect.fail(rebuildError(self.ids.toLiveValue(entry.error)));
      if (entry.defect !== undefined) return Effect.die(new Error(entry.defect));
      if (call.begin.member === "dispatchIfCurrent") return Effect.succeed(ran ?? Option.none());
      return Effect.succeed(self.ids.toLiveValue(entry.ok));
    });
  }

  private readonly answered = new Set<number>();
  /** Which event on the tape brought each turn item the core was handed. */
  private readonly items = new WeakMap<object, number>();

  /** A member answered from the tape: what was written down since the last step, or before it. */
  private lookup(scope: string, member: string, args: ReadonlyArray<unknown>): TapeEntry {
    const key = stable(this.ids.toTapeValue(args.map((arg) => encodePlain(arg))));
    const horizon = this.horizon();
    let before: number | undefined;
    let after: number | undefined;
    for (let index = 0; index < this.entries.length; index++) {
      const entry = this.entries[index]!;
      if (entry.k !== "query" || entry.scope !== scope || entry.member !== member) continue;
      if (stable(entry.args) !== key) continue;
      if (index < horizon) {
        before = index;
        if (!this.answered.has(index)) break;
      } else {
        after ??= index;
        break;
      }
    }
    const found = before ?? after;
    if (found === undefined) {
      return this.diverge(`the core asked ${scope}.${member}(${key.slice(0, 300)}) and the tape has no answer`);
    }
    this.answered.add(found);
    return this.entries[found]!;
  }

  private queryResult(member: string, entry: TapeEntry): Exit.Exit<unknown, unknown> {
    if (entry.error !== undefined) return Exit.fail(rebuildError(this.ids.toLiveValue(entry.error)));
    if (entry.defect !== undefined) return Exit.die(new Error(entry.defect));
    return Exit.succeed(this.decodeResult(member, this.ids.toLiveValue(entry.ok)));
  }

  private decodeResult(member: string, json: unknown): unknown {
    const codec = resultCodecs[member];
    if (codec !== undefined) return json === null ? undefined : codec().decode(json);
    return json === null ? undefined : json;
  }

  /** The value a property of a runtime had at this point. */
  private latestRead(scope: string, member: string, initial: unknown): unknown {
    let value = initial;
    const horizon = this.horizon();
    for (let index = 0; index < horizon; index++) {
      const entry = this.entries[index]!;
      if (entry.k === "read" && entry.scope === scope && entry.member === member) value = entry.value;
    }
    return value;
  }

  // -- what the core is given --------------------------------------------------

  registry(): Registry {
    const self = this;
    const adapters = new Map<string, Adapter>();
    for (const info of this.tape.adapters) adapters.set(info.instanceId, this.adapter(info));
    return {
      get: (instanceId) => {
        const adapter = adapters.get(instanceId);
        return adapter === undefined
          ? Effect.fail(new ProviderAdapterRegistry.ProviderAdapterRegistryLookupError({ instanceId }))
          : Effect.succeed(adapter);
      },
      list: () => Effect.succeed(self.tape.registry.instances.map((id) => ProviderInstanceId.make(id))),
    } as Registry;
  }

  private adapter(info: TapeAdapterInfo): Adapter {
    const self = this;
    const scope = `adapter:${info.instanceId}`;
    const query =
      (member: string) =>
      (...args: Array<unknown>) =>
        Effect.suspend(() => self.queryResult(member, self.lookup(scope, member, args)));
    const adapter: Record<string, unknown> = {
      instanceId: info.instanceId,
      driver: info.driver,
      getCapabilities: query("getCapabilities"),
      planSelectionTransition: query("planSelectionTransition"),
      openSession: (input: ProviderAdapter.ProviderAdapterOpenSessionInput) =>
        Effect.suspend(() => {
          const index = self.next(
            (entry) => entry.k === "call.begin" && entry.scope === scope && entry.member === "openSession",
          );
          const session = self.entries[index]?.session ?? -1;
          let opened = false;
          return Effect.gen(function* () {
            // Registered before the call is answered, so it is in place however the open ends.
            yield* Effect.addFinalizer(() =>
              Effect.suspend(() => (opened ? self.closeScope(session) : Effect.void)),
            );
            const shape = (yield* self.call(scope, "openSession", [input])) as Record<string, unknown>;
            opened = true;
            return self.runtime(session, shape);
          });
        }),
    };
    if (info.checksVersionAtHandshake !== null) adapter.checksVersionAtHandshake = info.checksVersionAtHandshake;
    if (info.requiresInstallationWhileRunning !== null) {
      adapter.requiresInstallationWhileRunning = info.requiresInstallationWhileRunning;
    }
    if (info.viewedIdleTimeoutMs !== null) {
      adapter.viewedIdlePolicy = () => ({
        timeoutMs: info.viewedIdleTimeoutMs,
        invalidated: self.call(scope, "viewedIdlePolicy/invalidated", []),
      });
    }
    if (info.members.includes("needsOwnTurn")) adapter.needsOwnTurn = query("needsOwnTurn");
    for (const signal of ADAPTER_SIGNALS) {
      if (info.members.includes(signal)) adapter[signal] = self.call(scope, signal, []);
    }
    return adapter as unknown as Adapter;
  }

  private closeScope(session: number): Effect.Effect<void> {
    return Effect.callback<void>(
      (resume) => {
        if (this.sched.off) return resume(Effect.void);
        this.scopeClosed.set(session, () => resume(Effect.void));
        this.onStop.push(() => resume(Effect.void));
        this.happened({ k: "scope.closing", session });
      },
      { blockedOn: this },
    );
  }

  private readonly onStop: Array<() => void> = [];

  /** The scenario is over: nothing on the tape is left to wait for. */
  stop() {
    for (const stop of this.onStop.splice(0)) stop();
  }

  private runtime(session: number, shape: Record<string, unknown>): Runtime {
    const self = this;
    const scope = `session:${session}`;
    const members = (shape.members as ReadonlyArray<string> | undefined) ?? [];
    const nested = (shape.nested as Record<string, ReadonlyArray<string>> | undefined) ?? {};
    const runtime: Record<string, unknown> = {};
    for (const key of RUNTIME_PLAIN_MEMBERS) {
      if (shape[key] !== undefined) {
        Object.defineProperty(runtime, key, {
          enumerable: true,
          get: () => self.latestRead(scope, key, shape[key]),
        });
      }
    }
    Object.defineProperty(runtime, "providerSession", {
      enumerable: true,
      get: () =>
        providerSessionCodec().decode(
          self.ids.toLiveValue(self.latestRead(scope, "providerSession", shape.providerSession)),
        ),
    });
    const member = (memberScope: string, name: string): unknown => {
      if (name === "events") {
        return Stream.suspend(() => {
          const queue = Effect.runSync(Queue.unbounded<any, unknown>());
          self.queues.set(session, queue);
          self.happened({ k: "stream.start", session });
          return Stream.fromQueue(queue).pipe(
            Stream.flattenArray,
            Stream.onExit((exit) =>
              Effect.sync(() => {
                if (Exit.isSuccess(exit) || !Cause.hasInterruptsOnly(exit.cause)) return;
                self.happened({ k: "stream.end", session, interrupted: true });
              }),
            ),
          );
        });
      }
      if (name === "hasPendingBackgroundWork") return self.call(memberScope, name, []);
      if (name === "onTurnItemDelivered") {
        return (item: object) =>
          self.happened({ k: "delivered", session, event: self.items.get(item) ?? null });
      }
      if (name === "nativeTurnKept") {
        return (...args: Array<unknown>) =>
          Effect.suspend(() => self.queryResult(name, self.lookup(memberScope, name, args)));
      }
      if (QUERY_MEMBERS.has(name)) {
        return (...args: Array<unknown>) => {
          const exit = self.queryResult(name, self.lookup(memberScope, name, args));
          if (Exit.isSuccess(exit)) return exit.value;
          throw new Error(`tape: ${memberScope}.${name} failed on the tape`);
        };
      }
      return (...args: Array<unknown>) =>
        self.call(memberScope, name, args).pipe(Effect.map((ok) => self.decodeResult(name, ok)));
    };
    for (const name of members) {
      const inner = nested[name];
      if (inner === undefined) {
        runtime[name] = member(scope, name);
      } else {
        const object: Record<string, unknown> = {};
        for (const innerName of inner) object[innerName] = member(`${scope}/${name}`, innerName);
        runtime[name] = object;
      }
    }
    return runtime as unknown as Runtime;
  }

  private offerContinuation(entry: TapeEntry) {
    const self = this;
    const scope = `continuation:${entry.continuation}`;
    const request: Record<string, unknown> = {
      ...(this.ids.toLiveValue(entry.request) as Record<string, unknown>),
    };
    if (entry.callbacks.includes("dispatchIfCurrent")) {
      request.dispatchIfCurrent = (effect: Effect.Effect<unknown, unknown>) =>
        self.call(scope, "dispatchIfCurrent", [], effect);
    }
    for (const name of ["clearIfCurrent", "onRunEndedWithoutStarting"]) {
      if (entry.callbacks.includes(name)) {
        request[name] = () => self.call(scope, name, []).pipe(Effect.asVoid, Effect.orDie);
      }
    }
    if (this.requests !== undefined) this.runFork?.(this.requests.offer(request as never));
  }

  // -- how it went -------------------------------------------------------------

  report(failed: boolean) {
    const left = this.entries.flatMap((entry, index) =>
      this.done[index] || NOTES.has(entry.k) ? [] : [`${index}: ${brief(entry)}`],
    );
    return {
      failed,
      divergence: this.divergence,
      entries: this.entries.length,
      cursor: this.cursor,
      left: left.length,
      firstLeft: left.slice(0, 6),
      notes: this.notes,
    };
  }
}

function brief(entry: TapeEntry): string {
  return JSON.stringify(entry).slice(0, 400);
}
