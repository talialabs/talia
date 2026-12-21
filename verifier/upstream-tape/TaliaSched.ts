// talia: runs upstream's core one step at a time. Not upstream code.
// See talia/verifier/README.md, "The schedule".
//
// Everything that can race is stopped at a *gate* before it happens: a commit of the event
// store, a batch of the provider commit worker, what the provider side hands over, a step of the
// harness, a move of the clock. When the core is at rest (no fiber can run and no I/O is in
// flight) one waiting gate is opened; what follows from it runs until the core is at rest again.
// So the order in which the gates were opened determines the run.
import * as NodeChildProcess from "node:child_process";
import * as NodeModule from "node:module";

import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import type * as Supervisor from "effect/Supervisor";
import * as Tracer from "effect/Tracer";

/** On whose behalf a fiber runs. Only the core has to be at rest before a gate opens. */
export type Side = "core" | "harness" | "provider";
export const CurrentSide = Context.Reference<Side>("talia/CurrentSide", {
  defaultValue: () => "core" as const,
});
export const onSide =
  (side: Side) =>
  <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
    Effect.provideService(effect, CurrentSide, side);

export type GateKind = "commit" | "commit.batch" | "output" | "harness" | "clock" | "end";

export interface Gate {
  readonly kind: GateKind;
  readonly order: number;
  /** What waits here, for matching it with a tape: plain data. */
  readonly what: any;
  readonly open: () => void;
}

export interface Driver {
  /**
   * The core is at rest. Opens one gate, or does something else that sets the core going, and
   * returns true; returns false when there is nothing to do until something changes.
   */
  readonly step: (gates: ReadonlyArray<Gate>) => boolean;
}

let current: Sched | undefined;
export const active = (): Sched | undefined => (current?.off === false ? current : undefined);

export class Sched {
  off = false;
  readonly gates: Array<Gate> = [];
  driver: Driver = { step: () => false };
  /** Fibers that are not waiting for another part of the program. */
  private readonly busy = new Map<number, { fiber: Fiber.Fiber<unknown, unknown>; blocked: boolean }>();
  private processes = 0;
  private epoch = 0;
  private scheduled = false;
  private pollers: Array<{ readonly since: number; readonly wake: () => void }> = [];
  private nextOrder = 0;
  /** Counts the steps the driver made: a poll is worth repeating only after one. */
  steps = 0;
  /** The step after which the pollers last looked at a core at rest. */
  private polledAt = -1;

  constructor() {
    if (current !== undefined) current.stop();
    current = this;
  }

  readonly supervisor: Supervisor.Supervisor = {
    onStart: (fiber) => {
      if (this.off) return;
      this.epoch++;
      this.busy.set(fiber.id, { fiber, blocked: false });
    },
    onBlock: (fiber, blockedOn) => {
      if (this.off) return;
      this.epoch++;
      if (blockedOn !== undefined) this.busy.delete(fiber.id);
      else this.busy.set(fiber.id, { fiber, blocked: true });
      this.touch();
    },
    onUnblock: (fiber) => {
      if (this.off) return;
      this.epoch++;
      this.busy.set(fiber.id, { fiber, blocked: false });
    },
    onEnd: (fiber) => {
      this.epoch++;
      this.busy.delete(fiber.id);
      this.touch();
    },
  };

  /** Lets everything run freely from now on. */
  stop() {
    if (this.off) return;
    this.off = true;
    this.busy.clear();
    for (const gate of this.gates.splice(0)) gate.open();
    for (const poller of this.pollers.splice(0)) poller.wake();
  }

  processStarted() {
    this.processes++;
    this.epoch++;
  }
  processEnded() {
    // The pipes' last data reaches its readers a few turns after `close`.
    setImmediate(() =>
      setImmediate(() => {
        this.processes--;
        this.epoch++;
        this.touch();
      }),
    );
  }

  /** Something outside the fibers changed what the driver can do. */
  touch() {
    if (this.scheduled || this.off) return;
    this.scheduled = true;
    setImmediate(() => this.check(this.epoch, 0));
  }

  private atRest(): boolean {
    if (this.processes > 0) return false;
    for (const { fiber, blocked } of this.busy.values()) {
      const side = fiber.getRef(CurrentSide);
      if (side === "provider") continue;
      if (side === "harness" && blocked) continue;
      return false;
    }
    return true;
  }

  /** What keeps the core from resting, for a stall report. */
  whatIsBusy(): Array<string> {
    const out = this.processes > 0 ? [`${this.processes} processes`] : [];
    for (const { fiber, blocked } of this.busy.values()) {
      const span = Context.getOrUndefined(fiber.context, Tracer.ParentSpan) as { name?: string } | undefined;
      out.push(`fiber ${fiber.id} ${fiber.getRef(CurrentSide)} ${blocked ? "waits outside" : "runs"} in ${span?.name}`);
    }
    return out;
  }

  private check(epoch: number, quiet: number) {
    if (this.off) return void (this.scheduled = false);
    if (!this.atRest()) return void (this.scheduled = false);
    if (epoch !== this.epoch) return void setImmediate(() => this.check(this.epoch, 0));
    if (quiet < 2) return void setImmediate(() => this.check(epoch, quiet + 1));
    this.scheduled = false;
    const due = this.pollers.filter((poller) => poller.since < this.steps);
    if (due.length > 0) {
      this.pollers = this.pollers.filter((poller) => poller.since >= this.steps);
      this.polledAt = this.steps;
      for (const poller of due) poller.wake();
      this.touch();
      return;
    }
    this.steps++;
    if (this.driver.step([...this.gates])) this.touch();
    else this.steps--;
  }

  /** Waits for the driver to open the gate; `opened` runs at that moment, before anything else. */
  gate(kind: GateKind, what: any, opened?: () => void): Effect.Effect<void> {
    return Effect.suspend(() => {
      if (this.off) {
        opened?.();
        return Effect.void;
      }
      const marker = { gate: kind };
      return Effect.callback<void>(
        (resume) => {
          const undo = this.enter(kind, what, () => {
            opened?.();
            resume(Effect.void);
          });
          return Effect.sync(undo);
        },
        { blockedOn: marker },
      );
    });
  }

  /** The same for code that is not in a fiber. Returns what withdraws it. */
  enter(kind: GateKind, what: any, open: () => void): () => void {
    if (this.off) {
      open();
      return () => {};
    }
    const gate: Gate = {
      kind,
      what,
      order: this.nextOrder++,
      open: () => {
        const at = this.gates.indexOf(gate);
        if (at >= 0) this.gates.splice(at, 1);
        this.epoch++;
        open();
      },
    };
    this.gates.push(gate);
    this.epoch++;
    this.touch();
    return () => {
      const at = this.gates.indexOf(gate);
      if (at >= 0) this.gates.splice(at, 1);
      this.epoch++;
      this.touch();
    };
  }

  /** For a loop that polls the core's state: returns when the core rests after another step. */
  readonly nextRest: Effect.Effect<void> = Effect.suspend(() =>
    this.off
      ? Effect.promise(() => new Promise<void>((resolve) => setImmediate(resolve)))
      : Effect.callback<void>(
          (resume) => {
            // A look taken while the core was still moving does not count.
            const since = this.polledAt === this.steps ? this.steps : this.steps - 1;
            const poller = { since, wake: () => resume(Effect.void) };
            this.pollers.push(poller);
            this.touch();
            return Effect.sync(() => {
              this.pollers = this.pollers.filter((other) => other !== poller);
            });
          },
          { blockedOn: { poll: true } },
        ),
  );
}

// ---------------------------------------------------------------------------
// Hooks in upstream's source
// ---------------------------------------------------------------------------

/** The write a commit makes, set by `namedWrites` for `commitGate`. */
const CurrentWrite = Context.Reference<{ readonly method: string; readonly input: any } | undefined>(
  "talia/CurrentWrite",
  { defaultValue: () => undefined },
);

const WRITES = new Set([
  "write",
  "writeWithEffects",
  "writeIfRunCurrent",
  "writeIfProviderThreadOwner",
  "writeIfProviderThreadUnchanged",
  "writeIfTurnItemUnchanged",
  "writeIfSubagentUnchanged",
  "commitCommand",
  "commitProjectCommand",
]);

/** EventSink.ts: names each write of the sink for the gate its transaction waits at. */
export function namedWrites<T extends object>(sink: T): T {
  return Object.fromEntries(
    Object.entries(sink).map(([method, value]) =>
      WRITES.has(method)
        ? [
            method,
            (input: any) =>
              Effect.provideService(
                (value as (input: any) => Effect.Effect<any, any, any>)(input),
                CurrentWrite,
                { method, input },
              ),
          ]
        : [method, value],
    ),
  ) as T;
}

/** EventSink.ts, commitThenPublishNow: a transaction that appends to the event store starts. */
export const commitGate: Effect.Effect<void> = Effect.suspend(() => {
  const sched = active();
  if (sched === undefined) return Effect.void;
  return Effect.flatMap(InBatch, (inBatch) =>
    inBatch
      ? Effect.void
      : Effect.flatMap(CurrentWrite, (write) => sched.gate("commit", write ?? { method: "group" })),
  );
});

/** Set while the worker commits a batch it already waited for. */
export const InBatch = Context.Reference<boolean>("talia/InBatch", { defaultValue: () => false });

/** ProviderCommitBatch.ts: the worker is about to take a batch. */
export const batchGate = Effect.suspend(() => active()?.gate("commit.batch", {}) ?? Effect.void);

// The core's git runs in child processes, whose waits look like waits inside the program.
const spawn = NodeChildProcess.spawn;
const patched = (NodeChildProcess as any).default as { spawn: typeof spawn };
patched.spawn = ((...args: Parameters<typeof spawn>) => {
  const child = (spawn as any)(...args);
  const sched = active();
  const fiber = Fiber.getCurrent();
  if (sched !== undefined && fiber?.getRef(CurrentSide) !== "provider") {
    sched.processStarted();
    let ended = false;
    const end = () => {
      if (ended) return;
      ended = true;
      sched.processEnded();
    };
    child.once("close", end);
    child.once("error", end);
  }
  return child;
}) as typeof spawn;
NodeModule.syncBuiltinESMExports();

// ---------------------------------------------------------------------------
// What a commit wrote
// ---------------------------------------------------------------------------

/** `[type, entity id, status]` of a domain event: enough to tell which write it is. */
export function describeEvent(event: any): Array<unknown> {
  const payload = event?.payload ?? {};
  const id = payload.id ?? payload.threadId ?? payload.runId ?? event?.threadId ?? null;
  return payload.status === undefined ? [event?.type, id] : [event?.type, id, payload.status];
}

export const observer: {
  /** The commit worker took these snapshots: `[event, key, dropped]`. */
  batch: ((taken: Array<readonly [event: unknown, key: string, dropped: boolean]>) => void) | undefined;
  /** The open transaction appended these events. */
  stored: ((events: ReadonlyArray<any>) => void) | undefined;
} = { batch: undefined, stored: undefined };

export function batchTaken(units: ReadonlyArray<{ job: any; superseded: ReadonlyArray<any> }>): void {
  if (active() === undefined) return;
  observer.batch?.(
    units.flatMap(({ job, superseded }) => [
      ...superseded.map((dropped) => [dropped.taliaEvent, dropped.key, true] as const),
      [job.taliaEvent, job.key, false] as const,
    ]),
  );
}

/** EventSink.ts: tells the observer what each transaction appended. */
export function observedStore<T extends { append: any }>(store: T): T {
  return {
    ...store,
    append: (input: any) =>
      Effect.tap(store.append(input), (stored: any) =>
        Effect.sync(() => {
          if (active() !== undefined) observer.stored?.(stored);
        }),
      ),
  };
}
