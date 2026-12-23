// What upstream's sync of linked pull requests asks its host and tells its
// threads (PullRequestSyncReactor.ts), over a host, threads and a clock of our
// own. The cases are invented; `tests/it/sync.rs` runs them again.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Queue = await pkg("effect/Queue");
const Stream = await pkg("effect/Stream");
const TestClock = await pkg("effect/testing/TestClock");
const SecureRandom = await pkg("effect/crypto/SecureRandom");
const orchestration = "apps/server/src/orchestration-v2";
const Reactor = await file(`${orchestration}/PullRequestSyncReactor.ts`);
const Orchestrator = await file(`${orchestration}/Orchestrator.ts`);
const ProjectionStore = await file(`${orchestration}/ProjectionStore.ts`);
const PullRequestService = await file("apps/server/src/pullRequest/PullRequestService.ts");
const GitManager = await file("apps/server/src/git/GitManager.ts");
const { PullRequestOperationError, PullRequestUnavailableError } = await file(
  "packages/contracts/src/pullRequest.ts",
);
const { PullRequestProviderError } = await file(
  "packages/source-control-core/src/server/PullRequestProvider.ts",
);

const NOW = 1_700_000_000_000;
const MINUTE = 60_000;
const at = (minutes) => new Date(NOW + minutes * MINUTE).toISOString();

const link = (number, snapshot = null, over = {}) => ({
  host: "github.com",
  repository: "acme/app",
  number,
  url: `https://github.com/acme/app/pull/${number}`,
  source: "manual",
  linkedAt: at(-600),
  snapshot:
    snapshot === null
      ? null
      : {
          state: "open",
          title: "Pull request",
          headBranch: "feature",
          baseBranch: "main",
          isDraft: false,
          updatedAt: at(-10),
          closedAt: null,
          mergedAt: null,
          syncedAt: at(-5),
          ...snapshot,
        },
  stack: null,
  ...over,
});
const thread = (id, pullRequests, over = {}) => ({
  createdBy: "user",
  creationSource: "web",
  id,
  projectId: "project:1",
  title: "A thread",
  providerInstanceId: "claude",
  modelSelection: { instanceId: "claude", model: "a-model" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  activeProviderThreadId: null,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
  forkedFrom: null,
  createdAt: at(-600),
  updatedAt: at(-600),
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  lastVisitedAt: null,
  deletedAt: null,
  pullRequests,
  ...over,
});
/** What the host says of a pull request: what the snapshot of `link` says, by default. */
const says = (over = {}) => ({
  summary: {
    provider: "github",
    title: "Pull request",
    state: "open",
    headBranch: "feature",
    baseBranch: "main",
    isDraft: false,
    updatedAt: at(-10),
    closedAt: null,
    mergedAt: null,
    ...over,
  },
});
const fails = (error) => ({ error });
const layer = (number, state = "open") => ({ number, headBranch: `layer-${number}`, state });
const stack = (...numbers) => ({
  id: "stack-9",
  number: 9,
  url: "https://github.com/acme/app/stacks/9",
  base: "main",
  layers: numbers.map((n) => layer(n)),
});
const merged = (minutes, over = {}) => ({
  state: "merged",
  updatedAt: at(minutes),
  closedAt: at(minutes),
  mergedAt: at(minutes),
  ...over,
});
const closed = (minutes) => ({ state: "closed", updatedAt: at(minutes), closedAt: at(minutes) });
const inStack = (...numbers) => ({ stack: { kind: "native", ...stack(...numbers) } });
const side = (parent, over = {}) => ({
  lineage: {
    parentThreadId: parent,
    relationshipToParent: "fork",
    rootThreadId: parent,
    sideChat: true,
  },
  ...over,
});
const actor = (login, avatarUrl) => ({ login, name: null, avatarUrl });

const cases = [
  {
    name: "how often each is read",
    threads: [
      thread("fresh", [link(1, {})]),
      thread("quiet", [link(2, { updatedAt: at(-31) })]),
      thread("one quiet, one fresh", [link(3, { updatedAt: at(-90) }), link(4, { updatedAt: at(-1) })]),
      thread("closed", [link(5, closed(-60))]),
      thread("closed for long", [link(6, closed(-24 * 60 + 8))]),
      thread("merged", [link(7, merged(-60))]),
      thread("merged without a time", [link(8, { state: "merged" })]),
      thread("settled", [link(9, {})], { settledOverride: "settled", settledAt: at(-1) }),
      thread("settled by itself", [link(10, {})], { settledAt: at(-1) }),
      thread("kept active", [link(11, {})], { settledOverride: "active" }),
      thread("unlinked", [link(12, null, { source: "stack-dismissed" })]),
      thread("no date", [link(13, { updatedAt: null })]),
    ],
    host: {
      1: says(),
      2: says({ updatedAt: at(-31) }),
      3: says({ updatedAt: at(-90) }),
      4: says({ updatedAt: at(-1) }),
      5: says(closed(-60)),
      6: says(closed(-24 * 60 + 8)),
      8: says({ state: "merged" }),
      11: says(),
      13: says({ updatedAt: null }),
    },
    steps: [{ minutes: 33 }],
  },
  {
    name: "one pull request of many threads is one read, per project",
    threads: [
      thread("a", [link(1)]),
      thread("b", [link(1, {})]),
      thread("c", [link(1, {}, { host: "GitHub.com", repository: "Acme/App" })]),
      thread("d", [link(1)], { projectId: "project:2" }),
      thread("e", [link(1)], { settledOverride: "settled", settledAt: at(-1) }),
    ],
    host: { 1: says({ title: "Renamed" }) },
    steps: [{ minutes: 1 }, { host: { 1: says({ title: "Again" }) } }, { minutes: 2 }],
  },
  {
    name: "a merge is seen, and one without its time is read until it has it",
    threads: [thread("a", [link(1, {}), link(2, {})])],
    host: { 1: says(), 2: says() },
    steps: [
      { minutes: 1 },
      { host: { 1: says(merged(1)), 2: says({ state: "merged", updatedAt: at(1) }) } },
      { minutes: 20 },
      { host: { 2: says(merged(1)) } },
      { minutes: 32 },
    ],
  },
  {
    name: "one the host does not know",
    threads: [thread("a", [link(1), link(2, {})])],
    host: { 1: fails("not-found"), 2: fails("not-found") },
    steps: [
      { minutes: 31 },
      { request: [1] },
      { minutes: 2 },
      { host: { 1: says() } },
      { minutes: 15 },
      { request: [1] },
    ],
  },
  {
    name: "a link added again beside a missing one",
    threads: [thread("a", [link(1)])],
    host: { 1: fails("not-found"), 2: says() },
    steps: [{ minutes: 1 }, { link: 2, thread: "a" }, { minutes: 1 }],
  },
  {
    name: "a host this server cannot read",
    threads: [
      thread("a", [link(1)]),
      thread("b", [link(2, null, { host: "git.example.com", url: "https://git.example.com/acme/app/pulls/2" })]),
    ],
    host: { 1: fails("cli-unauthenticated"), 2: fails("provider-unsupported") },
    steps: [{ minutes: 17 }],
  },
  {
    name: "failures wait longer each time",
    threads: [thread("a", [link(1, {})])],
    host: { 1: fails("down") },
    steps: [
      { minutes: 20 },
      { request: [1] },
      { minutes: 40 },
      { host: { 1: says() } },
      { minutes: 16 },
      { host: { 1: fails("down") } },
      { minutes: 4 },
    ],
  },
  {
    name: "a rate limit pauses the project's host",
    threads: [
      thread("a", [link(1, {})]),
      thread("b", [link(2, {})], { projectId: "project:2" }),
      thread("c", [link(3, {}, { host: "git.example.com", url: "https://git.example.com/acme/app/pull/3" })]),
    ],
    host: { 1: fails({ retryAt: NOW + 7 * MINUTE + 1 }), 2: says(), 3: says() },
    steps: [
      { minutes: 2 },
      { host: { 1: says() } },
      { request: [1] },
      { minutes: 8 },
      { host: { 1: fails({}) } },
      { minutes: 4 },
    ],
  },
  {
    name: "the layers of a stack are linked",
    threads: [
      thread("a", [link(1), link(3, null, { source: "stack-dismissed" })]),
      thread("b", [link(1)], { settledOverride: "settled", settledAt: at(-1) }),
    ],
    host: {
      1: { ...says(), stack: stack(1, 2, 3, 4) },
      2: { ...says({ title: "Second" }), stack: stack(1, 2, 3, 4) },
      4: { ...says(), stack: stack(1, 2, 3, 4) },
    },
    steps: [{ minutes: 2 }, { host: { 1: { ...says(merged(2)), stack: stack(1, 2, 3, 4) } } }, { minutes: 3 }],
  },
  {
    name: "a layer added on top is seen by the others",
    threads: [
      thread("a", [link(1, {}, inStack(1, 2))]),
      thread("b", [link(2, {}, inStack(1, 2))]),
      thread("c", [link(2, {}, inStack(1, 2))], { projectId: "project:2" }),
    ],
    host: {
      1: { ...says({ stack: { number: 9 } }), stack: stack(1, 2) },
      2: { ...says({ stack: { number: 9 } }), stack: stack(1, 2) },
      3: { ...says({ stack: { number: 9 } }), stack: stack(1, 2, 3) },
    },
    steps: [
      { minutes: 1 },
      {
        host: {
          1: { ...says({ stack: { number: 9 }, title: "Changed" }), stack: stack(1, 2, 3) },
          2: { ...says({ stack: { number: 9 } }), stack: stack(1, 2, 3) },
        },
      },
      { minutes: 3 },
    ],
  },
  {
    name: "a stack that is new, gone, or not read",
    threads: [thread("a", [link(1, {})]), thread("b", [link(2, {}, inStack(2, 1))]), thread("c", [link(5, {})])],
    host: {
      1: { ...says({ stack: { number: 9 } }), stack: stack(1) },
      2: { ...says({ stack: null }), stack: null },
      5: { ...says({ stack: { number: 9 } }), stackError: "down" },
    },
    steps: [
      { minutes: 3 },
      { host: { 5: { ...says({ stack: { number: 9 } }), stack: stack(5) } } },
      { minutes: 2 },
      { host: { 5: { ...says({ title: "New", stack: { number: 9 } }), stackError: { retryAt: NOW + 9 * MINUTE } } } },
      { minutes: 5 },
      { host: { 5: { ...says({ title: "New", stack: { number: 9 } }), stack: stack(5) } } },
      { minutes: 3 },
    ],
  },
  {
    name: "not in a stack: nothing is asked about one",
    threads: [thread("a", [link(1)])],
    host: { 1: says({ stack: null }) },
    steps: [{ minutes: 1 }, { host: { 1: says({ stack: null, title: "New" }) } }, { request: [1] }],
  },
  {
    name: "what is no change",
    threads: [
      thread("a", [link(1, { mergeability: "mergeable" })]),
      thread("b", [link(2, { author: actor("someone", "https://avatars.acme.ghe.com/u/1?token=one&size=8") })]),
      thread("c", [link(3, { author: actor("someone", "https://example.test/a.png?token=one") })]),
      thread("d", [
        link(4, { mergeability: "mergeable" }, {
          host: "gitlab.com",
          repository: "group/sub/app",
          url: "https://gitlab.com/group/sub/app/-/merge_requests/4",
        }),
      ]),
    ],
    host: {
      1: says({ mergeability: "unknown" }),
      2: says({ author: actor("someone", "https://avatars.acme.ghe.com/u/1?token=two&size=8") }),
      3: says({ author: actor("someone", "https://example.test/a.png?token=two") }),
      4: says({ provider: "gitlab", mergeability: "unknown", url: "https://gitlab.com/group/sub/app/-/merge_requests/4" }),
    },
    steps: [
      { minutes: 1 },
      { host: { 1: says({ mergeability: "unknown", updatedAt: at(1) }) } },
      { minutes: 1 },
    ],
  },
  {
    name: "each field of a snapshot is told",
    threads: [thread("a", [link(1, {})])],
    host: { 1: says() },
    steps: [
      { additions: 3 },
      { additions: 3, deletions: 1 },
      { additions: 3, deletions: 1, changedFiles: 2 },
      { reviewDecision: "approved" },
      { reviewDecision: null },
      { checksState: "failing" },
      { mergeability: "conflicting" },
      { mergeability: "conflicting", rebaseRequired: true },
      { isDraft: true },
      { headBranch: "other" },
      { baseBranch: "release" },
      { author: actor("someone", null) },
      { author: null },
      { updatedAt: at(9) },
      closed(3),
      {},
    ].flatMap((over) => [{ host: { 1: says(over) } }, { minutes: 1 }]),
  },
  {
    name: "the host has another address for it",
    threads: [thread("a", [link(1, {}), link(2, {}), link(3, {})])],
    host: {
      1: { ...says({ url: "https://github.com/acme/renamed/pull/1" }), stack: stack(1, 8) },
      2: says({ url: "https://github.com/acme/app/pull/77" }),
      3: says({ url: "https://example.test/nothing" }),
      8: says(),
    },
    steps: [{ minutes: 2 }, { request: [1] }],
  },
  {
    name: "what is asked for is read at once",
    threads: [
      thread("merged", [link(1, merged(-60))]),
      thread("settled", [link(2, {})], { settledOverride: "settled", settledAt: at(-1) }),
      thread("quiet", [link(3, { updatedAt: at(-90) })]),
      thread("elsewhere", [link(3, {})], { projectId: "project:2" }),
    ],
    host: {
      1: says(merged(-60)),
      2: says({ title: "Late" }),
      3: says({ updatedAt: at(-90) }),
      4: says(),
    },
    steps: [
      { minutes: 1 },
      { request: [1] },
      { request: [2, 3] },
      { request: [44] },
      { requestUrl: { host: "GITHUB.com", repository: "ACME/app", number: 1 } },
      { minutes: 5 },
      { host: { 1: says(merged(-60)) } },
    ],
  },
  {
    name: "a thread made with a link",
    threads: [thread("a", [link(1, {})])],
    host: { 1: says(), 2: says() },
    steps: [{ minutes: 1 }, { create: thread("b", [link(1, {}), link(2)]) }, { link: 1, thread: "b" }],
  },
  {
    name: "a command that merges or closes",
    threads: [
      thread("a", [link(1, {}), link(2, closed(-60)), link(3, merged(-60)), link(4, null, { source: "stack-dismissed" })]),
      thread("b", [link(1, {})]),
    ],
    host: { 1: says(), 2: says(closed(-60)), 3: says(merged(-60)) },
    steps: [
      { minutes: 1 },
      { command: "gh pr merge 1 --auto --squash", id: "one", status: "running", thread: "a" },
      { host: { 1: says(merged(1)) } },
      { command: "gh pr merge 1 --auto --squash", id: "one", status: "completed", thread: "a" },
      { command: "gh pr merge 1 --auto --squash", id: "one", status: "completed", thread: "a" },
      { command: "gh pr close 2", id: "two", status: "failed", thread: "a" },
      { command: "gh pr view 2", id: "three", status: "completed", thread: "a" },
      { run: "running", thread: "a" },
      { run: "completed", thread: "a" },
      { run: "completed", thread: "a" },
      { command: "glab mr merge 1", id: "four", status: "running", thread: "b" },
      { run: "cancelled", thread: "b" },
      { command: "glab mr merge 1", id: "five", status: "interrupted", thread: "b" },
      { run: "rolled_back", thread: "b" },
    ],
  },
  {
    name: "a thread that settles is read a last time",
    threads: [thread("a", [link(1, {}), link(2, closed(-60)), link(3, merged(-60)), link(4)])],
    host: { 1: says({ title: "Last" }), 2: says(closed(-60)), 3: says(), 4: fails("not-found") },
    steps: [{ minutes: 1 }, { settle: "a" }, { minutes: 16 }],
  },
  {
    name: "a side chat's copy follows its parent",
    threads: [
      thread("parent", [link(1, {}), link(2, {})]),
      thread("copy", [link(1, {})], side("parent")),
      thread("settled parent", [link(3, {})], { settledOverride: "settled", settledAt: at(-1) }),
      thread("copy of settled", [link(3, {})], side("settled parent")),
      thread("own link", [link(3, {}, { linkedAt: at(-3), repository: "acme/other" })], side("settled parent")),
    ],
    host: { 1: says(), 2: says(), 3: says() },
    steps: [{ minutes: 2 }, { settle: "parent" }, { minutes: 2 }],
  },
  {
    name: "a command that is refused is tried again",
    threads: [thread("a", [link(1, {})]), thread("b", [link(1, {})])],
    host: { 1: { ...says({ title: "New" }), stack: stack(1, 2) }, 2: { ...says(), stack: stack(1, 2) } },
    refuse: 1,
    steps: [{ minutes: 3 }],
  },
  {
    name: "what is not linked any more is forgotten",
    threads: [thread("a", [link(1, { updatedAt: at(-90) })])],
    host: { 1: fails("not-found") },
    steps: [{ minutes: 2 }, { drop: "a" }, { minutes: 1 }, { create: thread("b", [link(1, {})]) }, { minutes: 1 }],
  },
  {
    name: "many are read together",
    threads: Array.from({ length: 30 }, (_, i) => thread(`t${String(i).padStart(2, "0")}`, [link(i + 1)])),
    host: Object.fromEntries(Array.from({ length: 30 }, (_, i) => [i + 1, says()])),
    steps: [{ minutes: 1 }],
  },
];

const errorOf = (kind, operation) => {
  if (typeof kind === "object") {
    return new PullRequestOperationError({
      operation,
      detail: "The host said to wait.",
      cause: new PullRequestProviderError({
        provider: "github",
        operation,
        reason: "rate-limited",
        detail: "The host said to wait.",
        ...kind,
      }),
    });
  }
  if (kind === "not-found") {
    return new PullRequestOperationError({ operation, detail: "Not found.", reason: "not-found" });
  }
  if (kind === "down") return new PullRequestOperationError({ operation, detail: "The host is down." });
  return new PullRequestUnavailableError({ reason: kind });
};

const record = (scenario) =>
  Effect.gen(function* () {
    yield* TestClock.setTime(NOW);
    const threads = new Map(scenario.threads.map((it) => [it.id, structuredClone(it)]));
    const host = { ...scenario.host };
    let refuse = scenario.refuse ?? 0;
    let reads = [];
    let commands = [];
    const events = yield* Queue.unbounded();
    const now = () => Effect.map(Effect.clockWith((clock) => clock.currentTimeMillis), (ms) => new Date(ms).toISOString());
    const read = (what, ref) => reads.push(`${what} ${ref.projectId} ${ref.host}/${ref.repository}#${ref.number}`);

    const orchestrator = {
      streamReactorEvents: () => Stream.fromQueue(events),
      dispatch: (command) =>
        Effect.gen(function* () {
          const { commandId, ...told } = command;
          if (refuse > 0) {
            refuse -= 1;
            commands.push({ ...told, refused: true });
            return yield* Effect.fail(new Error("refused"));
          }
          commands.push(told);
          const held = threads.get(command.threadId);
          const same = (it) => it.number === command.number && it.repository.toLowerCase() === command.repository.toLowerCase();
          if (command.type === "thread.pull-request.link") {
            held.updatedAt = yield* now();
            const made = { ...link(command.number), url: command.url, source: command.source, linkedAt: yield* now() };
            held.pullRequests = [...held.pullRequests, made];
            yield* Queue.offer(events, { type: "thread.pull-request-synced", threadId: held.id, payload: structuredClone(held) });
          } else {
            const existing = held.pullRequests.find(same);
            // As the decider spells the key.
            Object.assign(existing, { host: existing.host.toLowerCase(), repository: existing.repository.toLowerCase() });
            Object.assign(existing, { snapshot: command.snapshot, stack: command.stack });
            if (command.url) existing.url = command.url;
            yield* Queue.offer(events, { type: "thread.pull-request-link-updated", threadId: held.id, payload: structuredClone(existing) });
          }
        }),
    };
    const projections = {
      getThreadsWithPullRequests: (only) =>
        Effect.sync(() =>
          [...threads.values()]
            .filter((it) => it.pullRequests.length > 0 && (only === undefined || it.id === only))
            .sort((a, b) => (a.updatedAt < b.updatedAt ? -1 : a.updatedAt > b.updatedAt ? 1 : a.id < b.id ? -1 : 1))
            .map((it) => structuredClone(it)),
        ),
    };
    const answer = (ref, what, value, error) => {
      read(what, ref);
      return error === undefined ? Effect.succeed(value) : Effect.fail(errorOf(error, what));
    };
    const service = {
      withSharedProjectReads: (effect) => effect,
      batchesReads: () => Effect.succeed(true),
      invalidate: ({ reference }) => Effect.sync(() => void read("invalidate", reference)),
      summary: (ref) =>
        Effect.suspend(() => {
          const said = host[ref.number];
          const url = `https://${ref.host}/${ref.repository}/pull/${ref.number}`;
          return answer(ref, "summary", said?.summary && { url, ...said.summary }, said?.error);
        }),
      stack: (ref, options) =>
        Effect.suspend(() => {
          if (options.includeDetails !== false) throw new Error("details were asked for");
          return answer(ref, "stack", host[ref.number]?.stack ?? null, host[ref.number]?.stackError);
        }),
      subscribeStateChanges: Effect.succeed(Stream.empty),
    };
    const git = { subscribePullRequestStateChanges: Effect.succeed(Stream.empty) };
    const services = Layer.mergeAll(
      Layer.succeed(Orchestrator.OrchestratorV2, orchestrator),
      Layer.succeed(ProjectionStore.ProjectionStoreV2, projections),
      Layer.succeed(PullRequestService.PullRequestService, service),
      Layer.succeed(GitManager.GitManager, git),
      Layer.succeed(SecureRandom.SecureRandom, SecureRandom.make((size) => new Uint8Array(size).fill(1))),
    );
    const reactor = yield* Reactor.make.pipe(Effect.provide(services));
    const calm = Effect.gen(function* () {
      for (let turn = 0; turn < 4; turn++) {
        for (let i = 0; i < 300; i++) yield* Effect.yieldNow;
        yield* reactor.drain;
      }
    });
    const log = [];
    let step = -1;
    let minute = 0;
    const note = Effect.gen(function* () {
      yield* calm;
      if (reads.length > 0 || commands.length > 0) {
        log.push(JSON.parse(JSON.stringify({ step, minute, reads: reads.sort(), commands })));
      }
      reads = [];
      commands = [];
    });
    yield* reactor.start();
    yield* note;
    for (const one of scenario.steps) {
      step += 1;
      const held = threads.get(one.thread ?? one.settle);
      if (one.host) Object.assign(host, one.host);
      else if (one.minutes) {
        for (let i = 0; i < one.minutes; i++) {
          minute += 1;
          yield* TestClock.adjust("1 minute");
          yield* note;
        }
      } else if (one.request) {
        for (const number of one.request) {
          yield* reactor.requestSync({ host: "github.com", repository: "acme/app", number });
        }
      } else if (one.requestUrl) yield* reactor.requestSync(one.requestUrl);
      else if (one.link) {
        const existing = held.pullRequests.some((it) => it.number === one.link);
        if (!existing) held.pullRequests = [...held.pullRequests, link(one.link)];
        held.updatedAt = yield* now();
        yield* Queue.offer(events, { type: "thread.pull-request-synced", threadId: held.id, payload: structuredClone(held) });
      } else if (one.create) {
        threads.set(one.create.id, structuredClone(one.create));
        yield* Queue.offer(events, { type: "thread.created", threadId: one.create.id, payload: one.create });
      } else if (one.drop) threads.delete(one.drop);
      else if (one.command) {
        const payload = { type: "command_execution", id: one.id, status: one.status, input: one.command };
        yield* Queue.offer(events, { type: "turn-item.updated", threadId: held.id, payload });
      } else if (one.run) {
        yield* Queue.offer(events, { type: "run.updated", threadId: held.id, payload: { status: one.run } });
      } else if (one.settle) {
        Object.assign(held, { settledOverride: "settled", settledAt: yield* now() });
        yield* Queue.offer(events, { type: "thread.settled", threadId: held.id, payload: structuredClone(held) });
      } else throw new Error(JSON.stringify(one));
      yield* note;
    }
    return { ...JSON.parse(JSON.stringify(scenario)), log };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer()));

const recorded = [];
for (const scenario of cases) recorded.push(await Effect.runPromise(record(scenario)));
writeExpected("sync", recorded);
