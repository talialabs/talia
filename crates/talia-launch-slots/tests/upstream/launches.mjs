// Drives upstream's DelegateLaunches through written and invented scripts and
// records after every step who has a slot. Time is Effect's TestClock. See
// record.sh.
//
// Written to $TALIA_OUT: { scenarios: [{ name, steps }] }. A step is
//
//   { op, ..., after: { ready, released, resend?, valid?, blocks } }
//
//   instances  the instances as they are from now on, each with what upstream's
//              `usageReports` makes of its limits; the change is published
//   acquire    a task asks for a slot
//   valid      a task with a slot asks whether it may start; null without one
//   retry      it goes back into the queue
//   leave      its start is over, or it stops waiting
//   accepted, finish, observe, restore   what the runs report
//   advance    time passes, in milliseconds
//
//   ready      the tasks that have a slot, in the order they got it
//   released   how often worker places were given back so far
//   resend     what `setResendWaiting` was told so far
//   blocks     `quotaBlocks`
import * as NodeFS from "node:fs";

import {
  applyUsageLimitsUpdate,
  makeUnavailableUsageLimits,
  makeUsageLimits,
  resolveUsageLimitsAfterProbe,
  usageReports,
  workspaceUsage,
} from "@t3tools/provider-core/server/usageLimits";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { TestClock } from "effect/testing";

import * as DelegateLaunches from "./src/orchestration-v2/DelegateLaunches.ts";
import * as ProviderInstanceRegistry from "./src/provider/ProviderInstanceRegistry.ts";
import * as ProviderRegistry from "./src/provider/ProviderRegistry.ts";

const START = Date.parse("2026-03-01T12:00:00.000Z");
const iso = (millis) => new Date(millis).toISOString();
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

const window = (id, usedPercent, resetsAt, more = {}) => ({
  id,
  kind: "other",
  label: id,
  usedPercent,
  ...(resetsAt === undefined ? {} : { resetsAt }),
  ...more,
});

/** One configured instance and what a script does to its account. */
const makeInstance = ({ id, driver, credentials, auth, models }) => ({
  id,
  driver,
  credentials,
  auth: auth ?? { status: "authenticated", type: "oauth", email: `${id}@example.com` },
  models: models ?? [{ slug: "model" }],
  limits: undefined,
  checkedAt: iso(START - HOUR),
  awaiting: false,
});

const snapshotOf = (instance) => ({
  instanceId: instance.id,
  driver: instance.driver,
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: instance.auth,
  checkedAt: instance.checkedAt,
  models: instance.models.map(({ slug, aliases }) => ({
    slug,
    name: slug,
    ...(aliases ? { aliases } : {}),
    isCustom: false,
    capabilities: null,
  })),
  slashCommands: [],
  skills: [],
  ...(instance.limits ? { usageLimits: instance.limits } : {}),
});

const drive = (steps) =>
  Effect.gen(function* () {
    let instances = [];
    // The snapshots keep their identity: upstream remembers readings by it.
    let snapshots = [];
    const changes = yield* PubSub.unbounded();
    const live = (instance) => ({
      instanceId: instance.id,
      driverKind: instance.driver,
      ...(instance.credentials
        ? {
            auth: {
              credentialBinding: {
                owner: instance.credentials.keptHere ? "t3" : "provider",
                key: instance.credentials.key,
              },
            },
          }
        : {}),
      snapshot: {
        getSnapshot: Effect.sync(() =>
          snapshots.find((snapshot) => snapshot.instanceId === instance.id),
        ),
        isAwaitingFirstCheck: Effect.sync(() => instance.awaiting),
      },
    });
    // Upstream remembers by the object which account an instance had.
    const objects = new Map();
    const instanceOf = (instance) => {
      if (!objects.has(instance.id)) objects.set(instance.id, live(instance));
      return objects.get(instance.id);
    };
    const layer = DelegateLaunches.layer.pipe(
      Layer.provide(
        Layer.mock(ProviderInstanceRegistry.ProviderInstanceRegistry)({
          getInstance: (id) =>
            Effect.sync(() => {
              const found = instances.find((instance) => instance.id === id);
              return found && instanceOf(found);
            }),
          listInstances: Effect.sync(() => instances.map(instanceOf)),
        }),
      ),
      Layer.provide(
        Layer.mock(ProviderRegistry.ProviderRegistry)({
          getProviders: Effect.sync(() => snapshots),
          streamChanges: Stream.fromPubSub(changes),
        }),
      ),
    );
    return yield* Effect.gen(function* () {
      const launches = yield* DelegateLaunches.DelegateLaunches;
      const settle = Effect.gen(function* () {
        for (let i = 0; i < 40; i++) yield* Effect.yieldNow;
        yield* TestClock.adjust(0);
        for (let i = 0; i < 40; i++) yield* Effect.yieldNow;
      });
      yield* settle;
      const jobs = new Map();
      const ready = [];
      const resend = [];
      const retries = new Map();
      let released = 0;
      const recorded = [];
      const unready = (attempt) => {
        const at = ready.indexOf(attempt);
        if (at >= 0) ready.splice(at, 1);
      };
      const perform = Effect.fnUntraced(function* (step, now) {
        switch (step.op) {
          case "instances": {
            step.change(instances, now);
            instances = step.list ?? instances;
            snapshots = instances.map(snapshotOf);
            // As OpenCode's driver keeps it beside the reading of another key.
            for (const { limits, workspace } of instances)
              if (limits && workspace) workspaceUsage.set(limits, workspace);
            step.instances = instances.map((instance, index) => ({
              snapshot: snapshots[index],
              readings: instance.limits
                ? usageReports(snapshots[index]).map(({ usageLimits, partial }) => ({
                    limits: usageLimits,
                    partial: partial === true,
                  }))
                : [],
              awaitingFirstCheck: instance.awaiting,
              credentials: instance.credentials ?? null,
              ...(instance.workspace ? { workspace: instance.workspace } : {}),
            }));
            step.instances = JSON.parse(JSON.stringify(step.instances));
            yield* PubSub.publish(changes, snapshots);
            return;
          }
          case "acquire": {
            const scope = yield* Scope.make();
            const job = { scope };
            jobs.set(step.attempt, job);
            const slot = {
              capacity: step.capacity,
              release: Effect.sync(() => released++),
              ...(step.resend
                ? {
                    setResendWaiting: (waiting) =>
                      Effect.sync(() => void resend.push([step.attempt, waiting])),
                  }
                : {}),
            };
            job.fiber = yield* launches
              .acquire(
                step.instance,
                step.parent,
                step.attempt,
                slot,
                step.model ?? undefined,
                step.checkout ?? undefined,
              )
              .pipe(
                Scope.provide(scope),
                Effect.tap((admission) =>
                  Effect.sync(() => {
                    job.admission = admission;
                    ready.push(step.attempt);
                  }),
                ),
                Effect.forkDetach,
              );
            return;
          }
          case "valid":
            // A written script may ask for a task that still waits.
            return {
              valid: ready.includes(step.attempt)
                ? (jobs.get(step.attempt).valid = yield* jobs.get(step.attempt).admission.valid)
                : null,
            };
          case "retry": {
            const job = jobs.get(step.attempt);
            if (!ready.includes(step.attempt)) return;
            unready(step.attempt);
            job.fiber = yield* job.admission.retry.pipe(
              Effect.tap(() => Effect.sync(() => ready.push(step.attempt))),
              Effect.forkDetach,
            );
            return;
          }
          case "leave": {
            const job = jobs.get(step.attempt);
            yield* Fiber.interrupt(job.fiber);
            yield* Scope.close(job.scope, Exit.void);
            unready(step.attempt);
            return;
          }
          case "accepted":
            return yield* launches.accepted(step.attempt);
          case "finish":
            return yield* launches.finish(step.attempt, step.succeeded);
          case "observe": {
            const { item, run } = step;
            if (!retries.has(run)) retries.set(run, new Map());
            const date = (text) => (text ? DateTime.makeUnsafe(text) : null);
            return yield* launches.observe(
              step.instance,
              {
                ...item,
                startedAt: date(item.startedAt),
                updatedAt: date(item.updatedAt),
              },
              {
                timedRetries: retries.get(run),
                ...(step.loginCurrent === null
                  ? {}
                  : { isUsageLoginCurrent: () => step.loginCurrent }),
                ...(step.model === null ? {} : { model: step.model }),
                rateLimited: step.rateLimited,
                modelCooldown: step.cooldown ?? undefined,
              },
            );
          }
          case "restore":
            return yield* launches.observe(step.instance, {
              resetAt: step.resetAt,
              updatedAt: DateTime.makeUnsafe(step.at),
              model: step.model,
            });
          case "advance":
            return yield* TestClock.adjust(step.millis);
        }
      });
      let now = START;
      const next = typeof steps === "function" ? steps : undefined;
      for (let i = 0; ; i++) {
        const step = next ? next({ i, now, ready, jobs, recorded, instances }) : steps[i];
        if (!step) break;
        const answer = yield* perform(step, now);
        if (step.op === "advance") now += step.millis;
        yield* settle;
        const { change, list, ...shown } = step;
        recorded.push({
          ...shown,
          after: {
            ready: [...ready],
            released,
            ...(resend.length ? { resend: [...resend] } : {}),
            ...(answer?.valid === undefined ? {} : { valid: answer.valid }),
            blocks: yield* launches.quotaBlocks,
          },
        });
        if (step.op === "leave") jobs.delete(step.attempt);
      }
      for (const { fiber } of jobs.values()) yield* Fiber.interrupt(fiber);
      return recorded;
    }).pipe(Effect.provide(layer));
  }).pipe(Effect.scoped);

const errorItem = (now, more = {}, failure = {}) => ({
  id: "item:retry",
  providerThreadId: "provider-thread:1",
  startedAt: iso(now),
  updatedAt: iso(now),
  status: "failed",
  ...more,
  failure: {
    class: "provider_error",
    code: null,
    message: "Overloaded",
    retryable: true,
    ...failure,
  },
});
const observe = (instance, item, more = {}) => ({
  op: "observe",
  instance,
  item,
  run: "run",
  model: "model",
  rateLimited: false,
  cooldown: null,
  loginCurrent: null,
  ...more,
});
const acquire = (attempt, instance, more = {}) => ({
  op: "acquire",
  attempt: `attempt:${attempt}`,
  instance,
  parent: "thread:parent",
  model: "model",
  checkout: null,
  capacity: 19,
  resend: false,
  ...more,
});
const on = (op) => (attempt, more) => ({ op, attempt: `attempt:${attempt}`, ...more });
const [valid, retry, leave, accepted] = ["valid", "retry", "leave", "accepted"].map(on);
const finish = (attempt, succeeded = true) => on("finish")(attempt, { succeeded });
const advance = (millis) => ({ op: "advance", millis });
const instances = (list) => ({ op: "instances", change: () => {}, list });
const change = (edit) => ({
  op: "instances",
  change: (list, now) => edit(Object.fromEntries(list.map((one) => [one.id, one])), now),
});

/** A whole reading, as `resolveUsageLimitsAfterProbe` publishes it. */
const probe = (instance, now, limits) => {
  instance.awaiting = false;
  instance.checkedAt = iso(now);
  instance.limits = resolveUsageLimitsAfterProbe({
    published: instance.limits,
    probed: limits,
  });
};
const reading = (instance, now, windows, more = {}) =>
  probe(instance, now, { ...makeUsageLimits({ checkedAt: iso(now), windows }), ...more });
/** What a turn reports. */
const tick = (instance, now, windows) => {
  instance.limits = applyUsageLimitsUpdate({
    previous: instance.limits,
    update: { windows },
    checkedAt: iso(now),
  });
};

const claude = (id, key = id, more = {}) =>
  makeInstance({
    id,
    driver: "claudeAgent",
    credentials: { keptHere: false, key: `claude:home:${key}` },
    models: [
      { slug: "claude-opus-5-5", aliases: ["opus"] },
      { slug: "claude-sonnet-5-5", aliases: ["sonnet"] },
    ],
    auth: { status: "authenticated", type: "oauth", email: `${key}@example.com` },
    ...more,
  });
const codex = (id, key = id, more = {}) =>
  makeInstance({
    id,
    driver: "codex",
    credentials: { keptHere: false, key: `codex:${key}` },
    models: [{ slug: "gpt-5.5" }],
    auth: {
      status: "authenticated",
      type: "chatgpt",
      email: `${key}@example.com`,
      workspaceId: `workspace-${key}`,
    },
    ...more,
  });
const opencode = (id) =>
  makeInstance({
    id,
    driver: "opencode",
    models: [
      { slug: "opencode/free" },
      { slug: "opencode-go/fast" },
      { slug: "anthropic/opus", aliases: ["anthropic/best"] },
      { slug: "anthropic/haiku" },
      { slug: "openai/gpt" },
    ],
  });
const plain = (id) => makeInstance({ id, driver: "kiro" });

const running = (now, delay, attempt = 1) =>
  errorItem(now, {
    status: "running",
    retry: { attempt, maxAttempts: null, retryDelayMs: delay },
  });
const at = (minutes) => iso(START + minutes * MINUTE);

const written = [
  {
    name: "many tasks at once take turns by parent and stop at the capacity",
    steps: [
      instances([claude("a")]),
      ...[1, 2, 3, 4, 5].map((n) =>
        acquire(n, "a", { capacity: 3, parent: `thread:${n < 4 ? "one" : "two"}` }),
      ),
      valid(1),
      valid(2),
      valid(3),
      accepted(1),
      valid(4),
      accepted(4),
      accepted(2),
      valid(5),
      leave(3),
      finish(1),
      advance(30_000),
      advance(30_000),
    ],
  },
  {
    name: "one task at a time starts in a folder",
    steps: [
      instances([claude("a"), claude("b")]),
      acquire(1, "a", { checkout: "/work/one" }),
      acquire(2, "b", { checkout: "/work/one" }),
      acquire(3, "b", { checkout: "/work/two" }),
      valid(1),
      valid(2),
      leave(3),
    ],
  },
  {
    name: "a slow start gives up its place among all but not in its account",
    steps: [
      instances([claude("a"), claude("b")]),
      acquire(1, "a", { capacity: 1 }),
      acquire(2, "a", { capacity: 1 }),
      acquire(3, "b", { capacity: 1 }),
      valid(1),
      advance(29_999),
      advance(1),
      valid(3),
      accepted(1),
      advance(30_000),
    ],
  },
  {
    name: "an announced retry holds the account until it is due, then one task at a time",
    steps: [
      instances([claude("a"), claude("b")]),
      observe("a", running(START, 10_000), { rateLimited: true }),
      ...[1, 2, 3].map((n) => acquire(n, "a", { parent: `thread:${n}` })),
      acquire(4, "b"),
      advance(9_999),
      observe("a", { ...running(START, 10_000), status: "failed" }, { rateLimited: true }),
      advance(1),
      valid(1),
      accepted(1),
      advance(2_000),
      finish(1),
      advance(2_000),
      valid(2),
      finish(2),
      advance(1_000),
      valid(3),
      advance(1_000),
      valid(3),
    ],
  },
  {
    name: "overloaded lowers a window of many starts and successes raise it",
    steps: [
      instances([codex("a")]),
      ...Array.from({ length: 10 }, (_, n) => acquire(n, "a")),
      ...Array.from({ length: 10 }, (_, n) => valid(n)),
      ...Array.from({ length: 10 }, (_, n) => accepted(n)),
      observe("a", errorItem(START, {}, { code: "serverOverloaded" })),
      acquire(20, "a"),
      acquire(21, "a"),
      advance(2_000),
      finish(0, false),
      finish(1),
      finish(2),
      finish(3),
      advance(500),
      valid(20),
      advance(500),
      valid(21),
      advance(30_000),
      observe("a", errorItem(START + 40_000, {}, { message: "HTTP 429" })),
      acquire(22, "a"),
      advance(2_000),
      advance(10 * MINUTE),
    ],
  },
  {
    name: "a usage limit holds every instance of the login until its reset",
    steps: [
      instances([claude("a", "home"), claude("b", "home"), claude("c")]),
      observe("a", errorItem(START, {}, { class: "usage_limit", resetAt: at(60) })),
      acquire(1, "b"),
      acquire(2, "c"),
      acquire(3, "a"),
      advance(59 * MINUTE),
      advance(MINUTE),
      valid(1),
      advance(2_000),
      valid(3),
    ],
  },
  {
    name: "a reading that shows room again ends the wait early",
    steps: [
      instances([claude("a")]),
      observe("a", errorItem(START, {}, { class: "usage_limit", resetAt: at(60) })),
      acquire(1, "a"),
      advance(MINUTE),
      change(({ a }, now) => reading(a, now, [window("five_hour", 100, at(90))])),
      advance(MINUTE),
      change(({ a }, now) => tick(a, now, [window("five_hour", 40, at(90))])),
      advance(MINUTE),
      change(({ a }, now) => reading(a, now, [window("five_hour", 40, at(90))])),
      advance(2_000),
      valid(1),
    ],
  },
  {
    name: "another login ends the wait and voids what the old one was given",
    steps: [
      instances([claude("a")]),
      acquire(1, "a"),
      acquire(2, "a"),
      valid(1),
      accepted(1),
      observe("a", errorItem(START, {}, { class: "usage_limit", resetAt: at(60) })),
      acquire(3, "a"),
      advance(MINUTE),
      change(({ a }, now) => {
        a.auth = { ...a.auth, email: "other@example.com" };
        a.limits = undefined;
        a.checkedAt = iso(now);
      }),
      valid(2),
      retry(2),
      valid(2),
      valid(3),
    ],
  },
  {
    name: "a limit of one model leaves the others alone",
    steps: [
      instances([claude("a")]),
      observe("a", errorItem(START, {}, { class: "usage_limit", resetAt: at(30) }), {
        model: "claude-opus-5-5",
        cooldown: { model: "claude-opus-5-5", resetAt: at(30) },
      }),
      acquire(1, "a", { model: "claude-opus-5-5" }),
      acquire(2, "a", { model: "claude-sonnet-5-5" }),
      acquire(3, "a", { model: "opus" }),
      change(({ a }, now) =>
        reading(a, now + 1, [
          window("five_hour", 20, at(90)),
          window("seven_day_opus", 100, at(30)),
        ]),
      ),
      advance(29 * MINUTE),
      advance(MINUTE),
      valid(1),
      advance(2_000),
      valid(3),
    ],
  },
  {
    name: "a model's limit beside one of the whole account",
    steps: [
      instances([claude("a")]),
      observe("a", errorItem(START, {}, { class: "usage_limit" }), {
        model: "claude-opus-5-5",
        cooldown: {
          model: "claude-opus-5-5",
          resetAt: at(30),
          windowId: "seven_day_opus",
          accountResetAt: null,
        },
      }),
      acquire(1, "a", { model: "claude-sonnet-5-5" }),
      advance(2_000),
      valid(1),
      change(({ a }, now) => reading(a, now, [window("five_hour", 100, at(20))])),
      acquire(2, "a", { model: "claude-sonnet-5-5" }),
      advance(20 * MINUTE),
    ],
  },
  {
    name: "after a start of the server a stored limit waits for the first reading",
    steps: [
      instances([Object.assign(claude("a"), { awaiting: true }), claude("b"), codex("c")]),
      { op: "restore", instance: "a", resetAt: at(60), at: at(-5), model: "claude-opus-5-5" },
      { op: "restore", instance: "b", resetAt: null, at: at(-5), model: "claude-opus-5-5" },
      { op: "restore", instance: "c", resetAt: null, at: at(-5), model: "gpt-5.5" },
      acquire(1, "a", { resend: true }),
      acquire(2, "a"),
      acquire(3, "b"),
      acquire(4, "c"),
      advance(29_999),
      advance(1),
      valid(1),
      accepted(1),
      advance(2_000),
      advance(28_000),
      valid(2),
    ],
  },
  {
    name: "a stored limit that still holds becomes the wait",
    steps: [
      instances([Object.assign(claude("a"), { awaiting: true })]),
      { op: "restore", instance: "a", resetAt: at(60), at: at(-5), model: "claude-opus-5-5" },
      acquire(1, "a", { resend: true }),
      advance(3_000),
      change(({ a }, now) => reading(a, now, [window("five_hour", 100, at(45))])),
      advance(MINUTE),
      advance(43 * MINUTE),
      advance(MINUTE),
      valid(1),
    ],
  },
  {
    name: "a stored limit that is gone holds nobody",
    steps: [
      instances([Object.assign(claude("a"), { awaiting: true })]),
      { op: "restore", instance: "a", resetAt: at(60), at: at(-5), model: "claude-opus-5-5" },
      ...[1, 2, 3].map((n) => acquire(n, "a")),
      advance(3_000),
      change(({ a }, now) => reading(a, now, [window("five_hour", 10, at(45))])),
    ],
  },
  {
    name: "a budget of an OpenCode workspace holds the providers it is for",
    steps: [
      instances([opencode("o")]),
      acquire(1, "o", { model: "anthropic/opus" }),
      valid(1),
      change(({ o }, now) =>
        reading(
          o,
          now + 1,
          [
            window("go_five_hour", 100, at(10)),
            window("budget:claude", 100, at(20), { providerIds: ["anthropic"] }),
            window("budget:one", 100, at(30), { modelIds: ["openai/gpt"] }),
          ],
          { credentialFingerprint: "workspace:1" },
        ),
      ),
      ...["anthropic/haiku", "openai/gpt", "openai/other", "opencode-go/fast", "opencode/free"].map(
        (model, n) => acquire(n + 2, "o", { model }),
      ),
      observe("o", errorItem(START + 2, {}, { class: "usage_limit", resetAt: at(20) }), {
        model: "anthropic/opus",
      }),
      advance(10 * MINUTE),
      advance(10 * MINUTE),
      change(({ o }, now) =>
        reading(o, now, [], {
          credentialFingerprint: "workspace:2",
          unavailable: { reason: "unsupported" },
        }),
      ),
      advance(10 * MINUTE),
    ],
  },
  {
    name: "a Go key beside a workspace without budgets releases the other providers",
    steps: [
      instances([opencode("o")]),
      acquire(1, "o", { model: "anthropic/opus" }),
      valid(1),
      change(({ o }, now) =>
        reading(
          o,
          // Later than the error below, so that the budget is what holds.
          now + 10,
          [window("budget:claude", 100, at(60), { providerIds: ["anthropic"] })],
          { credentialFingerprint: "workspace:1" },
        ),
      ),
      observe("o", errorItem(START + 2, {}, { class: "usage_limit", resetAt: at(60) }), {
        model: "anthropic/opus",
      }),
      acquire(2, "o", { model: "anthropic/haiku" }),
      advance(MINUTE),
      // The Go key's windows are shown; the workspace's reading says it has no budget.
      change(({ o }, now) => {
        o.workspace = {
          ...makeUnavailableUsageLimits({
            checkedAt: iso(now),
            reason: "unsupported",
            message: "No budgets",
          }),
          credentialFingerprint: "workspace:2",
        };
        reading(o, now, [window("go_five_hour", 100, at(30))]);
      }),
      acquire(3, "o", { model: "opencode-go/fast" }),
      acquire(4, "o", { model: "openai/gpt" }),
      advance(40 * MINUTE),
    ],
  },
];

/** A small generator, the same on every machine (mulberry32). */
const random = (seed) => {
  const next = () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const pick = (list) => list[Math.floor(next() * list.length)];
  return { chance: (p) => next() < p, pick, int: (n) => Math.floor(next() * n) };
};

const MODELS = {
  claudeAgent: ["claude-opus-5-5", "claude-sonnet-5-5", "opus", "claude-haiku-5-5"],
  codex: ["gpt-5.5"],
  opencode: [
    "opencode/free",
    "opencode-go/fast",
    "anthropic/opus",
    "anthropic/best",
    "anthropic/haiku",
    "openai/gpt",
    "bare",
  ],
  kiro: ["model"],
  cursor: ["auto", "gpt-5.5"],
  antigravity: ["gemini-pro"],
};
const WINDOWS = {
  claudeAgent: ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet", "monthly_spend"],
  codex: ["primary", "secondary", "individual"],
  opencode: ["go_five_hour", "go_weekly", "budget:all", "budget:claude", "budget:one"],
  kiro: ["credits"],
  cursor: ["apiPercentUsed", "autoPercentUsed", "totalPercentUsed"],
  antigravity: ["gemini-five_hour", "3p-five_hour", "gemini-weekly"],
};
const MORE = {
  "budget:all": { providerIds: [] },
  "budget:claude": { providerIds: ["anthropic", "openai"] },
  "budget:one": { modelIds: ["anthropic/opus", "openai/gpt"] },
};

const world = (r) => {
  const all = [
    claude("claude-a", "shared"),
    claude("claude-b", "shared"),
    claude("claude-c"),
    claude("claude-key", "key", { auth: { status: "authenticated", type: "apiKey" } }),
    codex("codex-a", "shared"),
    codex("codex-b", "shared"),
    makeInstance({
      id: "codex-managed",
      driver: "codex",
      credentials: { keptHere: true, key: "chatgpt:1" },
      models: [{ slug: "gpt-5.5" }],
    }),
    opencode("opencode"),
    plain("kiro"),
    makeInstance({
      id: "cursor",
      driver: "cursor",
      credentials: { keptHere: false, key: "cursor:1" },
      models: [{ slug: "auto" }, { slug: "gpt-5.5" }],
    }),
    makeInstance({ id: "antigravity", driver: "antigravity", models: [{ slug: "gemini-pro" }] }),
  ];
  // Few enough that they meet often.
  const count = 1 + r.int(3);
  const chosen = new Set();
  while (chosen.size < count) chosen.add(r.pick(all));
  if (chosen.has(all[0]) || r.chance(0.3)) chosen.add(all[0]).add(all[1]);
  for (const one of chosen) one.awaiting = r.chance(0.3);
  return all.filter((one) => chosen.has(one));
};

const invented = (seed, length) => {
  const r = random(seed);
  const list = world(r);
  let count = 0;
  const waiting = new Set();
  const usedAt = (now) =>
    r.chance(0.1) ? undefined : iso(now + r.pick([-MINUTE, 5_000, MINUTE, 7 * MINUTE, HOUR]));
  const windows = (driver, now) => {
    const ids = WINDOWS[driver].filter(() => r.chance(0.5));
    return ids.map((id) =>
      window(id, r.pick([0, 50, 99, 100, 100, 100]), usedAt(now), MORE[id] ?? {}),
    );
  };
  const edits = [
    (one, now) =>
      reading(one, now, windows(one.driver, now), {
        ...(one.driver === "opencode" && r.chance(0.6)
          ? { credentialFingerprint: `workspace:${r.int(2)}` }
          : {}),
        ...(r.chance(0.1) ? { unavailable: { reason: "unsupported" } } : {}),
      }),
    (one, now) =>
      reading(one, now, windows(one.driver, now)),
    (one, now) => tick(one, now, windows(one.driver, now)),
    (one, now) => tick(one, now, windows(one.driver, now)),
    (one, now) =>
      probe(one, now, makeUnavailableUsageLimits({ checkedAt: iso(now), reason: "probeFailed" })),
    (one, now) => {
      one.auth = { ...one.auth, email: `person${r.int(3)}@example.com` };
      one.checkedAt = iso(now);
      if (r.chance(0.5)) one.limits = undefined;
    },
    (one, now) => {
      one.auth = { status: r.pick(["unknown", "unauthenticated"]) };
      one.checkedAt = iso(now);
    },
    (one, now) => {
      one.auth = r.pick([
        { status: "authenticated", type: "apiKey" },
        { status: "authenticated", type: "oauth", email: "person1@example.com" },
        { status: "authenticated", endpoint: "https://example.com" },
        { status: "authenticated", type: "chatgpt", workspaceId: `workspace${r.int(2)}` },
      ]);
      one.checkedAt = iso(now);
    },
  ];
  return ({ i, now, ready, jobs }) => {
    if (i === 0) return instances(list);
    if (i > length) return;
    const instance = r.pick(list);
    const model = r.pick(MODELS[instance.driver]);
    const attempts = [...jobs.keys()];
    const waits = attempts.filter((attempt) => !ready.includes(attempt));
    const roll = r.int(100);
    if (roll < 24 || !attempts.length)
      return acquire(++count, instance.id, {
        model: r.chance(0.05) ? null : model,
        parent: `thread:${r.int(3)}`,
        capacity: r.pick([1, 2, 3, 19]) && (seed % 3 ? 19 : 2),
        checkout: r.chance(0.3) ? `/work/${r.int(3)}` : null,
        resend: r.chance(0.2),
      });
    if (roll < 48 && ready.length) {
      // As a start does: one that is not valid any more waits again.
      const attempt = r.pick(ready);
      const job = jobs.get(attempt);
      if (job.refused && r.chance(0.7)) {
        job.refused = false;
        return { op: "retry", attempt };
      }
      job.refused = true;
      return { op: "valid", attempt };
    }
    if (roll < 56 && ready.length) return { op: "accepted", attempt: r.pick(ready) };
    if (roll < 62) return { op: "finish", attempt: r.pick(attempts), succeeded: r.chance(0.7) };
    if (roll < 68) return { op: "leave", attempt: r.pick(waits.length ? waits : attempts) };
    if (roll < 78) {
      const isLimit = r.chance(0.5);
      const hasRetry = r.chance(0.4);
      const reset = usedAt(now);
      const failure = {
        class: isLimit ? "usage_limit" : "provider_error",
        code: r.pick([null, "429", "overloaded", "invalid_request"]),
        message: r.pick(["Failed", "HTTP status 429", "Rate limit exceeded.", "xHTTP 4290"]),
        ...(r.chance(0.6) && reset ? { resetAt: reset } : {}),
      };
      const more = {
        id: `item:${r.int(3)}`,
        providerThreadId: r.chance(0.2) ? null : `provider-thread:${r.int(2)}`,
        startedAt: r.chance(0.2) ? null : iso(START),
        status: r.pick(["failed", "failed", "running", "completed"]),
        ...(hasRetry
          ? {
              retry: {
                attempt: 1 + r.int(2),
                maxAttempts: null,
                retryDelayMs: r.pick([null, 1_000, 40_000]),
              },
            }
          : {}),
      };
      return observe(instance.id, errorItem(now, more, failure), {
        run: `run:${r.int(2)}`,
        model,
        rateLimited: r.chance(0.2),
        loginCurrent: r.pick([null, null, null, true, false]),
        cooldown: r.chance(0.3)
          ? {
              model,
              resetAt: usedAt(now) ?? null,
              ...(r.chance(0.4) ? { windowId: r.pick(WINDOWS[instance.driver]) } : {}),
              ...(r.chance(0.5) ? { accountResetAt: r.chance(0.5) ? null : usedAt(now) } : {}),
            }
          : null,
      });
    }
    if (roll < 81 && i < length / 2)
      return {
        op: "restore",
        instance: instance.id,
        resetAt: usedAt(now) ?? null,
        at: iso(now - r.pick([0, MINUTE, HOUR])),
        model,
      };
    if (roll < 90) {
      const edit = r.pick(edits);
      return change((_, at) => edit(instance, at));
    }
    return advance(r.pick([1, 500, 1_000, 2_000, 10_000, 30_000, MINUTE, 10 * MINUTE]));
  };
};

/** Many tasks for one account that is refused now and then; each start goes on
 * as a real one does. This is what the slowing down is for. */
const burst = (seed, length) => {
  const r = random(100_000 + seed);
  const one = makeInstance({ id: "claude-key", driver: "claudeAgent", credentials: null });
  one.auth = { status: "authenticated", type: "apiKey" };
  const total = 6 + r.int(25);
  let count = 0;
  const next = new Map();
  return ({ i, now, ready, jobs }) => {
    if (i === 0) return instances([one]);
    if (i > length) return;
    if (count < total && r.chance(count < total / 2 ? 0.8 : 0.3))
      return acquire(++count, one.id, {
        model: "claude-opus-5-5",
        parent: `thread:${r.int(4)}`,
        checkout: r.chance(0.1) ? `/work/${r.int(3)}` : null,
        capacity: 19,
        resend: false,
      });
    if (r.chance(0.12)) {
      const failure = {
        class: "provider_error",
        code: "overloaded",
        message: "Overloaded",
        ...(r.chance(0.2) ? { resetAt: iso(now + r.pick([5_000, MINUTE])) } : {}),
      };
      const more = {
        id: `item:${i}`,
        providerThreadId: "provider-thread:0",
        startedAt: iso(now),
        status: "failed",
      };
      return observe(one.id, errorItem(now, more, failure), {
        run: `run:${i}`,
        model: "claude-opus-5-5",
        rateLimited: false,
        loginCurrent: null,
        cooldown: null,
      });
    }
    const starts = ready.filter((attempt) => jobs.has(attempt) && next.get(attempt) !== "over");
    if (starts.length && r.chance(0.7)) {
      const attempt = r.chance(0.7) ? starts[0] : r.pick(starts);
      const step = next.get(attempt) ?? "valid";
      if (step === "valid") {
        next.set(attempt, "accepted");
        return { op: "valid", attempt };
      }
      if (step === "accepted") {
        if (jobs.get(attempt).valid === false) {
          next.delete(attempt);
          return { op: "retry", attempt };
        }
        next.set(attempt, "finish");
        return { op: "accepted", attempt };
      }
      next.set(attempt, "over");
      return { op: "finish", attempt, succeeded: r.chance(0.9) };
    }
    return advance(r.pick([1, 100, 500, 1_000, 2_000, 2_000, 10_000, 31_000]));
  };
};

const scenarios = [
  ...written,
  // The last three each showed a mistake that the others did not.
  ...[...Array(Number(process.env.TALIA_SEEDS ?? 20)).keys(), 94, 110, 367].map((seed) => ({
    name: `invented ${seed + 1}`,
    steps: invented(seed + 1, 60),
  })),
  ...Array.from({ length: Number(process.env.TALIA_BURSTS ?? 15) }, (_, seed) => ({
    name: `burst ${seed + 1}`,
    steps: burst(seed + 1, 90),
  })),
];

const recorded = [];
for (const { name, steps } of scenarios) {
  const program = TestClock.setTime(START).pipe(Effect.andThen(drive(steps)));
  recorded.push({
    name,
    steps: await Effect.runPromise(
      program.pipe(Effect.scoped, Effect.provide(TestClock.layer())),
    ),
  });
}
NodeFS.writeFileSync(
  process.env.TALIA_OUT,
  `{"start":${START},"scenarios":[\n${recorded
    .map(
      ({ name, steps }) =>
        `{"name":${JSON.stringify(name)},"steps":[\n${steps.map((step) => JSON.stringify(step)).join(",\n")}\n]}`,
    )
    .join(",\n")}\n]}\n`,
);
