// Whose answers upstream's `PullRequestService` holds, for how long and across
// what: a switch of account, a change of the settings, an old answer given while
// a new one is read, a restart and a refresh of one pull request. Each step is
// recorded with what it asked GitHub, under which login, and what it answered.
// Everything is invented.

import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { Effect, Layer, Option } from "./harness.mjs";
import { now } from "./harness.mjs";
import { pull, repository } from "./fixtures.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const PubSub = await pkg("effect/PubSub");
const Stream = await pkg("effect/Stream");
const TestClock = await pkg("effect/testing/TestClock");
const KeyValueStore = await pkg("effect/persistence/KeyValueStore");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const ReadCache = await file("apps/server/src/pullRequest/PullRequestReadCache.ts");
const Contracts = await file("packages/contracts/src/settings.ts");

const projects = [project("app", "Acme/App")];
const stateDirectory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "answers-"));

// What GitHub holds at each moment, and who asks.
const world = { login: "octo", edition: 1 };
let settings = Contracts.DEFAULT_SERVER_SETTINGS;
let asked = [];

const title = (number) => `Number ${number}, edition ${world.edition}, for ${world.login}`;
const patch = () => `diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+edition ${world.edition} for ${world.login}\n`;
const sha = "1111111111111111111111111111111111111111";
// The summary and the stack are of a pull request no detail was read of: a
// detail answers them for upstream.
const stack = () => ({
  id: 91,
  number: 4,
  node_id: "ST_4",
  url: "https://api.github.test/repos/Acme/App/stacks/4",
  html_url: "https://github.com/Acme/App/stacks/4",
  base: { ref: "main" },
  pull_requests: [
    { number: 9, title: title(9), draft: false, state: "open", merged_at: null, head: { ref: "step-9", sha } },
  ],
});

const github = (request, headers) => {
  const login = headers.authorization.replace("Bearer token-", "");
  const operation = named(request.body);
  const number = request.body?.variables?.number ?? 7;
  const reply = (() => {
    if (operation === "PullRequestHeads") {
      return graphql({ repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } });
    }
    if (operation === "PullRequestCore") {
      return graphql({ repository: repository(pull({ number, title: title(number) })) });
    }
    if (operation?.startsWith("PullRequestSummar")) {
      return graphql({
        _0_repository: {
          pullRequest: { ...pull({ number: 9, title: title(9) }), latestReviews: { nodes: [] }, stack: null, stackEntry: null },
        },
      });
    }
    if (request.path === "/user") return { body: { id: login === "octo" ? 1 : 2, login } };
    if (request.path.includes("/actions/runs")) return { body: { total_count: 0, workflow_runs: [] } };
    if (request.path === "/repos/Acme/App/pulls/7") return { body: patch() };
    if (request.path === "/repos/Acme/App/stacks?pull_request=9") return { body: [stack()] };
    if (request.path === "/repos/Acme/App/stacks/4") return { body: { ...stack(), base: "main" } };
    return { status: 404, body: { message: "Not Found" } };
  })();
  asked.push({ request, login, reply });
  return reply;
};

const changes = await Effect.runPromise(PubSub.unbounded());
let service;
let time = now;

const start = async () => {
  service = serve(github, projects, {
    media: true,
    login: () => world.login,
    settings: {
      get: Effect.sync(() => settings),
      changes: PubSub.subscribe(changes).pipe(Effect.map((subscription) => Stream.fromSubscription(subscription))),
    },
    readCache: Layer.effect(ReadCache.PullRequestReadCache, ReadCache.make).pipe(
      Layer.provide(KeyValueStore.layerFileSystem(stateDirectory)),
      Layer.provide(NodeCrypto.layerSecureRandom),
      Layer.provide(NodeCrypto.layer),
      Layer.provide(NodeServices.layer),
    ),
    under: TestClock.layer(),
  });
  await service.runtime.runPromise(TestClock.setTime(time));
};

/** Lets what was started behind an answer finish. */
const quiet = async () => {
  let before;
  do {
    before = asked.length;
    await new Promise((resolve) => setTimeout(resolve, 100));
  } while (asked.length !== before);
};

const ref = (number, over = {}) => ({ projectId: "app", repository: "Acme/App", number, ...over });
const said = {
  detail: (ok) => ({ title: ok.title, viewer: ok.viewer ?? null }),
  summary: (ok) => ({ title: ok.title }),
  stack: (ok) => ({ title: ok === null ? null : ok.layers[0].title }),
  diff: (ok) => ({ patch: ok.patch }),
};

const recorded = [];
/** One step: what it did, then what was asked for it, behind the answer too. */
const step = async (name, action) => {
  asked = [];
  const result = await action();
  await quiet();
  recorded.push({
    step: name,
    ...result,
    login: world.login,
    edition: world.edition,
    exchanges: asked,
  });
};
const read = (name, method, input) =>
  step(name, async () => {
    // A read of the persisted cache waits on the clock at times, which no one
    // else moves: a millisecond at a time while the call is out.
    const tick = setInterval(() => service.runtime.runPromise(TestClock.adjust(1)), 50);
    const answer = await service.call((pullRequests) => pullRequests[method](input));
    clearInterval(tick);
    if (answer.error !== undefined) throw new Error(`${name}: ${JSON.stringify(answer.error)}`);
    return { method, input, answer: said[method](answer.ok) };
  });
const later = async (seconds) => {
  time += seconds * 1000;
  await service.runtime.runPromise(TestClock.setTime(time));
  recorded.push({ step: "later", seconds });
};
const become = (login) => {
  world.login = login;
  recorded.push({ step: "account", login });
};
const edit = () => {
  world.edition += 1;
  recorded.push({ step: "edited", edition: world.edition });
};

await start();

await read("first", "detail", ref(7));
await read("again", "detail", ref(7));
become("hubot");
await read("another account", "detail", ref(7));
become("octo");
await read("the first account again", "detail", ref(7));

await later(61);
edit();
await read("an old answer at once", "detail", ref(7));
await read("then the new one", "detail", ref(7));
await later(61);
edit();
await read("a reader that wants no old answer", "detail", ref(7, { allowStale: false }));

await read("another pull request", "detail", ref(8));
await step("a refresh of one", async () => {
  await service.call((pullRequests) => pullRequests.invalidate({ reference: ref(7) }));
  return {};
});
edit();
await read("the refreshed one", "detail", ref(7));
await read("the other one", "detail", ref(8));

await read("a diff", "diff", ref(7));
await later(61);
edit();
await read("an old diff at once", "diff", ref(7));
await read("then the new diff", "diff", ref(7));
become("hubot");
await read("a diff for another account", "diff", ref(7));
become("octo");

await later(61);
await read("a summary", "summary", ref(9));
await read("a stack", "stack", ref(9));
await service.dispose();
await start();
recorded.push({ step: "restart" });
edit();
await read("the summary after a restart", "summary", ref(9));
await read("the stack after a restart", "stack", ref(9));
await service.dispose();
await start();
recorded.push({ step: "restart" });
become("hubot");
await read("another account after a restart", "summary", ref(9));
await read("its stack", "stack", ref(9));
become("octo");
await later(61);
await read("a minute later", "summary", ref(9));

// A change of the settings' accounts drops everything and says so.
await read("before the settings change", "detail", ref(8));
await step("the settings change", async () => {
  settings = { ...settings, sourceControlHosts: { github: { enabled: true, hosts: { "github.com": { account: "octo" } } } } };
  const event = await service.runtime.runPromise(
    Effect.gen(function* () {
      const Service = yield* Effect.promise(() => file("apps/server/src/pullRequest/PullRequestService.ts"));
      const pullRequests = yield* Service.PullRequestService;
      yield* PubSub.publish(changes, settings);
      return yield* pullRequests.subscribeRefreshEvents.pipe(Stream.runHead, Effect.map(Option.getOrNull));
    }),
  );
  const { streamId, ...rest } = event;
  return { event: rest };
});
edit();
await read("after the settings change", "detail", ref(8));

await service.dispose();
NodeFS.rmSync(stateDirectory, { recursive: true, force: true });
writeExpected("answers", recorded);
