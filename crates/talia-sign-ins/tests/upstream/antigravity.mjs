// Drives upstream's own `AntigravityAuth.ts` through the cases below and writes
// down, per step, what the calls answered, what two clients saw and what was
// asked of the agent; and what it makes of links, codes and addresses that
// people paste. Run by regenerate.sh.
//
// A step is `[what, ...arguments]`. The agent waits at each thing it does until
// `next`, which is for the latest of them and may name how it fails. `tests/it/antigravity.rs` does the same.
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
import * as AcpErrors from "effect-acp/errors";

import { makeAntigravityAuth } from "./src/provider/AntigravityAuth.ts";
import {
  antigravityLoginResponse,
  parseAntigravityAuthorizationUrl,
} from "./src/provider/antigravityAuthSupport.ts";
import { validateAntigravityCallbackUrl } from "./src/provider/antigravityCallback.ts";

const [out] = process.argv.slice(2);
const instanceId = ProviderInstanceId.make("antigravity");
const second = 1_000;
const minute = 60 * second;

const link = (path, redirect, more = "") =>
  `https://accounts.google.com${path}?response_type=code&redirect_uri=${encodeURIComponent(redirect)}&state=test-state${more}`;
const codeLink = link("/o/oauth2/auth", "https://antigravity.google/oauth-callback");
const loopbackLink = link("/o/oauth2/v2/auth", "http://127.0.0.1:51234/");
const callback = "http://127.0.0.1:51234/?state=test-state&code=test-code";

const signedIn = [["start", "own"], ["respond", "own", "4/abc"], ["next"], ["next"], ["next"]];
const cases = {
  "a pasted code": [
    ["start", "own"],
    ["respond", "own", "two words"],
    ["respond", "own", "4/abc", "other"],
    ["respond", "own", undefined],
    ["respond", "other", "4/abc"],
    ["complete", "own", callback],
    ["respond", "own", " 4/abc "],
    ["respond", "own", "4/abc"],
    ["next"],
    ["next"],
    ["next"],
    ["start", "other"],
  ],
  "the address of the page with the code": [
    ["start", "own"],
    ["respond", "own", "https://antigravity.google/oauth-callback?state=other&code=x"],
    ["respond", "own", "https://antigravity.google/oauth-callback?state=test-state&code=x"],
    ["next"],
  ],
  "the login fails": [["start", "own"], ["respond", "own", "4/abc"], ["next", "login"]],
  "no code is wanted yet": {
    url: null,
    steps: [["start", "own"], ["respond", "own", "4/abc"], ["complete", "own", callback]],
  },
  "a link that is not Google's": { url: "https://evil.test/", steps: [["start", "own"]] },
  "another start while one runs": [["start", "own"], ["start", "own"], ["start", "other"]],
  "another client may not drive it": [
    ["start", "own"],
    ["cancel", "other"],
    ["cancel", "own", "stale"],
    ["cancel", "own"],
    ["cancel", "own"],
    ["start", "other"],
  ],
  "calls without an attempt": [
    ["complete", "own", callback],
    ["respond", "own", "4/abc"],
    ["cancel", "own"],
  ],
  "out of time": [
    ["start", "own"],
    ["advance", 5 * minute - 1],
    ["advance", 1],
    ["respond", "own", "4/abc"],
  ],
  "out of time before it runs": {
    way: "loopback",
    steps: [
      ["start", "own"],
      ["advance", 90 * second - 1],
      ["advance", 1],
      ["advance", 5 * minute],
    ],
  },
  "out of time before it reaches Google": {
    way: "loopback",
    url: null,
    steps: [
      ["start", "own"],
      ["next"],
      ["advance", 30 * second - 1],
      ["advance", 1],
      ["advance", 5 * minute],
    ],
  },
  "signed out": [...signedIn, ["logout"], ["next"], ["next"], ["start", "own"]],
  "signed out during an attempt": [
    ["start", "own"],
    ["logout"],
    ["start", "own"],
    ["logout"],
    ["next"],
    ["next"],
    ["cancel", "own"],
  ],
  "signing out fails": [["logout"], ["next"], ["next", "denied"], ["start", "own"]],
  "signing out does not start": [["logout"], ["next", "setup"]],
  "it cannot sign out": { logout: "never", steps: [["logout"], ["next"]] },
  "signing out takes for ever": [["logout"], ["advance", 90 * second]],
  "the sessions do not stop": {
    sessions: "fail",
    steps: [["start", "own"], ["logout"]],
  },
  "the browser comes back": {
    way: "loopback",
    steps: [
      ["start", "own"],
      ["next"],
      ["respond", "own", "4/abc"],
      ["complete", "own", "http://127.0.0.1:51234/?state=other&code=x"],
      ["complete", "own", callback],
      ["complete", "own", callback],
      ["next"],
      ["next"],
    ],
  },
  "the address cannot be visited": {
    way: "loopback",
    steps: [["start", "own"], ["next"], ["complete", "own", callback], ["next", "forward"]],
  },
  "given up while the address is visited": {
    way: "loopback",
    steps: [["start", "own"], ["next"], ["complete", "own", callback], ["cancel", "own"]],
  },
  "two links": {
    way: "loopback",
    url: [loopbackLink, loopbackLink, `${loopbackLink}&prompt=consent`],
    steps: [["start", "own"], ["next"]],
  },
  "a key of the settings": {
    way: "key",
    steps: [["start", "own"], ["next"], ["next"]],
  },
};
for (const way of ["loopback", "key"]) {
  for (const kind of ["subscription", "denied", "internal", "params", "exited", "signal", "gone", "wrapped"]) {
    cases[`it fails: ${way}, ${kind}`] = { way, steps: [["start", "own"], ["next"], ["next", kind]] };
  }
}

const failure = (operation, detail) => new ProviderSetupError({ instanceId, operation, detail });
const request = (code, errorMessage, method = "session/new") =>
  new AcpErrors.AcpRequestError({ code, errorMessage, method });
const errors = {
  login: () => failure("start", "The login did not work."),
  setup: () => failure("start", "It is not installed."),
  forward: () => failure("complete", "never shown"),
  subscription: () => request(-32603, "SUBSCRIPTION_REQUIRED: secret"),
  denied: () => request(-32603, "The user Denied Access, secret"),
  internal: () => request(-32603, "secret"),
  params: () => request(-32602, "secret"),
  exited: () => new AcpErrors.AcpProcessExitedError({ code: 3 }),
  signal: () => new AcpErrors.AcpProcessExitedError({ signal: "SIGKILL" }),
  gone: () => new AcpErrors.AcpTransportError({ detail: "secret", cause: undefined }),
  wrapped: () =>
    new AcpErrors.AcpTransportError({ detail: "secret", cause: failure("runtime", "Update it.") }),
};

const run = (options) =>
  Effect.gen(function* () {
    const { way = "code" } = options;
    const heard = { answers: [], own: [], other: [], driver: [] };
    const did = (what) => Effect.sync(() => void heard.driver.push(what));
    const gates = [];
    const wait = (what) =>
      Effect.gen(function* () {
        yield* did(what);
        const gate = yield* Deferred.make();
        gates.push(gate);
        yield* Deferred.await(gate);
      });
    const urls = [
      options.url === undefined ? (way === "code" ? codeLink : loopbackLink) : (options.url ?? []),
    ].flat();
    const { controller } = yield* makeAntigravityAuth({
      instanceId,
      usesBrowser: way !== "key",
      codeLogin: (input) =>
        Effect.gen(function* () {
          if (way !== "code") return undefined;
          const failed = yield* Deferred.make();
          yield* Effect.forEach(urls, input.onAuthorizationUrl).pipe(
            Effect.mapError(() => failure("start", "Antigravity returned an invalid Google sign-in link.")),
            Effect.catch((error) => Deferred.fail(failed, error)),
            Effect.forkScoped,
          );
          return {
            submit: (code) => did(`code ${code}`),
            completed: Effect.raceFirst(wait("login"), Deferred.await(failed)),
          };
        }),
      makeRuntime: ({ onAuthorizationUrl }) =>
        Effect.gen(function* () {
          const initialize = yield* Effect.cached(
            wait("initialize").pipe(
              Effect.as({ agentCapabilities: options.logout ? {} : { auth: { logout: {} } } }),
            ),
          );
          return {
            initialize: () => initialize,
            start: () =>
              Effect.gen(function* () {
                yield* initialize;
                if (onAuthorizationUrl && way !== "key") {
                  yield* Effect.forEach(urls, onAuthorizationUrl);
                }
                yield* wait("session");
              }),
            request: wait,
          };
        }),
      onAuthenticated: () => did("learn"),
      onSignedOut: did("forget"),
      forwardCallback: () => wait("forward"),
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
      const name = (id) => id && `flow-${ids.indexOf(id) + 1}`;
      return {
        ...state,
        flowId: name(state.flowId),
        ...(state.interaction
          ? { interaction: { ...state.interaction, id: name(state.interaction.id) } }
          : {}),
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
    yield* watch("own");
    yield* watch("other");
    yield* settled;

    const flowId = (stale) => (stale ? "stale" : (ids.at(-1) ?? "none"));
    const calls = {
      start: (client) => controller.start(client, stopSessions),
      complete: (client, callbackUrl) =>
        controller.complete(client, { instanceId, flowId: flowId(), callbackUrl }),
      respond: (client, code, interactionId) =>
        controller.respond(client, {
          instanceId,
          flowId: flowId(),
          interactionId: interactionId ?? flowId(),
          response:
            code === undefined || code === null
              ? { type: "browser", action: "accept" }
              : { type: "credentials", values: { code } },
        }),
      cancel: (client, stale) => controller.cancel(client, flowId(stale)),
      logout: () => controller.logout(stopSessions),
    };
    const others = {
      next: (kind) =>
        Effect.suspend(() => {
          const gate = gates.pop();
          return kind ? Deferred.fail(gate, errors[kind]()) : Deferred.succeed(gate, undefined);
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
            if (Exit.isSuccess(exit)) return named(exit.value);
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

const exitOf = (effect) => Effect.runSyncExit(effect);
const long = "a".repeat(16_384);
const google = "https://accounts.google.com";
const links = [
  codeLink,
  loopbackLink,
  "",
  ` ${codeLink}`,
  `${codeLink}\u2028`,
  `${codeLink}#`,
  `${codeLink}#x`,
  `${codeLink}&state=again`,
  `${codeLink}&response_type=token`,
  `${codeLink}&redirect_uri=https%3A%2F%2Fevil.test`,
  `${codeLink}&x=${long}`,
  codeLink.replace("state=test-state", "state="),
  codeLink.replace("state=test-state", "state=a+b"),
  codeLink.replace("state=test-state", "state=a%0Ab"),
  codeLink.replace("state=test-state", `state=${"s".repeat(512)}`),
  codeLink.replace("state=test-state", `state=${"s".repeat(513)}`),
  codeLink.replace("response_type=code", "response_type=token"),
  codeLink.replace("https:", "http:"),
  codeLink.replace(google, "HTTPS://ACCOUNTS.GOOGLE.COM:443"),
  codeLink.replace(google, `${google}:444`),
  codeLink.replace(google, "https://me@accounts.google.com"),
  codeLink.replace(google, "https://:p@accounts.google.com"),
  codeLink.replace(google, "https://accounts.google.com.evil.test"),
  codeLink.replace("/o/oauth2/auth", "/o/x/../oauth2/auth"),
  link("/o/oauth2/auth", "https://antigravity.google/oauth-callback/"),
  ...[
    "http://127.0.0.1:1023/",
    "http://127.0.0.1:1024/",
    "http://127.0.0.1:65535/",
    "http://127.0.0.1:65536/",
    "http://127.0.0.1:80/",
    "http://127.0.0.1/",
    "http://127.0.0.1:51234",
    "http://127.0.0.1:51234/x",
    "http://127.0.0.1:051234/",
    "http://localhost:51234/",
    "https://127.0.0.1:51234/",
    "http://127.0.0.1:51234/\n",
  ].map((redirect) => link("/o/oauth2/v2/auth", redirect)),
];
const page = "https://antigravity.google/oauth-callback";
const codes = [
  "4/abc",
  "  4/abc\n",
  "",
  "a b",
  "a\nb",
  "c".repeat(2048),
  "c".repeat(2049),
  "4/äbc",
  "a?b",
  `${page}?code=x&state=test-state`,
  `${page}?code=x&state=test-state#there`,
  `${page}?code=&state=test-state`,
  `${page}?code=x&code=y&state=test-state`,
  `${page}?code=x&state=test-state&state=test-state`,
  `${page}?code=x&state=other`,
  `${page}?state=test-state`,
  `${page}/?code=x&state=test-state`,
  `https://me@antigravity.google/oauth-callback?code=x&state=test-state`,
  `http://antigravity.google/oauth-callback?code=x&state=test-state`,
  `https://evil.test/oauth-callback?code=x&state=test-state`,
  `${page}?code=${long}&state=test-state`,
];
const back = "http://127.0.0.1:51234/";
const callbacks = [
  callback,
  ` ${callback} `,
  "",
  "4/abc",
  `${back}?state=test-state&error=access_denied`,
  `${back}?state=test-state&error=access_denied&code=x`,
  `${back}?state=test-state&error=&code=x`,
  `${back}?state=test-state&code=`,
  `${back}?state=test-state&code=x&code=y`,
  `${back}?state=test-state`,
  `${back}?code=x`,
  `${back}?state=other&code=x`,
  `${back}?state=test-state&state=test-state&code=x`,
  `${callback}#`,
  `${callback}#x`,
  `${callback}&iss=https://accounts.google.com`,
  `${callback}&iss=https://accounts.google.com&iss=https://accounts.google.com`,
  `${callback}&iss=https://evil.test`,
  `${callback}&x=${long}`,
  callback.replace("51234", "51235"),
  callback.replace("51234/", "51234/x"),
  callback.replace("127.0.0.1", "localhost"),
  callback.replace("127.0.0.1", "127.1"),
  callback.replace("127.0.0.1", "me@127.0.0.1"),
  callback.replace("http:", "https:"),
];
const pendingCode = { authorizationUrl: codeLink, redirectUri: page, state: "test-state" };
const pending = { redirectUri: back, state: "test-state" };
const made = {
  links: links.map((text) => {
    const parsed = (kind) => {
      const exit = exitOf(parseAntigravityAuthorizationUrl(text, kind));
      return Exit.isSuccess(exit) ? [exit.value.redirectUri, exit.value.state] : null;
    };
    return { text, code: parsed("code"), loopback: parsed("loopback") };
  }),
  codes: codes.map((text) => ({ text, code: antigravityLoginResponse(pendingCode, text) ?? null })),
  callbacks: callbacks.map((text) => {
    const exit = exitOf(validateAntigravityCallbackUrl(instanceId, pending, text));
    return Exit.isSuccess(exit)
      ? { text, url: exit.value.href }
      : { text, refused: Cause.squash(exit.cause).detail };
  }),
};

// A line per step and per text.
const block = (list) => `[\n${list.map((one) => ` ${JSON.stringify(one)}`).join(",\n")}\n]`;
const flows = recorded.map(
  ({ steps, ...rest }) => `${JSON.stringify(rest).slice(0, -1)},"steps":${block(steps)}}`,
);
const texts = Object.entries(made).map(([name, list]) => `"${name}":${block(list)}`);
NodeFS.writeFileSync(out, `{"flows":[\n${flows.join(",\n")}\n],\n${texts.join(",\n")}}\n`);
