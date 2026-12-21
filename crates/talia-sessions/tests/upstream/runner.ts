
// Appended to upstream's test file by record.mjs.
import * as Schema from "effect/Schema";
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
export const record = (input: any) =>
  Effect.gen(function* () {
    noted.length = 0;
    noting = false;
    const state = yield* Ref.make(emptyState);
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
      for (const event of input.stored) {
        yield* sink.write({ events: [Schema.decodeUnknownSync(EventJson)(event)] });
      }
      noting = true;
      const emit = (session: string, event: any) =>
        Effect.gen(function* () {
          const queue: any = (yield* Ref.get(state)).eventQueues.get(session);
          yield* event === null ? Queue.end(queue) : Queue.offer(queue, event);
        });
      for (const step of input.steps) {
        switch (step.do) {
          case "open":
            yield* attempt(
              manager.open({
                threadId: step.thread,
                providerSessionId: step.session,
                modelSelection,
                runtimePolicy,
              }),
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
              }),
            );
            break;
          case "status": {
            const runtime: any = Option.getOrThrow(yield* manager.get(step.session));
            yield* emit(step.session, {
              type: "provider_session.updated",
              driver: CODEX_DRIVER,
              providerSession: { ...runtime.providerSession, status: step.status },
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
          case "advance":
            yield* TestClock.adjust(step.ms);
            break;
          default:
            throw new Error(`unknown step ${step.do}`);
        }
        yield* settled;
      }
    });
    // Closing the scope is the server's shutdown.
    yield* run.pipe(
      Effect.provide(
        layerTest({
          state,
          idleTimeoutMs: 3_600_000,
          ...(input.exclusive ? { capabilities: ExclusiveCapabilities } : {}),
          backgroundTasksEndWithProcess: input.tasksEndWithProcess !== false,
        }) as any,
      ),
    );
    const { openCount, closeCount } = yield* Ref.get(state);
    return { written: [...noted], errors, opened: openCount, closed: closeCount };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer() as any), Effect.runPromise as any);
