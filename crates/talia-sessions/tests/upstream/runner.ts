
// Appended to upstream's test file by record.mjs.
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import { OrchestrationV2DomainEvent } from "@t3tools/contracts";

const EventJson = Schema.toCodecJson(OrchestrationV2DomainEvent);
const noted: Array<unknown> = [];
let noting = false;

function note(events: ReadonlyArray<any>, effects: ReadonlyArray<any> = []) {
  if (!noting) return;
  for (const event of events) {
    const { id: _, ...json } = Schema.encodeSync(EventJson)(event) as any;
    noted.push(json);
  }
  for (const effect of effects) noted.push({ effect: JSON.parse(JSON.stringify(effect)) });
}

function notingSink(plain: any): any {
  return Layer.effect(
    EventSink.EventSinkV2,
    Effect.gen(function* () {
      const sink: any = yield* EventSink.EventSinkV2;
      const guarded = (name: string) => (input: any) =>
        sink[name](input).pipe(
          Effect.tap((result: any) => Effect.sync(() => result.committed && note(input.events))),
        );
      const direct = (name: string) => (input: any) =>
        sink[name](input).pipe(
          Effect.tap((stored: any) =>
            Effect.sync(() => stored.length > 0 && note(input.events, input.effects)),
          ),
        );
      return {
        ...sink,
        write: direct("write"),
        writeWithEffects: direct("writeWithEffects"),
        writeIfProviderThreadUnchanged: guarded("writeIfProviderThreadUnchanged"),
        writeIfTurnItemUnchanged: guarded("writeIfTurnItemUnchanged"),
        writeIfSubagentUnchanged: guarded("writeIfSubagentUnchanged"),
      };
    }),
  ).pipe(Layer.provide(plain));
}

// Real time: the manager's own clock stands still.
const pause = (ms: number) => Effect.promise(() => new Promise((done) => setTimeout(done, ms)));
const settled = Effect.gen(function* () {
  for (let last = -1, quiet = 0; quiet < 10; ) {
    yield* pause(10);
    quiet = noted.length === last ? quiet + 1 : 0;
    last = noted.length;
  }
});

export { CodexCapabilities };
// A native thread as a step names it: [id, app thread].
const nativeThread = (input: any, [id, thread]: [string, string]): any => {
  const stored = input.stored.map((event: any) => event.payload);
  const found = stored.find((payload: any) => payload.id === id && payload.nativeThreadRef);
  const event = input.stored.find((one: any) => one.payload === found);
  if (found === undefined) throw new Error(`no native thread ${id} of ${thread}`);
  return (Schema.decodeUnknownSync(EventJson)(event) as any).payload;
};

export const record = (input: any) =>
  Effect.gen(function* () {
    noted.length = 0;
    noting = false;
    const state = yield* Ref.make(emptyState);
    const calls = yield* Queue.unbounded<string>();
    const works = { process: false, thread: false, refuse: false, hang: false, archive: true, servers: [] };
    const errors: Array<string> = [];
    const attempt = (effect: Effect.Effect<any, any, any>) =>
      effect.pipe(
        Effect.catch((error: any) =>
          Effect.sync(() => errors.push(String(error.cause?.message ?? error.message))),
        ),
      );
    const run = Effect.gen(function* () {
      const sink = yield* EventSink.EventSinkV2;
      const manager = yield* ProviderSessionManager.ProviderSessionManagerV2;
      const store = (event: any) =>
        sink.write({ events: [Schema.decodeUnknownSync(EventJson)(event)] });
      for (const event of input.stored) yield* store(event);
      noting = true;
      const runtimes = new Map<string, any>();
      const viewers = yield* ThreadViewers.ThreadViewers;
      const looking = new Map<string, Scope.Closeable>();
      const emit = (session: string, event: any) =>
        Effect.gen(function* () {
          const queue: any = (yield* Ref.get(state)).eventQueues.get(session);
          yield* event === null ? Queue.end(queue) : Queue.offer(queue, event);
        });
      const turn = (step: any): any => ({
        threadId: step.native[1],
        runId: `run:${step.ordinal}`,
        runOrdinal: step.ordinal,
        providerThread: nativeThread(input, step.native),
        providerTurnId: `turn:${step.ordinal}`,
        message: { attachments: [] },
        modelSelection,
      });
      let resumed = 0;
      for (const step of input.steps) {
        const runtime = runtimes.get(step.session);
        switch (step.do) {
          case "open":
            yield* attempt(
              manager
                .open({
                  threadId: step.thread,
                  providerSessionId: step.session,
                  modelSelection,
                  runtimePolicy,
                  ...(step.driver === undefined ? {} : { expectedDriver: step.driver }),
                })
                .pipe(Effect.tap((opened) => Effect.sync(() => runtimes.set(step.session, opened)))),
            );
            break;
          case "release":
            yield* attempt(
              manager.release({
                providerSessionId: step.session,
                reason: step.reason,
                ...(step.detail === undefined ? {} : { detail: step.detail }),
              }),
            );
            break;
          case "detach":
            yield* attempt(
              manager.detach({
                providerSessionId: step.session,
                threadId: step.thread,
                ...(step.detail === undefined ? {} : { detail: step.detail }),
                ...(step.handoff === undefined
                  ? {}
                  : { handoffProviderThread: nativeThread(input, step.handoff) }),
              }),
            );
            break;
          case "get":
            yield* manager.get(step.session);
            break;
          case "resume":
            yield* attempt(runtime.resumeThread({ providerThread: nativeThread(input, step.native) }));
            break;
          case "start":
            yield* attempt(runtime.startTurn(turn(step)));
            break;
          case "terminal":
            yield* emit(step.session, {
              type: "turn.terminal",
              driver: CODEX_DRIVER,
              providerThreadId: step.native[0],
              providerTurnId: `turn:${step.ordinal}`,
              runOrdinal: step.ordinal,
              status: "completed",
              failure: null,
              threadDisposition: "reusable",
            });
            break;
          case "hold":
            yield* manager.holdForTurnStart(
              {
                providerSessionId: step.session,
                providerThreadId: step.native[0],
                runOrdinal: step.ordinal,
              },
              Effect.void,
            );
            break;
          case "steer":
            yield* attempt(runtime.steerTurn(turn(step)));
            break;
          case "interrupt":
            yield* attempt(runtime.interruptTurn(turn(step)));
            break;
          case "respond":
            yield* attempt(runtime.respondToRuntimeRequest({ requestId: "request:1" }));
            break;
          case "works":
            Object.assign(works, step.now);
            break;
          case "store":
            noting = false;
            yield* store(step.event);
            noting = true;
            break;
          case "status":
            yield* emit(step.session, {
              type: "provider_session.updated",
              driver: CODEX_DRIVER,
              providerSession: { ...runtime.providerSession, status: step.status },
            });
            break;
          case "output":
            yield* emit(step.session, {
              type: "command_output.delta",
              driver: CODEX_DRIVER,
              threadId: step.thread,
              itemId: "item:command",
              chunk: "ok\n",
            });
            break;
          case "says": {
            const event: any = { ...step.event, id: "event:said" };
            const item = (Schema.decodeUnknownSync(EventJson)(event) as any).payload;
            yield* emit(step.session, {
              type: "turn_item.updated",
              driver: CODEX_DRIVER,
              turnItem: item,
            });
            break;
          }
          case "lost":
            yield* emit(step.session, {
              type: "background_work.lost",
              driver: CODEX_DRIVER,
              threadId: step.thread,
              providerThreadId: step.providerThread,
              tasks: step.tasks,
            });
            break;
          case "end":
            yield* emit(step.session, null);
            break;
          case "view": {
            const scope = yield* Scope.make();
            yield* viewers.view(step.thread).pipe(Effect.provideService(Scope.Scope, scope));
            looking.set(step.thread, scope);
            break;
          }
          case "unview":
            yield* Scope.close(looking.get(step.thread)!, Exit.void);
            break;
          case "wait":
            yield* TestClock.adjust(step.ms);
            break;
          default:
            throw new Error(`unknown step ${step.do}`);
        }
        yield* settled;
        const called: Array<string> = yield* Queue.clear(calls);
        const { resumeCount } = yield* Ref.get(state);
        for (; resumed < resumeCount; resumed += 1) called.push("resume");
        if (called.length > 0) noted.push({ calls: called });
      }
    });
    // Closing the scope is the server's shutdown.
    yield* run.pipe(
      Effect.provide(
        layerTest({
          state,
          unloads: calls,
          ...(input.idle === undefined ? {} : { runtimeIdleTimeoutMs: input.idle }),
          ...(input.canResume === undefined ? {} : { canResumeAfterRestart: input.canResume }),
          ...(input.exclusive ? { capabilities: ExclusiveCapabilities } : {}),
          backgroundTasksEndWithProcess: input.tasksEndWithProcess !== false,
          hasPendingBackgroundWork: Effect.sync(() => works.process),
          portDiscoveryLayer: PortScanner.layerTestWith({
            hasAgentServerForThreads: (threadIds) =>
              Effect.sync(() => works.servers.some((id: any) => threadIds.has(id))),
          }),
          hasPendingBackgroundWorkForThread: Effect.sync(() => works.thread),
          beforeUnload: Effect.suspend(() => (works.hang ? Effect.never : Effect.void)),
          startTurn: Effect.suspend(() =>
            works.refuse ? Effect.fail(refused("the turn was refused")) : Effect.void,
          ),
          archive: Effect.suspend(() =>
            works.archive ? Effect.void : Effect.fail(refused("the archive was refused")),
          ),
        }) as any,
      ),
    );
    const { openCount, closeCount } = yield* Ref.get(state);
    return { written: [...noted], errors, opened: openCount, closed: closeCount };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer() as any), Effect.runPromise as any);

const refused = (detail: string) =>
  new ProviderAdapter.ProviderAdapterProtocolError({ driver: CODEX_DRIVER, detail });
