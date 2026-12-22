// Drives upstream's own `providerAuthFlow.ts` through the cases below and
// writes down, per step, what the calls answered, what two clients saw and what
// was asked of the driver. Run by regenerate.sh.
//
// A step is `[what, ...arguments]`; a call is not waited for, so that a case can
// do something while one is held. `tests/it/flow.rs` runs the same steps.
import * as NodeFS from "node:fs";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { ProviderInstanceId, ProviderSetupError } from "@t3tools/contracts";
import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import { TestClock } from "effect/testing";

import * as ProviderAuthFlow from "./src/server/providerAuthFlow.ts";

const [out] = process.argv.slice(2);
const instanceId = ProviderInstanceId.make("claudeAgent");
const minute = 60_000;

const cases = {
  "a pasted code": [
    ["start", "own", "code"],
    ["complete", "own", "malformed"],
    ["complete", "own", "good"],
    ["finish"],
    ["start", "own", "code"],
  ],
  "a rejected code": [["start", "own", "code"], ["complete", "own", "wrong"], ["finish"]],
  "the browser finishes by itself": [
    ["start", "own", "page"],
    ["complete", "own", "good"],
    ["finish"],
    ["finish"],
  ],
  "a code for another device": [
    ["start", "own", "device"],
    ["complete", "own", "good"],
    ["respond", "own"],
    ["finish"],
    ["finish"],
  ],
  "no method named, and an unknown one": [
    ["start", "own", null],
    ["cancel", "own"],
    ["start", "own", "unknown"],
  ],
  "a second start while one runs": [
    ["start", "own", "code"],
    ["start", "own", "page"],
    ["start", "other", "code"],
  ],
  "another client may not drive it": [
    ["start", "own", "code"],
    ["complete", "other", "good"],
    ["respond", "other"],
    ["cancel", "other"],
    ["cancel", "own", "stale"],
    ["complete", "own", "good", "stale"],
    ["complete", "own", "good"],
    ["finish"],
    ["start", "other", "code"],
  ],
  "calls without an attempt": [
    ["complete", "own", "good"],
    ["respond", "own"],
    ["cancel", "own"],
    ["invalidate"],
  ],
  "given up": [
    ["start", "own", "code"],
    ["cancel", "own"],
    ["cancel", "own"],
    ["complete", "own", "good"],
    ["start", "other", "code"],
  ],
  "given up, and it takes a while to end": [
    ["hold"],
    ["start", "own", "code"],
    ["cancel", "own"],
    ["start", "own", "code"],
    ["logout"],
    ["invalidate"],
    ["release"],
    ["start", "own", "code"],
  ],
  "out of time": [
    ["start", "own", "code"],
    ["advance", 5 * minute - 1],
    ["advance", 1],
    ["complete", "own", "good"],
    ["start", "own", "code"],
  ],
  "out of time while it is being checked": [
    ["start", "own", "code"],
    ["complete", "own", "good"],
    ["advance", 5 * minute],
  ],
  "it cannot start": [["start", "own", "broken"]],
  "it breaks": [["start", "own", "crash"], ["start", "own", "code"]],
  "signed out": [["logout"], ["logout"]],
  "signed out during an attempt": [
    ["start", "own", "code"],
    ["logout"],
    ["cancel", "own"],
    ["start", "own", "code"],
  ],
  "signed out while an attempt takes a while to end": [
    ["hold"],
    ["start", "own", "code"],
    ["logout"],
    ["logout"],
    ["start", "own", "code"],
    ["release"],
  ],
  "signing out fails": {
    logout: "fails",
    steps: [["logout"], ["start", "own", "code"]],
  },
  "signing out has nothing to say": { logout: "silent", steps: [["logout"]] },
  "the sessions do not stop": {
    sessions: "fail",
    steps: [["start", "own", "code"], ["logout"]],
  },
  "the methods are not known": {
    methods: "fail",
    steps: [["start", "own", "code"], ["logout"]],
  },
  "there are no methods": { methods: "none", steps: [["start", "own", null]] },
  "a key typed in": [
    ["start", "own", "fields"],
    ["respond", "own", ""],
    ["respond", "own", "good", "older"],
    ["respond", "own"],
    ["respond", "other", "good"],
    ["complete", "own", "good"],
    ["respond", "own", "good"],
    ["respond", "own", "better"],
    ["finish"],
    ["respond", "own", "good"],
  ],
  "a key that takes a while to look at": [
    ["start", "own", "fields"],
    ["hold"],
    ["respond", "own", "slow"],
    ["respond", "own", "good"],
    ["complete", "own", "good"],
    ["release"],
    ["respond", "own", "wrong"],
    ["finish"],
  ],
  "a key where a code is wanted": [
    ["start", "own", "code"],
    ["respond", "own", "good"],
    ["complete", "own", "good"],
  ],
  "another instance changed the login": [
    ["invalidate"],
    ["start", "own", "code"],
    ["invalidate"],
    ["cancel", "own"],
    ["invalidate"],
  ],
};

const method = (id) => ({ id, name: id, description: null, type: "agent" });
const failure = (operation, detail) => new ProviderSetupError({ instanceId, operation, detail });

const run = (options) =>
  Effect.gen(function* () {
    const heard = { answers: [], own: [], other: [], driver: [] };
    const did = (what) => Effect.sync(() => void heard.driver.push(what));
    let finish = yield* Deferred.make();
    let held;

    const controller = yield* ProviderAuthFlow.make({
      instanceId,
      credentialBinding: { owner: "provider", key: "shared" },
      methods:
        options.methods === "fail"
          ? Effect.fail(failure("methods", "The agent does not say how to sign in."))
          : Effect.succeed(
              options.methods === "none"
                ? []
                : ["code", "page", "device", "fields", "broken", "crash"].map(method),
            ),
      authenticate: (id, context) =>
        Effect.gen(function* () {
          yield* did(`sign in with ${id}`);
          if (id === "broken") return yield* failure("start", "Could not start it.");
          if (id === "crash") return yield* Effect.die("secret");
          yield* Effect.addFinalizer(() =>
            did("stopping").pipe(
              Effect.andThen(Effect.suspend(() => (held ? Deferred.await(held) : Effect.void))),
              Effect.andThen(did("stopped")),
            ),
          );
          finish = yield* Deferred.make();
          let code;
          const url = "https://example.com/login";
          if (id === "device") {
            yield* context.setInteraction({ type: "deviceCode", id: "ask", url, userCode: "AB-12" });
          } else if (id === "fields") {
            const fields = [{ name: "key", label: "Key", secret: true }];
            yield* context.setInteraction({ type: "credentials", id: "ask", fields }, (response) =>
              Effect.gen(function* () {
                const { key } = response.values;
                if (!key) return yield* failure("respond", "Enter a key.");
                if (key === "slow" && held) yield* Deferred.await(held);
                code = key;
              }),
            );
          } else {
            const pasted = id === "code";
            yield* context.setInteraction(
              {
                type: "browser",
                id: "ask",
                url,
                requiresConsent: false,
                acceptsCallback: pasted,
                ...(pasted ? { callbackKind: "code" } : {}),
              },
              undefined,
              pasted
                ? (text) =>
                    Effect.gen(function* () {
                      if (text === "malformed")
                        return yield* failure("complete", "Paste the code again.");
                      code = text;
                      yield* context.verifying;
                    })
                : undefined,
            );
          }
          yield* Deferred.await(finish);
          yield* context.verifying;
          if (code === "wrong") return yield* failure("start", "It did not take the code.");
        }),
      logout: Effect.gen(function* () {
        yield* did("sign out");
        if (options.logout === "fails") return yield* failure("logout", "It did not sign out.");
        if (options.logout !== "silent") return "Signed out of the agent.";
      }),
    });
    const stopSessions = did("stop sessions").pipe(
      Effect.andThen(
        options.sessions === "fail"
          ? Effect.fail(failure("stopSessions", "Could not stop all sessions."))
          : Effect.void,
      ),
    );

    const ids = [];
    const named = (state) => {
      if (state.flowId !== null && !ids.includes(state.flowId)) ids.push(state.flowId);
      return {
        ...state,
        flowId: state.flowId && `flow-${ids.indexOf(state.flowId) + 1}`,
        ...(state.methods ? { methods: state.methods.map((method) => method.id).join(" ") } : {}),
      };
    };
    const watch = (client) =>
      controller.subscribe(client).pipe(
        Stream.runForEach((state) => Effect.sync(() => void heard[client].push(named(state)))),
        Effect.forkScoped,
      );
    const settled = Effect.promise(async () => {
      for (let turn = 0; turn < 50; turn++) await new Promise((done) => setImmediate(done));
    });
    yield* settled;
    yield* watch("own");
    yield* watch("other");
    yield* settled;

    const flowId = (stale) => (stale ? "stale" : (ids.at(-1) ?? "none"));
    const calls = {
      start: (client, id) => controller.start(client, stopSessions, id ?? undefined),
      complete: (client, callbackUrl, stale) =>
        controller.complete(client, { instanceId, flowId: flowId(stale), callbackUrl }),
      respond: (client, key, interactionId = "ask") =>
        controller.respond(client, {
          instanceId,
          flowId: flowId(),
          interactionId,
          response:
            key === undefined
              ? { type: "browser", action: "accept" }
              : { type: "credentials", values: { key } },
        }),
      cancel: (client, stale) => controller.cancel(client, flowId(stale)),
      logout: () => controller.logout(stopSessions),
      invalidate: () => controller.invalidate.pipe(Effect.as(null)),
    };
    const others = {
      finish: () => Effect.suspend(() => Deferred.succeed(finish, undefined)),
      hold: () => Deferred.make().pipe(Effect.map((made) => void (held = made))),
      release: () =>
        Effect.suspend(() => {
          const holding = held;
          held = undefined;
          return Deferred.succeed(holding, undefined);
        }),
      advance: (ms) => TestClock.adjust(ms),
    };
    const answered = [];
    const drain = () => {
      const taken = structuredClone(heard);
      for (const list of Object.values(heard)) list.length = 0;
      return taken;
    };
    answered.push({ step: ["subscribe"], ...drain() });
    for (const step of options.steps) {
      const [what, ...args] = step;
      if (calls[what]) {
        yield* calls[what](...args).pipe(
          Effect.exit,
          Effect.map((exit) => {
            if (Exit.isSuccess(exit)) return exit.value && named(exit.value);
            const { operation, detail } = Cause.squash(exit.cause);
            return { refused: operation, detail };
          }),
          Effect.tap((answer) => Effect.sync(() => void heard.answers.push({ to: what, answer }))),
          Effect.forkScoped,
        );
      } else {
        yield* others[what](...args);
      }
      yield* settled;
      answered.push({ step, ...drain() });
    }
    return answered;
  }).pipe(
    Effect.scoped,
    Effect.provide(Layer.mergeAll(NodeCrypto.layer, TestClock.layer())),
    Effect.runPromise,
  );

const recorded = [];
for (const [name, given] of Object.entries(cases)) {
  const options = Array.isArray(given) ? { steps: given } : given;
  const { steps: _, ...driver } = options;
  recorded.push({ name, driver, steps: await run(options) });
}
// A line per step.
const lines = recorded.map(({ steps, ...rest }) => {
  const start = JSON.stringify(rest).slice(0, -1);
  return `${start},"steps":[\n${steps.map((step) => ` ${JSON.stringify(step)}`).join(",\n")}\n]}`;
});
NodeFS.writeFileSync(out, `[\n${lines.join(",\n")}\n]\n`);
